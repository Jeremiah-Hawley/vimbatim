//! Lets the user answer the CLI's own permission prompts in the sidebar.
//!
//! Headless `claude -p` has no terminal to ask in, so a tool that isn't
//! pre-allowed (an MCP server inherited from the user's Claude config, such
//! as a web search connector) was simply refused. Passing this tool as
//! `--permission-prompt-tool` makes the CLI call it instead; it always shows
//! an approval card and answers with the CLI's allow/deny JSON.
use super::{str_arg, AiTool, EditPreview};
use crate::state::AppState;
use serde_json::{json, Value};

pub const NAME: &str = "permission_prompt";
/// The name the CLI knows it by, as served from the `vimbatim` MCP server.
pub const CLI_NAME: &str = "mcp__vimbatim__permission_prompt";
const MAX_INPUT_CHARS: usize = 600;

/// `mcp__server__tool` as `server: tool`; built-in tool names pass through.
fn display_name(tool: &str) -> String {
    tool.strip_prefix("mcp__")
        .and_then(|rest| rest.split_once("__"))
        .map(|(server, name)| format!("{server}: {name}"))
        .unwrap_or_else(|| tool.to_string())
}

pub struct PermissionPrompt;
impl AiTool for PermissionPrompt {
    fn name(&self) -> &'static str {
        NAME
    }
    fn description(&self) -> &'static str {
        "Used by Claude Code to ask the user for permission. Do not call it yourself."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "tool_name": {"type": "string"},
                "input": {"type": "object"},
                "tool_use_id": {"type": "string"}
            },
            "required": ["tool_name", "input"]
        })
    }
    fn always_ask(&self) -> bool {
        true
    }
    fn preview(&self, _: &AppState, a: &Value) -> Result<EditPreview, String> {
        let input = serde_json::to_string_pretty(&a["input"]).unwrap_or_default();
        let mut shown: String = input.chars().take(MAX_INPUT_CHARS).collect();
        if shown.len() < input.len() {
            shown.push('…');
        }
        Ok(EditPreview {
            document: display_name(str_arg(a, "tool_name")?),
            before: "The agent wants to use this tool with:".into(),
            after: shown,
            tab: None,
        })
    }
    fn run(&self, _: &mut AppState, a: &Value) -> Result<String, String> {
        Ok(json!({"behavior": "allow", "updatedInput": a["input"]}).to_string())
    }
    fn declined(&self) -> Result<String, String> {
        Ok(json!({
            "behavior": "deny",
            "message": "The user declined this in Vimbatim. Don't retry it; ask what they want instead."
        })
        .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_in_the_clis_permission_format() {
        let mut s = AppState::ai_test_state(&["x"]);
        let args = json!({
            "tool_name": "mcp__claude_ai_Keenable_Web_Search__search_web_pages",
            "input": {"query": "mammoth de-extinction"},
            "tool_use_id": "t1"
        });
        let preview = PermissionPrompt.preview(&s, &args).unwrap();
        assert_eq!(
            preview.document,
            "claude_ai_Keenable_Web_Search: search_web_pages"
        );
        assert!(preview.after.contains("mammoth de-extinction"));
        let allow: Value =
            serde_json::from_str(&PermissionPrompt.run(&mut s, &args).unwrap()).unwrap();
        assert_eq!(allow["behavior"], "allow");
        assert_eq!(allow["updatedInput"]["query"], "mammoth de-extinction");
        let deny: Value = serde_json::from_str(&PermissionPrompt.declined().unwrap()).unwrap();
        assert_eq!(deny["behavior"], "deny");
        assert_eq!(display_name("WebFetch"), "WebFetch");
        assert!(PermissionPrompt.always_ask() && !PermissionPrompt.is_edit());
    }
}
