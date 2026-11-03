//! Pi coding agent CLI provider (`pi -p --mode json`).
//!
//! Pi has no MCP client, so Vimbatim's document tools reach it through a
//! small extension (`pi_bridge.ts`) that registers each tool of the local
//! MCP server and forwards calls over HTTP. Pi has no permission prompts
//! either; edits still go through Vimbatim's own approval cards.
use crate::ai::{
    claude_code::{locate_named, search_dirs},
    provider::{spawn_streaming, AgentEvent, AgentProvider, TurnHandle, TurnRequest},
};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{mpsc::Sender, Arc, Mutex},
};

pub const ID: &str = "pi";
const BRIDGE: &str = include_str!("pi_bridge.ts");
#[cfg(windows)]
const CLI_NAMES: &[&str] = &["pi.cmd", "pi.exe"];
#[cfg(not(windows))]
const CLI_NAMES: &[&str] = &["pi"];

pub struct PiProvider {
    models: Arc<Mutex<Vec<String>>>,
}
impl PiProvider {
    /// Starts from Pi's catalog file, then, unless the user picked an
    /// `enabledModels` list, swaps in `pi --list-models` once it answers:
    /// that's the only source that knows extension providers (such as
    /// Antigravity) and which logins exist, but Pi takes seconds to start.
    pub fn new(cli_override: Option<&Path>) -> Self {
        let dir = pi_agent_dir();
        let enabled = enabled_models(&dir.join("settings.json"));
        let models = Arc::new(Mutex::new(if enabled.is_empty() {
            catalog_models(&dir.join("models-store.json"))
        } else {
            enabled.clone()
        }));
        if enabled.is_empty() {
            if let Ok(cli) = locate_named(CLI_NAMES, "Pi", cli_override, &search_dirs()) {
                let models = models.clone();
                std::thread::spawn(move || {
                    let mut cmd = Command::new(cli);
                    cmd.arg("--list-models").stdin(Stdio::null());
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                    }
                    let listed = cmd
                        .output()
                        .map(|o| listed_models(&String::from_utf8_lossy(&o.stdout)))
                        .unwrap_or_default();
                    if !listed.is_empty() {
                        *models.lock().unwrap() = listed;
                    }
                });
            }
        }
        Self { models }
    }
}

/// `pi --list-models` prints a table: a `provider model ...` header, then
/// one model per row. Columns are padded with two or more spaces, and some
/// model names (Omniroute's) contain single spaces.
fn listed_models(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| {
            let mut cols = l.split("  ").map(str::trim).filter(|c| !c.is_empty());
            let (p, m) = (cols.next()?, cols.next()?);
            (p != "provider").then(|| format!("{p}/{m}"))
        })
        .collect()
}

fn pi_agent_dir() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".pi/agent")
}
/// Pi's model catalog as `provider/id`: the menu until `pi --list-models`
/// answers. It lacks extension providers and includes ones without a login.
fn catalog_models(path: &Path) -> Vec<String> {
    let Some(Value::Object(providers)) = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return vec![];
    };
    providers
        .iter()
        .flat_map(|(p, v)| {
            v["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(move |m| Some(format!("{p}/{}", m["id"].as_str()?)))
        })
        .collect()
}
/// Pi's `enabledModels` (its Ctrl+P cycle), so the picker matches what the
/// user set up in Pi.
fn enabled_models(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["enabledModels"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| m.as_str().map(str::to_owned))
        .collect()
}

pub fn build_args(r: &TurnRequest, bridge: Option<&Path>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--mode",
        "json",
        // Vimbatim's tools only: no bash, read, edit or write.
        "--no-builtin-tools",
        "--no-skills",
        "--no-prompt-templates",
        // Nobody can answer a project-trust question headless.
        "--no-approve",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    // "Inherit CLI MCP servers" off means none of the user's own Pi
    // extensions, which is where Pi's MCP adapters live.
    if r.strict_mcp {
        a.push("--no-extensions".into());
    }
    if let Some(bridge) = bridge {
        a.extend(["-e".into(), bridge.to_string_lossy().into_owned()]);
    }
    a.extend([
        "--append-system-prompt".into(),
        r.system_prompt_path.to_string_lossy().into_owned(),
    ]);
    for (flag, value) in [
        ("--model", r.model.as_ref()),
        ("--session-id", r.session_id.as_ref()),
    ] {
        if let Some(v) = value {
            a.extend([flag.into(), v.clone()])
        }
    }
    a
}

