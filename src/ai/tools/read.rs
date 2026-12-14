use super::{str_arg, AiTool};
use crate::ai::{
    doc_text::{self, DocRef},
    skills,
};
use crate::state::AppState;
use serde_json::{json, Value};
const MAX_PARAGRAPHS: usize = 400;
/// Roughly 6k tokens per read; longer ranges are continued in another call.
const MAX_CHARS: usize = 24_000;
const MAX_HITS: usize = 50;
const MAX_SEARCHED_FILES: usize = 200;
const HIT_CHARS: usize = 160;
pub struct ListDocuments;
impl AiTool for ListDocuments {
    fn name(&self) -> &'static str {
        "list_documents"
    }
    fn description(&self) -> &'static str {
        "List open tabs and workspace .docx files."
    }
    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    fn run(&self, s: &mut AppState, _: &Value) -> Result<String, String> {
        let mut o = String::from("Open tabs:\n");
        for t in s.ai_tabs() {
            o.push_str(&format!("- {}", t.title));
            if let Some(p) = t.path {
                o.push_str(&format!(" ({})", p.display()))
            }
            if t.modified {
                o.push_str(" [unsaved changes]")
            }
            o.push('\n')
        }
        let root = s.workspace().working_directory.clone();
        o.push_str(&format!("\nWorkspace folder: {}\n", root.display()));
        let files = doc_text::workspace_documents(&root);
        if files.is_empty() {
            o.push_str("(no .docx files)\n")
        }
        for f in files {
            o.push_str(&format!("- {f}\n"))
        }
        Ok(o)
    }
}
pub struct ReadDocument;
impl AiTool for ReadDocument {
    fn name(&self) -> &'static str {
        "read_document"
    }
    fn description(&self) -> &'static str {
        "Read a document as numbered paragraphs; select a paragraph range to save context. highlights_only shows cards as read aloud (headings, cites and highlighted words), far shorter; use it to learn what cards say."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "first_paragraph": {"type": "integer", "minimum": 1},
                "last_paragraph": {"type": "integer", "minimum": 1},
                "highlights_only": {"type": "boolean"}
            },
            "required": ["document"]
        })
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let d = doc_text::resolve(s, str_arg(a, "document")?)?;
        let p = doc_text::load(s, &d)?;
        let n = p.len();
        let first = a
            .get("first_paragraph")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1) as usize;
        let requested = a
            .get("last_paragraph")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(n);
        let limit = requested
            .min(n)
            .min(first.saturating_add(MAX_PARAGRAPHS - 1));
        let format = if a["highlights_only"].as_bool().unwrap_or(false) {
            doc_text::format_highlights
        } else {
            doc_text::format_paragraphs
        };
        let mut out = format!(
            "Document: {} ({n} paragraphs)",
            doc_text::display_name(s, &d)
        );
        let mut last = first.saturating_sub(1);
        // Always at least one paragraph, so a continuation makes progress.
        for i in first..=limit {
            let line = format(&p, i, i);
            if i > first && out.len() + line.len() > MAX_CHARS {
                break;
            }
            last = i;
            if !line.is_empty() {
                out.push('\n');
                out.push_str(&line);
            }
        }
        if last < requested.min(n) {
            out.push_str(&format!(
                "\n… {} more paragraphs. Call again with first_paragraph={}.",
                requested.min(n) - last,
                last + 1
            ))
        }
        Ok(out)
    }
}
/// Pocket, Hat, Block and Tag are heading levels 1–4 (`apply_card_style`).
const LEVELS: [&str; 4] = ["pocket", "hat", "block", "tag"];
pub struct OutlineDocument;
impl AiTool for OutlineDocument {
    fn name(&self) -> &'static str {
        "outline_document"
    }
    fn description(&self) -> &'static str {
        "List a document's headings down to a level (pocket, hat, block or tag; each includes the levels above it). Each line starts with the heading's ID, its paragraph number; pass it to read_section to read the text under that heading."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "level": {"type": "string", "enum": LEVELS}
            },
            "required": ["document", "level"]
        })
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let wanted = str_arg(a, "level")?.to_ascii_lowercase();
        let depth = LEVELS
            .iter()
            .position(|l| *l == wanted)
            .ok_or("Level must be pocket, hat, block or tag")?
            + 1;
        let d = doc_text::resolve(s, str_arg(a, "document")?)?;
        let p = doc_text::load(s, &d)?;
        let mut out = format!(
            "Outline of {} to {wanted} level (ID = paragraph number; IDs shift after edits, so outline again after changing the document):\n",
            doc_text::display_name(s, &d)
        );
        let mut found = false;
        for (i, para) in p.iter().enumerate() {
            let level = para.heading as usize;
            let Some(end) = (level <= depth)
                .then(|| crate::document_ops::section_end(&p, i))
                .flatten()
            else {
                continue;
            };
            found = true;
            out.push_str(&format!(
                "{}{} [{}] {} (paragraphs {}-{end})\n",
                "  ".repeat(level - 1),
                i + 1,
                LEVELS[level - 1],
                doc_text::plain(para).trim(),
                i + 1,
            ));
        }
        if !found {
            out.push_str("(no headings at this level)\n");
        }
        Ok(out)
    }
}
pub struct ReadSection;
impl AiTool for ReadSection {
    fn name(&self) -> &'static str {
        "read_section"
    }
    fn description(&self) -> &'static str {
        "Read a heading and all the text under it, up to the next heading of the same or a higher level. The ID is the paragraph number from outline_document."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "id": {"type": "integer", "minimum": 1},
                "first_paragraph": {"type": "integer", "minimum": 1, "description": "Continue a long section from here"},
                "highlights_only": {"type": "boolean", "description": "Headings, cites and highlighted words only"}
            },
            "required": ["document", "id"]
        })
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let id = super::usize_arg(a, "id")?;
        let d = doc_text::resolve(s, str_arg(a, "document")?)?;
        let p = doc_text::load(s, &d)?;
        let end = id
            .checked_sub(1)
            .and_then(|i| crate::document_ops::section_end(&p, i))
            .ok_or_else(|| {
                format!("Paragraph {id} is not a pocket, hat, block or tag heading. Call outline_document for current IDs.")
            })?;
        let first = super::opt_usize_arg(a, "first_paragraph")?
            .unwrap_or(id)
            .clamp(id, end);
        // Same paging and output as read_document, limited to the section.
        let range = json!({
            "document": a["document"],
            "first_paragraph": first,
            "last_paragraph": end,
            "highlights_only": a["highlights_only"]
        });
        ReadDocument.run(s, &range)
    }
}
pub struct ListSkills;
impl AiTool for ListSkills {
    fn name(&self) -> &'static str {
        "list_skills"
    }
    fn description(&self) -> &'static str {
        "List the skills: saved instructions for debate tasks such as cutting cards. Check this before starting a task a skill might cover, then load one with read_skill."
    }
    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    fn run(&self, _: &mut AppState, _: &Value) -> Result<String, String> {
        let dir = skills::skills_dir();
        let lines: Vec<String> = skills::list(&dir)
            .into_iter()
            .map(|name| {
                let first = skills::load(&dir, &name)
                    .and_then(|t| t.lines().find(|l| !l.trim().is_empty()).map(clip))
                    .unwrap_or_default();
                format!("- {name}: {first}")
            })
            .collect();
        Ok(if lines.is_empty() {
            "No skills.".into()
        } else {
            lines.join("\n")
        })
    }
}
pub struct ReadSkill;
impl AiTool for ReadSkill {
    fn name(&self) -> &'static str {
        "read_skill"
    }
    fn description(&self) -> &'static str {
        "Load a skill's full instructions by name (from list_skills) and follow them for the task."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"name": {"type": "string"}},
            "required": ["name"]
        })
    }
    fn run(&self, _: &mut AppState, a: &Value) -> Result<String, String> {
        let name = str_arg(a, "name")?.trim().trim_start_matches('/');
        skills::load(&skills::skills_dir(), name)
            .ok_or_else(|| format!("No skill named \"{name}\". Call list_skills for the names."))
    }
}
pub struct SearchDocuments;
fn clip(s: &str) -> String {
    let mut chars = s.chars();
    let out: String = chars.by_ref().take(HIT_CHARS).collect();
    if chars.next().is_some() {
        format!("{out}…")
    } else {
        out
    }
}
impl AiTool for SearchDocuments {
    fn name(&self) -> &'static str {
        "search_documents"
    }
    fn description(&self) -> &'static str {
        "Find text case-insensitively across open tabs and workspace documents."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"query": {"type": "string"}},
            "required": ["query"]
        })
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let q = str_arg(a, "query")?.trim().to_lowercase();
        if q.is_empty() {
            return Err("The query must not be empty.".into());
        }
        let tabs = s.ai_tabs();
        let mut docs: Vec<DocRef> = tabs.iter().map(|t| DocRef::Open(t.id)).collect();
        let root = s.workspace().working_directory.clone();
        for f in doc_text::workspace_documents(&root)
            .into_iter()
            .take(MAX_SEARCHED_FILES)
        {
            if let Ok(d @ DocRef::Closed(_)) = doc_text::resolve(s, &f) {
                docs.push(d)
            }
        }
        let mut hits = Vec::new();
        'docs: for d in docs {
            let Ok(paras) = doc_text::load(s, &d) else {
                continue;
            };
            let name = doc_text::display_name(s, &d);
            for (i, p) in paras.iter().enumerate() {
                let text = doc_text::plain(p);
                let lower = text.to_lowercase();
                if let Some(at) = lower.find(&q) {
                    let skip = lower[..at].chars().count().saturating_sub(HIT_CHARS / 4);
                    let around: String = text.chars().skip(skip).collect();
                    let lead = if skip > 0 { "…" } else { "" };
                    hits.push(format!("{name}:{}: {lead}{}", i + 1, clip(&around)));
                    if hits.len() >= MAX_HITS {
                        break 'docs;
                    }
                }
            }
        }
        if hits.is_empty() {
            Ok("No matches.".into())
        } else {
            Ok(hits.join("\n"))
        }
    }
}

