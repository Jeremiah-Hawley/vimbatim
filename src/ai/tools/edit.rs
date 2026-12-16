use super::{str_arg, usize_arg, AiTool, EditPreview};
use crate::{
    ai::doc_text::{self, DocRef},
    document::{Paragraph, TabId},
    state::{AiStyle, AppState},
};
use serde_json::{json, Value};
struct Target {
    name: String,
    paragraphs: Vec<Paragraph>,
    tab: Option<(TabId, u64)>,
}
fn target(s: &AppState, a: &Value) -> Result<Target, String> {
    let d = doc_text::resolve(s, str_arg(a, "document")?)?;
    let tab = if let DocRef::Open(id) = d {
        s.ai_content_version(id).map(|v| (id, v))
    } else {
        None
    };
    Ok(Target {
        name: doc_text::display_name(s, &d),
        paragraphs: doc_text::load(s, &d)?,
        tab,
    })
}
pub(super) fn open(s: &mut AppState, a: &Value) -> Result<TabId, String> {
    match doc_text::resolve(s, str_arg(a, "document")?)? {
        DocRef::Open(id) => Ok(id),
        DocRef::Closed(p) => {
            s.open_file(p.clone());
            s.ai_tab_for_path(&p)
                .ok_or_else(|| format!("Could not open {}", p.display()))
        }
    }
}
fn texts(a: &Value) -> Result<Vec<String>, String> {
    let a = a
        .get("paragraphs")
        .and_then(Value::as_array)
        .ok_or("Missing paragraphs array")?;
    let v: Option<Vec<_>> = a.iter().map(|x| x.as_str().map(str::to_owned)).collect();
    let v = v.ok_or("Paragraphs must all be text")?;
    if v.is_empty() {
        return Err("Paragraphs must not be empty".into());
    }
    Ok(v)
}
fn preview(target: Target, before: String, after: String) -> EditPreview {
    EditPreview {
        document: target.name,
        before,
        after,
        tab: target.tab,
    }
}
pub struct InsertParagraphs;
impl AiTool for InsertParagraphs {
    fn name(&self) -> &'static str {
        "insert_paragraphs"
    }
    fn description(&self) -> &'static str {
        "Insert plain-text paragraphs after a paragraph number; zero inserts at the top."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "after_paragraph": {"type": "integer", "minimum": 0},
                "paragraphs": {"type": "array", "items": {"type": "string"}, "minItems": 1}
            },
            "required": ["document", "after_paragraph", "paragraphs"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, s: &AppState, a: &Value) -> Result<EditPreview, String> {
        let t = target(s, a)?;
        let after = usize_arg(a, "after_paragraph")?;
        if after > t.paragraphs.len() {
            return Err("Insertion position out of range".into());
        }
        Ok(preview(
            t,
            format!("(insert after paragraph {after})"),
            texts(a)?.join("\n"),
        ))
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let n = usize_arg(a, "after_paragraph")?;
        let p = texts(a)?;
        let id = open(s, a)?;
        s.ai_insert_paragraphs(id, n, &p)?;
        let count: usize = p.iter().map(|t| t.split('\n').count()).sum();
        Ok(format!("Inserted paragraphs {}-{}.", n + 1, n + count))
    }
}
/// What the app's own copy and paste carries (`rich_clipboard`): run
/// formatting, heading level and alignment. Pictures, note references, list
/// markers and unmodelled XML belong to the source file and stay behind.
fn copied(source: &[Paragraph]) -> Vec<Paragraph> {
    let mut out: Vec<Paragraph> = source
        .iter()
        .map(|p| Paragraph {
            runs: p
                .runs
                .iter()
                .filter(|r| r.drawing.is_none())
                .cloned()
                .collect(),
            heading: p.heading,
            alignment: p.alignment,
            ..Paragraph::default()
        })
        .collect();
    crate::document_ops::strip_note_refs(&mut out);
    out
}
/// The source paragraphs a copy names, read from the live tab if it is open.
fn copy_source(s: &AppState, a: &Value) -> Result<Vec<Paragraph>, String> {
    let d = doc_text::resolve(s, str_arg(a, "from_document")?)?;
    let all = doc_text::load(s, &d)?;
    let first = usize_arg(a, "first_paragraph")?;
    let last = usize_arg(a, "last_paragraph")?;
    if first == 0 || first > last || last > all.len() {
        return Err("Source paragraph range out of bounds".into());
    }
    Ok(copied(&all[first - 1..last]))
}
/// `after_heading`, refusing it alongside `after_paragraph`.
fn heading(a: &Value) -> Result<Option<&str>, String> {
    match (
        a.get("after_heading").and_then(Value::as_str),
        a.get("after_paragraph"),
    ) {
        (Some(_), Some(p)) if !p.is_null() => {
            Err("Give after_heading or after_paragraph, not both".into())
        }
        (h, _) => Ok(h),
    }
}
pub struct CopyParagraphs;
impl AiTool for CopyParagraphs {
    fn name(&self) -> &'static str {
        "copy_paragraphs"
    }
    fn description(&self) -> &'static str {
        "Copy a paragraph range, keeping its formatting, and paste it after a paragraph number in the same or another document (zero pastes at the top), or with after_heading at the end of that heading's section. Use this instead of insert_paragraphs to move or duplicate formatted text such as cards. Use after_heading to add finished cards to a document the user is editing: it can't land in the wrong place, and the user's undo won't remove it."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "from_document": {"type": "string"},
                "first_paragraph": {"type": "integer", "minimum": 1},
                "last_paragraph": {"type": "integer", "minimum": 1},
                "document": {"type": "string", "description": "Document to paste into"},
                "after_paragraph": {"type": "integer", "minimum": 0},
                "after_heading": {"type": "string", "description": "Full text of the pocket, hat, block or tag to add to the end of; instead of after_paragraph"}
            },
            "required": ["from_document", "first_paragraph", "last_paragraph", "document"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, s: &AppState, a: &Value) -> Result<EditPreview, String> {
        let mut t = target(s, a)?;
        let place = match heading(a)? {
            Some(h) => {
                doc_text::heading_end(&t.paragraphs, h)?;
                // Found again by its text when approved, so the user typing
                // meanwhile doesn't make this card stale.
                t.tab = None;
                format!("(paste at the end of \"{h}\")")
            }
            None => {
                let after = usize_arg(a, "after_paragraph")?;
                if after > t.paragraphs.len() {
                    return Err("Insertion position out of range".into());
                }
                format!("(paste after paragraph {after})")
            }
        };
        let source = copy_source(s, a)?;
        Ok(preview(
            t,
            place,
            doc_text::format_paragraphs(&source, 1, source.len()),
        ))
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let h = heading(a)?;
        // Read the source before `open` can change which tabs exist.
        let source = copy_source(s, a)?;
        let count = source.len();
        let id = open(s, a)?;
        if let Some(h) = h {
            let first = s.ai_deliver(id, h, source)?;
            return Ok(format!(
                "Copied with formatting to paragraphs {first}-{}, at the end of \"{h}\".",
                first + count - 1
            ));
        }
        let n = usize_arg(a, "after_paragraph")?;
        s.ai_insert_formatted(id, n, source)?;
        Ok(format!(
            "Copied with formatting to paragraphs {}-{}.",
            n + 1,
            n + count
        ))
    }
}
pub struct NewDocument;
impl AiTool for NewDocument {
    fn name(&self) -> &'static str {
        "new_document"
    }
    fn description(&self) -> &'static str {
        "Open a blank, unsaved scratch tab in the background and get its name. Build cards there while the user edits their own file, then copy them in with copy_paragraphs and after_heading."
    }
    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, _: &AppState, _: &Value) -> Result<EditPreview, String> {
        Ok(EditPreview {
            document: "New scratch tab".into(),
            before: String::new(),
            after: "(new blank tab)".into(),
            tab: None,
        })
    }
    fn run(&self, s: &mut AppState, _: &Value) -> Result<String, String> {
        let title = s.ai_new_scratch_tab();
        Ok(format!("Opened \"{title}\". Use it as the document name."))
    }
}
pub struct ReplaceText;
impl AiTool for ReplaceText {
    fn name(&self) -> &'static str {
        "replace_text"
    }
    fn description(&self) -> &'static str {
        "Replace an exact unique text match within one paragraph."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "paragraph": {"type": "integer", "minimum": 1},
                "old_text": {"type": "string"},
                "new_text": {"type": "string"}
            },
            "required": ["document", "paragraph", "old_text", "new_text"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, s: &AppState, a: &Value) -> Result<EditPreview, String> {
        let t = target(s, a)?;
        let n = usize_arg(a, "paragraph")?;
        let p = t
            .paragraphs
            .get(n.checked_sub(1).ok_or("Paragraph starts at 1")?)
            .ok_or("Paragraph out of range")?;
        let old = str_arg(a, "old_text")?;
        let new = str_arg(a, "new_text")?;
        let text = doc_text::plain(p);
        if old.is_empty() {
            return Err("old_text must not be empty".into());
        }
        match text.matches(old).count() {
            0 => return Err("Text not found".into()),
            1 => (),
            _ => return Err("Text occurs more than once".into()),
        }
        if new.contains('\n') {
            return Err("new_text must not contain line breaks".into());
        }
        Ok(preview(t, old.into(), new.into()))
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let n = usize_arg(a, "paragraph")?;
        let old = str_arg(a, "old_text")?.to_owned();
        let new = str_arg(a, "new_text")?.to_owned();
        let id = open(s, a)?;
        s.ai_replace_text(id, n, &old, &new)?;
        Ok(format!("Replaced text in paragraph {n}."))
    }
}
pub struct DeleteParagraphs;
impl AiTool for DeleteParagraphs {
    fn name(&self) -> &'static str {
        "delete_paragraphs"
    }
    fn description(&self) -> &'static str {
        "Delete an inclusive paragraph range."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "first_paragraph": {"type": "integer", "minimum": 1},
                "last_paragraph": {"type": "integer", "minimum": 1}
            },
            "required": ["document", "first_paragraph", "last_paragraph"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, s: &AppState, a: &Value) -> Result<EditPreview, String> {
        let t = target(s, a)?;
        let first = usize_arg(a, "first_paragraph")?;
        let last = usize_arg(a, "last_paragraph")?;
        if first == 0 || first > last || last > t.paragraphs.len() {
            return Err("Paragraph range out of bounds".into());
        }
        let before = doc_text::format_paragraphs(&t.paragraphs, first, last);
        Ok(preview(t, before, "(deleted)".into()))
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let f = usize_arg(a, "first_paragraph")?;
        let l = usize_arg(a, "last_paragraph")?;
        let id = open(s, a)?;
        s.ai_delete_paragraphs(id, f, l)?;
        Ok(format!("Deleted paragraphs {f}–{l}."))
    }
}
fn remove(a: &Value) -> bool {
    a.get("remove").and_then(Value::as_bool).unwrap_or(false)
}
fn occurrence(a: &Value) -> Result<Option<usize>, String> {
    super::opt_usize_arg(a, "occurrence")
}
/// For styles that take the whole line (all but cite), `text` names the line
/// the agent means; it must still be there, or the document moved under it.
fn check_line(p: &Paragraph, n: usize, text: Option<&str>) -> Result<(), String> {
    let fold = |t: &str| super::mark::fold(t.trim()).0;
    let now = doc_text::plain(p);
    match text {
        Some(t) if fold(t) != fold(&now) => Err(format!(
            "Nothing was styled: paragraph {n} now reads \"{}\", not \"{t}\". The document changed; find the line again and retry.",
            short(&now)
        )),
        _ => Ok(()),
    }
}
fn short(t: &str) -> String {
    let t = t.trim();
    match t.char_indices().nth(60) {
        Some((i, _)) => format!("{}…", &t[..i]),
        None => t.to_string(),
    }
}
pub struct ApplyStyle;
impl AiTool for ApplyStyle {
    fn name(&self) -> &'static str {
        "apply_style"
    }
    fn description(&self) -> &'static str {
        "Apply a debate paragraph style, or emphasis, underline or highlight to one exact text match (part of a word is fine). To mark up a card body use mark_card instead. Cite may also take text to style only part of the line."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "paragraph": {"type": "integer", "minimum": 1},
                "style": {"type": "string", "enum": ["pocket", "hat", "block", "tag", "cite", "analytic", "emphasis", "underline", "highlight"]},
                "text": {"type": "string", "description": "Exact text to style; required for emphasis, underline and highlight, optional for cite (styles only that part of the line). For pocket, hat, block, tag and analytic, the line's full text, which is checked so a moved line isn't styled by mistake"},
                "occurrence": {"type": "integer", "minimum": 1, "description": "Which match of text to style when it appears more than once in the paragraph"},
                "remove": {"type": "boolean", "description": "Take underline, highlight or emphasis off the text instead of adding it"}
            },
            "required": ["document", "paragraph", "style"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, s: &AppState, a: &Value) -> Result<EditPreview, String> {
        let t = target(s, a)?;
        let n = usize_arg(a, "paragraph")?;
        let p = t
            .paragraphs
            .get(n.checked_sub(1).ok_or("Paragraph starts at 1")?)
            .ok_or("Paragraph out of range")?;
        let style = AiStyle::parse(str_arg(a, "style")?).ok_or("Unknown style")?;
        let text = a.get("text").and_then(Value::as_str);
        if matches!(
            style,
            AiStyle::Emphasis | AiStyle::Underline | AiStyle::Highlight
        ) {
            let wanted = text.ok_or("Inline style requires text")?;
            crate::state::ai_match(&doc_text::plain(p), wanted, occurrence(a)?)?;
        } else if let (AiStyle::Cite, Some(wanted)) = (style, text) {
            crate::state::ai_match(&doc_text::plain(p), wanted, occurrence(a)?)?;
        } else {
            check_line(p, n, text)?;
        }
        if remove(a) && style.card().is_some() {
            return Err("Only underline, highlight and emphasis can be removed".into());
        }
        let before = format!("{n} {}", doc_text::plain(p));
        let what = if remove(a) { "remove" } else { "add" };
        let after = format!(
            "{} ({what} {}{})",
            doc_text::plain(p),
            str_arg(a, "style")?,
            text.map(|t| format!(": \"{t}\"")).unwrap_or_default()
        );
        Ok(preview(t, before, after))
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let n = usize_arg(a, "paragraph")?;
        let style = AiStyle::parse(str_arg(a, "style")?).ok_or("Unknown style")?;
        let text = a.get("text").and_then(Value::as_str);
        let occurrence = occurrence(a)?;
        let remove = remove(a);
        let id = open(s, a)?;
        let line = |s: &AppState| {
            s.ai_paragraphs(id)
                .and_then(|p| p.get(n.wrapping_sub(1)))
                .cloned()
                .ok_or("Paragraph number is out of range")
        };
        let whole = style.card().is_some() && style != AiStyle::Cite;
        if whole {
            check_line(&line(s)?, n, text)?;
        }
        let text = if whole { None } else { text };
        s.ai_apply_style_at(id, n, style, text, occurrence, remove)?;
        let done = if remove { "Removed" } else { "Applied" };
        let now = doc_text::plain(&line(s)?);
        Ok(format!(
            "{done} {style:?} in paragraph {n}: \"{}\"",
            short(&now)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::tools::{check_fresh, tests::workspace, ToolRegistry};
    use serde_json::json;

    fn tab_text(s: &AppState) -> String {
        let id = s.ai_tabs()[0].id;
        s.ai_paragraphs(id)
            .unwrap()
            .iter()
            .map(doc_text::plain)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn edit_tools_are_listed_only_when_enabled() {
        let r = ToolRegistry::standard();
        let names = |yes| {
            r.list_json(yes)
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        for name in [
            "insert_paragraphs",
            "replace_text",
            "delete_paragraphs",
            "apply_style",
        ] {
            assert!(names(true).contains(&name.to_string()));
            assert!(!names(false).contains(&name.to_string()));
            assert!(r.get(name).unwrap().is_edit());
        }
        assert_eq!(names(true).len(), 15);
        assert_eq!(names(false).len(), 8);
    }
    #[test]
    fn insert_preview_is_pure_then_inserts_at_requested_position() {
        let (mut s, _) = workspace("edit-insert");
        let title = s.ai_tabs()[0].title.clone();
        let r = ToolRegistry::standard();
        let t = r.get("insert_paragraphs").unwrap();
        let args =
            json!({"document":title,"after_paragraph":1,"paragraphs":["New tag","New cite"]});
        let p = t.preview(&s, &args).unwrap();
        assert_eq!(p.after, "New tag\nNew cite");
        assert!(p.tab.is_some());
        assert_eq!(tab_text(&s), "Warming is real\nsecond line");
        t.run(&mut s, &args).unwrap();
        assert_eq!(
            tab_text(&s),
            "Warming is real\nNew tag\nNew cite\nsecond line"
        );
    }
    #[test]
    fn insert_preview_rejects_invalid_positions_payloads_and_missing_fields() {
        let (s, _) = workspace("edit-insert-invalid");
        let title = s.ai_tabs()[0].title.clone();
        let t = ToolRegistry::standard();
        let tool = t.get("insert_paragraphs").unwrap();
        for a in [
            json!({"document":title,"after_paragraph":9,"paragraphs":["x"]}),
            json!({"document":title,"after_paragraph":0,"paragraphs":[]}),
            json!({"document":title,"after_paragraph":0,"paragraphs":[1]}),
            json!({"document":title,"paragraphs":["x"]}),
        ] {
            assert!(tool.preview(&s, &a).is_err(), "{a}");
        }
    }
    #[test]
    fn replace_preview_validates_unique_unicode_matches_and_applies() {
        let (mut s, _) = workspace("edit-replace");
        let title = s.ai_tabs()[0].title.clone();
        let t = ToolRegistry::standard();
        let tool = t.get("replace_text").unwrap();
        let args = json!({"document":title,"paragraph":1,"old_text":"real","new_text":"réel"});
        let p = tool.preview(&s, &args).unwrap();
        assert_eq!((p.before.as_str(), p.after.as_str()), ("real", "réel"));
        tool.run(&mut s, &args).unwrap();
        assert_eq!(tab_text(&s), "Warming is réel\nsecond line");
        let bad = json!({"document":title,"paragraph":1,"old_text":"absent","new_text":"x"});
        assert!(tool.preview(&s, &bad).is_err());
    }
    #[test]
    fn delete_preview_shows_exact_range_and_rejects_bad_ranges() {
        let (mut s, _) = workspace("edit-delete");
        let title = s.ai_tabs()[0].title.clone();
        let t = ToolRegistry::standard();
        let tool = t.get("delete_paragraphs").unwrap();
        let args = json!({"document":title,"first_paragraph":2,"last_paragraph":2});
        assert_eq!(tool.preview(&s, &args).unwrap().before, "2 second line");
        tool.run(&mut s, &args).unwrap();
        assert_eq!(tab_text(&s), "Warming is real");
        assert!(tool
            .preview(
                &s,
                &json!({"document":title,"first_paragraph":3,"last_paragraph":2})
            )
            .is_err());
    }
    #[test]
    fn apply_style_validates_and_applies_card_and_inline_styles() {
        let (mut s, _) = workspace("edit-style");
        let title = s.ai_tabs()[0].title.clone();
        let id = s.ai_tabs()[0].id;
        let t = ToolRegistry::standard();
        let tool = t.get("apply_style").unwrap();
        let bad = json!({"document":title,"paragraph":1,"style":"comic-sans"});
        assert!(tool.preview(&s, &bad).unwrap_err().contains("style"));
        let good = json!({"document":title,"paragraph":1,"style":"tag"});
        assert_eq!(
            tool.preview(&s, &good).unwrap().after,
            "Warming is real (add tag)"
        );
        // The named line is checked, quotes folded, and the reply quotes it.
        let moved =
            json!({"document":title,"paragraph":2,"style":"pocket","text":"Warming is real"});
        assert!(tool.preview(&s, &moved).is_err());
        assert!(tool
            .run(&mut s, &moved)
            .unwrap_err()
            .contains("now reads \"second line\""));
        assert_eq!(s.ai_paragraphs(id).unwrap()[1].heading, 0);
        let named = json!({"document":title,"paragraph":1,"style":"tag","text":"Warming is real "});
        assert!(tool.preview(&s, &named).is_ok());
        assert_eq!(
            tool.run(&mut s, &named).unwrap(),
            "Applied Tag in paragraph 1: \"Warming is real\""
        );
        tool.run(&mut s, &good).unwrap();
        assert_eq!(s.ai_paragraphs(id).unwrap()[0].heading, 4);
    }
    #[test]
    fn edit_preview_becomes_stale_after_user_change() {
        let (mut s, _) = workspace("edit-stale");
        let title = s.ai_tabs()[0].title.clone();
        let id = s.ai_tabs()[0].id;
        let tool = ToolRegistry::standard();
        let t = tool.get("delete_paragraphs").unwrap();
        let args = json!({"document":title,"first_paragraph":2,"last_paragraph":2});
        let p = t.preview(&s, &args).unwrap();
        s.ai_insert_paragraphs(id, 0, &["user text".into()])
            .unwrap();
        assert!(check_fresh(&s, &p).unwrap_err().contains("changed"));
    }
    #[test]
    fn editing_a_closed_docx_opens_a_tab_without_saving() {
        let (mut s, dir) = workspace("edit-closed");
        let file = dir.join("lists_reference.docx");
        let original = std::fs::read(&file).unwrap();
        let count = s.ai_tabs().len();
        let t = ToolRegistry::standard();
        let edit = t.get("insert_paragraphs").unwrap();
        let args = json!({"document":"lists_reference.docx","after_paragraph":0,"paragraphs":["Agent line"]});
        assert!(edit.preview(&s, &args).unwrap().tab.is_none());
        edit.run(&mut s, &args).unwrap();
        let opened = s
            .ai_tabs()
            .into_iter()
            .find(|t| {
                t.path
                    .as_ref()
                    .is_some_and(|p| p.canonicalize().ok() == file.canonicalize().ok())
            })
            .unwrap();
        assert_eq!(s.ai_tabs().len(), count + 1);
        assert!(opened.modified);
        assert_eq!(
            doc_text::plain(&s.ai_paragraphs(opened.id).unwrap()[0]),
            "Agent line"
        );
        assert_eq!(std::fs::read(file).unwrap(), original);
    }
    #[test]
    fn edit_tools_refuse_paths_outside_the_workspace() {
        let (mut s, _) = workspace("edit-outside");
        let file = crate::ai::test_dir("edit-outside-file")
            .canonicalize()
            .unwrap()
            .join("secret.docx");
        std::fs::write(&file, b"x").unwrap();
        let args =
            json!({"document":file.to_str().unwrap(),"after_paragraph":0,"paragraphs":["x"]});
        let t = ToolRegistry::standard();
        let tool = t.get("insert_paragraphs").unwrap();
        assert!(tool.preview(&s, &args).is_err());
        assert!(tool.run(&mut s, &args).is_err());
    }
    #[test]
    fn copy_by_heading_reports_where_it_landed() {
        let mut s = AppState::ai_test_state(&["Aff", "card", "Neg"]);
        let id = s.ai_tabs()[0].id;
        s.ai_apply_style(id, 1, AiStyle::Block, None).unwrap();
        s.ai_apply_style(id, 3, AiStyle::Block, None).unwrap();
        let args = json!({"from_document": "test", "first_paragraph": 2, "last_paragraph": 2,
            "document": "test", "after_heading": "Aff"});
        let card = CopyParagraphs.preview(&s, &args).unwrap();
        assert!(card.before.contains("end of \"Aff\""));
        // The user typing while the card waits doesn't make it stale.
        s.ai_insert_paragraphs(id, 3, &["typed".into()]).unwrap();
        assert!(check_fresh(&s, &card).is_ok());
        s.ai_delete_paragraphs(id, 4, 4).unwrap();
        assert_eq!(
            CopyParagraphs.run(&mut s, &args).unwrap(),
            "Copied with formatting to paragraphs 3-3, at the end of \"Aff\"."
        );
        let both = json!({"from_document": "test", "first_paragraph": 2, "last_paragraph": 2,
            "document": "test", "after_heading": "Aff", "after_paragraph": 0});
        assert!(CopyParagraphs.run(&mut s, &both).is_err());
    }
    #[test]
    fn new_document_opens_unique_background_tabs() {
        let mut s = AppState::ai_test_state(&["mine"]);
        let active = s.workspace().active_tab;
        assert!(NewDocument
            .run(&mut s, &json!({}))
            .unwrap()
            .contains("\"Scratch 1\""));
        assert!(NewDocument
            .run(&mut s, &json!({}))
            .unwrap()
            .contains("\"Scratch 2\""));
        assert_eq!(s.workspace().active_tab, active);
        assert!(matches!(
            doc_text::resolve(&s, "Scratch 2"),
            Ok(DocRef::Open(_))
        ));
    }
    #[test]
    fn copy_keeps_formatting_and_checks_both_ranges() {
        let mut s = AppState::ai_test_state(&["Tag line", "body", "end"]);
        let id = s.ai_tabs()[0].id;
        s.ai_apply_style(id, 1, AiStyle::Tag, None).unwrap();
        s.ai_apply_style(id, 2, AiStyle::Underline, Some("body"))
            .unwrap();
        let args = json!({"from_document": "test", "first_paragraph": 1, "last_paragraph": 2,
            "document": "test", "after_paragraph": 3});
        let preview = CopyParagraphs.preview(&s, &args).unwrap();
        assert!(preview.after.contains("[tag] Tag line"));
        CopyParagraphs.run(&mut s, &args).unwrap();
        let p = s.ai_paragraphs(id).unwrap();
        assert_eq!(p.len(), 5);
        assert_eq!((p[3].heading, &p[3].runs), (p[0].heading, &p[0].runs));
        assert!(p[4].runs.iter().all(|r| r.underline));
        s.undo();
        assert_eq!(s.ai_paragraphs(id).unwrap().len(), 3);
        for bad in [
            json!({"from_document": "test", "first_paragraph": 2, "last_paragraph": 9,
                "document": "test", "after_paragraph": 0}),
            json!({"from_document": "test", "first_paragraph": 1, "last_paragraph": 1,
                "document": "test", "after_paragraph": 9}),
        ] {
            assert!(CopyParagraphs.preview(&s, &bad).is_err());
            assert!(CopyParagraphs.run(&mut s, &bad).is_err());
        }
        assert_eq!(s.ai_paragraphs(id).unwrap().len(), 3);
    }
}
