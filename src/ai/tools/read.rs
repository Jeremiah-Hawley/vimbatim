use super::{str_arg, AiTool};
use crate::ai::doc_text::{self, DocRef};
use crate::state::AppState;
use serde_json::{json, Value};
const MAX_PARAGRAPHS: usize = 400;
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
        "Read a document as numbered paragraphs; optionally select a paragraph range."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "first_paragraph": {"type": "integer", "minimum": 1},
                "last_paragraph": {"type": "integer", "minimum": 1}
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
        let last = requested
            .min(n)
            .min(first.saturating_add(MAX_PARAGRAPHS - 1));
        let mut out = format!(
            "Document: {} ({n} paragraphs)\n{}",
            doc_text::display_name(s, &d),
            doc_text::format_paragraphs(&p, first, last)
        );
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
                if text.to_lowercase().contains(&q) {
                    hits.push(format!("{name}:{}: {}", i + 1, clip(&text)));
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