#[cfg(test)]
mod section_tests {
    use super::*;

    fn outlined() -> AppState {
        let mut s = AppState::ai_test_state(&[
            "Aff",
            "Advantage",
            "Warming",
            "Tag one",
            "card one",
            "Tag two",
            "card two",
            "Solvency",
            "Tag three",
            "card three",
        ]);
        let id = s.ai_tabs()[0].id;
        for (n, style) in [
            (1, crate::state::AiStyle::Pocket),
            (2, crate::state::AiStyle::Hat),
            (3, crate::state::AiStyle::Block),
            (4, crate::state::AiStyle::Tag),
            (6, crate::state::AiStyle::Tag),
            (8, crate::state::AiStyle::Block),
            (9, crate::state::AiStyle::Tag),
        ] {
            s.ai_apply_style(id, n, style, None).unwrap();
        }
        s
    }

    #[test]
    fn outline_stops_at_the_requested_level_and_ids_are_paragraph_numbers() {
        let mut s = outlined();
        let out = OutlineDocument
            .run(&mut s, &json!({"document": "test", "level": "block"}))
            .unwrap();
        assert!(out.contains("\n1 [pocket] Aff (paragraphs 1-10)"));
        assert!(out.contains("\n    3 [block] Warming (paragraphs 3-7)"));
        assert!(out.contains("\n    8 [block] Solvency (paragraphs 8-10)"));
        assert!(!out.contains("[tag]"));
        let tags = OutlineDocument
            .run(&mut s, &json!({"document": "test", "level": "Tag"}))
            .unwrap();
        assert!(tags.contains("4 [tag] Tag one (paragraphs 4-5)"));
        assert!(OutlineDocument
            .run(&mut s, &json!({"document": "test", "level": "card"}))
            .is_err());
    }

