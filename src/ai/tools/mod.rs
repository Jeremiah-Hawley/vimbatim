pub mod edit;
pub mod mark;
pub mod permission;
pub mod read;
use crate::{document::TabId, state::AppState};
use serde_json::{json, Value};
/// Describes the document and text change shown before an edit is approved.
#[derive(Clone, Debug, PartialEq)]
pub struct EditPreview {
    pub document: String,
    pub before: String,
    pub after: String,
    pub tab: Option<(TabId, u64)>,
}
/// A read-only document operation or an explicitly approval-gated edit.
pub trait AiTool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn input_schema(&self) -> Value;
    fn is_edit(&self) -> bool {
        false
    }
    /// Shows an approval card on every call, whatever the edit mode.
    fn always_ask(&self) -> bool {
        false
    }
    /// The reply sent when the user rejects the card.
    fn declined(&self) -> Result<String, String> {
        Err(crate::ai::approval::DECLINED.into())
    }
    fn preview(&self, _: &AppState, _: &Value) -> Result<EditPreview, String> {
        Err("This tool does not edit documents.".into())
    }
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String>;
}
/// Registry of document tools exposed by the local MCP server.
pub struct ToolRegistry {
    tools: Vec<Box<dyn AiTool>>,
}
impl ToolRegistry {
    pub fn new(tools: Vec<Box<dyn AiTool>>) -> Self {
        Self { tools }
    }
    pub fn standard() -> Self {
        Self::new(vec![
            Box::new(read::ListDocuments),
            Box::new(read::ReadDocument),
            Box::new(read::SearchDocuments),
            Box::new(read::OutlineDocument),
            Box::new(read::ReadSection),
            Box::new(read::ListSkills),
            Box::new(read::ReadSkill),
            Box::new(permission::PermissionPrompt),
            Box::new(edit::InsertParagraphs),
            Box::new(edit::CopyParagraphs),
            Box::new(edit::NewDocument),
            Box::new(edit::ReplaceText),
            Box::new(edit::DeleteParagraphs),
            Box::new(edit::ApplyStyle),
            Box::new(mark::MarkCard),
        ])
    }
    pub fn get(&self, name: &str) -> Option<&dyn AiTool> {
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .map(|t| t.as_ref())
    }
    pub fn list_json(&self, allow_edits: bool) -> Value {
        Value::Array(self.tools.iter().filter(|t|allow_edits||!t.is_edit()).map(|t|json!({"name":t.name(),"description":t.description(),"inputSchema":t.input_schema()})).collect())
    }
}
/// Rejects an edit preview if its open document changed or closed.
pub fn check_fresh(state: &AppState, p: &EditPreview) -> Result<(), String> {
    let Some((id, version)) = p.tab else {
        return Ok(());
    };
    match state.ai_content_version(id) {
        Some(now) if now == version => Ok(()),
        Some(_) => Err(
            "The document changed after this edit was proposed. Read it again and retry.".into(),
        ),
        None => Err("That document is no longer open.".into()),
    }
}
pub fn str_arg<'a>(v: &'a Value, name: &str) -> Result<&'a str, String> {
    v.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing or non-text argument: {name}"))
}
pub fn opt_usize_arg(v: &Value, name: &str) -> Result<Option<usize>, String> {
    match v.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| format!("Argument {name} must be a non-negative integer.")),
    }
}
pub fn usize_arg(v: &Value, name: &str) -> Result<usize, String> {
    opt_usize_arg(v, name)?.ok_or_else(|| format!("Missing argument: {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_exposes_only_read_tools_when_edits_are_disabled() {
        let r = ToolRegistry::standard();
        let read = r.list_json(false);
        let names: Vec<_> = read
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"read_document"));
        assert!(!names.contains(&"replace_text"));
        assert!(r.get("apply_style").unwrap().is_edit());
        assert!(usize_arg(&json!({"n":3}), "n").is_ok());
        assert!(usize_arg(&json!({"n":-1}), "n").is_err());
    }

    pub(crate) fn workspace(tag: &str) -> (AppState, std::path::PathBuf) {
        let dir = crate::ai::test_dir(tag).canonicalize().unwrap();
        std::fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/lists_reference.docx"
            ),
            dir.join("lists_reference.docx"),
        )
        .unwrap();
        let mut state = AppState::ai_test_state(&["Warming is real", "second line"]);
        state.ai_test_set_workdir(dir.clone());
        (state, dir)
    }

    #[test]
    fn standard_registry_lists_read_tools_with_schemas() {
        let listed = ToolRegistry::standard().list_json(false);
        let names: Vec<_> = listed
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        for name in ["list_documents", "read_document", "search_documents"] {
            assert!(names.contains(&name));
        }
        for item in listed.as_array().unwrap() {
            assert_eq!(item["inputSchema"]["type"], "object");
            assert!(!item["description"].as_str().unwrap().is_empty());
        }
    }
    #[test]
    fn unknown_tool_names_are_not_found() {
        assert!(ToolRegistry::standard().get("delete_everything").is_none());
    }
    #[test]
    fn list_documents_shows_tabs_and_workspace_files() {
        let (mut s, _) = workspace("tools-list");
        let out = ToolRegistry::standard()
            .get("list_documents")
            .unwrap()
            .run(&mut s, &json!({}))
            .unwrap();
        assert!(out.contains("Open tabs:"));
        assert!(out.contains("lists_reference.docx"));
    }
    #[test]
    fn read_open_document_returns_numbered_text_and_ranges() {
        let (mut s, _) = workspace("tools-read-open");
        let title = s.ai_tabs()[0].title.clone();
        let t = ToolRegistry::standard();
        let read = t.get("read_document").unwrap();
        let out = read.run(&mut s, &json!({"document":title})).unwrap();
        assert!(out.contains("2 paragraphs"));
        assert!(out.ends_with("1 Warming is real\n2 second line"));
        let ranged = read
            .run(
                &mut s,
                &json!({"document":title,"first_paragraph":2,"last_paragraph":2}),
            )
            .unwrap();
        assert!(ranged.ends_with("2 second line"));
        assert!(!ranged.contains("Warming"));
    }
    #[test]
    fn read_closed_docx_without_opening_tab() {
        let (mut s, _) = workspace("tools-read-closed");
        let tabs = s.ai_tabs().len();
        let out = ToolRegistry::standard()
            .get("read_document")
            .unwrap()
            .run(&mut s, &json!({"document":"lists_reference.docx"}))
            .unwrap();
        assert!(out.starts_with("Document: lists_reference.docx"));
        assert!(out.lines().count() > 1);
        assert_eq!(s.ai_tabs().len(), tabs);
    }
    #[test]
    fn read_document_reports_bad_arguments_and_missing_documents() {
        let (mut s, _) = workspace("tools-read-bad");
        let t = ToolRegistry::standard();
        let read = t.get("read_document").unwrap();
        assert!(read
            .run(&mut s, &json!({}))
            .unwrap_err()
            .contains("document"));
        assert!(read.run(&mut s, &json!({"document":7})).is_err());
        assert!(read
            .run(&mut s, &json!({"document":"missing.docx"}))
            .is_err());
    }
    #[test]
    fn search_is_case_insensitive_and_reports_document_and_paragraph() {
        let (mut s, _) = workspace("tools-search");
        let title = s.ai_tabs()[0].title.clone();
        let search = ToolRegistry::standard();
        let tool = search.get("search_documents").unwrap();
        let hit = tool.run(&mut s, &json!({"query":"WARMING"})).unwrap();
        assert!(hit.contains(&format!("{title}:1: Warming is real")));
        assert!(tool
            .run(&mut s, &json!({"query":"no-such-match"}))
            .unwrap()
            .contains("No matches"));
        assert!(tool.run(&mut s, &json!({"query":" "})).is_err());
    }
    #[test]
    fn freshness_changes_when_the_open_tab_mutates() {
        let (mut s, _) = workspace("tools-fresh");
        let id = s.ai_tabs()[0].id;
        let p = EditPreview {
            document: "x".into(),
            before: String::new(),
            after: String::new(),
            tab: Some((id, s.ai_content_version(id).unwrap())),
        };
        assert!(check_fresh(&s, &p).is_ok());
        s.ai_insert_paragraphs(id, 0, &["edited".into()]).unwrap();
        assert!(check_fresh(&s, &p).unwrap_err().contains("changed"));
        let closed = EditPreview { tab: None, ..p };
        assert!(check_fresh(&s, &closed).is_ok());
    }
}