fn summary(input: &Value) -> String {
    ["document", "query", "name", "url"]
        .iter()
        .find_map(|k| input.get(k)?.as_str())
        .map(|s| s.chars().take(60).collect())
        .unwrap_or_default()
}

/// Turns Pi's JSON event stream into agent events. A failed model call is
/// an assistant message with `stopReason: "error"`, but Pi may retry it, so
/// the error is only reported if it's still the last word when Pi settles.
#[derive(Default)]
pub struct Parser {
    last_error: Option<String>,
}
impl Parser {
    pub fn line(&mut self, line: &str) -> Vec<AgentEvent> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![];
        };
        match v["type"].as_str() {
            Some("session") => v["id"]
                .as_str()
                .map(|id| vec![AgentEvent::SessionStarted(id.into())])
                .unwrap_or_default(),
            Some("message_update") if v["assistantMessageEvent"]["type"] == "text_delta" => v
                ["assistantMessageEvent"]["delta"]
                .as_str()
                .map(|s| vec![AgentEvent::TextDelta(s.into())])
                .unwrap_or_default(),
            Some("message_end") if v["message"]["role"] == "assistant" => {
                self.last_error = (v["message"]["stopReason"] == "error").then(|| {
                    v["message"]["errorMessage"]
                        .as_str()
                        .unwrap_or("The model returned an error.")
                        .to_string()
                });
                vec![]
            }
            Some("tool_execution_start") => vec![AgentEvent::ToolStarted {
                id: v["toolCallId"].as_str().unwrap_or("").into(),
                name: v["toolName"].as_str().unwrap_or("").into(),
                summary: summary(&v["args"]),
            }],
            Some("tool_execution_end") => vec![AgentEvent::ToolFinished {
                id: v["toolCallId"].as_str().unwrap_or("").into(),
                is_error: v["isError"].as_bool().unwrap_or(false),
            }],
            Some("agent_settled") => vec![match self.last_error.take() {
                Some(e) => AgentEvent::Error(e),
                None => AgentEvent::Done,
            }],
            _ => vec![],
        }
    }
}

