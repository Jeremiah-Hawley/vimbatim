//! Claude Code CLI provider.
use crate::ai::{
    provider::{AgentEvent, AgentProvider, TurnHandle, TurnRequest},
    settings::{parse_kv_lines, AiSettings},
};
use serde_json::{json, Map, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{mpsc::Sender, Arc, Mutex},
};

pub struct ClaudeCodeProvider;
#[cfg(windows)]
pub const CLI_NAMES: &[&str] = &["claude.exe", "claude.cmd"];
#[cfg(not(windows))]
pub const CLI_NAMES: &[&str] = &["claude"];
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
    {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".claude/local"));
    }
    if !cfg!(windows) {
        dirs.extend([
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/opt/homebrew/bin"),
        ]);
    }
    dirs
}
pub fn locate_in(override_path: Option<&Path>, dirs: &[PathBuf]) -> Result<PathBuf, String> {
    if let Some(p) = override_path {
        return if p.is_file() {
            Ok(p.to_path_buf())
        } else {
            Err(format!("CLI path does not exist: {}", p.display()))
        };
    }
    dirs.iter()
        .flat_map(|d| CLI_NAMES.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "Claude Code CLI not found. Install it, or set its path in Settings → AI.".into()
        })
}
pub fn build_args(r: &TurnRequest) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.extend([
        "--mcp-config".into(),
        r.mcp_config_path.to_string_lossy().into_owned(),
    ]);
    if r.strict_mcp {
        a.push("--strict-mcp-config".into())
    }
    a.extend([
        "--tools".into(),
        r.builtin_tools.join(","),
        "--allowedTools".into(),
        r.allowed_tools.join(","),
        "--append-system-prompt-file".into(),
        r.system_prompt_path.to_string_lossy().into_owned(),
    ]);
    for (flag, value) in [
        ("--model", r.model.as_ref()),
        ("--resume", r.session_id.as_ref()),
    ] {
        if let Some(v) = value {
            a.extend([flag.into(), v.clone()])
        }
    }
    a
}
fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s != "vimbatim"
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}
fn kv(text: &str) -> Value {
    Value::Object(
        parse_kv_lines(text)
            .into_iter()
            .map(|(k, v)| (k, Value::String(v)))
            .collect::<Map<_, _>>(),
    )
}
pub fn build_mcp_config(s: &AiSettings, local: Option<(u16, &str)>) -> (String, Vec<String>) {
    let (mut servers, mut allowed) = (Map::new(), Vec::new());
    if let Some((port, token)) = local {
        servers.insert("vimbatim".into(),json!({"type":"http","url":format!("http://127.0.0.1:{port}/mcp"),"headers":{"Authorization":format!("Bearer {token}")}}));
        allowed.push("mcp__vimbatim".into());
    }
    for e in &s.mcp_servers {
        let t = e.target.trim();
        if !e.enabled || t.is_empty() || !valid_name(&e.name) {
            continue;
        }
        let v = if t.starts_with("http://") || t.starts_with("https://") {
            json!({"type":"http","url":t,"headers":kv(&e.extra)})
        } else {
            let mut w = t.split_whitespace();
            json!({"command":w.next().unwrap_or_default(),"args":w.collect::<Vec<_>>(),"env":kv(&e.extra)})
        };
        servers.insert(e.name.clone(), v);
        allowed.push(format!("mcp__{}", e.name));
    }
    (json!({"mcpServers":servers}).to_string(), allowed)
}
fn truncate(s: &str, n: usize) -> String {
    let mut c = s.chars();
    let mut out: String = c.by_ref().take(n).collect();
    if c.next().is_some() {
        out.push('…')
    }
    out
}
fn summary(input: &Value) -> String {
    ["document", "query", "url", "path"]
        .iter()
        .find_map(|k| input.get(k)?.as_str())
        .map(|s| truncate(s, 60))
        .unwrap_or_default()
}
pub fn parse_line(line: &str) -> Vec<AgentEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![];
    };
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => v["session_id"]
            .as_str()
            .map(|s| vec![AgentEvent::SessionStarted(s.into())])
            .unwrap_or_default(),
        // The CLI's own /compact prints nothing else, so say it happened.
        Some("system") if v["subtype"] == "compact_boundary" => {
            vec![AgentEvent::TextDelta("Conversation compacted.".into())]
        }
        Some("stream_event")
            if v["event"]["type"] == "content_block_delta"
                && v["event"]["delta"]["type"] == "text_delta" =>
        {
            v["event"]["delta"]["text"]
                .as_str()
                .map(|s| vec![AgentEvent::TextDelta(s.into())])
                .unwrap_or_default()
        }
        Some("assistant") => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| x["type"] == "tool_use")
            .map(|x| {
                let n = x["name"].as_str().unwrap_or("");
                AgentEvent::ToolStarted {
                    id: x["id"].as_str().unwrap_or("").into(),
                    name: n.strip_prefix("mcp__vimbatim__").unwrap_or(n).into(),
                    summary: summary(&x["input"]),
                }
            })
            .collect(),
        Some("user") => v["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| x["type"] == "tool_result")
            .map(|x| AgentEvent::ToolFinished {
                id: x["tool_use_id"].as_str().unwrap_or("").into(),
                is_error: x["is_error"].as_bool().unwrap_or(false),
            })
            .collect(),
        Some("result") if v["is_error"].as_bool().unwrap_or(false) => vec![AgentEvent::Error(
            v["result"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| v["subtype"].as_str())
                .unwrap_or("Agent error")
                .into(),
        )],
        Some("result") => vec![AgentEvent::Done],
        _ => vec![],
    }
}
struct Handle(Arc<Mutex<Child>>);
impl TurnHandle for Handle {
    fn cancel(&mut self) {
        if let Ok(mut c) = self.0.lock() {
            let _ = c.kill();
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.cancel()
    }
}
impl AgentProvider for ClaudeCodeProvider {
    fn id(&self) -> &'static str {
        "claude-code"
    }
    fn models(&self) -> Vec<String> {
        ["default", "fable", "opus", "sonnet", "haiku"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }
    fn locate(&self, p: Option<&Path>) -> Result<PathBuf, String> {
        locate_in(p, &search_dirs())
    }
    fn start_turn(
        &self,
        cli: &Path,
        r: TurnRequest,
        tx: Sender<AgentEvent>,
    ) -> Result<Box<dyn TurnHandle>, String> {
        let mut cmd = Command::new(cli);
        cmd.args(build_args(&r))
            .current_dir(&r.cwd)
            .envs(r.env.iter().cloned())
            .env("MCP_TOOL_TIMEOUT", "3600000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Could not start {}: {e}", cli.display()))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(r.prompt.as_bytes());
        }
        let stdout = child.stdout.take().ok_or("CLI stdout unavailable")?;
        let stderr = child.stderr.take().ok_or("CLI stderr unavailable")?;
        let child = Arc::new(Mutex::new(child));
        let wait = child.clone();
        // Drain both pipes concurrently to avoid deadlock; stderr is retained for failed exits.
        let child2 = child.clone();
        let (err_tx, err_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut tail = std::collections::VecDeque::with_capacity(2000);
            let mut buf = [0u8; 1024];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                tail.extend(&buf[..n]);
                while tail.len() > 2000 {
                    tail.pop_front();
                }
            }
            let _ = err_tx
                .send(String::from_utf8_lossy(&tail.into_iter().collect::<Vec<_>>()).into_owned());
        });
        std::thread::spawn(move || {
            let mut terminal = false;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                for e in parse_line(&line) {
                    terminal |= matches!(e, AgentEvent::Done | AgentEvent::Error(_));
                    if tx.send(e).is_err() {
                        return;
                    }
                }
            }
            if let Ok(mut c) = child2.lock() {
                let _ = c.wait();
            }
            if !terminal {
                let e = err_rx.recv().unwrap_or_default();
                let e = e.trim();
                let msg = if e.is_empty() {
                    "The agent stopped without a response.".into()
                } else {
                    truncate_tail(e, 2000)
                };
                let _ = tx.send(AgentEvent::Error(msg));
            }
        });
        drop(wait);
        Ok(Box::new(Handle(child)))
    }
}
fn truncate_tail(s: &str, max: usize) -> String {
    let start = s
        .char_indices()
        .find(|(i, _)| s.len() - i <= max)
        .map(|(i, _)| i)
        .unwrap_or(0);
    s[start..].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::{provider::AgentEvent, settings::McpServerEntry};

    #[test]
    fn builds_restricted_args_without_prompt() {
        let r = TurnRequest {
            prompt: "private prompt".into(),
            builtin_tools: vec!["WebSearch".into()],
            allowed_tools: vec!["mcp__vimbatim".into()],
            ..TurnRequest::default()
        };
        let args = build_args(&r);
        assert!(args.contains(&"--tools".into()));
        assert!(!args.contains(&r.prompt));
        assert!(args.windows(2).any(|a| a == ["--tools", "WebSearch"]));
    }

    #[cfg(unix)]
    #[test]
    fn fake_cli_streams_events_without_network_access() {
        use std::{fs, os::unix::fs::PermissionsExt, sync::mpsc, time::Duration};
        let path =
            std::env::temp_dir().join(format!("vimbatim-fake-claude-{}", std::process::id()));
        fs::write(&path,"#!/bin/sh\nprintf '%s\\n' '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\"}' '{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}}' '{\"type\":\"result\",\"is_error\":false}'\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let (tx, rx) = mpsc::channel();
        let request = TurnRequest {
            cwd: std::env::temp_dir(),
            ..TurnRequest::default()
        };
        let handle = ClaudeCodeProvider.start_turn(&path, request, tx).unwrap();
        let mut events = Vec::new();
        loop {
            let event = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("fake CLI event");
            let done = event == AgentEvent::Done;
            events.push(event);
            if done {
                break;
            }
        }
        assert!(events.contains(&AgentEvent::SessionStarted("s1".into())));
        assert!(events.contains(&AgentEvent::TextDelta("hello".into())));
        drop(handle);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn parses_stream_deltas_tool_calls_and_terminal_events() {
        assert_eq!(
            parse_line(
                r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"café"}}}"#
            ),
            vec![AgentEvent::TextDelta("café".into())]
        );
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"mcp__vimbatim__read_document","input":{"document":"A.docx"}}]}}"#;
        assert_eq!(
            parse_line(call),
            vec![AgentEvent::ToolStarted {
                id: "t".into(),
                name: "read_document".into(),
                summary: "A.docx".into()
            }]
        );
        assert_eq!(
            parse_line(r#"{"type":"result","is_error":true,"result":"Not logged in"}"#),
            vec![AgentEvent::Error("Not logged in".into())]
        );
        assert!(parse_line("not json").is_empty());
        assert_eq!(
            parse_line(r#"{"type":"system","subtype":"compact_boundary","session_id":"s"}"#),
            vec![AgentEvent::TextDelta("Conversation compacted.".into())]
        );
    }

    fn request() -> TurnRequest {
        TurnRequest {
            prompt: "hello".into(),
            mcp_config_path: "/run/mcp.json".into(),
            system_prompt_path: "/run/system.txt".into(),
            builtin_tools: vec!["WebSearch".into(), "WebFetch".into()],
            allowed_tools: vec!["mcp__vimbatim".into(), "WebSearch".into()],
            ..TurnRequest::default()
        }
    }
    fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        let i = args.iter().position(|x| x == flag)?;
        args.get(i + 1).map(String::as_str)
    }
    #[test]
    fn base_flags_are_headless_and_prompt_is_stdin_only() {
        let a = build_args(&request());
        assert_eq!(a[0], "-p");
        assert_eq!(value_after(&a, "--output-format"), Some("stream-json"));
        assert!(a.contains(&"--verbose".into()));
        assert!(a.contains(&"--include-partial-messages".into()));
        assert_eq!(value_after(&a, "--mcp-config"), Some("/run/mcp.json"));
        assert_eq!(
            value_after(&a, "--append-system-prompt-file"),
            Some("/run/system.txt")
        );
        assert!(!a.contains(&"hello".into()));
    }
    #[test]
    fn tool_lists_are_comma_joined_and_empty_is_explicit() {
        let a = build_args(&request());
        assert_eq!(value_after(&a, "--tools"), Some("WebSearch,WebFetch"));
        assert_eq!(
            value_after(&a, "--allowedTools"),
            Some("mcp__vimbatim,WebSearch")
        );
        let mut r = request();
        r.builtin_tools.clear();
        assert_eq!(value_after(&build_args(&r), "--tools"), Some(""));
    }
    #[test]
    fn optional_flags_only_appear_when_configured() {
        let mut r = request();
        assert!(!build_args(&r).contains(&"--model".into()));
        assert!(!build_args(&r).contains(&"--resume".into()));
        assert!(!build_args(&r).contains(&"--strict-mcp-config".into()));
        r.model = Some("opus".into());
        r.session_id = Some("s1".into());
        r.strict_mcp = true;
        let a = build_args(&r);
        assert_eq!(value_after(&a, "--model"), Some("opus"));
        assert_eq!(value_after(&a, "--resume"), Some("s1"));
        assert!(a.contains(&"--strict-mcp-config".into()));
    }
    #[test]
    fn local_server_configuration_includes_loopback_bearer_token() {
        let (text, allowed) = build_mcp_config(&AiSettings::default(), Some((4123, "tok")));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v["mcpServers"]["vimbatim"]["url"],
            "http://127.0.0.1:4123/mcp"
        );
        assert_eq!(
            v["mcpServers"]["vimbatim"]["headers"]["Authorization"],
            "Bearer tok"
        );
        assert_eq!(allowed, vec!["mcp__vimbatim"]);
    }
    #[test]
    fn no_local_server_leaves_tools_empty() {
        let (text, allowed) = build_mcp_config(&AiSettings::default(), None);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert!(v["mcpServers"].as_object().unwrap().is_empty());
        assert!(allowed.is_empty());
    }
    #[test]
    fn managed_servers_map_stdio_and_http_options() {
        let s = AiSettings {
            mcp_servers: vec![
                McpServerEntry {
                    name: "search".into(),
                    enabled: true,
                    target: "npx -y search --fast".into(),
                    extra: "API_KEY=k1".into(),
                },
                McpServerEntry {
                    name: "remote".into(),
                    enabled: true,
                    target: "https://example.org/mcp".into(),
                    extra: "Authorization=Bearer z".into(),
                },
            ],
            ..AiSettings::default()
        };
        let (text, allowed) = build_mcp_config(&s, None);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["mcpServers"]["search"]["command"], "npx");
        assert_eq!(
            v["mcpServers"]["search"]["args"],
            json!(["-y", "search", "--fast"])
        );
        assert_eq!(v["mcpServers"]["search"]["env"]["API_KEY"], "k1");
        assert_eq!(v["mcpServers"]["remote"]["type"], "http");
        assert_eq!(
            v["mcpServers"]["remote"]["headers"]["Authorization"],
            "Bearer z"
        );
        assert_eq!(allowed, vec!["mcp__search", "mcp__remote"]);
    }
    #[test]
    fn disabled_blank_reserved_and_invalid_names_are_skipped() {
        let entry = |name: &str, enabled, target: &str| McpServerEntry {
            name: name.into(),
            enabled,
            target: target.into(),
            extra: String::new(),
        };
        let s = AiSettings {
            mcp_servers: vec![
                entry("off", false, "cmd"),
                entry("", true, "cmd"),
                entry("none", true, " "),
                entry("bad name", true, "cmd"),
                entry("vimbatim", true, "cmd"),
                entry("ok_1-a", true, "cmd"),
            ],
            ..AiSettings::default()
        };
        let (text, allowed) = build_mcp_config(&s, None);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            v["mcpServers"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec!["ok_1-a"]
        );
        assert_eq!(allowed, vec!["mcp__ok_1-a"]);
    }
    #[test]
    fn locate_honors_valid_override_and_rejects_missing_override() {
        let d = crate::ai::test_dir("cli-override");
        let cli = d.join("fake");
        std::fs::write(&cli, b"").unwrap();
        assert_eq!(locate_in(Some(&cli), &[]), Ok(cli));
        assert!(
            locate_in(Some(&d.join("missing")), std::slice::from_ref(&d))
                .unwrap_err()
                .contains("missing")
        );
    }
    #[test]
    fn locate_searches_directories_in_order_and_reports_absence() {
        let a = crate::ai::test_dir("cli-a");
        let b = crate::ai::test_dir("cli-b");
        std::fs::write(b.join(CLI_NAMES[0]), b"").unwrap();
        assert_eq!(locate_in(None, &[a, b.clone()]), Ok(b.join(CLI_NAMES[0])));
        assert!(locate_in(None, &[]).unwrap_err().contains("not found"));
    }
    #[test]
    fn init_and_non_init_system_messages_are_distinguished() {
        assert_eq!(
            parse_line(r#"{"type":"system","subtype":"init","session_id":"s-1"}"#),
            vec![AgentEvent::SessionStarted("s-1".into())]
        );
        assert!(parse_line(r#"{"type":"system","subtype":"hook_started"}"#).is_empty());
    }
    #[test]
    fn non_text_deltas_and_unknown_events_are_ignored() {
        for line in [
            r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{"}}}"#,
            r#"{"type":"mystery"}"#,
            "",
            "not json",
        ] {
            assert!(parse_line(line).is_empty());
        }
    }
    #[test]
    fn text_delta_preserves_non_ascii_characters() {
        assert_eq!(
            parse_line(
                r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"café — ok"}}}"#
            ),
            vec![AgentEvent::TextDelta("café — ok".into())]
        );
    }
    #[test]
    fn assistant_tool_use_emits_only_the_tool_event() {
        assert_eq!(
            parse_line(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"streamed"},{"type":"tool_use","id":"t1","name":"mcp__vimbatim__read_document","input":{"document":"Aff.docx"}}]}}"#
            ),
            vec![AgentEvent::ToolStarted {
                id: "t1".into(),
                name: "read_document".into(),
                summary: "Aff.docx".into()
            }]
        );
    }
    #[test]
    fn tool_results_preserve_error_status() {
        assert_eq!(
            parse_line(
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#
            ),
            vec![AgentEvent::ToolFinished {
                id: "t1".into(),
                is_error: false
            }]
        );
        assert_eq!(
            parse_line(
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true}]}}"#
            ),
            vec![AgentEvent::ToolFinished {
                id: "t2".into(),
                is_error: true
            }]
        );
    }
    #[test]
    fn successful_and_failed_results_end_with_done_or_error() {
        assert_eq!(
            parse_line(r#"{"type":"result","subtype":"success","is_error":false}"#),
            vec![AgentEvent::Done]
        );
        assert_eq!(
            parse_line(
                r#"{"type":"result","subtype":"error","is_error":true,"result":"Not logged in"}"#
            ),
            vec![AgentEvent::Error("Not logged in".into())]
        );
        assert_eq!(
            parse_line(r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#),
            vec![AgentEvent::Error("error_max_turns".into())]
        );
    }
    #[test]
    fn tool_summaries_truncate_at_character_boundaries() {
        let long = "é".repeat(200);
        let line = format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t","name":"WebSearch","input":{{"query":"{long}"}}}}]}}}}"#
        );
        let events = parse_line(&line);
        let AgentEvent::ToolStarted { summary, .. } = &events[0] else {
            panic!()
        };
        assert_eq!(summary.chars().count(), 61);
    }
    #[test]
    fn missing_cli_fails_without_waiting() {
        let d = crate::ai::test_dir("cli-missing");
        let (tx, _) = std::sync::mpsc::channel();
        assert!(ClaudeCodeProvider
            .start_turn(
                &d.join("missing"),
                TurnRequest {
                    cwd: d.clone(),
                    ..request()
                },
                tx
            )
            .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn non_json_only_output_finishes_with_one_recoverable_error() {
        use std::{fs, os::unix::fs::PermissionsExt, sync::mpsc, time::Duration};
        let dir = crate::ai::test_dir("cli-garbage");
        let cli = dir.join("fake");
        fs::write(&cli, "#!/bin/sh\ncat >/dev/null\necho 'stray log line'\n").unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let (tx, rx) = mpsc::channel();
        let _handle = ClaudeCodeProvider
            .start_turn(
                &cli,
                TurnRequest {
                    cwd: dir,
                    ..request()
                },
                tx,
            )
            .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            AgentEvent::Error("The agent stopped without a response.".into())
        );
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn cli_stderr_is_reported_when_it_exits_without_a_terminal_event() {
        use std::{fs, os::unix::fs::PermissionsExt, sync::mpsc, time::Duration};
        let dir = crate::ai::test_dir("cli-stderr");
        let cli = dir.join("fake");
        fs::write(
            &cli,
            "#!/bin/sh\ncat >/dev/null\necho 'Invalid API key' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
        let (tx, rx) = mpsc::channel();
        let _handle = ClaudeCodeProvider
            .start_turn(
                &cli,
                TurnRequest {
                    cwd: dir,
                    ..request()
                },
                tx,
            )
            .unwrap();
        let AgentEvent::Error(message) = rx.recv_timeout(Duration::from_secs(2)).unwrap() else {
            panic!("expected an error event")
        };
        assert!(message.contains("Invalid API key"));
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    }
}