    #[test]
    fn long_reads_continue_and_highlights_only_drops_unread_text() {
        let long = "word ".repeat(3000);
        let mut s = AppState::ai_test_state(&[&long, &long, "quiet", "one two three"]);
        let out = ReadDocument
            .run(&mut s, &json!({"document": "test"}))
            .unwrap();
        assert!(out.ends_with("first_paragraph=2."), "cut at MAX_CHARS");
        let id = s.ai_tabs()[0].id;
        s.ai_apply_style(id, 4, crate::state::AiStyle::Highlight, Some("two"))
            .unwrap();
        let read = ReadDocument
            .run(
                &mut s,
                &json!({"document": "test", "highlights_only": true}),
            )
            .unwrap();
        assert!(read.ends_with("(4 paragraphs)\n4 two"), "{read}");
    }

    #[test]
    fn read_section_returns_only_the_text_under_that_heading() {
        let mut s = outlined();
        let out = ReadSection
            .run(&mut s, &json!({"document": "test", "id": 3}))
            .unwrap();
        assert!(out.contains("3 [block] Warming"));
        assert!(out.contains("7 card two"));
        assert!(!out.contains("Solvency"));
        let rest = ReadSection
            .run(
                &mut s,
                &json!({"document": "test", "id": 3, "first_paragraph": 6}),
            )
            .unwrap();
        assert!(!rest.contains("Warming") && rest.contains("6 [tag] Tag two"));
        for bad in [5, 0, 99] {
            assert!(ReadSection
                .run(&mut s, &json!({"document": "test", "id": bad}))
                .is_err());
        }
    }
}

#[cfg(test)]
mod skill_tests {
    use super::*;

    #[test]
    fn skills_are_listed_with_their_first_line_and_load_by_name() {
        let mut s = AppState::ai_test_state(&["x"]);
        let list = ListSkills.run(&mut s, &json!({})).unwrap();
        // Reads the real skills folder, where a user's own cut.md may
        // replace the bundled text, so only the name is certain.
        assert!(list.contains("- cut: "));
        assert!(!ReadSkill
            .run(&mut s, &json!({"name": "/cut"}))
            .unwrap()
            .is_empty());
        for bad in ["nope", "../cut", ""] {
            assert!(ReadSkill.run(&mut s, &json!({"name": bad})).is_err());
        }
    }
}