impl AgentProvider for PiProvider {
    fn id(&self) -> &'static str {
        ID
    }
    fn models(&self) -> Vec<String> {
        let mut models = vec!["default".to_string()];
        models.extend(self.models.lock().unwrap().iter().cloned());
        models
    }
    fn locate(&self, p: Option<&Path>) -> Result<PathBuf, String> {
        locate_named(CLI_NAMES, "Pi", p, &search_dirs())
    }
    fn start_turn(
        &self,
        cli: &Path,
        r: TurnRequest,
        tx: Sender<AgentEvent>,
    ) -> Result<Box<dyn TurnHandle>, String> {
        let mut cmd = Command::new(cli);
        let bridge = match &r.vimbatim {
            Some((port, token)) => {
                let dir = r.system_prompt_path.parent().unwrap_or(Path::new("."));
                let path = dir.join("vimbatim-pi.ts");
                std::fs::write(&path, BRIDGE).map_err(|e| e.to_string())?;
                cmd.env("VIMBATIM_MCP_URL", format!("http://127.0.0.1:{port}/mcp"))
                    .env("VIMBATIM_MCP_TOKEN", token);
                Some(path)
            }
            None => None,
        };
        cmd.args(build_args(&r, bridge.as_deref()))
            .current_dir(&r.cwd)
            .envs(r.env.iter().cloned());
        let mut parser = Parser::default();
        spawn_streaming(cmd, cli, &r.prompt, tx, move |line| parser.line(line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_restrict_tools_and_carry_session_model_and_bridge() {
        let r = TurnRequest {
            prompt: "secret prompt".into(),
            system_prompt_path: "/run/system.txt".into(),
            model: Some("anthropic/claude-sonnet-5-5".into()),
            session_id: Some("abc".into()),
            strict_mcp: true,
            ..TurnRequest::default()
        };
        let a = build_args(&r, Some(Path::new("/run/vimbatim-pi.ts")));
        let after = |flag: &str| {
            a.iter()
                .position(|x| x == flag)
                .and_then(|i| a.get(i + 1))
                .map(String::as_str)
        };
        assert!(a.contains(&"--no-builtin-tools".into()) && a.contains(&"--no-extensions".into()));
        assert_eq!(after("-e"), Some("/run/vimbatim-pi.ts"));
        assert_eq!(after("--append-system-prompt"), Some("/run/system.txt"));
        assert_eq!(after("--model"), Some("anthropic/claude-sonnet-5-5"));
        assert_eq!(after("--session-id"), Some("abc"));
        assert!(!a.contains(&r.prompt));
        let open = build_args(&TurnRequest::default(), None);
        assert!(!open.contains(&"--no-extensions".into()) && !open.contains(&"-e".into()));
    }

    #[test]
    fn parses_text_tools_and_a_settled_error_after_retries() {
        let mut p = Parser::default();
        assert_eq!(
            p.line(r#"{"type":"session","version":3,"id":"s1","cwd":"/x"}"#),
            vec![AgentEvent::SessionStarted("s1".into())]
        );
        assert_eq!(
            p.line(r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"café"}}"#),
            vec![AgentEvent::TextDelta("café".into())]
        );
        assert_eq!(
            p.line(r#"{"type":"tool_execution_start","toolCallId":"t","toolName":"read_document","args":{"document":"A.docx"}}"#),
            vec![AgentEvent::ToolStarted {
                id: "t".into(),
                name: "read_document".into(),
                summary: "A.docx".into()
            }]
        );
        assert_eq!(
            p.line(r#"{"type":"tool_execution_end","toolCallId":"t","toolName":"read_document","result":{},"isError":true}"#),
            vec![AgentEvent::ToolFinished {
                id: "t".into(),
                is_error: true
            }]
        );
        let failed = r#"{"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"rate limited"}}"#;
        let fine = r#"{"type":"message_end","message":{"role":"assistant","stopReason":"stop"}}"#;
        let settled = r#"{"type":"agent_settled"}"#;
        assert!(p.line(failed).is_empty());
        assert!(p.line(fine).is_empty(), "a retry that succeeds clears it");
        assert_eq!(p.line(settled), vec![AgentEvent::Done]);
        p.line(failed);
        assert_eq!(
            p.line(settled),
            vec![AgentEvent::Error("rate limited".into())]
        );
        assert!(p.line("not json").is_empty());
    }

    #[test]
    fn model_list_is_pis_enabled_models() {
        let dir = crate::ai::test_dir("pi-models");
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            r#"{"enabledModels":["claude-*","openai/gpt-6-luna"]}"#,
        )
        .unwrap();
        assert_eq!(enabled_models(&path), vec!["claude-*", "openai/gpt-6-luna"]);
        assert!(enabled_models(&dir.join("missing.json")).is_empty());
        let store = dir.join("models-store.json");
        std::fs::write(
            &store,
            r#"{"openai-codex":{"models":[{"id":"gpt-5.4"},{"id":"gpt-5.6-luna"}]},"anthropic":{"models":[{"id":"claude-opus-4-8"}]}}"#,
        )
        .unwrap();
        let table = "provider      model                            context  max-out\n\
                     omniroute     ag/gemini-3-pro                  1M       64K\n\
                     omniroute     aihorde/A-Zovya RPG Inpainting   128K     4.1K\n\
                     openai-codex  gpt-5.4                          272K     128K\n\n";
        assert_eq!(
            listed_models(table),
            vec![
                "omniroute/ag/gemini-3-pro",
                "omniroute/aihorde/A-Zovya RPG Inpainting",
                "openai-codex/gpt-5.4"
            ]
        );
        let mut got = catalog_models(&store);
        got.sort();
        assert_eq!(
            got,
            vec!["anthropic/claude-opus-4-8", "openai-codex/gpt-5.4", "openai-codex/gpt-5.6-luna"]
        );
    }
}
