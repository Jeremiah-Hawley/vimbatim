# AI Integration Sidebar Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A right-hand sidebar in Vimbatim where the user chats with the Claude Code CLI, which can read and edit the open `.docx` documents through tools Vimbatim serves over a local MCP server.

**Architecture:** All new code lives in `src/ai/`. An `AiStore` entity owns settings, the conversation and pending edit approvals; it spawns one `claude -p` process per turn through an `AgentProvider` trait and pumps its streamed events into the conversation. A hand-written localhost HTTP JSON-RPC server exposes a `ToolRegistry`; tool calls are forwarded to the UI thread, where they act on `AppState` through `src/state/ai_bridge.rs`.

**Tech Stack:** Rust 2021, GPUI (pinned Zed rev in `Cargo.toml`), `serde` + `serde_json` (new), the Rust standard library for HTTP, threads and channels, the `claude` CLI (2.1.x) at run time.

**Spec:** `docs/superpowers/specs/2026-10-10-ai-integration-design.md` — read it before starting any task.

## Global Constraints

- New dependencies: `serde` (with `derive`) and `serde_json` only. No HTTP, MCP, markdown, async or random-number crates.
- All new code goes under `src/ai/`, plus the single file `src/state/ai_bridge.rs`. Changes to any other existing file are limited to what the task lists; do not refactor or reformat existing code.
- `src/preferences.rs` and the `settings.conf` parser are not modified. AI settings live in `ai.json` in `crate::recovery::app_data_dir()`.
- The feature is off by default (`AiSettings::enabled == false`). While off: no toolbar button, no sidebar, no CLI process, no MCP server.
- The CLI never gets built-in file or shell tools. Built-in tools are limited with `--tools` to `WebSearch,WebFetch` (web access on) or nothing.
- Document tools accept only paths under the workspace folder or belonging to an open tab.
- Every agent edit is exactly one undo step, marks the tab modified, and is never saved to disk automatically.
- Do not commit. The repository owner commits themselves: each task ends by staging its files with `git add <listed files>`. Never use `git add -A` or `git add .` — the working tree holds unrelated uncommitted changes in `src/formatting_ribbon.rs`, `src/state/editing.rs` and `src/state/editing_tests.rs` that must not be touched or staged.
- `docs/` and `tests/` are gitignored; nothing in this plan adds files there.
- Match the surrounding code's style: block comments explaining *why*, `p.<field>` palette colours, `crate::theme::{space, radius}` constants.
- Verification commands, run from the repository root:
  - one module: `cargo test --lib ai::<module>`
  - everything: `cargo test --lib` and `cargo clippy --all-targets -- -D warnings`
- GPUI snippets in this plan follow patterns already in the codebase and cite the reference lines. They were not compiled. When one does not compile, fix it by matching the cited reference, not by changing the design.

## Review Focus

1. **Multi-byte text.** Prompts, document text and tool arguments contain non-ASCII characters (curly quotes, em dashes, accented names). Backspace must remove one whole character, and `replace_text` / `apply_style` must never slice a string off a char boundary. Pinned by tests in Tasks 6 and 9.
2. **Stale edit.** The user edits a document between the agent proposing an edit and the user accepting it. The edit must be refused with a message, not applied to shifted text. Pinned by a test in Task 12.
3. **Path escape.** `../other/file.docx`, an absolute path outside the workspace, and a symlink inside the workspace pointing outside must all be refused. Pinned by tests in Task 10.
4. **Hostile or broken HTTP.** A request with no token, a wrong token, a body over 1 MB, or a non-JSON body must get an error response and must not reach a tool. Pinned by tests in Task 13.
5. **CLI trouble.** CLI missing, not logged in, exiting mid-stream, or printing non-JSON lines: the chat shows one error row and the input becomes usable again. It never hangs in the "responding" state. Pinned by tests in Tasks 2, 3 and 7.

## Task order and dependencies

| Task | Depends on | Can run in parallel with |
|---|---|---|
| 1 Scaffold, settings, provider types | — | — |
| 2 Claude adaptor: locate, arguments, MCP config | 1 | 3–6, 9, 10 |
| 3 Claude adaptor: stream parser and process | 2 | 4–6, 9, 10 |
| 4 Markdown parser | 1 | 2, 3, 5, 6, 9, 10 |
| 5 Sessions | 1 | 2–4, 6, 9, 10 |
| 6 Skills and prompt input logic | 1 | 2–5, 9, 10 |
| 7 `AiStore` | 3, 5, 6 | 9, 10 |
| 8 Sidebar view and app wiring | 4, 7 | 9, 10 |
| 9 Document bridge | 1 | 2–8 |
| 10 Document text format and path scope | 9 | 2–8 |
| 11 Tool registry and read tools | 10 | 8 |
| 12 Edit tools | 11 | 8, 13 |
| 13 MCP server | 11 | 8, 12 |
| 14 Tool pump and approval cards | 8, 12, 13 | — |
| 15 History, model picker, completion popup, selection context | 14 | 16 |
| 16 Settings pane | 14 | 15 |
| 17 Final cleanup and full manual pass | 15, 16 | — |

Tasks 8, 14, 15 and 16 all edit `src/ai/sidebar.rs` or `src/ai/mod.rs`; do not run two of those at once.

## File map

| File | Created in | Responsibility |
|---|---|---|
| `src/ai/mod.rs` | 1, 7 | Module list, `AiStore`, `AiGlobal`, system prompt |
| `src/ai/settings.rs` | 1 | `AiSettings`, load/save, `parse_kv_lines` |
| `src/ai/provider.rs` | 1 | `AgentProvider`, `TurnRequest`, `AgentEvent`, `TurnHandle` |
| `src/ai/claude_code.rs` | 2, 3 | Claude Code adaptor |
| `src/ai/markdown.rs` | 4 | Markdown to blocks |
| `src/ai/session.rs` | 5 | `Conversation`, `ChatItem`, storage |
| `src/ai/skills.rs` | 6 | Skill files |
| `src/ai/input.rs` | 6 | `PromptInput`, key handling helper, completion logic |
| `src/ai/sidebar.rs` | 8 | Right panel view |
| `src/state/ai_bridge.rs` | 9 | `impl AppState` document operations for tools |
| `src/ai/doc_text.rs` | 10 | Paragraph formatting, document resolution and scope |
| `src/ai/tools/mod.rs` | 11 | `AiTool`, `ToolRegistry` |
| `src/ai/tools/read.rs` | 11 | `list_documents`, `read_document`, `search_documents` |
| `src/ai/tools/edit.rs` | 12 | `insert_paragraphs`, `replace_text`, `delete_paragraphs`, `apply_style` |
| `src/ai/mcp_server.rs` | 13 | HTTP JSON-RPC server |
| `src/ai/approval.rs` | 14 | `PendingEdit` |
| `src/ai/settings_view.rs` | 16 | Settings pane |

---

### Task 1: Scaffold, settings and provider types

**Files:**
- Modify: `Cargo.toml` (the `[dependencies]` table)
- Modify: `src/lib.rs` (module list, lines 17–48)
- Create: `src/ai/mod.rs`, `src/ai/settings.rs`, `src/ai/provider.rs`

**Interfaces:**
- Consumes: `crate::recovery::app_data_dir() -> PathBuf`.
- Produces: `ai::settings::{AiSettings, EditMode, McpServerEntry, settings_path, parse_kv_lines, clamp_sidebar_width}`, `ai::provider::{AgentProvider, TurnRequest, AgentEvent, TurnHandle}`, `ai::test_dir(tag) -> PathBuf` (tests only).

- [ ] **Step 1: Add the dependencies**

In `Cargo.toml`, after the `ttf-parser = "0.25"` line:

```toml
# JSON for the AI integration (src/ai/): the agent CLI's event stream, the
# local MCP server, and ai.json. The only crates that feature adds.
serde      = { version = "1", features = ["derive"] }
serde_json = "1"
```

- [ ] **Step 2: Register the module**

In `src/lib.rs`, add `mod ai;` as the first line of the alphabetical `mod` list (directly above `mod app_toolbar;`).

- [ ] **Step 3: Create `src/ai/mod.rs`**

```rust
//! AI integration: a right-hand sidebar that drives an agent CLI.
//!
//! Self-contained by design. The rest of the app reaches in only through the
//! items re-exported here; see docs/superpowers/specs/2026-10-10-ai-integration-design.md.

// Removed in the final task, once every item is wired up.
#![allow(dead_code)]

pub mod provider;
pub mod settings;

/// A unique, empty temp directory for one test. Mirrors the helper in
/// `state/editing_tests.rs` — no `tempfile` dependency.
#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vimbatim-ai-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
```

- [ ] **Step 4: Create `src/ai/provider.rs`**

```rust
//! The provider-neutral seam. The sidebar only ever sees `AgentEvent`;
//! supporting another CLI means one new file implementing `AgentProvider`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

/// Everything one turn needs. The prompt goes to the CLI's stdin and the
/// system prompt and MCP config travel as files, so no user text is ever a
/// command-line argument (quoting breaks on Windows `.cmd` shims).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnRequest {
    pub prompt: String,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub cwd: PathBuf,
    pub system_prompt_path: PathBuf,
    pub mcp_config_path: PathBuf,
    /// True = use only the servers in `mcp_config_path`.
    pub strict_mcp: bool,
    /// The CLI's own built-in tools to leave available (may be empty).
    pub builtin_tools: Vec<String>,
    /// Tool names pre-approved for this headless run.
    pub allowed_tools: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    SessionStarted(String),
    TextDelta(String),
    ToolStarted { id: String, name: String, summary: String },
    ToolFinished { id: String, is_error: bool },
    Done,
    Error(String),
}

pub trait TurnHandle: Send {
    /// Stops the turn. Safe to call more than once.
    fn cancel(&mut self);
}

pub trait AgentProvider: Send + Sync {
    fn id(&self) -> &'static str;
    /// Model names offered in the picker. The first entry means "CLI default".
    fn models(&self) -> Vec<String>;
    /// Finds the CLI executable, or explains why it could not.
    fn locate(&self, override_path: Option<&Path>) -> Result<PathBuf, String>;
    fn start_turn(
        &self,
        cli: &Path,
        request: TurnRequest,
        events: Sender<AgentEvent>,
    ) -> Result<Box<dyn TurnHandle>, String>;
}
```

- [ ] **Step 5: Write the failing settings tests**

Create `src/ai/settings.rs` containing only the tests for now:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults_with_ai_off() {
        let dir = crate::ai::test_dir("settings-missing");
        let s = AiSettings::load_from(&dir.join("ai.json"));
        assert_eq!(s, AiSettings::default());
        assert!(!s.enabled);
        assert!(s.allow_edits);
        assert_eq!(s.edit_mode, EditMode::Ask);
    }

    #[test]
    fn round_trips_every_field() {
        let dir = crate::ai::test_dir("settings-roundtrip");
        let path = dir.join("ai.json");
        let s = AiSettings {
            enabled: true,
            cli_path: Some("/opt/claude".into()),
            model: Some("opus".into()),
            allow_edits: false,
            edit_mode: EditMode::Apply,
            web_access: false,
            include_selection: false,
            custom_instructions: "Be brief — always.".into(),
            env: "A=1\nB=two".into(),
            inherit_cli_mcp: false,
            mcp_servers: vec![McpServerEntry {
                name: "search".into(),
                enabled: true,
                target: "npx -y some-server".into(),
                extra: "KEY=abc".into(),
            }],
            sidebar_width: 400.0,
            ..AiSettings::default()
        };
        s.save_to(&path).unwrap();
        assert_eq!(AiSettings::load_from(&path), s);
    }

    #[test]
    fn unknown_and_missing_keys_are_tolerated() {
        let dir = crate::ai::test_dir("settings-partial");
        let path = dir.join("ai.json");
        std::fs::write(&path, r#"{"enabled":true,"future_key":7}"#).unwrap();
        let s = AiSettings::load_from(&path);
        assert!(s.enabled);
        assert!(s.web_access, "absent keys keep their defaults");
    }

    #[test]
    fn corrupt_file_is_set_aside_not_overwritten() {
        let dir = crate::ai::test_dir("settings-corrupt");
        let path = dir.join("ai.json");
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(AiSettings::load_from(&path), AiSettings::default());
        assert!(!path.exists());
        assert_eq!(std::fs::read_to_string(dir.join("ai.json.bad")).unwrap(), "{not json");
    }

    #[test]
    fn kv_lines_skip_blanks_comments_and_malformed() {
        let got = parse_kv_lines("A=1\n\n# note\n B = two words \nnoequals\n=novalue\nC=x=y");
        assert_eq!(
            got,
            vec![
                ("A".to_string(), "1".to_string()),
                ("B".to_string(), "two words".to_string()),
                ("C".to_string(), "x=y".to_string()),
            ]
        );
    }

    #[test]
    fn sidebar_width_is_clamped() {
        assert_eq!(clamp_sidebar_width(10.0), 260.0);
        assert_eq!(clamp_sidebar_width(5000.0), 720.0);
        assert_eq!(clamp_sidebar_width(400.0), 400.0);
    }
}
```

- [ ] **Step 6: Run the tests to verify they fail**

Run: `cargo test --lib ai::settings`
Expected: compile errors — `AiSettings`, `EditMode`, `McpServerEntry`, `parse_kv_lines`, `clamp_sidebar_width` not found.

- [ ] **Step 7: Implement settings**

Put this above the `tests` module in `src/ai/settings.rs`:

```rust
//! AI settings, stored as `ai.json` in the user data directory.
//!
//! Kept out of settings.conf on purpose: the MCP server list is nested data
//! the key=value format cannot hold, and this keeps the existing parser
//! untouched.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditMode {
    /// Each edit waits for Accept/Reject on a card in the chat.
    Ask,
    /// Edits land immediately as one undo step.
    Apply,
}

/// One user-added MCP server. `target` is a URL (HTTP server) or a command
/// line split on whitespace (stdio server). `extra` is `NAME=value` lines:
/// env vars for stdio, request headers for HTTP.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerEntry {
    pub name: String,
    pub enabled: bool,
    pub target: String,
    pub extra: String,
}

impl Default for McpServerEntry {
    fn default() -> Self {
        McpServerEntry {
            name: String::new(),
            enabled: true,
            target: String::new(),
            extra: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    pub provider: String,
    pub cli_path: Option<PathBuf>,
    pub model: Option<String>,
    pub allow_edits: bool,
    pub edit_mode: EditMode,
    pub web_access: bool,
    pub include_selection: bool,
    pub custom_instructions: String,
    /// `NAME=value` lines passed to the CLI process.
    pub env: String,
    pub inherit_cli_mcp: bool,
    pub mcp_servers: Vec<McpServerEntry>,
    pub sidebar_width: f32,
}

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings {
            enabled: false,
            provider: "claude-code".into(),
            cli_path: None,
            model: None,
            allow_edits: true,
            edit_mode: EditMode::Ask,
            web_access: true,
            include_selection: true,
            custom_instructions: String::new(),
            env: String::new(),
            inherit_cli_mcp: true,
            mcp_servers: Vec::new(),
            sidebar_width: 360.0,
        }
    }
}

pub fn settings_path() -> PathBuf {
    crate::recovery::app_data_dir().join("ai.json")
}

impl AiSettings {
    /// A missing file is the normal first-launch state and yields defaults.
    /// An unparseable one is renamed to `ai.json.bad` so the next save does
    /// not destroy whatever the user had.
    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return AiSettings::default();
        };
        match serde_json::from_str(&text) {
            Ok(settings) => settings,
            Err(err) => {
                crate::state::log_line(&format!("[ai] ai.json unreadable: {err}"));
                let _ = std::fs::rename(path, path.with_extension("json.bad"));
                AiSettings::default()
            }
        }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }
}

/// Parses `NAME=value` lines. Blank lines, `#` comments, lines with no `=`
/// and lines with an empty name are skipped. Only the first `=` splits.
pub fn parse_kv_lines(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (name, value) = line.split_once('=')?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_string(), value.trim().to_string()))
        })
        .collect()
}

pub fn clamp_sidebar_width(width: f32) -> f32 {
    width.clamp(260.0, 720.0)
}
```

If `crate::state::log_line` is not reachable from `src/ai/`, check its visibility at `src/state.rs:1187` (`pub fn log_line`) — it is public within the crate.

- [ ] **Step 8: Run the tests to verify they pass**

Run: `cargo test --lib ai::settings`
Expected: 6 passed.

- [ ] **Step 9: Check the whole crate still builds cleanly**

Run: `cargo clippy --all-targets -- -D warnings`
Expected: no warnings, no errors.

- [ ] **Step 10: Stage**

```bash
git add Cargo.toml Cargo.lock src/lib.rs src/ai/mod.rs src/ai/settings.rs src/ai/provider.rs
```

---

### Task 2: Claude adaptor — locate, arguments, MCP config

**Files:**
- Create: `src/ai/claude_code.rs`
- Modify: `src/ai/mod.rs` (add `pub mod claude_code;`)

**Interfaces:**
- Consumes: `provider::TurnRequest`, `settings::{AiSettings, McpServerEntry, parse_kv_lines}`.
- Produces:
  - `claude_code::build_args(request: &TurnRequest) -> Vec<String>`
  - `claude_code::build_mcp_config(settings: &AiSettings, vimbatim: Option<(u16, &str)>) -> (String, Vec<String>)` — the config JSON and the tool names to pre-approve
  - `claude_code::locate_in(override_path: Option<&Path>, dirs: &[PathBuf]) -> Result<PathBuf, String>`
  - `claude_code::search_dirs() -> Vec<PathBuf>`
  - `claude_code::ClaudeCodeProvider` (unit struct; its `AgentProvider` impl is completed in Task 3)

- [ ] **Step 1: Confirm the CLI flags this task relies on**

Run: `claude --help | grep -E -- '--(tools|allowedTools|mcp-config|strict-mcp-config|append-system-prompt|include-partial-messages|output-format|resume|model)\b'`
Expected: every one of those flags appears, and the `--append-system-prompt` help text mentions the `-file` form. If `claude` is not installed, skip this step and say so in your report. If a flag is missing or renamed, stop and report it; do not guess a replacement.

- [ ] **Step 2: Write the failing tests**

Create `src/ai/claude_code.rs` with:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::provider::TurnRequest;
    use crate::ai::settings::{AiSettings, McpServerEntry};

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
        let i = args.iter().position(|a| a == flag)?;
        args.get(i + 1).map(String::as_str)
    }

    #[test]
    fn base_args_are_headless_streaming_and_never_contain_the_prompt() {
        let args = build_args(&request());
        assert_eq!(args[0], "-p");
        assert_eq!(value_after(&args, "--output-format"), Some("stream-json"));
        assert!(args.contains(&"--verbose".to_string()));
        assert!(args.contains(&"--include-partial-messages".to_string()));
        assert_eq!(value_after(&args, "--mcp-config"), Some("/run/mcp.json"));
        assert_eq!(value_after(&args, "--append-system-prompt-file"), Some("/run/system.txt"));
        assert!(!args.contains(&"hello".to_string()), "prompt goes to stdin");
    }

    #[test]
    fn tools_and_allowed_tools_are_comma_joined() {
        let args = build_args(&request());
        assert_eq!(value_after(&args, "--tools"), Some("WebSearch,WebFetch"));
        assert_eq!(value_after(&args, "--allowedTools"), Some("mcp__vimbatim,WebSearch"));
    }

    #[test]
    fn no_builtin_tools_passes_an_empty_tools_value() {
        let mut r = request();
        r.builtin_tools.clear();
        let args = build_args(&r);
        assert_eq!(value_after(&args, "--tools"), Some(""));
    }

    #[test]
    fn optional_flags_appear_only_when_set() {
        let args = build_args(&request());
        for flag in ["--model", "--resume", "--strict-mcp-config"] {
            assert!(!args.contains(&flag.to_string()), "{flag} should be absent");
        }
        let mut r = request();
        r.model = Some("opus".into());
        r.session_id = Some("abc-123".into());
        r.strict_mcp = true;
        let args = build_args(&r);
        assert_eq!(value_after(&args, "--model"), Some("opus"));
        assert_eq!(value_after(&args, "--resume"), Some("abc-123"));
        assert!(args.contains(&"--strict-mcp-config".to_string()));
    }

    #[test]
    fn mcp_config_holds_vimbatim_server_with_bearer_token() {
        let (json, allowed) = build_mcp_config(&AiSettings::default(), Some((4123, "tok")));
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let server = &v["mcpServers"]["vimbatim"];
        assert_eq!(server["type"], "http");
        assert_eq!(server["url"], "http://127.0.0.1:4123/mcp");
        assert_eq!(server["headers"]["Authorization"], "Bearer tok");
        assert_eq!(allowed, vec!["mcp__vimbatim".to_string()]);
    }

    #[test]
    fn mcp_config_without_a_running_server_omits_vimbatim() {
        let (json, allowed) = build_mcp_config(&AiSettings::default(), None);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v["mcpServers"].as_object().unwrap().is_empty());
        assert!(allowed.is_empty());
    }

    #[test]
    fn user_servers_become_stdio_or_http_entries() {
        let settings = AiSettings {
            mcp_servers: vec![
                McpServerEntry {
                    name: "search".into(),
                    enabled: true,
                    target: "npx -y search-server --fast".into(),
                    extra: "API_KEY=k1".into(),
                },
                McpServerEntry {
                    name: "remote".into(),
                    enabled: true,
                    target: "https://example.com/mcp".into(),
                    extra: "Authorization=Bearer z".into(),
                },
            ],
            ..AiSettings::default()
        };
        let (json, allowed) = build_mcp_config(&settings, None);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let search = &v["mcpServers"]["search"];
        assert_eq!(search["command"], "npx");
        assert_eq!(search["args"], serde_json::json!(["-y", "search-server", "--fast"]));
        assert_eq!(search["env"]["API_KEY"], "k1");
        let remote = &v["mcpServers"]["remote"];
        assert_eq!(remote["type"], "http");
        assert_eq!(remote["url"], "https://example.com/mcp");
        assert_eq!(remote["headers"]["Authorization"], "Bearer z");
        assert_eq!(allowed, vec!["mcp__search".to_string(), "mcp__remote".to_string()]);
    }

    #[test]
    fn disabled_blank_badly_named_and_reserved_servers_are_skipped() {
        let entry = |name: &str, enabled: bool, target: &str| McpServerEntry {
            name: name.into(),
            enabled,
            target: target.into(),
            extra: String::new(),
        };
        let settings = AiSettings {
            mcp_servers: vec![
                entry("off", false, "cmd"),
                entry("", true, "cmd"),
                entry("notarget", true, "   "),
                entry("bad name!", true, "cmd"),
                entry("vimbatim", true, "cmd"),
                entry("ok_1-a", true, "cmd"),
            ],
            ..AiSettings::default()
        };
        let (json, allowed) = build_mcp_config(&settings, None);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let names: Vec<&String> = v["mcpServers"].as_object().unwrap().keys().collect();
        assert_eq!(names, vec!["ok_1-a"]);
        assert_eq!(allowed, vec!["mcp__ok_1-a".to_string()]);
    }

    #[test]
    fn locate_prefers_a_valid_override() {
        let dir = crate::ai::test_dir("locate-override");
        let cli = dir.join("my-claude");
        std::fs::write(&cli, "").unwrap();
        assert_eq!(locate_in(Some(&cli), &[]), Ok(cli));
    }

    #[test]
    fn locate_reports_a_missing_override_instead_of_falling_back() {
        let dir = crate::ai::test_dir("locate-missing-override");
        std::fs::write(dir.join(CLI_NAMES[0]), "").unwrap();
        let err = locate_in(Some(&dir.join("nope")), std::slice::from_ref(&dir)).unwrap_err();
        assert!(err.contains("nope"), "{err}");
    }

    #[test]
    fn locate_searches_dirs_in_order() {
        let a = crate::ai::test_dir("locate-a");
        let b = crate::ai::test_dir("locate-b");
        std::fs::write(b.join(CLI_NAMES[0]), "").unwrap();
        assert_eq!(locate_in(None, &[a, b.clone()]), Ok(b.join(CLI_NAMES[0])));
    }

    #[test]
    fn locate_explains_when_nothing_is_found() {
        let a = crate::ai::test_dir("locate-none");
        let err = locate_in(None, &[a]).unwrap_err();
        assert!(err.contains("not found"), "{err}");
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Add `pub mod claude_code;` to `src/ai/mod.rs`, then run: `cargo test --lib ai::claude_code`
Expected: compile errors — `build_args`, `build_mcp_config`, `locate_in`, `CLI_NAMES` not found.

- [ ] **Step 4: Implement**

Above the `tests` module in `src/ai/claude_code.rs`:

```rust
//! The Claude Code adaptor: one `claude -p` process per turn.

use crate::ai::provider::TurnRequest;
use crate::ai::settings::{parse_kv_lines, AiSettings};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub struct ClaudeCodeProvider;

/// Executable names to look for, most specific first for this platform.
#[cfg(windows)]
pub const CLI_NAMES: &[&str] = &["claude.exe", "claude.cmd"];
#[cfg(not(windows))]
pub const CLI_NAMES: &[&str] = &["claude"];

/// Where to look for the CLI: PATH first, then the installer's usual
/// locations. The extras matter on macOS, where an app launched from Finder
/// does not inherit the shell's PATH.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if let Some(home) = home {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".claude").join("local"));
    }
    if !cfg!(windows) {
        dirs.push("/usr/local/bin".into());
        dirs.push("/opt/homebrew/bin".into());
    }
    dirs
}

/// An explicit override that does not exist is an error rather than a
/// silent fallback: the user typed that path and should learn it is wrong.
pub fn locate_in(override_path: Option<&Path>, dirs: &[PathBuf]) -> Result<PathBuf, String> {
    if let Some(path) = override_path {
        return if path.is_file() {
            Ok(path.to_path_buf())
        } else {
            Err(format!("CLI path does not exist: {}", path.display()))
        };
    }
    dirs.iter()
        .flat_map(|dir| CLI_NAMES.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| "Claude Code CLI not found. Install it, or set its path in Settings → AI.".to_string())
}

pub fn build_args(request: &TurnRequest) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push("--mcp-config".into());
    args.push(request.mcp_config_path.to_string_lossy().into_owned());
    if request.strict_mcp {
        args.push("--strict-mcp-config".into());
    }
    // `--tools` restricts the CLI's *built-in* tools. An empty value means
    // none, which is what keeps Bash/Write/Edit/Read out of reach.
    args.push("--tools".into());
    args.push(request.builtin_tools.join(","));
    args.push("--allowedTools".into());
    args.push(request.allowed_tools.join(","));
    args.push("--append-system-prompt-file".into());
    args.push(request.system_prompt_path.to_string_lossy().into_owned());
    if let Some(model) = &request.model {
        args.push("--model".into());
        args.push(model.clone());
    }
    if let Some(session) = &request.session_id {
        args.push("--resume".into());
        args.push(session.clone());
    }
    args
}

fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name != "vimbatim"
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn kv_object(text: &str) -> Value {
    let mut map = Map::new();
    for (name, value) in parse_kv_lines(text) {
        map.insert(name, Value::String(value));
    }
    Value::Object(map)
}

/// Builds the `mcpServers` JSON and the list of server-level tool rules to
/// pre-approve. `vimbatim` is `(port, token)` of the local server, or `None`
/// when it could not start.
pub fn build_mcp_config(settings: &AiSettings, vimbatim: Option<(u16, &str)>) -> (String, Vec<String>) {
    let mut servers = Map::new();
    let mut allowed = Vec::new();
    if let Some((port, token)) = vimbatim {
        servers.insert(
            "vimbatim".into(),
            json!({
                "type": "http",
                "url": format!("http://127.0.0.1:{port}/mcp"),
                "headers": { "Authorization": format!("Bearer {token}") },
            }),
        );
        allowed.push("mcp__vimbatim".to_string());
    }
    for entry in &settings.mcp_servers {
        let target = entry.target.trim();
        if !entry.enabled || target.is_empty() || !valid_server_name(&entry.name) {
            continue;
        }
        let server = if target.starts_with("http://") || target.starts_with("https://") {
            json!({ "type": "http", "url": target, "headers": kv_object(&entry.extra) })
        } else {
            // ponytail: whitespace split, so an argument containing a space
            // cannot be expressed. Add quote handling if a user needs it.
            let mut words = target.split_whitespace();
            let command = words.next().unwrap_or_default();
            let args: Vec<&str> = words.collect();
            json!({ "command": command, "args": args, "env": kv_object(&entry.extra) })
        };
        servers.insert(entry.name.clone(), server);
        allowed.push(format!("mcp__{}", entry.name));
    }
    (json!({ "mcpServers": Value::Object(servers) }).to_string(), allowed)
}
```

`serde_json`'s default `Map` is a `BTreeMap`, so keys come out sorted — the `names` assertion in the skip test relies on there being exactly one key, not on order.

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test --lib ai::claude_code`
Expected: 12 passed.

- [ ] **Step 6: Stage**

```bash
git add src/ai/mod.rs src/ai/claude_code.rs
```

---

### Task 3: Claude adaptor — stream parser and process

**Files:**
- Modify: `src/ai/claude_code.rs`

**Interfaces:**
- Consumes: `build_args`, `locate_in`, `search_dirs`, `ClaudeCodeProvider` from Task 2; `provider::{AgentProvider, AgentEvent, TurnHandle, TurnRequest}`.
- Produces: `claude_code::parse_line(line: &str) -> Vec<AgentEvent>`, and `impl AgentProvider for ClaudeCodeProvider` (`id() == "claude-code"`).

- [ ] **Step 1: Write the failing parser tests**

Add inside the existing `tests` module in `src/ai/claude_code.rs`:

```rust
    use crate::ai::provider::AgentEvent;

    #[test]
    fn init_line_yields_the_session_id() {
        let line = r#"{"type":"system","subtype":"init","session_id":"s-1","tools":[]}"#;
        assert_eq!(parse_line(line), vec![AgentEvent::SessionStarted("s-1".into())]);
    }

    #[test]
    fn other_system_lines_yield_nothing() {
        let line = r#"{"type":"system","subtype":"hook_started","session_id":"s-1"}"#;
        assert!(parse_line(line).is_empty());
    }

    #[test]
    fn text_delta_carries_its_text_including_non_ascii() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"café — ok"}}}"#;
        assert_eq!(parse_line(line), vec![AgentEvent::TextDelta("café — ok".into())]);
    }

    #[test]
    fn non_text_deltas_are_ignored() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{"}}}"#;
        assert!(parse_line(line).is_empty());
    }

    #[test]
    fn assistant_tool_use_yields_tool_started_but_not_duplicate_text() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"already streamed"},{"type":"tool_use","id":"t1","name":"mcp__vimbatim__read_document","input":{"document":"Aff.docx"}}]}}"#;
        assert_eq!(
            parse_line(line),
            vec![AgentEvent::ToolStarted {
                id: "t1".into(),
                name: "read_document".into(),
                summary: "Aff.docx".into(),
            }]
        );
    }

    #[test]
    fn tool_result_yields_tool_finished_with_error_flag() {
        let ok = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"x"}]}}"#;
        let bad = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"x"}]}}"#;
        assert_eq!(parse_line(ok), vec![AgentEvent::ToolFinished { id: "t1".into(), is_error: false }]);
        assert_eq!(parse_line(bad), vec![AgentEvent::ToolFinished { id: "t2".into(), is_error: true }]);
    }

    #[test]
    fn result_line_ends_the_turn() {
        let ok = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-1"}"#;
        let bad = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"Not logged in"}"#;
        assert_eq!(parse_line(ok), vec![AgentEvent::Done]);
        assert_eq!(parse_line(bad), vec![AgentEvent::Error("Not logged in".into())]);
    }

    #[test]
    fn error_result_without_text_falls_back_to_its_subtype() {
        let line = r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#;
        assert_eq!(parse_line(line), vec![AgentEvent::Error("error_max_turns".into())]);
    }

    #[test]
    fn garbage_blank_and_unknown_lines_yield_nothing() {
        for line in ["", "   ", "not json", "{", "[1,2]", r#"{"type":"mystery"}"#, r#"{"no_type":1}"#] {
            assert!(parse_line(line).is_empty(), "line {line:?}");
        }
    }

    #[test]
    fn long_tool_summaries_are_truncated_on_a_char_boundary() {
        let long = "é".repeat(200);
        let line = format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t","name":"WebSearch","input":{{"query":"{long}"}}}}]}}}}"#
        );
        let events = parse_line(&line);
        let AgentEvent::ToolStarted { summary, .. } = &events[0] else {
            panic!("expected ToolStarted");
        };
        assert_eq!(summary.chars().count(), 61, "60 chars plus an ellipsis");
    }

    #[test]
    fn missing_cli_fails_to_start_instead_of_hanging() {
        use crate::ai::provider::AgentProvider;
        let dir = crate::ai::test_dir("spawn-missing");
        let (tx, _rx) = std::sync::mpsc::channel();
        let request = TurnRequest { cwd: dir.clone(), ..request() };
        let result = ClaudeCodeProvider.start_turn(&dir.join("no-such-cli"), request, tx);
        assert!(result.is_err());
    }

    /// A stand-in CLI that prints a fixed stream, to exercise the real
    /// spawn → read → events path without the network.
    #[cfg(unix)]
    fn fake_cli(tag: &str, script_body: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::ai::test_dir(tag);
        let cli = dir.join("fake-claude");
        std::fs::write(&cli, format!("#!/bin/sh\ncat > /dev/null\n{script_body}\n")).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, cli)
    }

    #[cfg(unix)]
    #[test]
    fn a_full_stream_arrives_as_events_in_order() {
        use crate::ai::provider::AgentProvider;
        let (dir, cli) = fake_cli(
            "spawn-ok",
            r#"echo '{"type":"system","subtype":"init","session_id":"s-9"}'
echo 'some stray log line'
echo '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"Hi"}'"#,
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let request = TurnRequest { cwd: dir, ..request() };
        let _turn = ClaudeCodeProvider.start_turn(&cli, request, tx).unwrap();
        let events: Vec<AgentEvent> = rx.iter().collect();
        assert_eq!(
            events,
            vec![
                AgentEvent::SessionStarted("s-9".into()),
                AgentEvent::TextDelta("Hi".into()),
                AgentEvent::Done,
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_cli_that_dies_without_a_result_reports_its_stderr() {
        use crate::ai::provider::AgentProvider;
        let (dir, cli) = fake_cli("spawn-dies", "echo 'Invalid API key' >&2\nexit 1");
        let (tx, rx) = std::sync::mpsc::channel();
        let request = TurnRequest { cwd: dir, ..request() };
        let _turn = ClaudeCodeProvider.start_turn(&cli, request, tx).unwrap();
        let events: Vec<AgentEvent> = rx.iter().collect();
        assert_eq!(events.len(), 1);
        let AgentEvent::Error(message) = &events[0] else {
            panic!("expected Error, got {events:?}");
        };
        assert!(message.contains("Invalid API key"), "{message}");
    }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib ai::claude_code`
Expected: compile errors — `parse_line` not found, `AgentProvider` not implemented for `ClaudeCodeProvider`.

- [ ] **Step 3: Implement the parser**

Add to `src/ai/claude_code.rs` (above `tests`), and extend the `use` lines at the top with `AgentEvent`, `AgentProvider`, `TurnHandle`:

```rust
const SUMMARY_CHARS: usize = 60;

fn truncate(text: &str) -> String {
    if text.chars().count() <= SUMMARY_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(SUMMARY_CHARS).collect();
    out.push('…');
    out
}

/// A one-line description of a tool call for the chat's status row: the
/// first of the arguments a reader would recognise.
fn summarize_tool(input: &Value) -> String {
    ["document", "query", "url", "path"]
        .iter()
        .find_map(|key| input.get(key).and_then(Value::as_str))
        .map(truncate)
        .unwrap_or_default()
}

fn content_items(value: &Value) -> impl Iterator<Item = &Value> {
    value["message"]["content"].as_array().into_iter().flatten()
}

/// Turns one line of `--output-format stream-json` into events. Anything
/// unrecognised yields nothing: the CLI adds event types between versions
/// and prints the odd plain-text line, and neither should break a chat.
///
/// Text arrives twice with `--include-partial-messages` — as deltas and
/// again in the finished `assistant` message — so only the deltas are used.
pub fn parse_line(line: &str) -> Vec<AgentEvent> {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    match value["type"].as_str() {
        Some("system") if value["subtype"] == "init" => value["session_id"]
            .as_str()
            .map(|id| vec![AgentEvent::SessionStarted(id.to_string())])
            .unwrap_or_default(),
        Some("stream_event") => {
            let delta = &value["event"]["delta"];
            if value["event"]["type"] == "content_block_delta" && delta["type"] == "text_delta" {
                delta["text"]
                    .as_str()
                    .map(|text| vec![AgentEvent::TextDelta(text.to_string())])
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        }
        Some("assistant") => content_items(&value)
            .filter(|item| item["type"] == "tool_use")
            .map(|item| {
                let name = item["name"].as_str().unwrap_or_default();
                AgentEvent::ToolStarted {
                    id: item["id"].as_str().unwrap_or_default().to_string(),
                    name: name.strip_prefix("mcp__vimbatim__").unwrap_or(name).to_string(),
                    summary: summarize_tool(&item["input"]),
                }
            })
            .collect(),
        Some("user") => content_items(&value)
            .filter(|item| item["type"] == "tool_result")
            .map(|item| AgentEvent::ToolFinished {
                id: item["tool_use_id"].as_str().unwrap_or_default().to_string(),
                is_error: item["is_error"].as_bool().unwrap_or(false),
            })
            .collect(),
        Some("result") => {
            if value["is_error"].as_bool().unwrap_or(false) {
                let message = value["result"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| value["subtype"].as_str())
                    .unwrap_or("The agent reported an error.");
                vec![AgentEvent::Error(message.to_string())]
            } else {
                vec![AgentEvent::Done]
            }
        }
        _ => Vec::new(),
    }
}
```

- [ ] **Step 4: Implement the process**

Add to `src/ai/claude_code.rs` (above `tests`):

```rust
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// How much of the CLI's stderr to show when it dies without a result.
const STDERR_TAIL_BYTES: usize = 2000;

struct ClaudeTurn {
    child: Arc<Mutex<Child>>,
}

impl TurnHandle for ClaudeTurn {
    fn cancel(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

impl Drop for ClaudeTurn {
    /// Closing the app or starting a new chat mid-turn must not leave a CLI
    /// process running in the background.
    fn drop(&mut self) {
        self.cancel();
    }
}

impl AgentProvider for ClaudeCodeProvider {
    fn id(&self) -> &'static str {
        "claude-code"
    }

    fn models(&self) -> Vec<String> {
        ["default", "fable", "opus", "sonnet", "haiku"].iter().map(|s| s.to_string()).collect()
    }

    fn locate(&self, override_path: Option<&Path>) -> Result<PathBuf, String> {
        locate_in(override_path, &search_dirs())
    }

    fn start_turn(
        &self,
        cli: &Path,
        request: TurnRequest,
        events: Sender<AgentEvent>,
    ) -> Result<Box<dyn TurnHandle>, String> {
        let mut command = Command::new(cli);
        command
            .args(build_args(&request))
            .current_dir(&request.cwd)
            .envs(request.env.iter().cloned())
            // An edit can sit on an approval card for as long as the user
            // likes; the CLI's default MCP tool timeout would give up first.
            .env("MCP_TOOL_TIMEOUT", "3600000")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW: without it a console window flashes up for
            // every turn in a GUI app.
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|e| format!("Could not start {}: {e}", cli.display()))?;

        // Dropping stdin after the write is what tells the CLI the prompt is
        // complete.
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(request.prompt.as_bytes());
        }
        let stdout = child.stdout.take().ok_or("CLI stdout unavailable")?;
        let stderr = child.stderr.take().ok_or("CLI stderr unavailable")?;
        let child = Arc::new(Mutex::new(child));

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let tail = stderr_tail.clone();
        let stderr_thread = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = BufReader::new(stderr).read_to_string(&mut text);
            if let Ok(mut tail) = tail.lock() {
                *tail = text;
            }
        });

        let waiter = child.clone();
        std::thread::spawn(move || {
            let mut finished = false;
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                for event in parse_line(&line) {
                    finished |= matches!(event, AgentEvent::Done | AgentEvent::Error(_));
                    if events.send(event).is_err() {
                        return; // receiver gone: the turn was stopped
                    }
                }
            }
            let _ = stderr_thread.join();
            if let Ok(mut child) = waiter.lock() {
                let _ = child.wait();
            }
            if !finished {
                let tail = stderr_tail.lock().map(|t| t.clone()).unwrap_or_default();
                let tail = tail.trim();
                let start = tail
                    .char_indices()
                    .map(|(i, _)| i)
                    .find(|i| tail.len() - i <= STDERR_TAIL_BYTES)
                    .unwrap_or(0);
                let message = if tail.is_empty() {
                    "The agent stopped without a response.".to_string()
                } else {
                    tail[start..].to_string()
                };
                let _ = events.send(AgentEvent::Error(message));
            }
        });

        Ok(Box::new(ClaudeTurn { child }))
    }
}
```

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test --lib ai::claude_code`
Expected: 25 passed on Linux/macOS (12 from Task 2, 13 new).

- [ ] **Step 6: Check the parser against the real CLI**

Skip this step and say so in your report if `claude` is not installed or not logged in.

```bash
mkdir -p /tmp/vimbatim-ai-probe && cd /tmp/vimbatim-ai-probe
echo '{"mcpServers":{}}' > mcp.json && echo 'Reply with one short sentence.' > sys.txt
echo 'Say hello.' | claude -p --output-format stream-json --verbose --include-partial-messages \
  --mcp-config mcp.json --strict-mcp-config --tools "" --allowedTools "" \
  --append-system-prompt-file sys.txt > stream.jsonl
grep -o '"type":"[a-z_]*"' stream.jsonl | sort | uniq -c
```

Expected: the output includes `"type":"system"`, `"type":"stream_event"`, `"type":"assistant"` and `"type":"result"`. Open `stream.jsonl` and confirm the field names `parse_line` reads (`subtype`, `session_id`, `event.delta.text`, `message.content[].type`, `is_error`, `result`) match. If any differ, fix `parse_line` and the affected test line together, and state exactly what changed in your report.

- [ ] **Step 7: Stage**

```bash
git add src/ai/claude_code.rs
```

---

### Task 4: Markdown parser

**Files:**
- Create: `src/ai/markdown.rs`
- Modify: `src/ai/mod.rs` (add `pub mod markdown;`)

**Interfaces:**
- Consumes: nothing.
- Produces: `markdown::{Block, Span, parse(src: &str) -> Vec<Block>}`.

- [ ] **Step 1: Write the failing tests**

Create `src/ai/markdown.rs`. (The code blocks in this task use four-backtick fences because the code itself contains three backticks; copy only what is between the fences.)

````rust
#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Span {
        Span { text: text.into(), bold: false, italic: false, code: false }
    }

    #[test]
    fn consecutive_lines_join_into_one_paragraph_and_blank_lines_split() {
        assert_eq!(
            parse("one\ntwo\n\nthree"),
            vec![
                Block::Paragraph(vec![plain("one two")]),
                Block::Paragraph(vec![plain("three")]),
            ]
        );
    }

    #[test]
    fn headings_carry_their_level() {
        assert_eq!(
            parse("# A\n### B"),
            vec![
                Block::Heading(1, vec![plain("A")]),
                Block::Heading(3, vec![plain("B")]),
            ]
        );
    }

    #[test]
    fn hashes_without_a_space_are_plain_text() {
        assert_eq!(parse("#hashtag"), vec![Block::Paragraph(vec![plain("#hashtag")])]);
    }

    #[test]
    fn dash_and_star_bullets() {
        assert_eq!(
            parse("- a\n* b"),
            vec![Block::Bullet(vec![plain("a")]), Block::Bullet(vec![plain("b")])]
        );
    }

    #[test]
    fn numbered_items_stay_on_their_own_lines() {
        assert_eq!(
            parse("1. first\n2. second"),
            vec![
                Block::Paragraph(vec![plain("1. first")]),
                Block::Paragraph(vec![plain("2. second")]),
            ]
        );
    }

    #[test]
    fn inline_bold_italic_and_code() {
        assert_eq!(
            parse("a **b** *c* `d`"),
            vec![Block::Paragraph(vec![
                plain("a "),
                Span { text: "b".into(), bold: true, italic: false, code: false },
                plain(" "),
                Span { text: "c".into(), bold: false, italic: true, code: false },
                plain(" "),
                Span { text: "d".into(), bold: false, italic: false, code: true },
            ])]
        );
    }

    #[test]
    fn stars_inside_code_are_literal() {
        assert_eq!(
            parse("`a*b*c`"),
            vec![Block::Paragraph(vec![Span {
                text: "a*b*c".into(),
                bold: false,
                italic: false,
                code: true,
            }])]
        );
    }

    #[test]
    fn fenced_code_keeps_lines_and_ignores_markup() {
        assert_eq!(
            parse("before\n```rust\nlet a = **1**;\n\n- x\n```\nafter"),
            vec![
                Block::Paragraph(vec![plain("before")]),
                Block::Code("let a = **1**;\n\n- x".into()),
                Block::Paragraph(vec![plain("after")]),
            ]
        );
    }

    #[test]
    fn an_unclosed_fence_still_renders_while_streaming() {
        assert_eq!(parse("```\npartial"), vec![Block::Code("partial".into())]);
    }

    #[test]
    fn an_unclosed_bold_marker_does_not_lose_text() {
        let blocks = parse("**streaming");
        let Block::Paragraph(spans) = &blocks[0] else { panic!() };
        assert_eq!(spans.iter().map(|s| s.text.as_str()).collect::<String>(), "streaming");
    }

    #[test]
    fn empty_input_and_non_ascii_text() {
        assert!(parse("").is_empty());
        assert!(parse("\n\n").is_empty());
        assert_eq!(parse("naïve — “quoted”"), vec![Block::Paragraph(vec![plain("naïve — “quoted”")])]);
    }
}
````

- [ ] **Step 2: Run the tests to verify they fail**

Add `pub mod markdown;` to `src/ai/mod.rs`. Run: `cargo test --lib ai::markdown`
Expected: compile errors — `Block`, `Span`, `parse` not found.

- [ ] **Step 3: Implement**

Above `tests` in `src/ai/markdown.rs`:

````rust
//! The small subset of markdown the chat renders: paragraphs, headings,
//! bullets, fenced code, and inline bold / italic / code.
//!
//! Hand-written rather than a crate: the whole message is re-parsed on every
//! streamed chunk, so it has to tolerate half-finished markup, and the
//! subset is small.

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Vec<Span>),
    Heading(u8, Vec<Span>),
    Bullet(Vec<Span>),
    Code(String),
}

fn flush_span(current: &mut String, spans: &mut Vec<Span>, bold: bool, italic: bool, code: bool) {
    if !current.is_empty() {
        spans.push(Span { text: std::mem::take(current), bold, italic, code });
    }
}

// ponytail: a lone `*` (as in "2 * 3") toggles italic for the rest of the
// line. Add delimiter-run rules if that shows up in real replies.
fn inline(text: &str) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut current = String::new();
    let (mut bold, mut italic, mut code) = (false, false, false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '`' {
            flush_span(&mut current, &mut spans, bold, italic, code);
            code = !code;
            i += 1;
        } else if c == '*' && !code {
            flush_span(&mut current, &mut spans, bold, italic, code);
            if chars.get(i + 1) == Some(&'*') {
                bold = !bold;
                i += 2;
            } else {
                italic = !italic;
                i += 1;
            }
        } else {
            current.push(c);
            i += 1;
        }
    }
    flush_span(&mut current, &mut spans, bold, italic, code);
    spans
}

fn flush_paragraph(paragraph: &mut String, out: &mut Vec<Block>) {
    if !paragraph.is_empty() {
        out.push(Block::Paragraph(inline(&std::mem::take(paragraph))));
    }
}

fn is_numbered(line: &str) -> bool {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && line[digits..].starts_with(". ")
}

pub fn parse(src: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut paragraph = String::new();
    let mut code: Option<String> = None;
    for line in src.lines() {
        let trimmed = line.trim();
        if let Some(buffer) = code.as_mut() {
            if trimmed.starts_with("```") {
                out.push(Block::Code(code.take().unwrap_or_default()));
            } else {
                if !buffer.is_empty() {
                    buffer.push('\n');
                }
                buffer.push_str(line);
            }
            continue;
        }
        if trimmed.starts_with("```") {
            flush_paragraph(&mut paragraph, &mut out);
            code = Some(String::new());
            continue;
        }
        if trimmed.is_empty() {
            flush_paragraph(&mut paragraph, &mut out);
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush_paragraph(&mut paragraph, &mut out);
            out.push(Block::Heading(hashes as u8, inline(trimmed[hashes..].trim())));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            flush_paragraph(&mut paragraph, &mut out);
            out.push(Block::Bullet(inline(rest)));
            continue;
        }
        if is_numbered(trimmed) {
            flush_paragraph(&mut paragraph, &mut out);
            out.push(Block::Paragraph(inline(trimmed)));
            continue;
        }
        if !paragraph.is_empty() {
            paragraph.push(' ');
        }
        paragraph.push_str(trimmed);
    }
    // A fence still open at the end is a reply mid-stream, not an error.
    if let Some(buffer) = code {
        out.push(Block::Code(buffer));
    }
    flush_paragraph(&mut paragraph, &mut out);
    out
}
````

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib ai::markdown`
Expected: 11 passed.

- [ ] **Step 5: Stage**

```bash
git add src/ai/mod.rs src/ai/markdown.rs
```

---

### Task 5: Sessions

**Files:**
- Create: `src/ai/session.rs`
- Modify: `src/ai/mod.rs` (add `pub mod session;`)

**Interfaces:**
- Consumes: `provider::AgentEvent`, `crate::recovery::app_data_dir()`.
- Produces:
  - `session::{ChatItem, ToolStatus, Conversation, SessionSummary}`
  - `Conversation::new(provider_id: &str) -> Conversation`
  - `Conversation::push_user(&mut self, text: &str)`
  - `Conversation::apply(&mut self, event: &AgentEvent)`
  - `Conversation::end_turn(&mut self)`
  - `session::sessions_dir() -> PathBuf`
  - `session::save(dir: &Path, conversation: &Conversation) -> std::io::Result<()>`
  - `session::load(dir: &Path, id: &str) -> Option<Conversation>`
  - `session::list(dir: &Path) -> Vec<SessionSummary>` (newest first)

- [ ] **Step 1: Write the failing tests**

Create `src/ai/session.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::provider::AgentEvent;

    #[test]
    fn first_prompt_becomes_the_title_truncated_on_a_char_boundary() {
        let mut c = Conversation::new("claude-code");
        c.push_user(&"é".repeat(100));
        assert_eq!(c.title.chars().count(), 60);
        c.push_user("second prompt");
        assert_eq!(c.title.chars().count(), 60, "title is set once");
        assert_eq!(c.items.len(), 2);
    }

    #[test]
    fn title_uses_only_the_first_line() {
        let mut c = Conversation::new("claude-code");
        c.push_user("line one\nline two");
        assert_eq!(c.title, "line one");
    }

    #[test]
    fn text_deltas_append_to_one_assistant_item() {
        let mut c = Conversation::new("claude-code");
        c.push_user("hi");
        c.apply(&AgentEvent::TextDelta("Hel".into()));
        c.apply(&AgentEvent::TextDelta("lo".into()));
        assert_eq!(c.items.last(), Some(&ChatItem::Assistant { text: "Hello".into() }));
        assert_eq!(c.items.len(), 2);
    }

    #[test]
    fn text_after_a_tool_starts_a_new_assistant_item() {
        let mut c = Conversation::new("claude-code");
        c.apply(&AgentEvent::TextDelta("Looking.".into()));
        c.apply(&AgentEvent::ToolStarted { id: "t1".into(), name: "read_document".into(), summary: "A.docx".into() });
        c.apply(&AgentEvent::ToolFinished { id: "t1".into(), is_error: false });
        c.apply(&AgentEvent::TextDelta("Found it.".into()));
        assert_eq!(
            c.items,
            vec![
                ChatItem::Assistant { text: "Looking.".into() },
                ChatItem::Tool {
                    id: "t1".into(),
                    name: "read_document".into(),
                    summary: "A.docx".into(),
                    status: ToolStatus::Done,
                },
                ChatItem::Assistant { text: "Found it.".into() },
            ]
        );
    }

    #[test]
    fn failed_tool_and_unknown_tool_id() {
        let mut c = Conversation::new("claude-code");
        c.apply(&AgentEvent::ToolStarted { id: "t1".into(), name: "x".into(), summary: String::new() });
        c.apply(&AgentEvent::ToolFinished { id: "nope".into(), is_error: true });
        c.apply(&AgentEvent::ToolFinished { id: "t1".into(), is_error: true });
        assert!(matches!(&c.items[0], ChatItem::Tool { status: ToolStatus::Failed, .. }));
        assert_eq!(c.items.len(), 1);
    }

    #[test]
    fn session_id_and_error_are_recorded() {
        let mut c = Conversation::new("claude-code");
        c.apply(&AgentEvent::SessionStarted("s-1".into()));
        c.apply(&AgentEvent::Error("Not logged in".into()));
        assert_eq!(c.provider_session_id.as_deref(), Some("s-1"));
        assert_eq!(c.items, vec![ChatItem::Error { text: "Not logged in".into() }]);
    }

    #[test]
    fn end_turn_fails_tools_still_running() {
        let mut c = Conversation::new("claude-code");
        c.apply(&AgentEvent::ToolStarted { id: "t1".into(), name: "x".into(), summary: String::new() });
        c.end_turn();
        assert!(matches!(&c.items[0], ChatItem::Tool { status: ToolStatus::Failed, .. }));
    }

    #[test]
    fn save_load_round_trip_and_newest_first_listing() {
        let dir = crate::ai::test_dir("sessions");
        let mut old = Conversation::new("claude-code");
        old.id = "100".into();
        old.created_at = 100;
        old.push_user("older");
        let mut new = Conversation::new("claude-code");
        new.id = "200".into();
        new.created_at = 200;
        new.push_user("newer");
        new.apply(&AgentEvent::TextDelta("reply".into()));
        save(&dir, &old).unwrap();
        save(&dir, &new).unwrap();

        assert_eq!(load(&dir, "200"), Some(new));
        let titles: Vec<String> = list(&dir).into_iter().map(|s| s.title).collect();
        assert_eq!(titles, vec!["newer".to_string(), "older".to_string()]);
    }

    #[test]
    fn listing_skips_corrupt_and_foreign_files_and_a_missing_dir() {
        let dir = crate::ai::test_dir("sessions-junk");
        std::fs::write(dir.join("bad.json"), "{nope").unwrap();
        std::fs::write(dir.join("notes.txt"), "hi").unwrap();
        assert!(list(&dir).is_empty());
        assert!(list(&dir.join("does-not-exist")).is_empty());
        assert_eq!(load(&dir, "bad"), None);
    }

    #[test]
    fn load_refuses_ids_that_are_not_plain_names() {
        let dir = crate::ai::test_dir("sessions-traversal");
        assert_eq!(load(&dir, "../secret"), None);
        assert_eq!(load(&dir, ""), None);
    }

    #[test]
    fn an_empty_conversation_is_not_written() {
        let dir = crate::ai::test_dir("sessions-empty");
        save(&dir, &Conversation::new("claude-code")).unwrap();
        assert!(list(&dir).is_empty());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Add `pub mod session;` to `src/ai/mod.rs`. Run: `cargo test --lib ai::session`
Expected: compile errors — `Conversation` and friends not found.

- [ ] **Step 3: Implement**

Above `tests` in `src/ai/session.rs`:

```rust
//! The conversation model and its storage: one JSON file per conversation
//! in `<app data>/ai/sessions/`.

use crate::ai::provider::AgentEvent;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const TITLE_CHARS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ChatItem {
    User { text: String },
    Assistant { text: String },
    Tool { id: String, name: String, summary: String, status: ToolStatus },
    Error { text: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    /// Seconds since the Unix epoch.
    pub created_at: u64,
    pub provider_id: String,
    /// The CLI's own session id, passed back to resume. `None` until the
    /// first turn reports one.
    pub provider_session_id: Option<String>,
    pub items: Vec<ChatItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub created_at: u64,
}

impl Conversation {
    pub fn new(provider_id: &str) -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Conversation {
            // Milliseconds, so two conversations started in the same second
            // still get distinct files.
            id: now.as_millis().to_string(),
            title: String::new(),
            created_at: now.as_secs(),
            provider_id: provider_id.to_string(),
            provider_session_id: None,
            items: Vec::new(),
        }
    }

    pub fn push_user(&mut self, text: &str) {
        if self.title.is_empty() {
            self.title = text.lines().next().unwrap_or_default().chars().take(TITLE_CHARS).collect();
        }
        self.items.push(ChatItem::User { text: text.to_string() });
    }

    pub fn apply(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::SessionStarted(id) => self.provider_session_id = Some(id.clone()),
            AgentEvent::TextDelta(delta) => {
                if let Some(ChatItem::Assistant { text }) = self.items.last_mut() {
                    text.push_str(delta);
                } else {
                    self.items.push(ChatItem::Assistant { text: delta.clone() });
                }
            }
            AgentEvent::ToolStarted { id, name, summary } => self.items.push(ChatItem::Tool {
                id: id.clone(),
                name: name.clone(),
                summary: summary.clone(),
                status: ToolStatus::Running,
            }),
            AgentEvent::ToolFinished { id, is_error } => {
                for item in self.items.iter_mut().rev() {
                    if let ChatItem::Tool { id: item_id, status, .. } = item {
                        if item_id == id {
                            *status = if *is_error { ToolStatus::Failed } else { ToolStatus::Done };
                            break;
                        }
                    }
                }
            }
            AgentEvent::Error(text) => self.items.push(ChatItem::Error { text: text.clone() }),
            AgentEvent::Done => {}
        }
    }

    /// A tool still marked running when the turn is over never finished
    /// (the turn was stopped or the CLI died); show it as failed rather
    /// than spinning forever.
    pub fn end_turn(&mut self) {
        for item in &mut self.items {
            if let ChatItem::Tool { status, .. } = item {
                if *status == ToolStatus::Running {
                    *status = ToolStatus::Failed;
                }
            }
        }
    }
}

pub fn sessions_dir() -> PathBuf {
    crate::recovery::app_data_dir().join("ai").join("sessions")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn save(dir: &Path, conversation: &Conversation) -> std::io::Result<()> {
    if conversation.items.is_empty() || !valid_id(&conversation.id) {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let text = serde_json::to_string(conversation).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(format!("{}.json", conversation.id)), text)
}

pub fn load(dir: &Path, id: &str) -> Option<Conversation> {
    if !valid_id(id) {
        return None;
    }
    let text = std::fs::read_to_string(dir.join(format!("{id}.json"))).ok()?;
    serde_json::from_str(&text).ok()
}

// ponytail: reads and parses every file to build the list. Fine for
// hundreds of conversations; add an index file if it ever gets slow.
pub fn list(dir: &Path) -> Vec<SessionSummary> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<SessionSummary> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|entry| {
            let text = std::fs::read_to_string(entry.path()).ok()?;
            let c: Conversation = serde_json::from_str(&text).ok()?;
            Some(SessionSummary { id: c.id, title: c.title, created_at: c.created_at })
        })
        .collect();
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
    out
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib ai::session`
Expected: 11 passed.

- [ ] **Step 5: Stage**

```bash
git add src/ai/mod.rs src/ai/session.rs
```

---

### Task 6: Skills and prompt input logic

**Files:**
- Create: `src/ai/skills.rs`, `src/ai/input.rs`
- Modify: `src/ai/mod.rs` (add `pub mod input;` and `pub mod skills;`)

**Interfaces:**
- Consumes: `crate::recovery::app_data_dir()`.
- Produces:
  - `skills::skills_dir() -> PathBuf`
  - `skills::list(dir: &Path) -> Vec<String>` (sorted names)
  - `skills::expand(dir: &Path, prompt: &str) -> String`
  - `input::PromptInput { pub text: String, pub popup_index: usize }` with `insert(&mut self, s: &str)`, `backspace(&mut self)`, `take(&mut self) -> String`, `completion(&self) -> Option<Completion>`, `accept(&mut self, value: &str)`
  - `input::{Completion { kind: CompletionKind, query: String }, CompletionKind::{Mention, Skill}}`
  - `input::filter(candidates: &[String], query: &str) -> Vec<String>` (at most 8)
  - `input::apply_key(text: &mut String, keystroke: &gpui::Keystroke, multiline: bool) -> bool`

- [ ] **Step 1: Write the failing skills tests**

Create `src/ai/skills.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn dir_with(tag: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = crate::ai::test_dir(tag);
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        dir
    }

    #[test]
    fn lists_valid_markdown_files_sorted_by_name() {
        let dir = dir_with(
            "skills-list",
            &[("cut-card.md", "x"), ("Block_2.md", "x"), ("notes.txt", "x"), ("bad name.md", "x"), (".hidden.md", "x")],
        );
        assert_eq!(list(&dir), vec!["Block_2".to_string(), "cut-card".to_string()]);
    }

    #[test]
    fn a_missing_folder_lists_nothing() {
        let dir = crate::ai::test_dir("skills-missing");
        assert!(list(&dir.join("nope")).is_empty());
    }

    #[test]
    fn expands_a_leading_skill_name_and_appends_the_rest() {
        let dir = dir_with("skills-expand", &[("cut.md", "Cut this card.\n")]);
        assert_eq!(expand(&dir, "/cut the Smith evidence"), "Cut this card.\n\nthe Smith evidence");
        assert_eq!(expand(&dir, "/cut"), "Cut this card.");
        assert_eq!(expand(&dir, "/cut\nmore"), "Cut this card.\n\nmore");
    }

    #[test]
    fn leaves_everything_else_untouched() {
        let dir = dir_with("skills-noexpand", &[("cut.md", "Cut this card.")]);
        for prompt in ["/unknown thing", "not /cut", "/", "/../cut", "plain", ""] {
            assert_eq!(expand(&dir, prompt), prompt, "prompt {prompt:?}");
        }
    }
}
```

- [ ] **Step 2: Write the failing input tests**

Create `src/ai/input.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn input(text: &str) -> PromptInput {
        PromptInput { text: text.into(), popup_index: 0 }
    }

    #[test]
    fn backspace_removes_one_whole_character() {
        let mut i = input("café—");
        i.backspace();
        assert_eq!(i.text, "café");
        i.backspace();
        assert_eq!(i.text, "caf");
        let mut empty = input("");
        empty.backspace();
        assert_eq!(empty.text, "");
    }

    #[test]
    fn take_empties_the_input_and_resets_the_popup() {
        let mut i = input("hello");
        i.popup_index = 3;
        assert_eq!(i.take(), "hello");
        assert_eq!(i.text, "");
        assert_eq!(i.popup_index, 0);
    }

    #[test]
    fn a_leading_slash_with_no_space_is_a_skill_query() {
        assert_eq!(
            input("/cu").completion(),
            Some(Completion { kind: CompletionKind::Skill, query: "cu".into() })
        );
        assert_eq!(input("/cut now").completion(), None);
        assert_eq!(input("say /cut").completion(), None);
    }

    #[test]
    fn a_trailing_at_token_is_a_mention_query() {
        assert_eq!(
            input("compare @Aff").completion(),
            Some(Completion { kind: CompletionKind::Mention, query: "Aff".into() })
        );
        assert_eq!(
            input("@").completion(),
            Some(Completion { kind: CompletionKind::Mention, query: String::new() })
        );
        assert_eq!(input("compare @Aff ").completion(), None, "a space ends the token");
        assert_eq!(input("mail a@b").completion(), None, "@ must start the token");
    }

    #[test]
    fn accept_replaces_only_the_token_being_completed() {
        let mut i = input("compare @Af");
        i.popup_index = 2;
        i.accept("Aff/1AC.docx");
        assert_eq!(i.text, "compare @Aff/1AC.docx ");
        assert_eq!(i.popup_index, 0);

        let mut s = input("/cu");
        s.accept("cut-card");
        assert_eq!(s.text, "/cut-card ");
    }

    #[test]
    fn accept_without_an_active_completion_changes_nothing() {
        let mut i = input("plain text");
        i.accept("x");
        assert_eq!(i.text, "plain text");
    }

    #[test]
    fn filter_is_case_insensitive_substring_capped_at_eight() {
        let candidates: Vec<String> = (0..20).map(|n| format!("File{n}.docx")).collect();
        assert_eq!(filter(&candidates, "").len(), 8);
        assert_eq!(filter(&candidates, "file1"), vec![
            "File1.docx", "File10.docx", "File11.docx", "File12.docx",
            "File13.docx", "File14.docx", "File15.docx", "File16.docx",
        ]);
        assert!(filter(&candidates, "zzz").is_empty());
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Add `pub mod input;` and `pub mod skills;` to `src/ai/mod.rs`. Run: `cargo test --lib ai::skills ai::input`
(`cargo test` takes one filter; run `cargo test --lib ai::skills` then `cargo test --lib ai::input`.)
Expected: compile errors in both.

- [ ] **Step 4: Implement skills**

Above `tests` in `src/ai/skills.rs`:

```rust
//! Skills: reusable prompts, one markdown file each. The file name is the
//! skill's name and the whole file is its text — no index, no front matter,
//! so a user manages them with any file manager.
//!
//! Expansion happens here, before the prompt reaches the provider, so skills
//! behave the same with every CLI.

use std::path::{Path, PathBuf};

pub fn skills_dir() -> PathBuf {
    crate::recovery::app_data_dir().join("ai").join("skills")
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn list(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "md"))
        .filter_map(|path| path.file_stem()?.to_str().map(str::to_string))
        .filter(|name| valid_name(name))
        .collect();
    names.sort();
    names
}

/// Replaces a leading `/name` with that skill's text. Anything that is not
/// a known skill is returned unchanged, so a prompt that merely starts with
/// a slash still reaches the agent as typed.
pub fn expand(dir: &Path, prompt: &str) -> String {
    let Some(rest) = prompt.strip_prefix('/') else {
        return prompt.to_string();
    };
    let name_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let (name, tail) = rest.split_at(name_end);
    if !valid_name(name) {
        return prompt.to_string();
    }
    let Ok(skill) = std::fs::read_to_string(dir.join(format!("{name}.md"))) else {
        return prompt.to_string();
    };
    let tail = tail.trim();
    if tail.is_empty() {
        skill.trim_end().to_string()
    } else {
        format!("{}\n\n{tail}", skill.trim_end())
    }
}
```

Note the first `expand` assertion expects `"Cut this card.\n\nthe Smith evidence"`: the skill's own trailing newline is trimmed before the blank line is added.

- [ ] **Step 5: Implement the input logic**

Above `tests` in `src/ai/input.rs`:

```rust
//! The prompt box's state, kept free of GPUI so it can be unit-tested.
//!
//! GPUI ships no text input and this codebase has no reusable one (see
//! `find_bar.rs`'s doc comment), so views claim focus and feed keystrokes
//! in here.

/// ponytail: editing is append-only — type, paste and backspace at the end,
/// the same model as the settings modal's word-list box. Add a cursor
/// position if mid-text editing is asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PromptInput {
    pub text: String,
    /// Which row of the completion popup is highlighted.
    pub popup_index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    /// `@file` — a document in the workspace.
    Mention,
    /// `/name` — a skill.
    Skill,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub kind: CompletionKind,
    pub query: String,
}

impl PromptInput {
    pub fn insert(&mut self, s: &str) {
        self.text.push_str(s);
        self.popup_index = 0;
    }

    pub fn backspace(&mut self) {
        self.text.pop();
        self.popup_index = 0;
    }

    pub fn take(&mut self) -> String {
        self.popup_index = 0;
        std::mem::take(&mut self.text)
    }

    /// Byte offset where the token being completed starts, with its kind.
    fn completion_start(&self) -> Option<(usize, CompletionKind)> {
        if self.text.starts_with('/') && !self.text.contains(char::is_whitespace) {
            return Some((0, CompletionKind::Skill));
        }
        let start = self.text.rfind(char::is_whitespace).map(|i| {
            // Step past the whitespace character itself, however wide it is.
            i + self.text[i..].chars().next().map_or(1, char::len_utf8)
        });
        let start = start.unwrap_or(0);
        self.text[start..].starts_with('@').then_some((start, CompletionKind::Mention))
    }

    pub fn completion(&self) -> Option<Completion> {
        let (start, kind) = self.completion_start()?;
        Some(Completion { kind, query: self.text[start + 1..].to_string() })
    }

    /// Replaces the token being completed with `value`, keeping its `@` or
    /// `/` prefix and adding a trailing space so typing can continue.
    pub fn accept(&mut self, value: &str) {
        let Some((start, _)) = self.completion_start() else {
            return;
        };
        self.text.truncate(start + 1);
        self.text.push_str(value);
        self.text.push(' ');
        self.popup_index = 0;
    }
}

const POPUP_ROWS: usize = 8;

pub fn filter(candidates: &[String], query: &str) -> Vec<String> {
    let query = query.to_lowercase();
    candidates
        .iter()
        .filter(|c| c.to_lowercase().contains(&query))
        .take(POPUP_ROWS)
        .cloned()
        .collect()
}

/// Applies one keystroke to a text buffer. Returns false when the key is
/// not text input, so the caller can handle it (Enter to send, Escape…).
/// Ctrl/Cmd combinations are never consumed: they belong to the keymap.
pub fn apply_key(text: &mut String, keystroke: &gpui::Keystroke, multiline: bool) -> bool {
    if keystroke.modifiers.control || keystroke.modifiers.platform {
        return false;
    }
    match keystroke.key.as_str() {
        "backspace" => {
            text.pop();
            true
        }
        "enter" if multiline => {
            text.push('\n');
            true
        }
        "enter" | "escape" | "tab" | "up" | "down" | "left" | "right" => false,
        "space" => {
            text.push(' ');
            true
        }
        _ => match keystroke.key_char.as_deref() {
            Some(typed) if !typed.is_empty() => {
                text.push_str(typed);
                true
            }
            _ => false,
        },
    }
}
```

`gpui::Keystroke` has `key: String`, `key_char: Option<String>` and `modifiers` with `control`, `platform`, `shift` — the same fields `src/find_bar.rs:39-47` and `src/settings_modal.rs:231-247` read. If `key_char` already carries `" "` for the space bar in this GPUI revision, the explicit `"space"` arm still gives the right result because it is matched first.

- [ ] **Step 6: Run the tests to verify they pass**

Run: `cargo test --lib ai::skills` — expected: 4 passed.
Run: `cargo test --lib ai::input` — expected: 7 passed.

- [ ] **Step 7: Stage**

```bash
git add src/ai/mod.rs src/ai/skills.rs src/ai/input.rs
```

---

### Task 7: `AiStore`

**Files:**
- Modify: `src/ai/mod.rs`

**Interfaces:**
- Consumes: `settings::{AiSettings, settings_path, parse_kv_lines}`, `provider::*`, `claude_code::{ClaudeCodeProvider, build_mcp_config}`, `session::{Conversation, save, sessions_dir}`, `skills::{expand, skills_dir}`, `crate::state::AppState` (`workspace().working_directory`).
- Produces:
  - `ai::AiStore` with public fields `settings: AiSettings`, `visible: bool`, `conversation: Conversation`, `streaming: bool`
  - `AiStore::new(app: Entity<AppState>, cx: &mut Context<Self>) -> Self`
  - `AiStore::toggle_visible(&mut self)`
  - `AiStore::update_settings(&mut self, change: impl FnOnce(&mut AiSettings), cx: &mut Context<Self>)`
  - `AiStore::send(&mut self, typed: String, cx: &mut Context<Self>)`
  - `AiStore::stop(&mut self, cx: &mut Context<Self>)`
  - `AiStore::new_conversation(&mut self, cx: &mut Context<Self>)`
  - `AiStore::models(&self) -> Vec<String>`
  - `ai::AiGlobal { pub store: Entity<AiStore> }` and `ai::store(cx: &App) -> Option<Entity<AiStore>>`
  - `ai::{build_system_prompt(custom: &str) -> String, builtin_tools(settings: &AiSettings) -> Vec<String>, drain(rx, conversation) -> TurnState, TurnState::{Running, Finished}, run_dir() -> PathBuf}`

- [ ] **Step 1: Write the failing tests**

Add at the bottom of `src/ai/mod.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::provider::AgentEvent;
    use crate::ai::session::{ChatItem, Conversation};
    use crate::ai::settings::AiSettings;

    #[test]
    fn system_prompt_always_keeps_the_default_and_appends_custom_text() {
        let base = build_system_prompt("");
        assert!(base.contains("read_document"));
        assert!(base.contains("pocket"));
        assert!(!base.contains("User instructions"));

        let custom = build_system_prompt("  Always answer in French.  ");
        assert!(custom.starts_with(&base), "custom text is appended, never a replacement");
        assert!(custom.contains("User instructions"));
        assert!(custom.trim_end().ends_with("Always answer in French."));
    }

    #[test]
    fn web_tools_follow_the_setting_and_nothing_else_is_ever_offered() {
        let on = AiSettings::default();
        assert_eq!(builtin_tools(&on), vec!["WebSearch".to_string(), "WebFetch".to_string()]);
        let off = AiSettings { web_access: false, ..AiSettings::default() };
        assert!(builtin_tools(&off).is_empty());
    }

    #[test]
    fn drain_applies_events_and_reports_running_until_a_terminal_event() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Conversation::new("claude-code");
        tx.send(AgentEvent::TextDelta("Hi".into())).unwrap();
        assert_eq!(drain(&rx, &mut c), TurnState::Running);
        assert_eq!(c.items, vec![ChatItem::Assistant { text: "Hi".into() }]);
        tx.send(AgentEvent::Done).unwrap();
        assert_eq!(drain(&rx, &mut c), TurnState::Finished);
    }

    #[test]
    fn drain_finishes_on_an_error_event() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Conversation::new("claude-code");
        tx.send(AgentEvent::Error("boom".into())).unwrap();
        assert_eq!(drain(&rx, &mut c), TurnState::Finished);
        assert_eq!(c.items, vec![ChatItem::Error { text: "boom".into() }]);
    }

    #[test]
    fn a_dropped_sender_ends_the_turn_with_an_error_instead_of_hanging() {
        let (tx, rx) = std::sync::mpsc::channel::<AgentEvent>();
        let mut c = Conversation::new("claude-code");
        drop(tx);
        assert_eq!(drain(&rx, &mut c), TurnState::Finished);
        assert!(matches!(c.items.last(), Some(ChatItem::Error { .. })));
    }

    #[test]
    fn events_queued_before_the_terminal_one_are_not_lost() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Conversation::new("claude-code");
        tx.send(AgentEvent::TextDelta("a".into())).unwrap();
        tx.send(AgentEvent::TextDelta("b".into())).unwrap();
        tx.send(AgentEvent::Done).unwrap();
        drop(tx);
        assert_eq!(drain(&rx, &mut c), TurnState::Finished);
        assert_eq!(c.items, vec![ChatItem::Assistant { text: "ab".into() }]);
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib ai::tests`
Expected: compile errors — `build_system_prompt`, `builtin_tools`, `drain`, `TurnState` not found.

- [ ] **Step 3: Implement the pure helpers**

Add to `src/ai/mod.rs`, below the `pub mod` lines:

```rust
use crate::ai::provider::{AgentEvent, AgentProvider, TurnHandle, TurnRequest};
use crate::ai::session::Conversation;
use crate::ai::settings::AiSettings;
use crate::state::AppState;
use gpui::{App, AppContext as _, Context, Entity, Global};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_SYSTEM_PROMPT: &str = "\
You are an assistant built into Vimbatim, a .docx editor for collegiate policy debate. \
You work on the user's debate documents through the `vimbatim` tools only.

Tools: `list_documents` shows open tabs and the files in the workspace folder. \
`read_document` returns a document as numbered paragraphs. `search_documents` finds text \
across documents. Edit tools change one document at a time and may wait for the user's \
approval; if an edit is declined or fails, do not retry it unchanged.

Document format: each line is `<paragraph number> [style] text`. Styles are the debate \
structure, from broadest to narrowest: [pocket], [hat], [block], [tag]. A [tag] is the \
one-line claim above a piece of evidence; a [cite] is the author and date line under it. \
Inside body text, **bold**, __underline__ and ==highlight== mark emphasis: underlined text \
is the part of the evidence that matters, highlighted text is what gets read aloud. These \
markers are for reading only; never type them into edits.

Rules: read a document before editing it, and read it again after an edit before making \
another, because paragraph numbers shift. A name written as @path refers to a document you \
can read with `read_document`. Never change the wording of quoted evidence unless asked.";

/// The default prompt is always present; the user's text is appended to it.
pub fn build_system_prompt(custom: &str) -> String {
    let custom = custom.trim();
    if custom.is_empty() {
        DEFAULT_SYSTEM_PROMPT.to_string()
    } else {
        format!("{DEFAULT_SYSTEM_PROMPT}\n\nUser instructions:\n{custom}")
    }
}

/// The CLI's own built-in tools left available. Deliberately never includes
/// file or shell tools: documents are reached only through Vimbatim's tools.
pub fn builtin_tools(settings: &AiSettings) -> Vec<String> {
    if settings.web_access {
        vec!["WebSearch".to_string(), "WebFetch".to_string()]
    } else {
        Vec::new()
    }
}

/// Scratch files handed to the CLI for one turn.
pub fn run_dir() -> PathBuf {
    crate::recovery::app_data_dir().join("ai").join("run")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnState {
    Running,
    Finished,
}

/// Applies every event waiting on the channel. A closed channel with no
/// terminal event means the reader thread died; that ends the turn with an
/// error so the UI can never be stuck "responding".
pub fn drain(rx: &Receiver<AgentEvent>, conversation: &mut Conversation) -> TurnState {
    loop {
        match rx.try_recv() {
            Ok(event) => {
                let terminal = matches!(event, AgentEvent::Done | AgentEvent::Error(_));
                conversation.apply(&event);
                if terminal {
                    return TurnState::Finished;
                }
            }
            Err(TryRecvError::Empty) => return TurnState::Running,
            Err(TryRecvError::Disconnected) => {
                conversation.apply(&AgentEvent::Error("The agent stopped unexpectedly.".into()));
                return TurnState::Finished;
            }
        }
    }
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib ai::tests`
Expected: 6 passed.

- [ ] **Step 5: Implement the store**

Add to `src/ai/mod.rs` (above the `tests` module). The repaint loop copies `Timer::start_ticking` at `src/timer.rs:271-300`; read that first.

```rust
/// How often a running turn's events are moved into the conversation.
/// ponytail: polling a std channel from a timer instead of an async channel,
/// so no async runtime dependency. 50ms is invisible for streamed text.
const PUMP_INTERVAL: Duration = Duration::from_millis(50);

/// Owns everything about the AI integration that outlives a single view.
pub struct AiStore {
    app: Entity<AppState>,
    pub settings: AiSettings,
    settings_path: PathBuf,
    pub visible: bool,
    pub conversation: Conversation,
    pub streaming: bool,
    provider: Arc<dyn AgentProvider>,
    turn: Option<Box<dyn TurnHandle>>,
    events: Option<Receiver<AgentEvent>>,
}

pub struct AiGlobal {
    pub store: Entity<AiStore>,
}

impl Global for AiGlobal {}

/// The store, for views that are not handed it directly (the toolbar, the
/// settings modal). `None` only before `MainWindow` has installed it.
pub fn store(cx: &App) -> Option<Entity<AiStore>> {
    cx.try_global::<AiGlobal>().map(|g| g.store.clone())
}

impl AiStore {
    pub fn new(app: Entity<AppState>, _cx: &mut Context<Self>) -> Self {
        let settings_path = settings::settings_path();
        let settings = AiSettings::load_from(&settings_path);
        let provider: Arc<dyn AgentProvider> = Arc::new(claude_code::ClaudeCodeProvider);
        AiStore {
            app,
            conversation: Conversation::new(provider.id()),
            settings,
            settings_path,
            visible: false,
            streaming: false,
            provider,
            turn: None,
            events: None,
        }
    }

    pub fn models(&self) -> Vec<String> {
        self.provider.models()
    }

    /// Does nothing while the feature is disabled: the keybind and palette
    /// entry exist regardless, and must not reveal a sidebar that is off.
    pub fn toggle_visible(&mut self) {
        if self.settings.enabled {
            self.visible = !self.visible;
        }
    }

    pub fn update_settings(&mut self, change: impl FnOnce(&mut AiSettings), cx: &mut Context<Self>) {
        change(&mut self.settings);
        self.settings.sidebar_width = settings::clamp_sidebar_width(self.settings.sidebar_width);
        if !self.settings.enabled {
            self.stop(cx);
            self.visible = false;
        }
        if let Err(err) = self.settings.save_to(&self.settings_path) {
            crate::state::log_line(&format!("[ai] could not save ai.json: {err}"));
        }
        cx.notify();
    }

    pub fn send(&mut self, typed: String, cx: &mut Context<Self>) {
        let typed = typed.trim().to_string();
        if typed.is_empty() || self.streaming || !self.settings.enabled {
            return;
        }
        // The chat shows what the user typed; skill expansion is sent to the
        // agent but would only be noise on screen.
        self.conversation.push_user(&typed);
        match self.start_turn(&typed, cx) {
            Ok(()) => {
                self.streaming = true;
                self.start_pump(cx);
            }
            Err(message) => self.conversation.apply(&AgentEvent::Error(message)),
        }
        cx.notify();
    }

    fn start_turn(&mut self, typed: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let cli = self.provider.locate(self.settings.cli_path.as_deref())?;
        let dir = run_dir();
        std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;

        // ponytail: this JSON shape is Claude Code's. When a second provider
        // arrives, move config building behind `AgentProvider`.
        let (mcp_json, mut allowed_tools) = claude_code::build_mcp_config(&self.settings, None);
        let mcp_config_path = dir.join("mcp.json");
        let system_prompt_path = dir.join("system.txt");
        std::fs::write(&mcp_config_path, mcp_json).map_err(|e| e.to_string())?;
        std::fs::write(&system_prompt_path, build_system_prompt(&self.settings.custom_instructions))
            .map_err(|e| e.to_string())?;

        let builtin = builtin_tools(&self.settings);
        allowed_tools.extend(builtin.iter().cloned());
        let request = TurnRequest {
            prompt: skills::expand(&skills::skills_dir(), typed),
            session_id: self.conversation.provider_session_id.clone(),
            model: self.settings.model.clone(),
            cwd: self.app.read(cx).workspace().working_directory.clone(),
            system_prompt_path,
            mcp_config_path,
            strict_mcp: !self.settings.inherit_cli_mcp,
            builtin_tools: builtin,
            allowed_tools,
            env: settings::parse_kv_lines(&self.settings.env),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.turn = Some(self.provider.start_turn(&cli, request, tx)?);
        self.events = Some(rx);
        Ok(())
    }

    fn start_pump(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(PUMP_INTERVAL).await;
            let running = this.update(cx, |this: &mut AiStore, cx| {
                let running = this.pump(cx);
                cx.notify();
                running
            });
            // `Err` means the store is gone (window closed).
            if !matches!(running, Ok(true)) {
                return;
            }
        })
        .detach();
    }

    /// Returns true while the turn is still running.
    fn pump(&mut self, _cx: &mut Context<Self>) -> bool {
        let Some(rx) = self.events.as_ref() else {
            return false;
        };
        if drain(rx, &mut self.conversation) == TurnState::Running {
            return true;
        }
        self.finish_turn();
        false
    }

    fn finish_turn(&mut self) {
        self.streaming = false;
        self.turn = None;
        self.events = None;
        self.conversation.end_turn();
        if let Err(err) = session::save(&session::sessions_dir(), &self.conversation) {
            crate::state::log_line(&format!("[ai] could not save conversation: {err}"));
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(mut turn) = self.turn.take() {
            turn.cancel();
        }
        if self.streaming {
            self.finish_turn();
        }
        cx.notify();
    }

    pub fn new_conversation(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        self.conversation = Conversation::new(self.provider.id());
        cx.notify();
    }
}
```

Also add `pub mod claude_code;`, `pub mod session;`, `pub mod skills;`, `pub mod input;`, `pub mod markdown;` if earlier tasks have not already (they should have). Keep the `pub mod` lines in alphabetical order.

If `cx.spawn(async move |this, cx| ...)` does not compile, copy the exact closure shape from `src/timer.rs:276`.

- [ ] **Step 6: Run everything**

Run: `cargo test --lib ai::` — expected: all AI tests pass.
Run: `cargo clippy --all-targets -- -D warnings` — expected: clean.

- [ ] **Step 7: Stage**

```bash
git add src/ai/mod.rs
```

---

### Task 8: Sidebar view and app wiring

After this task the feature works end to end as a plain chat (no document tools yet).

**Files:**
- Create: `src/ai/sidebar.rs`, `icons/ai.svg`
- Modify: `src/ai/mod.rs`, `src/icons.rs`, `src/keybinds.rs`, `default_settings.conf`, `src/main_window.rs`, `src/app_toolbar.rs`

**Interfaces:**
- Consumes: `AiStore` and `ai::store` (Task 7), `markdown::{parse, Block, Span}` (Task 4), `input::{PromptInput, apply_key}` (Task 6), `session::{ChatItem, ToolStatus}` (Task 5).
- Produces:
  - `sidebar::AiSidebar` with `AiSidebar::new(store: Entity<AiStore>, cx: &mut Context<Self>) -> Self`
  - `sidebar::AiResizePayload`
  - `ai::install(app: Entity<AppState>, cx: &mut App) -> (Entity<AiStore>, Entity<AiSidebar>)`
  - `keybinds::KeybindAction::ToggleAiSidebar`, `keybinds::ToggleAiSidebarAction`
  - `icons::Icon::Ai`

- [ ] **Step 1: Add the icon**

Create `icons/ai.svg` (same attributes as `icons/timer.svg`):

```xml
<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/></svg>
```

In `src/icons.rs` add `Ai` to the `Icon` enum (first variant, above `AlignCenter`), `Icon::Ai => "icons/ai.svg",` to the path `match` (near line 58), and `Icon::Ai,` to the list of all icons (near line 146). Search the file for every place `Icon::Timer` appears and add the matching `Icon::Ai` entry beside each.

Run: `cargo test --lib icons` — expected: existing icon tests still pass (they check every listed icon's file exists).

- [ ] **Step 2: Add the keybind action**

`src/keybinds.rs` lists every action in nine places. Search for `ToggleSidebarMode` and add a `ToggleAiSidebar` entry directly after each occurrence:

| Near line | What to add |
|---|---|
| 285 (enum `KeybindAction`) | `ToggleAiSidebar,` |
| 341 (`all()`) | `ToggleAiSidebar,` |
| 397 (`label`) | `ToggleAiSidebar => "Toggle AI Sidebar",` |
| 453 (`category`) | add `\| ToggleAiSidebar` to the arm that maps `ToggleSidebarMode` to `C::General` |
| 484 (conf key) | `ToggleAiSidebar => "toggle_ai_sidebar",` |
| 552 (default combo) | `ToggleAiSidebar => KeyCombo::new(false, false, false, ""),` |
| 913 (`actions!` list) | `ToggleAiSidebarAction,` |
| 1008 (`rebuild_keymap`) | `bindings.extend(bind_all(keybinds, ToggleAiSidebar, ToggleAiSidebarAction));` |
| 1080 (`action_for`) | `ToggleAiSidebar => Box::new(ToggleAiSidebarAction),` |

In `default_settings.conf`, add `toggle_ai_sidebar=` on the line after `toggle_files_nav=`.

Add this test next to `toggle_files_nav_ships_unbound` (near line 1128) in `src/keybinds.rs`:

```rust
    #[test]
    fn toggle_ai_sidebar_ships_unbound_and_is_listed() {
        assert!(KeybindAction::all().contains(&KeybindAction::ToggleAiSidebar));
        assert!(!KeybindAction::ToggleAiSidebar.is_stub());
        assert_eq!(KeybindAction::ToggleAiSidebar.label(), "Toggle AI Sidebar");
    }
```

Run: `cargo test --lib keybinds` — expected: all pass, including the new one. If another test counts actions or checks that every conf key is present in `default_settings.conf`, it now passes because of the line added above.

- [ ] **Step 3: Create the sidebar view**

Create `src/ai/sidebar.rs`. Reference patterns: `src/find_bar.rs:20-110` and `:285-300` (a view that claims focus and reads keys), `src/file_explorer.rs:18-30` and `:1876-1898` (resize payload and handle), `src/timer.rs:519-540` (panel root that stops click propagation).

```rust
//! The AI chat panel on the right edge of the window.

use gpui::prelude::*;
use gpui::*;

use crate::ai::input::{apply_key, PromptInput};
use crate::ai::markdown::{self, Block, Span};
use crate::ai::session::{ChatItem, ToolStatus};
use crate::ai::AiStore;
use crate::theme::{radius, space, Palette};

/// Drag payload for the handle on the sidebar's left edge. Renders nothing:
/// the resize is felt through the panel's width changing, exactly like
/// `file_explorer::SidebarResizePayload`.
#[derive(Clone)]
pub struct AiResizePayload;

impl Render for AiResizePayload {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

pub struct AiSidebar {
    store: Entity<AiStore>,
    focus_handle: FocusHandle,
    input: PromptInput,
    scroll: ScrollHandle,
}

impl AiSidebar {
    pub fn new(store: Entity<AiStore>, cx: &mut Context<Self>) -> Self {
        // Streamed text changes the store, not this view; without this the
        // panel would only repaint on the next unrelated event.
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        AiSidebar {
            store,
            focus_handle: cx.focus_handle(),
            input: PromptInput::default(),
            scroll: ScrollHandle::new(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).streaming {
            return;
        }
        let text = self.input.take();
        self.store.update(cx, |store, cx| store.send(text, cx));
        self.scroll.scroll_to_bottom();
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        match ks.key.as_str() {
            // Enter sends; Shift+Enter is a line break.
            "enter" if !ks.modifiers.shift => self.submit(cx),
            "enter" => self.input.insert("\n"),
            "escape" => {
                self.store.update(cx, |store, cx| store.stop(cx));
            }
            _ => {
                if !apply_key(&mut self.input.text, ks, true) {
                    return; // not text: let the keymap have it
                }
                self.input.popup_index = 0;
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Without this, Ctrl+V while the prompt has focus would run the app's
    /// global paste action and paste into the document instead.
    fn paste(&mut self, _: &crate::keybinds::PasteAction, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.input.insert(&text);
            cx.notify();
        }
    }

    fn button(id: impl Into<ElementId>, label: &'static str, p: Palette) -> Stateful<Div> {
        div()
            .id(id)
            .px(px(space::SM))
            .py(px(space::XS))
            .rounded(px(radius::MD))
            .text_xs()
            .text_color(rgb(p.text))
            .bg(rgb(p.chrome_elevated))
            .border_1()
            .border_color(rgb(p.border))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(p.chrome_hover)))
            .child(label)
    }

    fn spans(spans: &[Span], p: Palette) -> StyledText {
        let mut text = String::new();
        let mut highlights = Vec::new();
        for span in spans {
            let start = text.len();
            text.push_str(&span.text);
            if span.bold || span.italic || span.code {
                highlights.push((
                    start..text.len(),
                    HighlightStyle {
                        font_weight: span.bold.then_some(FontWeight::BOLD),
                        font_style: span.italic.then_some(FontStyle::Italic),
                        background_color: span.code.then(|| rgb(p.chrome_active).into()),
                        ..Default::default()
                    },
                ));
            }
        }
        StyledText::new(text).with_highlights(highlights)
    }

    fn block(block: &Block, p: Palette) -> AnyElement {
        match block {
            Block::Paragraph(spans) => div().child(Self::spans(spans, p)).into_any_element(),
            Block::Heading(_, spans) => div()
                .font_weight(FontWeight::BOLD)
                .child(Self::spans(spans, p))
                .into_any_element(),
            Block::Bullet(spans) => div()
                .flex()
                .flex_row()
                .gap(px(space::XS))
                .child(div().flex_none().child("•"))
                .child(div().flex_1().min_w_0().child(Self::spans(spans, p)))
                .into_any_element(),
            Block::Code(code) => div()
                .p(px(space::SM))
                .rounded(px(radius::MD))
                .bg(rgb(p.editor_bg))
                .text_xs()
                .child(code.clone())
                .into_any_element(),
        }
    }

    fn item(item: &ChatItem, p: Palette) -> AnyElement {
        match item {
            ChatItem::User { text } => div()
                .p(px(space::SM))
                .rounded(px(radius::MD))
                .bg(rgb(p.accent_wash))
                .text_color(rgb(p.text))
                .child(text.clone())
                .into_any_element(),
            // ponytail: the whole reply is re-parsed on every frame while it
            // streams. Cache per item if long replies ever feel slow.
            ChatItem::Assistant { text } => div()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .text_color(rgb(p.text))
                .children(markdown::parse(text).iter().map(|b| Self::block(b, p)))
                .into_any_element(),
            ChatItem::Tool { name, summary, status, .. } => {
                let mark = match status {
                    ToolStatus::Running => "…",
                    ToolStatus::Done => "✓",
                    ToolStatus::Failed => "✗",
                };
                div()
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(format!("{mark} {name} {summary}"))
                    .into_any_element()
            }
            ChatItem::Error { text } => div()
                .p(px(space::SM))
                .rounded(px(radius::MD))
                .border_1()
                .border_color(rgb(p.accent_alt))
                .text_color(rgb(p.text))
                .child(text.clone())
                .into_any_element(),
        }
    }
}

impl Render for AiSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.store.read(cx).app_palette(cx);
        let store = self.store.read(cx);
        let width = store.settings.sidebar_width;
        let streaming = store.streaming;
        let items: Vec<AnyElement> = store.conversation.items.iter().map(|i| Self::item(i, p)).collect();
        let empty = items.is_empty();
        let focused = self.focus_handle.is_focused(window);
        let shown = if self.input.text.is_empty() && !focused {
            "Ask about your documents…".to_string()
        } else if focused {
            format!("{}▏", self.input.text)
        } else {
            self.input.text.clone()
        };

        div()
            .id("ai-sidebar")
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .h_full()
            .w(px(width))
            .bg(rgb(p.sidebar))
            .border_l_1()
            .border_color(rgb(p.border))
            .text_sm()
            // Same trap as the timer panel: without this every click also
            // reaches MainWindow's window-spanning handlers.
            .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
            // ── Header ───────────────────────────────────────────────────
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .p(px(space::SM))
                    .border_b_1()
                    .border_color(rgb(p.border_subtle))
                    .child(div().font_weight(FontWeight::BOLD).text_color(rgb(p.text)).child("AI"))
                    .child(Self::button("ai-new-chat", "New", p).on_click(cx.listener(
                        |this, _ev, _window, cx| {
                            this.store.update(cx, |store, cx| store.new_conversation(cx));
                        },
                    ))),
            )
            // ── Messages ─────────────────────────────────────────────────
            .child(
                div()
                    .id("ai-messages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .gap(px(space::SM))
                    .p(px(space::SM))
                    .when(empty, |d| {
                        d.child(
                            div()
                                .text_color(rgb(p.text_muted))
                                .child("Ask a question, or type @ to mention a document and / for a skill."),
                        )
                    })
                    .children(items)
                    .when(streaming, |d| {
                        d.child(div().text_xs().text_color(rgb(p.text_muted)).child("Responding…"))
                    }),
            )
            // ── Prompt ───────────────────────────────────────────────────
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(space::XS))
                    .p(px(space::SM))
                    .border_t_1()
                    .border_color(rgb(p.border_subtle))
                    .child(
                        div()
                            .id("ai-input")
                            .track_focus(&self.focus_handle)
                            .on_key_down(cx.listener(Self::handle_key_down))
                            .on_action(cx.listener(Self::paste))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.focus_handle.clone().focus(window, cx);
                                cx.notify();
                            }))
                            .min_h(px(56.0))
                            .max_h(px(160.0))
                            .overflow_y_scroll()
                            .p(px(space::SM))
                            .rounded(px(radius::MD))
                            .bg(rgb(p.editor_bg))
                            .border_1()
                            .border_color(rgb(if focused { p.accent } else { p.border }))
                            .text_color(rgb(if self.input.text.is_empty() { p.text_muted } else { p.text }))
                            .child(shown),
                    )
                    .child(
                        div().flex().flex_row().justify_end().child(if streaming {
                            Self::button("ai-stop", "Stop", p).on_click(cx.listener(|this, _ev, _window, cx| {
                                this.store.update(cx, |store, cx| store.stop(cx));
                            }))
                        } else {
                            Self::button("ai-send", "Send", p)
                                .on_click(cx.listener(|this, _ev, _window, cx| this.submit(cx)))
                        }),
                    ),
            )
            // ── Resize handle (left edge) ────────────────────────────────
            .child(
                div()
                    .id("ai-resize-handle")
                    .absolute()
                    .top(px(0.0))
                    .left(px(-2.0))
                    .h_full()
                    .w(px(4.0))
                    .cursor_col_resize()
                    .occlude()
                    .on_drag(AiResizePayload, |payload: &AiResizePayload, _offset, _window, cx| {
                        cx.new(|_| payload.clone())
                    }),
            )
    }
}
```

The view needs the theme palette, which lives on `AppState`. Add this method to `impl AiStore` in `src/ai/mod.rs`:

```rust
    pub fn app_palette(&self, cx: &App) -> crate::theme::Palette {
        self.app.read(cx).current_palette()
    }
```

Things most likely to need adjusting to compile, and where to look:
- `item.text()` on a clipboard item: copy the form used at `src/main_window.rs:781-790`.
- `ScrollHandle::scroll_to_bottom`: if this GPUI revision lacks it, delete that line; the list still scrolls by hand.
- `StyledText::with_highlights`: its signature is in the GPUI checkout under `~/.cargo/git/checkouts/zed-*/*/crates/gpui/src/elements/text.rs` — it takes an iterator of `(Range<usize>, HighlightStyle)`.
- `.on_click` needs an element with an `.id(...)`, which `button` and `ai-input` have.

- [ ] **Step 4: Add `install`**

In `src/ai/mod.rs` add `pub mod sidebar;` and:

```rust
/// Creates the store and sidebar and registers the toggle action. Called
/// once from `MainWindow::new`.
///
/// Takes `&mut App`, not a `Context<MainWindow>`, for the reason given on
/// `MainWindow::register_actions`' doc comment (main_window.rs ~line 289):
/// `Context<T>::on_action` is a different, window-scoped method.
pub fn install(app: Entity<AppState>, cx: &mut App) -> (Entity<AiStore>, Entity<sidebar::AiSidebar>) {
    let store = cx.new(|cx| AiStore::new(app, cx));
    let sidebar = cx.new(|cx| sidebar::AiSidebar::new(store.clone(), cx));
    cx.set_global(AiGlobal { store: store.clone() });
    let toggled = store.clone();
    cx.on_action(move |_: &crate::keybinds::ToggleAiSidebarAction, cx| {
        toggled.update(cx, |store, cx| {
            store.toggle_visible();
            cx.notify();
        });
    });
    (store, sidebar)
}
```

- [ ] **Step 5: Wire into `MainWindow`**

All in `src/main_window.rs`:

1. Struct fields (after `timer: Entity<Timer>,` near line 93):

```rust
    ai_store: Entity<crate::ai::AiStore>,
    ai_sidebar: Entity<crate::ai::sidebar::AiSidebar>,
```

2. In `MainWindow::new`, after `let timer = cx.new(...)` (near line 145):

```rust
        let (ai_store, ai_sidebar) = crate::ai::install(state.clone(), cx);
        // The AI store changes on its own clock (streamed text, settings);
        // the window has to repaint for the toolbar button and panel to follow.
        cx.observe(&ai_store, |_, _, cx| cx.notify()).detach();
```

   and add `ai_store,` and `ai_sidebar,` to the `MainWindow { ... }` literal (near line 285).

3. In `render`, next to the other `let ... = self.state.read(cx)...` lines (near line 1125):

```rust
        let ai_visible = {
            let ai = self.ai_store.read(cx);
            ai.settings.enabled && ai.visible
        };
        let ai_resize_store = self.ai_store.clone();
        let ai_split_store = self.ai_store.clone();
```

4. The split-divider drag (near line 1204) measures the editor area as `window_width - left`. With the AI sidebar open that area is narrower. Replace the line `let width = (window_width - left).max(1.0);` with:

```rust
                    let ai = ai_split_store.read(cx);
                    let right = if ai.settings.enabled && ai.visible {
                        ai.settings.sidebar_width
                    } else {
                        0.0
                    };
                    let width = (window_width - left - right).max(1.0);
```

5. Directly after the existing `.on_drag_move(move |e: &DragMoveEvent<SidebarResizePayload>, ...)` block (ends near line 1224), add:

```rust
            // AI sidebar resize. Its handle is on the panel's *left* edge,
            // so the width is measured from the window's right side.
            .on_drag_move(
                move |e: &DragMoveEvent<crate::ai::sidebar::AiResizePayload>, _window, cx| {
                    let new_width = window_width - e.event.position.x.as_f32();
                    ai_resize_store.update(cx, |store, cx| {
                        store.settings.sidebar_width = crate::ai::settings::clamp_sidebar_width(new_width);
                        cx.notify();
                    });
                },
            )
```

   The new width is written to `ai.json` the next time any AI setting is saved or the sidebar is toggled (step 6), not on every mouse move.

6. In the main content row, after the editor-area child (the `div().relative().flex().flex_row().flex_1()...` block that ends near line 1380 with `),` just before `// ── Settings modal overlay`), add as the row's last child:

```rust
                    .when(!read_mode && ai_visible, |d| d.child(self.ai_sidebar.clone())),
```

   Make sure it is a child of the *row* `div` (the one with `.flex_row().flex_1().min_h_0()` near line 1270), not of the editor area.

7. Persist the width when the sidebar is toggled. In `src/ai/mod.rs`, change `toggle_visible` to save:

```rust
    pub fn toggle_visible(&mut self) {
        if self.settings.enabled {
            self.visible = !self.visible;
            let _ = self.settings.save_to(&self.settings_path);
        }
    }
```

- [ ] **Step 6: Add the toolbar button**

In `src/app_toolbar.rs`, in `render`, next to `let sidebar_visible = ...` (line 39):

```rust
        let ai_enabled = crate::ai::store(cx).is_some_and(|s| s.read(cx).settings.enabled);
```

Directly after the sidebar toggle's `.child( div().id("toolbar-sidebar-toggle") ... )` block, add:

```rust
            // ── AI sidebar toggle ─────────────────────────────────────────────
            // Absent entirely while the AI integration is switched off.
            .when(ai_enabled, |d| {
                d.child(
                    div()
                        .id("toolbar-ai-toggle")
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(24.0))
                        .px(px(10.0))
                        .rounded(px(radius::MD))
                        .text_xs()
                        .text_color(rgb(p.text))
                        .cursor_pointer()
                        .bg(rgb(p.accent_muted))
                        .border_1()
                        .border_color(rgb(p.accent))
                        .hover(move |s| s.bg(rgb(p.accent_strong)))
                        .on_click(cx.listener(|_this, _ev, window, cx| {
                            window.dispatch_action(Box::new(crate::keybinds::ToggleAiSidebarAction), cx);
                        }))
                        .child("AI"),
                )
            })
```

If `.when` is not in scope in this file, add `use gpui::prelude::*;` as `src/find_bar.rs:1` does.

- [ ] **Step 7: Build and run the automated checks**

Run: `cargo build` — expected: success.
Run: `cargo test --lib` — expected: all pass.
Run: `cargo clippy --all-targets -- -D warnings` — expected: clean.

- [ ] **Step 8: Manual check**

The settings pane does not exist yet, so enable the feature by hand:

```bash
mkdir -p ~/.vimbatim && echo '{"enabled":true}' > ~/.vimbatim/ai.json
./run.sh   # or: cargo run
```

(On Windows the file is `%APPDATA%\vimbatim\ai.json`.) Confirm each of these, and report any that fail:

1. An "AI" button is in the toolbar. Clicking it opens a panel on the right; clicking again closes it.
2. With the left sidebar also open, both panels show and the editor sits between them.
3. Dragging the panel's left edge resizes it, and it stops at a minimum and maximum width.
4. With split view open, dragging the split divider tracks the cursor correctly while the AI panel is open.
5. Click the prompt box, type `Say hello in five words.`, press Enter. A reply streams in.
6. Typed characters do not appear in the document while the prompt box has focus. Ctrl+V pastes into the prompt box, not the document.
7. Shift+Enter adds a line break. A reply containing `**bold**` or a bullet list renders formatted.
8. Send a long request and press Stop: the reply stops and the box is usable again.
9. Edit `ai.json` to `{"enabled":true,"cli_path":"/nonexistent"}`, restart, send a prompt: an error row appears and the box stays usable.
10. Edit `ai.json` to `{"enabled":false}`, restart: no AI button, and the Toggle AI Sidebar command in the command palette does nothing.
11. Entering read mode hides the panel.

- [ ] **Step 9: Stage**

```bash
git add icons/ai.svg src/icons.rs src/keybinds.rs default_settings.conf src/main_window.rs src/app_toolbar.rs src/ai/mod.rs src/ai/sidebar.rs
```

---

### Task 9: Document bridge

**Files:**
- Create: `src/state/ai_bridge.rs`
- Modify: `src/state.rs` (the `mod` list at lines 1618–1624)

**Interfaces:**
- Consumes: private `AppState` fields (`workspace`, `preferences`), `AppState::{tab_index, insert_str, delete_selection, apply_card_style, apply_cite_style, apply_emphasis_style, apply_formatting_to_selection, undo}`, `DocumentBuffer::{paragraphs, edit_structure, plain_text_index}`, `super::vim_motion::clamp_to_char_boundary`.
- Produces (all `pub(crate)`, on `AppState` unless noted):
  - `state::ai_bridge::AiTabInfo { id: TabId, title: String, path: Option<PathBuf>, modified: bool }`
  - `state::ai_bridge::AiStyle::{Pocket, Hat, Block, Tag, Cite, Emphasis, Underline, Highlight}` with `AiStyle::parse(name: &str) -> Option<AiStyle>`
  - `state::ai_bridge::AiSelection { title: String, text: String, first_paragraph: usize, last_paragraph: usize }`
  - `ai_tabs(&self) -> Vec<AiTabInfo>`
  - `ai_paragraphs(&self, id: TabId) -> Option<&[Paragraph]>`
  - `ai_content_version(&self, id: TabId) -> Option<u64>`
  - `ai_tab_for_path(&self, path: &Path) -> Option<TabId>`
  - `ai_active_context(&self) -> Option<AiSelection>`
  - `ai_insert_paragraphs(&mut self, id: TabId, after: usize, texts: &[String]) -> Result<(), String>`
  - `ai_replace_text(&mut self, id: TabId, paragraph: usize, old: &str, new: &str) -> Result<(), String>`
  - `ai_delete_paragraphs(&mut self, id: TabId, first: usize, last: usize) -> Result<(), String>`
  - `ai_apply_style(&mut self, id: TabId, paragraph: usize, style: AiStyle, text: Option<&str>) -> Result<(), String>`
  - test-only: `AppState::ai_test_state(lines: &[&str]) -> AppState`, `ai_test_set_workdir(&mut self, dir: PathBuf)`, `ai_test_set_path(&mut self, id: TabId, path: PathBuf)`

Paragraph numbers are 1-based everywhere in this interface.

- [ ] **Step 1: Read the code this builds on**

Read these before writing anything: `src/document.rs:16-70` (`DocumentBuffer`), `src/state.rs:248-300` (`Tab`), `src/state/editing.rs:343-400` (`push_undo_snapshot`), `:789-830` (`apply_formatting_to_selection`), `:1893-1955` (`apply_card_style`), `:2211-2260` (`apply_cite_style`, `undo`), `:2353-2395` (`insert_str`).

The existing editing operations all act on the *active tab's cursor and selection*. The bridge points them at a given tab and range, runs them, then puts everything back, and replaces whatever undo entries they pushed with a single one.

- [ ] **Step 2: Write the failing tests**

Create `src/state/ai_bridge.rs` containing:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn text(state: &AppState) -> String {
        state.workspace.tabs[0].document.content()
    }

    fn id(state: &AppState) -> TabId {
        state.workspace.tabs[0].id
    }

    #[test]
    fn insert_after_a_paragraph_at_the_top_and_at_the_end() {
        let mut s = AppState::ai_test_state(&["one", "two"]);
        let tab = id(&s);
        s.ai_insert_paragraphs(tab, 1, &["A".into(), "B".into()]).unwrap();
        assert_eq!(text(&s), "one\nA\nB\ntwo");
        s.ai_insert_paragraphs(tab, 0, &["top".into()]).unwrap();
        assert_eq!(text(&s), "top\none\nA\nB\ntwo");
        s.ai_insert_paragraphs(tab, 5, &["end".into()]).unwrap();
        assert_eq!(text(&s), "top\none\nA\nB\ntwo\nend");
    }

    #[test]
    fn inserted_text_with_line_breaks_becomes_separate_paragraphs() {
        let mut s = AppState::ai_test_state(&["one"]);
        let tab = id(&s);
        s.ai_insert_paragraphs(tab, 1, &["a\nb".into()]).unwrap();
        assert_eq!(s.ai_paragraphs(tab).unwrap().len(), 3);
    }

    #[test]
    fn insert_rejects_bad_positions_and_empty_input() {
        let mut s = AppState::ai_test_state(&["one"]);
        let tab = id(&s);
        assert!(s.ai_insert_paragraphs(tab, 2, &["x".into()]).is_err());
        assert!(s.ai_insert_paragraphs(tab, 0, &[]).is_err());
        assert_eq!(text(&s), "one");
    }

    #[test]
    fn replace_text_handles_non_ascii_and_touches_only_its_paragraph() {
        let mut s = AppState::ai_test_state(&["café — naïve", "café — naïve"]);
        let tab = id(&s);
        s.ai_replace_text(tab, 2, "naïve", "sûr").unwrap();
        assert_eq!(text(&s), "café — naïve\ncafé — sûr");
        s.ai_replace_text(tab, 1, "café — ", "").unwrap();
        assert_eq!(text(&s), "naïve\ncafé — sûr");
    }

    #[test]
    fn replace_text_refuses_missing_ambiguous_empty_and_multiline() {
        let mut s = AppState::ai_test_state(&["the cat and the dog"]);
        let tab = id(&s);
        assert!(s.ai_replace_text(tab, 1, "bird", "x").unwrap_err().contains("not found"));
        assert!(s.ai_replace_text(tab, 1, "the", "x").unwrap_err().contains("more than once"));
        assert!(s.ai_replace_text(tab, 1, "", "x").is_err());
        assert!(s.ai_replace_text(tab, 1, "cat", "a\nb").is_err());
        assert!(s.ai_replace_text(tab, 9, "cat", "x").is_err());
        assert_eq!(text(&s), "the cat and the dog");
    }

    #[test]
    fn delete_a_range_and_delete_everything() {
        let mut s = AppState::ai_test_state(&["a", "b", "c", "d"]);
        let tab = id(&s);
        s.ai_delete_paragraphs(tab, 2, 3).unwrap();
        assert_eq!(text(&s), "a\nd");
        s.ai_delete_paragraphs(tab, 1, 2).unwrap();
        assert_eq!(text(&s), "");
        let paragraphs = s.ai_paragraphs(tab).unwrap();
        assert_eq!(paragraphs.len(), 1, "a document always keeps one paragraph");
        assert_eq!(paragraphs[0].runs.len(), 1, "and that paragraph keeps one run");
    }

    #[test]
    fn delete_rejects_bad_ranges() {
        let mut s = AppState::ai_test_state(&["a", "b"]);
        let tab = id(&s);
        for (first, last) in [(0, 1), (2, 1), (1, 3), (3, 3)] {
            assert!(s.ai_delete_paragraphs(tab, first, last).is_err(), "{first}..{last}");
        }
        assert_eq!(text(&s), "a\nb");
    }

    #[test]
    fn tag_style_marks_the_paragraph_as_a_level_four_heading() {
        let mut s = AppState::ai_test_state(&["body", "Warming causes extinction", "body"]);
        let tab = id(&s);
        s.ai_apply_style(tab, 2, AiStyle::Tag, None).unwrap();
        let paragraphs = s.ai_paragraphs(tab).unwrap();
        assert_eq!(paragraphs[1].heading, 4);
        assert!(paragraphs[1].runs.iter().all(|r| r.style == Some(crate::document::CardStyle::Tag)));
        assert_eq!(paragraphs[0].heading, 0);
        assert_eq!(paragraphs[2].heading, 0);
        assert_eq!(text(&s), "body\nWarming causes extinction\nbody");
    }

    #[test]
    fn underline_applies_to_exactly_the_matched_text() {
        let mut s = AppState::ai_test_state(&["the évidence shows warming"]);
        let tab = id(&s);
        s.ai_apply_style(tab, 1, AiStyle::Underline, Some("évidence shows")).unwrap();
        let underlined: String = s.ai_paragraphs(tab).unwrap()[0]
            .runs
            .iter()
            .filter(|r| r.underline)
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(underlined, "évidence shows");
        assert_eq!(text(&s), "the évidence shows warming");
    }

    #[test]
    fn a_run_style_without_text_covers_the_whole_paragraph() {
        let mut s = AppState::ai_test_state(&["Smith 24", "body"]);
        let tab = id(&s);
        s.ai_apply_style(tab, 1, AiStyle::Cite, None).unwrap();
        let paragraphs = s.ai_paragraphs(tab).unwrap();
        assert!(paragraphs[0].runs.iter().all(|r| r.bold));
        assert!(paragraphs[1].runs.iter().all(|r| !r.bold));
    }

    #[test]
    fn run_styles_refuse_missing_text_and_empty_paragraphs() {
        let mut s = AppState::ai_test_state(&["some text", ""]);
        let tab = id(&s);
        assert!(s.ai_apply_style(tab, 1, AiStyle::Highlight, Some("absent")).is_err());
        assert!(s.ai_apply_style(tab, 2, AiStyle::Underline, None).is_err());
    }

    #[test]
    fn every_edit_is_exactly_one_undo_step_that_restores_the_document() {
        let mut s = AppState::ai_test_state(&["Heading line", "body text here"]);
        let tab = id(&s);
        let original = s.ai_paragraphs(tab).unwrap().to_vec();

        // Pocket runs many formatting operations internally.
        s.ai_apply_style(tab, 1, AiStyle::Pocket, None).unwrap();
        assert_eq!(s.workspace.tabs[0].document.undo_stack.len(), 1);
        s.undo();
        assert_eq!(s.ai_paragraphs(tab).unwrap(), original.as_slice());

        s.ai_replace_text(tab, 2, "text", "words").unwrap();
        s.ai_insert_paragraphs(tab, 2, &["new".into()]).unwrap();
        assert_eq!(s.workspace.tabs[0].document.undo_stack.len(), 2, "one per edit, none coalesced");
        s.undo();
        assert_eq!(text(&s), "Heading line\nbody words here");
        s.undo();
        assert_eq!(text(&s), "Heading line\nbody text here");
    }

    #[test]
    fn edits_mark_the_tab_modified_and_bump_its_version() {
        let mut s = AppState::ai_test_state(&["one"]);
        let tab = id(&s);
        let before = s.ai_content_version(tab).unwrap();
        assert!(!s.workspace.tabs[0].document.is_modified);
        s.ai_insert_paragraphs(tab, 1, &["two".into()]).unwrap();
        assert!(s.workspace.tabs[0].document.is_modified);
        assert!(s.ai_content_version(tab).unwrap() > before);
    }

    #[test]
    fn editing_a_background_tab_leaves_the_active_tab_and_cursor_alone() {
        let mut s = AppState::ai_test_state(&["first tab text"]);
        let background = id(&s);
        s.new_tab();
        let active = s.workspace.active_tab;
        assert_ne!(active, 0, "new_tab should have made the new tab active");
        s.ai_replace_text(background, 1, "first", "1st").unwrap();
        assert_eq!(s.workspace.active_tab, active);
        assert_eq!(text(&s), "1st tab text");
        assert_eq!(s.workspace.tabs[0].selection, None);
    }

    #[test]
    fn a_closed_tab_id_is_an_error_not_a_panic() {
        let mut s = AppState::ai_test_state(&["one"]);
        let gone = TabId(9999);
        assert!(s.ai_insert_paragraphs(gone, 0, &["x".into()]).is_err());
        assert!(s.ai_paragraphs(gone).is_none());
    }

    #[test]
    fn the_cursor_stays_on_a_char_boundary_after_text_before_it_shrinks() {
        let mut s = AppState::ai_test_state(&["ééééé"]);
        let tab = id(&s);
        s.workspace.tabs[0].cursor = "ééééé".len();
        s.ai_replace_text(tab, 1, "ééééé", "é").unwrap();
        let t = &s.workspace.tabs[0];
        assert!(t.document.content().is_char_boundary(t.cursor));
        assert!(t.cursor <= t.document.content().len());
    }

    #[test]
    fn active_context_reports_the_selection_with_paragraph_numbers() {
        let mut s = AppState::ai_test_state(&["one", "two", "three"]);
        assert_eq!(s.ai_active_context().unwrap().text, "");
        // Select from inside "two" to inside "three".
        s.workspace.tabs[0].selection = Some((5, 10));
        let ctx = s.ai_active_context().unwrap();
        assert_eq!(ctx.text, "wo\nth");
        assert_eq!((ctx.first_paragraph, ctx.last_paragraph), (2, 3));
    }

    #[test]
    fn style_names_parse_case_insensitively() {
        assert_eq!(AiStyle::parse("Tag"), Some(AiStyle::Tag));
        assert_eq!(AiStyle::parse("HIGHLIGHT"), Some(AiStyle::Highlight));
        assert_eq!(AiStyle::parse("bold"), None);
    }
}
```

- [ ] **Step 3: Run the tests to verify they fail**

Add `mod ai_bridge;` to the `mod` list in `src/state.rs` (first, above `mod editing;`). Because other modules need the types, also add directly under that list: `pub(crate) use ai_bridge::{AiSelection, AiStyle, AiTabInfo};`

Run: `cargo test --lib state::ai_bridge`
Expected: compile errors — `ai_test_state`, `ai_insert_paragraphs` and the rest not found.

- [ ] **Step 4: Implement**

Above `tests` in `src/state/ai_bridge.rs`:

```rust
//! Document operations for the AI integration's tools (`src/ai/tools/`).
//!
//! Lives in `state/` rather than `ai/` because it needs `AppState`'s private
//! tab list. Everything here addresses a document by tab id and 1-based
//! paragraph number, never by the user's cursor: the agent may be editing a
//! tab the user is not even looking at.

use super::vim_motion::clamp_to_char_boundary;
use super::*;
use crate::document::{Paragraph, Run};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AiTabInfo {
    pub id: TabId,
    pub title: String,
    pub path: Option<PathBuf>,
    pub modified: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiStyle {
    Pocket,
    Hat,
    Block,
    Tag,
    Cite,
    Emphasis,
    Underline,
    Highlight,
}

impl AiStyle {
    pub(crate) fn parse(name: &str) -> Option<AiStyle> {
        Some(match name.to_ascii_lowercase().as_str() {
            "pocket" => AiStyle::Pocket,
            "hat" => AiStyle::Hat,
            "block" => AiStyle::Block,
            "tag" => AiStyle::Tag,
            "cite" => AiStyle::Cite,
            "emphasis" => AiStyle::Emphasis,
            "underline" => AiStyle::Underline,
            "highlight" => AiStyle::Highlight,
            _ => return None,
        })
    }

    /// The four that restyle a whole line and make it a heading.
    fn card_kind(self) -> Option<CardStyleKind> {
        match self {
            AiStyle::Pocket => Some(CardStyleKind::Pocket),
            AiStyle::Hat => Some(CardStyleKind::Hat),
            AiStyle::Block => Some(CardStyleKind::Block),
            AiStyle::Tag => Some(CardStyleKind::Tag),
            _ => None,
        }
    }
}

/// The active document and what is selected in it. `text` is empty when
/// there is no selection; the paragraph numbers then give the cursor's line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AiSelection {
    pub title: String,
    pub text: String,
    pub first_paragraph: usize,
    pub last_paragraph: usize,
}

fn plain_paragraph(text: &str) -> Paragraph {
    Paragraph {
        runs: vec![Run { text: text.to_string(), ..Run::default() }],
        ..Paragraph::default()
    }
}

/// The byte offset of the one place `needle` occurs in `haystack`.
fn unique_match(haystack: &str, needle: &str) -> Result<usize, String> {
    if needle.is_empty() {
        return Err("The text to find must not be empty.".into());
    }
    let mut matches = haystack.match_indices(needle);
    let Some((offset, _)) = matches.next() else {
        return Err(format!("Text not found in that paragraph: {needle:?}. Read the document again."));
    };
    if matches.next().is_some() {
        return Err(format!(
            "{needle:?} appears more than once in that paragraph; include more surrounding text."
        ));
    }
    Ok(offset)
}

impl AppState {
    pub(crate) fn ai_tabs(&self) -> Vec<AiTabInfo> {
        self.workspace
            .tabs
            .iter()
            .map(|tab| AiTabInfo {
                id: tab.id,
                title: tab.title.clone(),
                path: tab.file_path.clone(),
                modified: tab.document.is_modified,
            })
            .collect()
    }

    pub(crate) fn ai_paragraphs(&self, id: TabId) -> Option<&[Paragraph]> {
        let idx = self.tab_index(id)?;
        Some(self.workspace.tabs[idx].document.paragraphs())
    }

    pub(crate) fn ai_content_version(&self, id: TabId) -> Option<u64> {
        let idx = self.tab_index(id)?;
        Some(self.workspace.tabs[idx].document.content_version)
    }

    pub(crate) fn ai_tab_for_path(&self, path: &Path) -> Option<TabId> {
        self.workspace
            .tabs
            .iter()
            .find(|tab| tab.file_path.as_deref() == Some(path))
            .map(|tab| tab.id)
    }

    pub(crate) fn ai_active_context(&self) -> Option<AiSelection> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let content = tab.document.content();
        let (start, end) = match tab.selection {
            Some((a, b)) if a != b => (a.min(b), a.max(b)),
            _ => (tab.cursor, tab.cursor),
        };
        let start = clamp_to_char_boundary(&content, start.min(content.len()));
        let end = clamp_to_char_boundary(&content, end.min(content.len()));
        let paragraph_at = |offset: usize| content[..offset].matches('\n').count() + 1;
        Some(AiSelection {
            title: tab.title.clone(),
            text: content[start..end].to_string(),
            first_paragraph: paragraph_at(start),
            last_paragraph: paragraph_at(end),
        })
    }

    /// Byte range of a 1-based paragraph within the tab's plain text,
    /// excluding its line break.
    fn ai_paragraph_span(&self, idx: usize, paragraph: usize) -> Result<(usize, usize), String> {
        let document = &self.workspace.tabs[idx].document;
        let count = document.paragraphs().len();
        if paragraph == 0 || paragraph > count {
            return Err(format!(
                "Paragraph {paragraph} does not exist; the document has {count} paragraphs."
            ));
        }
        let index = document.plain_text_index();
        let start = index.paragraph_starts[paragraph - 1];
        // `paragraph_starts` has one extra entry holding the text length.
        let end = if paragraph < count {
            index.paragraph_starts[paragraph] - 1
        } else {
            index.paragraph_starts[paragraph]
        };
        Ok((start, end))
    }

    /// Runs `edit` against one tab as if the user had placed the cursor and
    /// selection given, then restores the active tab and collapses whatever
    /// undo entries the edit pushed into exactly one.
    ///
    /// The tab's undo stack is swapped out for the duration rather than
    /// truncated afterwards: the existing operations coalesce and cap the
    /// stack as they push, so its length before and after is not a reliable
    /// measure of what they added.
    fn ai_edit(
        &mut self,
        id: TabId,
        cursor: usize,
        selection: Option<(usize, usize)>,
        edit: impl FnOnce(&mut AppState),
    ) -> Result<(), String> {
        let idx = self.tab_index(id).ok_or("That document is no longer open.")?;
        let previous_active = self.workspace.active_tab;
        let tab = &mut self.workspace.tabs[idx];
        let before = tab.document.paragraphs().to_vec();
        let saved_undo = std::mem::take(&mut tab.document.undo_stack);
        let saved_cursor = tab.cursor;
        tab.similar_ranges.clear();
        tab.cursor = cursor;
        tab.selection = selection;
        self.workspace.active_tab = idx;

        edit(self);

        // No bridge edit opens or closes a tab, so `idx` is still this tab.
        self.workspace.active_tab = previous_active;
        let tab = &mut self.workspace.tabs[idx];
        // ponytail: can leave the stack one entry over its size-aware cap;
        // the next ordinary edit's `push_undo_snapshot` trims it.
        tab.document.undo_stack = saved_undo;
        tab.document.undo_stack.push(before);
        tab.document.redo_stack.clear();
        // Stops the user's next keystroke coalescing into the agent's edit.
        tab.document.last_edit_at = None;
        tab.document.content_version += 1;
        tab.document.is_modified = true;
        tab.selection = None;
        let content = tab.document.content();
        tab.cursor = clamp_to_char_boundary(&content, saved_cursor.min(content.len()));
        Ok(())
    }

    pub(crate) fn ai_insert_paragraphs(
        &mut self,
        id: TabId,
        after: usize,
        texts: &[String],
    ) -> Result<(), String> {
        let idx = self.tab_index(id).ok_or("That document is no longer open.")?;
        let count = self.workspace.tabs[idx].document.paragraphs().len();
        if after > count {
            return Err(format!(
                "Cannot insert after paragraph {after}; the document has {count} paragraphs."
            ));
        }
        let new: Vec<Paragraph> = texts.iter().flat_map(|t| t.split('\n')).map(plain_paragraph).collect();
        if new.is_empty() {
            return Err("No text to insert.".into());
        }
        // Spliced in directly rather than typed through `insert_str`, whose
        // Enter-key semantics restyle the line being split.
        self.ai_edit(id, 0, None, |state| {
            let active = state.workspace.active_tab;
            state.workspace.tabs[active]
                .document
                .edit_structure(|paragraphs| {
                    paragraphs.splice(after..after, new);
                });
        })
    }

    pub(crate) fn ai_delete_paragraphs(&mut self, id: TabId, first: usize, last: usize) -> Result<(), String> {
        let idx = self.tab_index(id).ok_or("That document is no longer open.")?;
        let count = self.workspace.tabs[idx].document.paragraphs().len();
        if first == 0 || first > last || last > count {
            return Err(format!(
                "Invalid paragraph range {first}-{last}; the document has {count} paragraphs."
            ));
        }
        self.ai_edit(id, 0, None, |state| {
            let active = state.workspace.active_tab;
            state.workspace.tabs[active]
                .document
                .edit_structure(|paragraphs| {
                    paragraphs.drain(first - 1..last);
                    // The editor relies on a document never being empty.
                    if paragraphs.is_empty() {
                        paragraphs.push(plain_paragraph(""));
                    }
                });
        })
    }

    pub(crate) fn ai_replace_text(
        &mut self,
        id: TabId,
        paragraph: usize,
        old: &str,
        new: &str,
    ) -> Result<(), String> {
        let idx = self.tab_index(id).ok_or("That document is no longer open.")?;
        if new.contains('\n') {
            return Err("Replacement text must not contain line breaks; use insert_paragraphs.".into());
        }
        let (start, end) = self.ai_paragraph_span(idx, paragraph)?;
        let content = self.workspace.tabs[idx].document.content();
        let offset = start + unique_match(&content[start..end], old)?;
        let selection = Some((offset, offset + old.len()));
        let new = new.to_string();
        self.ai_edit(id, offset + old.len(), selection, |state| {
            if new.is_empty() {
                state.delete_selection();
            } else {
                state.insert_str(&new);
            }
        })
    }

    pub(crate) fn ai_apply_style(
        &mut self,
        id: TabId,
        paragraph: usize,
        style: AiStyle,
        text: Option<&str>,
    ) -> Result<(), String> {
        let idx = self.tab_index(id).ok_or("That document is no longer open.")?;
        let (start, end) = self.ai_paragraph_span(idx, paragraph)?;
        if let Some(kind) = style.card_kind() {
            // Card styles act on the cursor's whole line.
            return self.ai_edit(id, start, None, |state| state.apply_card_style(kind));
        }
        let (from, to) = match text {
            Some(needle) => {
                let content = self.workspace.tabs[idx].document.content();
                let offset = start + unique_match(&content[start..end], needle)?;
                (offset, offset + needle.len())
            }
            None => (start, end),
        };
        if from == to {
            return Err("That paragraph is empty; there is nothing to style.".into());
        }
        let highlight = self.preferences.highlight_color.clone();
        self.ai_edit(id, to, Some((from, to)), |state| match style {
            AiStyle::Cite => state.apply_cite_style(),
            AiStyle::Emphasis => state.apply_emphasis_style(),
            AiStyle::Underline => state.apply_formatting_to_selection(FormatOp::Underline(true)),
            AiStyle::Highlight => state.apply_formatting_to_selection(FormatOp::Highlight(Some(highlight))),
            AiStyle::Pocket | AiStyle::Hat | AiStyle::Block | AiStyle::Tag => {}
        })
    }
}

#[cfg(test)]
impl AppState {
    /// A state with one tab holding `lines` as plain paragraphs. Uses the
    /// real constructor, as `editor/view_tests.rs` and `main_window_tests.rs`
    /// already do.
    pub(crate) fn ai_test_state(lines: &[&str]) -> AppState {
        let mut state = AppState::new();
        state.workspace.tabs.truncate(1);
        let tab = &mut state.workspace.tabs[0];
        tab.document = crate::document::DocumentBuffer::new(lines.iter().map(|l| plain_paragraph(l)).collect());
        tab.cursor = 0;
        tab.selection = None;
        tab.file_path = None;
        state.workspace.active_tab = 0;
        state
    }

    pub(crate) fn ai_test_set_workdir(&mut self, dir: PathBuf) {
        self.workspace.working_directory = dir;
    }

    pub(crate) fn ai_test_set_path(&mut self, id: TabId, path: PathBuf) {
        if let Some(idx) = self.tab_index(id) {
            self.workspace.tabs[idx].file_path = Some(path);
        }
    }
}
```

Notes for whoever implements this:
- `FormatOp`, `CardStyleKind`, `TabId` and `DocumentBuffer` are expected to be in scope through `use super::*;`, as they are in `src/state/editing.rs`. If one is not, import it by the path that file uses.
- `delete_selection` is the public method at `src/state/editing.rs:595`.
- Applying Underline or Highlight to text that already has it *removes* it — `apply_formatting_to_selection` toggles, like Word's toolbar. That behaviour is kept and is stated in the tool description in Task 12.
- If `a_run_style_without_text_covers_the_whole_paragraph` fails because Cite leaves `bold` unset in this build, read `apply_cite_style` (`src/state/editing.rs:2211`) and assert on what it actually sets (it applies `FormatOp::Style(Some(CardStyle::Cite))`), keeping the "paragraph 2 is untouched" half of the test.

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test --lib state::ai_bridge`
Expected: 18 passed.

- [ ] **Step 6: Make sure nothing else moved**

Run: `cargo test --lib` — expected: every pre-existing test still passes.
Run: `cargo clippy --all-targets -- -D warnings` — expected: clean. If clippy reports the bridge functions as unused, add `#![allow(dead_code)]` at the top of `src/state/ai_bridge.rs` with the comment `// Removed in the AI plan's final task.`

- [ ] **Step 7: Stage**

```bash
git add src/state/ai_bridge.rs
git add src/state.rs
```

---

### Task 10: Document text format and path scope

**Files:**
- Create: `src/ai/doc_text.rs`
- Modify: `src/ai/mod.rs` (add `pub mod doc_text;`)

**Interfaces:**
- Consumes: `AppState::{ai_tabs, ai_paragraphs, workspace}`, `state::AiTabInfo`, `crate::document::{Paragraph, Run, CardStyle}`, `crate::app::store::DocumentStore` with the `crate::app::repository::DocumentRepository` trait.
- Produces:
  - `doc_text::format_paragraphs(paragraphs: &[Paragraph], first: usize, last: usize) -> String` (1-based, inclusive, clamped)
  - `doc_text::plain(paragraph: &Paragraph) -> String`
  - `doc_text::DocRef::{Open(TabId), Closed(PathBuf)}`
  - `doc_text::resolve(state: &AppState, document: &str) -> Result<DocRef, String>`
  - `doc_text::load(state: &AppState, doc: &DocRef) -> Result<Vec<Paragraph>, String>`
  - `doc_text::display_name(state: &AppState, doc: &DocRef) -> String`
  - `doc_text::workspace_documents(root: &Path) -> Vec<String>` (paths relative to `root`, `/`-separated, sorted)

- [ ] **Step 1: Write the failing tests**

Create `src/ai/doc_text.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{CardStyle, Paragraph, Run};
    use crate::state::AppState;

    fn run(text: &str) -> Run {
        Run { text: text.into(), ..Run::default() }
    }

    fn para(runs: Vec<Run>) -> Paragraph {
        Paragraph { runs, ..Paragraph::default() }
    }

    #[test]
    fn lines_are_numbered_from_one() {
        let doc = vec![para(vec![run("first")]), para(vec![run("")]), para(vec![run("third")])];
        assert_eq!(format_paragraphs(&doc, 1, 3), "1 first\n2\n3 third");
    }

    #[test]
    fn a_range_keeps_the_real_paragraph_numbers_and_is_clamped() {
        let doc: Vec<Paragraph> = (1..=5).map(|n| para(vec![run(&format!("p{n}"))])).collect();
        assert_eq!(format_paragraphs(&doc, 2, 3), "2 p2\n3 p3");
        assert_eq!(format_paragraphs(&doc, 4, 99), "4 p4\n5 p5");
        assert_eq!(format_paragraphs(&doc, 0, 1), "1 p1");
        assert_eq!(format_paragraphs(&doc, 9, 12), "");
    }

    #[test]
    fn card_styles_are_shown_as_a_tag_without_inline_markers() {
        let tag = para(vec![Run { text: "Warming bad".into(), bold: true, style: Some(CardStyle::Tag), ..Run::default() }]);
        let cite = para(vec![Run { text: "Smith 24".into(), bold: true, style: Some(CardStyle::Cite), ..Run::default() }]);
        assert_eq!(format_paragraphs(&[tag, cite], 1, 2), "1 [tag] Warming bad\n2 [cite] Smith 24");
    }

    #[test]
    fn body_text_marks_bold_underline_and_highlight() {
        let doc = vec![para(vec![
            run("The "),
            Run { text: "evidence".into(), bold: true, underline: true, ..Run::default() },
            run(" shows "),
            Run { text: "warming".into(), highlight: true, ..Run::default() },
        ])];
        assert_eq!(format_paragraphs(&doc, 1, 1), "1 The **__evidence__** shows ==warming==");
    }

    #[test]
    fn adjacent_runs_with_the_same_formatting_share_one_marker_pair() {
        let doc = vec![para(vec![
            Run { text: "under".into(), underline: true, ..Run::default() },
            Run { text: "lined".into(), underline: true, ..Run::default() },
            run(" plain"),
        ])];
        assert_eq!(format_paragraphs(&doc, 1, 1), "1 __underlined__ plain");
    }

    #[test]
    fn plain_joins_run_text() {
        assert_eq!(plain(&para(vec![run("a"), run("b")])), "ab");
    }

    fn workspace(tag: &str) -> (AppState, std::path::PathBuf) {
        let dir = crate::ai::test_dir(tag).canonicalize().unwrap();
        let mut state = AppState::ai_test_state(&["open tab text"]);
        state.ai_test_set_workdir(dir.clone());
        (state, dir)
    }

    #[test]
    fn resolves_an_open_tab_by_title_with_or_without_the_at_sign() {
        let (state, _dir) = workspace("resolve-title");
        let title = state.ai_tabs()[0].title.clone();
        let id = state.ai_tabs()[0].id;
        assert_eq!(resolve(&state, &title), Ok(DocRef::Open(id)));
        assert_eq!(resolve(&state, &format!("@{title}")), Ok(DocRef::Open(id)));
    }

    #[test]
    fn resolves_a_workspace_file_by_relative_and_absolute_path() {
        let (state, dir) = workspace("resolve-file");
        std::fs::create_dir_all(dir.join("Aff")).unwrap();
        let file = dir.join("Aff").join("1AC.docx");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(resolve(&state, "Aff/1AC.docx"), Ok(DocRef::Closed(file.clone())));
        assert_eq!(resolve(&state, file.to_str().unwrap()), Ok(DocRef::Closed(file)));
    }

    #[test]
    fn a_file_open_in_a_tab_resolves_to_that_tab() {
        let (mut state, dir) = workspace("resolve-open-file");
        let file = dir.join("Open.docx");
        std::fs::write(&file, "x").unwrap();
        let id = state.ai_tabs()[0].id;
        state.ai_test_set_path(id, file);
        assert_eq!(resolve(&state, "Open.docx"), Ok(DocRef::Open(id)));
    }

    #[test]
    fn an_open_tab_outside_the_workspace_is_still_allowed() {
        let (mut state, _dir) = workspace("resolve-outside-tab");
        let elsewhere = crate::ai::test_dir("resolve-outside-tab-other").canonicalize().unwrap();
        let file = elsewhere.join("Other.docx");
        std::fs::write(&file, "x").unwrap();
        let id = state.ai_tabs()[0].id;
        state.ai_test_set_path(id, file.clone());
        assert_eq!(resolve(&state, file.to_str().unwrap()), Ok(DocRef::Open(id)));
    }

    #[test]
    fn refuses_paths_that_leave_the_workspace() {
        let (state, dir) = workspace("resolve-escape");
        let outside = crate::ai::test_dir("resolve-escape-outside").canonicalize().unwrap();
        let secret = outside.join("secret.docx");
        std::fs::write(&secret, "x").unwrap();
        let relative = format!("../{}/secret.docx", outside.file_name().unwrap().to_str().unwrap());
        assert!(dir.join(&relative).exists(), "the test's escape path must really exist");
        for attempt in [relative.as_str(), secret.to_str().unwrap()] {
            let err = resolve(&state, attempt).unwrap_err();
            assert!(err.contains("outside"), "{attempt}: {err}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symlink_inside_the_workspace_that_points_outside() {
        let (state, dir) = workspace("resolve-symlink");
        let outside = crate::ai::test_dir("resolve-symlink-outside").canonicalize().unwrap();
        let secret = outside.join("secret.docx");
        std::fs::write(&secret, "x").unwrap();
        std::os::unix::fs::symlink(&secret, dir.join("link.docx")).unwrap();
        assert!(resolve(&state, "link.docx").unwrap_err().contains("outside"));
    }

    #[test]
    fn refuses_missing_files_non_docx_files_and_empty_names() {
        let (state, dir) = workspace("resolve-bad");
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert!(resolve(&state, "nope.docx").is_err());
        assert!(resolve(&state, "notes.txt").unwrap_err().contains(".docx"));
        assert!(resolve(&state, "   ").is_err());
        assert!(resolve(&state, "@").is_err());
    }

    #[test]
    fn workspace_listing_is_relative_sorted_docx_only_and_skips_hidden_folders() {
        let dir = crate::ai::test_dir("ws-list");
        std::fs::create_dir_all(dir.join("Neg")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        for file in ["b.docx", "a.DOCX", "notes.txt", "Neg/1NC.docx", ".git/x.docx", "~$lock.docx"] {
            std::fs::write(dir.join(file), "x").unwrap();
        }
        assert_eq!(workspace_documents(&dir), vec!["Neg/1NC.docx", "a.DOCX", "b.docx"]);
        assert!(workspace_documents(&dir.join("missing")).is_empty());
    }

    #[test]
    fn load_reads_an_open_tab_and_reports_an_unreadable_file() {
        let (state, dir) = workspace("load");
        let id = state.ai_tabs()[0].id;
        let paragraphs = load(&state, &DocRef::Open(id)).unwrap();
        assert_eq!(plain(&paragraphs[0]), "open tab text");
        let junk = dir.join("junk.docx");
        std::fs::write(&junk, "not a zip").unwrap();
        assert!(load(&state, &DocRef::Closed(junk)).is_err());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Add `pub mod doc_text;` to `src/ai/mod.rs`. Run: `cargo test --lib ai::doc_text`
Expected: compile errors — `format_paragraphs`, `resolve`, `DocRef` and the rest not found.

- [ ] **Step 3: Implement**

Above `tests` in `src/ai/doc_text.rs`:

```rust
//! How documents are shown to the agent, and which documents it may name.

use crate::app::repository::DocumentRepository;
use crate::document::{CardStyle, Paragraph, Run, TabId};
use crate::state::AppState;
use std::path::{Path, PathBuf};

pub fn plain(paragraph: &Paragraph) -> String {
    paragraph.runs.iter().map(|r| r.text.as_str()).collect()
}

fn style_tag(style: CardStyle) -> &'static str {
    match style {
        CardStyle::Pocket => "pocket",
        CardStyle::Hat => "hat",
        CardStyle::Block => "block",
        CardStyle::Tag => "tag",
        CardStyle::Cite => "cite",
        CardStyle::Analytic => "analytic",
    }
}

fn marks(run: &Run) -> (bool, bool, bool) {
    (run.bold, run.underline, run.highlight)
}

/// Body text with `**bold**`, `__underline__` and `==highlight==` markers.
/// Neighbouring runs with identical formatting are merged first so the
/// agent sees one marked span, not a pair per run.
fn marked(paragraph: &Paragraph) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < paragraph.runs.len() {
        let flags = marks(&paragraph.runs[i]);
        let mut text = String::new();
        while i < paragraph.runs.len() && marks(&paragraph.runs[i]) == flags {
            text.push_str(&paragraph.runs[i].text);
            i += 1;
        }
        if text.is_empty() {
            continue;
        }
        let (bold, underline, highlight) = flags;
        let open = format!(
            "{}{}{}",
            if highlight { "==" } else { "" },
            if bold { "**" } else { "" },
            if underline { "__" } else { "" }
        );
        let close = format!(
            "{}{}{}",
            if underline { "__" } else { "" },
            if bold { "**" } else { "" },
            if highlight { "==" } else { "" }
        );
        out.push_str(&open);
        out.push_str(&text);
        out.push_str(&close);
    }
    out
}

fn format_line(number: usize, paragraph: &Paragraph) -> String {
    // A card style is stamped on the line's runs; the first run with text
    // speaks for the paragraph.
    let style = paragraph.runs.iter().find(|r| !r.text.is_empty()).and_then(|r| r.style);
    let line = match style {
        // Those styles are bold or underlined by definition, so inline
        // markers would only be noise.
        Some(style) => format!("{number} [{}] {}", style_tag(style), plain(paragraph)),
        None => format!("{number} {}", marked(paragraph)),
    };
    line.trim_end().to_string()
}

/// `first` and `last` are 1-based and inclusive, and are clamped to the
/// document, so an over-long range is not an error.
pub fn format_paragraphs(paragraphs: &[Paragraph], first: usize, last: usize) -> String {
    let first = first.max(1);
    let last = last.min(paragraphs.len());
    if first > last {
        return String::new();
    }
    (first..=last)
        .map(|n| format_line(n, &paragraphs[n - 1]))
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Clone, Debug, PartialEq)]
pub enum DocRef {
    Open(TabId),
    Closed(PathBuf),
}

/// Turns a name the agent gave into a document it is allowed to touch: an
/// open tab (by title or path) or a `.docx` under the workspace folder.
///
/// Paths are canonicalised before the containment check, which is what
/// stops `../` and symlinks from reaching outside the workspace.
pub fn resolve(state: &AppState, document: &str) -> Result<DocRef, String> {
    let name = document.trim().trim_start_matches('@').trim();
    if name.is_empty() {
        return Err("No document was named.".into());
    }
    let tabs = state.ai_tabs();
    let titled: Vec<_> = tabs.iter().filter(|t| t.title == name).collect();
    if let [only] = titled.as_slice() {
        return Ok(DocRef::Open(only.id));
    }
    let root = &state.workspace().working_directory;
    let candidate = if Path::new(name).is_absolute() { PathBuf::from(name) } else { root.join(name) };
    let canonical = candidate
        .canonicalize()
        .map_err(|_| format!("No document named {name:?}. Use list_documents to see what is available."))?;
    let open = tabs.iter().find(|t| {
        t.path.as_ref().and_then(|p| p.canonicalize().ok()).as_ref() == Some(&canonical)
    });
    if let Some(tab) = open {
        return Ok(DocRef::Open(tab.id));
    }
    let root = root
        .canonicalize()
        .map_err(|_| "The workspace folder is not available.".to_string())?;
    if !canonical.starts_with(&root) {
        return Err(format!("{name:?} is outside the workspace folder and is not an open tab."));
    }
    if !canonical.extension().is_some_and(|e| e.eq_ignore_ascii_case("docx")) {
        return Err(format!("{name:?} is not a .docx document."));
    }
    Ok(DocRef::Closed(canonical))
}

pub fn load(state: &AppState, doc: &DocRef) -> Result<Vec<Paragraph>, String> {
    match doc {
        DocRef::Open(id) => state
            .ai_paragraphs(*id)
            .map(<[Paragraph]>::to_vec)
            .ok_or_else(|| "That document is no longer open.".to_string()),
        DocRef::Closed(path) => crate::app::store::DocumentStore
            .load_document(path)
            .map(|(paragraphs, _origin)| paragraphs)
            .map_err(|e| format!("Could not read {}: {e}", path.display())),
    }
}

pub fn display_name(state: &AppState, doc: &DocRef) -> String {
    match doc {
        DocRef::Open(id) => state
            .ai_tabs()
            .into_iter()
            .find(|t| t.id == *id)
            .map(|t| t.title)
            .unwrap_or_else(|| "closed tab".to_string()),
        DocRef::Closed(path) => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
    }
}

const MAX_LISTED: usize = 2000;
const MAX_DEPTH: usize = 8;

fn walk(dir: &Path, root: &Path, depth: usize, out: &mut Vec<String>) {
    if depth > MAX_DEPTH || out.len() >= MAX_LISTED {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        // Dot folders are never documents; `~$` files are Word's lock files.
        if name.starts_with('.') || name.starts_with("~$") {
            continue;
        }
        if path.is_dir() {
            walk(&path, root, depth + 1, out);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("docx")) {
            if let Ok(relative) = path.strip_prefix(root) {
                let parts: Vec<String> =
                    relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                out.push(parts.join("/"));
            }
        }
    }
}

// ponytail: walks the folder on every call, capped at 2000 files and 8
// levels. Reuse the file explorer's tree if a huge workspace makes this slow.
pub fn workspace_documents(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out.sort();
    out.truncate(MAX_LISTED);
    out
}
```

`TabId` is defined in `src/document.rs:3`. `AppError` must implement `Display` for the `{e}` in `load` — it does (`src/app/error.rs:13`).

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib ai::doc_text`
Expected: 15 passed on Linux/macOS (14 on Windows, where the symlink test is skipped).

- [ ] **Step 5: Stage**

```bash
git add src/ai/mod.rs src/ai/doc_text.rs
```

---

### Task 11: Tool registry and read tools

**Files:**
- Create: `src/ai/tools/mod.rs`, `src/ai/tools/read.rs`
- Modify: `src/ai/mod.rs` (add `pub mod tools;`)

**Interfaces:**
- Consumes: `doc_text::{resolve, load, display_name, format_paragraphs, plain, workspace_documents, DocRef}`, `AppState::{ai_tabs, ai_content_version, workspace}`.
- Produces:
  - `tools::AiTool` trait: `name`, `description`, `input_schema`, `is_edit` (default `false`), `preview` (default `Err`), `run`
  - `tools::EditPreview { document: String, before: String, after: String, tab: Option<(TabId, u64)> }`
  - `tools::ToolRegistry` with `new(tools: Vec<Box<dyn AiTool>>)`, `standard()`, `get(&self, name: &str) -> Option<&dyn AiTool>`, `list_json(&self, allow_edits: bool) -> serde_json::Value`
  - `tools::check_fresh(state: &AppState, preview: &EditPreview) -> Result<(), String>`
  - `tools::{str_arg, usize_arg, opt_usize_arg}`
  - tools named `list_documents`, `read_document`, `search_documents`

- [ ] **Step 1: Write the failing tests**

Create `src/ai/tools/mod.rs`. The test module is `pub(crate)` because Task 12's tests reuse its `workspace` helper:

```rust
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::AppState;
    use serde_json::json;

    /// A workspace holding one real .docx copied from the repo's fixtures.
    pub(crate) fn workspace(tag: &str) -> (AppState, std::path::PathBuf) {
        let dir = crate::ai::test_dir(tag).canonicalize().unwrap();
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/lists_reference.docx"),
            dir.join("lists_reference.docx"),
        )
        .unwrap();
        let mut state = AppState::ai_test_state(&["Warming is real", "second line"]);
        state.ai_test_set_workdir(dir.clone());
        (state, dir)
    }

    #[test]
    fn standard_registry_lists_read_tools_with_schemas() {
        let registry = ToolRegistry::standard();
        let listed = registry.list_json(false);
        let names: Vec<&str> = listed.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        for expected in ["list_documents", "read_document", "search_documents"] {
            assert!(names.contains(&expected), "{expected} missing from {names:?}");
        }
        for tool in listed.as_array().unwrap() {
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert!(!tool["description"].as_str().unwrap().is_empty());
        }
    }

    #[test]
    fn unknown_tool_names_are_not_found() {
        assert!(ToolRegistry::standard().get("delete_everything").is_none());
    }

    #[test]
    fn list_documents_shows_tabs_and_workspace_files() {
        let (mut state, _dir) = workspace("tool-list");
        let out = ToolRegistry::standard().get("list_documents").unwrap().run(&mut state, &json!({})).unwrap();
        assert!(out.contains("Open tabs:"));
        assert!(out.contains("lists_reference.docx"));
    }

    #[test]
    fn read_document_returns_numbered_text_for_an_open_tab() {
        let (mut state, _dir) = workspace("tool-read-open");
        let title = state.ai_tabs()[0].title.clone();
        let tool_registry = ToolRegistry::standard();
        let tool = tool_registry.get("read_document").unwrap();
        let out = tool.run(&mut state, &json!({ "document": title })).unwrap();
        assert!(out.contains("2 paragraphs"));
        assert!(out.ends_with("1 Warming is real\n2 second line"));
        let ranged = tool.run(&mut state, &json!({ "document": title, "first_paragraph": 2, "last_paragraph": 2 })).unwrap();
        assert!(ranged.ends_with("2 second line"));
        assert!(!ranged.contains("Warming"));
    }

    #[test]
    fn read_document_reads_a_closed_file_without_opening_a_tab() {
        let (mut state, _dir) = workspace("tool-read-closed");
        let tabs_before = state.ai_tabs().len();
        let registry = ToolRegistry::standard();
        let out = registry.get("read_document").unwrap().run(&mut state, &json!({ "document": "lists_reference.docx" })).unwrap();
        assert!(out.starts_with("Document: lists_reference.docx"));
        assert!(out.lines().count() > 1);
        assert_eq!(state.ai_tabs().len(), tabs_before);
    }

    #[test]
    fn read_document_reports_missing_arguments_and_documents() {
        let (mut state, _dir) = workspace("tool-read-bad");
        let registry = ToolRegistry::standard();
        let tool = registry.get("read_document").unwrap();
        assert!(tool.run(&mut state, &json!({})).unwrap_err().contains("document"));
        assert!(tool.run(&mut state, &json!({ "document": 7 })).is_err());
        assert!(tool.run(&mut state, &json!({ "document": "nope.docx" })).is_err());
    }

    #[test]
    fn search_is_case_insensitive_and_names_document_and_paragraph() {
        let (mut state, _dir) = workspace("tool-search");
        let title = state.ai_tabs()[0].title.clone();
        let registry = ToolRegistry::standard();
        let tool = registry.get("search_documents").unwrap();
        let out = tool.run(&mut state, &json!({ "query": "WARMING" })).unwrap();
        assert!(out.contains(&format!("{title}:1: Warming is real")), "{out}");
        let none = tool.run(&mut state, &json!({ "query": "zzzz-not-present" })).unwrap();
        assert!(none.contains("No matches"));
        assert!(tool.run(&mut state, &json!({ "query": "  " })).is_err());
    }

    #[test]
    fn freshness_check_passes_until_the_tab_changes() {
        let (mut state, _dir) = workspace("tool-fresh");
        let id = state.ai_tabs()[0].id;
        let preview = EditPreview {
            document: "x".into(),
            before: String::new(),
            after: String::new(),
            tab: Some((id, state.ai_content_version(id).unwrap())),
        };
        assert!(check_fresh(&state, &preview).is_ok());
        state.ai_insert_paragraphs(id, 0, &["user typed this".into()]).unwrap();
        assert!(check_fresh(&state, &preview).unwrap_err().contains("changed"));
        let closed = EditPreview { tab: None, ..preview };
        assert!(check_fresh(&state, &closed).is_ok());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Add `pub mod tools;` to `src/ai/mod.rs`. Run: `cargo test --lib ai::tools`
Expected: compile errors — `ToolRegistry`, `EditPreview`, `check_fresh` not found.

- [ ] **Step 3: Implement the registry**

Above `tests` in `src/ai/tools/mod.rs`:

```rust
//! What the agent can do. Each tool is one small type implementing
//! `AiTool`; adding an ability (open a tab, save a file) is a new file and
//! one line in `ToolRegistry::standard`.

pub mod read;

use crate::document::TabId;
use crate::state::AppState;
use serde_json::{json, Value};

/// What an approval card shows for a proposed edit.
#[derive(Clone, Debug, PartialEq)]
pub struct EditPreview {
    pub document: String,
    pub before: String,
    pub after: String,
    /// The open tab the edit targets and its content version when the edit
    /// was proposed. `None` for a file that is not open yet.
    pub tab: Option<(TabId, u64)>,
}

pub trait AiTool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    /// JSON Schema for the arguments object.
    fn input_schema(&self) -> Value;
    /// Edit tools are hidden and refused when edits are disabled, and go
    /// through approval when the edit mode is "ask".
    fn is_edit(&self) -> bool {
        false
    }
    /// Validates the arguments and describes the change without making it.
    fn preview(&self, _state: &AppState, _args: &Value) -> Result<EditPreview, String> {
        Err("This tool does not edit documents.".into())
    }
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String>;
}

pub struct ToolRegistry {
    tools: Vec<Box<dyn AiTool>>,
}

impl ToolRegistry {
    pub fn new(tools: Vec<Box<dyn AiTool>>) -> Self {
        ToolRegistry { tools }
    }

    pub fn standard() -> Self {
        ToolRegistry::new(vec![
            Box::new(read::ListDocuments),
            Box::new(read::ReadDocument),
            Box::new(read::SearchDocuments),
        ])
    }

    pub fn get(&self, name: &str) -> Option<&dyn AiTool> {
        self.tools.iter().find(|t| t.name() == name).map(|t| t.as_ref())
    }

    /// The MCP `tools/list` payload.
    pub fn list_json(&self, allow_edits: bool) -> Value {
        Value::Array(
            self.tools
                .iter()
                .filter(|t| allow_edits || !t.is_edit())
                .map(|t| json!({ "name": t.name(), "description": t.description(), "inputSchema": t.input_schema() }))
                .collect(),
        )
    }
}

/// Refuses an edit whose target changed after it was proposed. Paragraph
/// numbers shift when the user types, so a stale edit could land on the
/// wrong text without any error.
pub fn check_fresh(state: &AppState, preview: &EditPreview) -> Result<(), String> {
    let Some((id, version)) = preview.tab else {
        return Ok(());
    };
    match state.ai_content_version(id) {
        Some(current) if current == version => Ok(()),
        Some(_) => Err("The document changed after this edit was proposed. Read it again and retry.".into()),
        None => Err("That document is no longer open.".into()),
    }
}

pub fn str_arg<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing or non-text argument: {name}"))
}

pub fn opt_usize_arg(args: &Value, name: &str) -> Result<Option<usize>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(|n| Some(n as usize))
            .ok_or_else(|| format!("Argument {name} must be a whole number, zero or greater.")),
    }
}

pub fn usize_arg(args: &Value, name: &str) -> Result<usize, String> {
    opt_usize_arg(args, name)?.ok_or_else(|| format!("Missing argument: {name}"))
}
```

- [ ] **Step 4: Implement the read tools**

Create `src/ai/tools/read.rs`:

```rust
//! Tools that look but do not touch.

use super::{opt_usize_arg, str_arg, AiTool};
use crate::ai::doc_text::{self, DocRef};
use crate::state::AppState;
use serde_json::{json, Value};

/// Paragraphs returned by one `read_document` call. Debate files run to
/// thousands of paragraphs; the agent pages through with a range.
const MAX_PARAGRAPHS: usize = 400;
const MAX_HITS: usize = 50;
/// ponytail: searching closed files parses each .docx from disk, so only
/// the first 200 are searched. Build an index if workspaces outgrow that.
const MAX_SEARCHED_FILES: usize = 200;
const HIT_CHARS: usize = 160;

pub struct ListDocuments;

impl AiTool for ListDocuments {
    fn name(&self) -> &'static str {
        "list_documents"
    }
    fn description(&self) -> &'static str {
        "List the documents open in tabs and the .docx files in the workspace folder."
    }
    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }
    fn run(&self, state: &mut AppState, _args: &Value) -> Result<String, String> {
        let mut out = String::from("Open tabs:\n");
        for tab in state.ai_tabs() {
            out.push_str(&format!("- {}", tab.title));
            if let Some(path) = &tab.path {
                out.push_str(&format!(" ({})", path.display()));
            }
            if tab.modified {
                out.push_str(" [unsaved changes]");
            }
            out.push('\n');
        }
        let root = state.workspace().working_directory.clone();
        out.push_str(&format!("\nWorkspace folder: {}\n", root.display()));
        let files = doc_text::workspace_documents(&root);
        if files.is_empty() {
            out.push_str("(no .docx files)\n");
        }
        for file in files {
            out.push_str(&format!("- {file}\n"));
        }
        Ok(out)
    }
}

pub struct ReadDocument;

impl AiTool for ReadDocument {
    fn name(&self) -> &'static str {
        "read_document"
    }
    fn description(&self) -> &'static str {
        "Read a document as numbered paragraphs. `document` is a tab title or a path from \
         list_documents. Returns at most 400 paragraphs per call; pass first_paragraph and \
         last_paragraph to read a specific range."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": { "type": "string" },
                "first_paragraph": { "type": "integer", "minimum": 1 },
                "last_paragraph": { "type": "integer", "minimum": 1 }
            },
            "required": ["document"]
        })
    }
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String> {
        let doc = doc_text::resolve(state, str_arg(args, "document")?)?;
        let paragraphs = doc_text::load(state, &doc)?;
        let total = paragraphs.len();
        let first = opt_usize_arg(args, "first_paragraph")?.unwrap_or(1).max(1);
        let requested_last = opt_usize_arg(args, "last_paragraph")?.unwrap_or(total);
        let last = requested_last.min(total).min(first.saturating_add(MAX_PARAGRAPHS - 1));
        let mut out = format!(
            "Document: {} ({total} paragraphs)\n{}",
            doc_text::display_name(state, &doc),
            doc_text::format_paragraphs(&paragraphs, first, last)
        );
        if last < requested_last.min(total) {
            out.push_str(&format!(
                "\n… {} more paragraphs. Call again with first_paragraph={}.",
                requested_last.min(total) - last,
                last + 1
            ));
        }
        Ok(out)
    }
}

pub struct SearchDocuments;

fn clip(text: &str) -> String {
    if text.chars().count() <= HIT_CHARS {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(HIT_CHARS).collect();
        out.push('…');
        out
    }
}

impl AiTool for SearchDocuments {
    fn name(&self) -> &'static str {
        "search_documents"
    }
    fn description(&self) -> &'static str {
        "Find text (case-insensitive) across open tabs and workspace .docx files. Returns \
         up to 50 matches as `document:paragraph: text`."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "query": { "type": "string" } },
            "required": ["query"]
        })
    }
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String> {
        let query = str_arg(args, "query")?.trim().to_lowercase();
        if query.is_empty() {
            return Err("The query must not be empty.".into());
        }
        let tabs = state.ai_tabs();
        let mut docs: Vec<DocRef> = tabs.iter().map(|t| DocRef::Open(t.id)).collect();
        let root = state.workspace().working_directory.clone();
        for file in doc_text::workspace_documents(&root).into_iter().take(MAX_SEARCHED_FILES) {
            // `resolve` maps a file that is open in a tab back to that tab,
            // so it is not searched twice (and its unsaved text wins).
            if let Ok(doc @ DocRef::Closed(_)) = doc_text::resolve(state, &file) {
                docs.push(doc);
            }
        }
        let mut hits = Vec::new();
        'documents: for doc in &docs {
            let Ok(paragraphs) = doc_text::load(state, doc) else {
                continue; // an unreadable file should not fail the search
            };
            let name = doc_text::display_name(state, doc);
            for (i, paragraph) in paragraphs.iter().enumerate() {
                let text = doc_text::plain(paragraph);
                if text.to_lowercase().contains(&query) {
                    hits.push(format!("{name}:{}: {}", i + 1, clip(&text)));
                    if hits.len() >= MAX_HITS {
                        break 'documents;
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
```

- [ ] **Step 5: Run the tests to verify they pass**

Run: `cargo test --lib ai::tools`
Expected: 8 passed.

- [ ] **Step 6: Stage**

```bash
git add src/ai/mod.rs src/ai/tools/mod.rs src/ai/tools/read.rs
```

---

### Task 12: Edit tools

**Files:**
- Create: `src/ai/tools/edit.rs`
- Modify: `src/ai/tools/mod.rs` (`pub mod edit;`, and register the four tools in `standard()`)

**Interfaces:**
- Consumes: `AiTool`, `EditPreview`, `str_arg`, `usize_arg`, `opt_usize_arg` (Task 11); `doc_text::{resolve, load, display_name, format_paragraphs, plain, DocRef}` (Task 10); `AppState::{ai_insert_paragraphs, ai_replace_text, ai_delete_paragraphs, ai_apply_style, ai_tab_for_path, ai_content_version, open_file}` and `state::AiStyle` (Task 9).
- Produces: tools named `insert_paragraphs`, `replace_text`, `delete_paragraphs`, `apply_style`, all with `is_edit() == true`.

- [ ] **Step 1: Write the failing tests**

Create `src/ai/tools/edit.rs`:

```rust
#[cfg(test)]
mod tests {
    use crate::ai::tools::tests::workspace;
    use crate::ai::tools::{check_fresh, ToolRegistry};
    use serde_json::json;

    fn tab_text(state: &crate::state::AppState) -> String {
        let id = state.ai_tabs()[0].id;
        state.ai_paragraphs(id).unwrap().iter().map(crate::ai::doc_text::plain).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn edits_are_hidden_when_disabled_and_listed_when_enabled() {
        let registry = ToolRegistry::standard();
        let names = |allow: bool| -> Vec<String> {
            registry.list_json(allow).as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
        };
        let edits = ["insert_paragraphs", "replace_text", "delete_paragraphs", "apply_style"];
        for edit in edits {
            assert!(names(true).contains(&edit.to_string()), "{edit} should be listed");
            assert!(!names(false).contains(&edit.to_string()), "{edit} should be hidden");
            assert!(registry.get(edit).unwrap().is_edit());
        }
        assert_eq!(names(true).len(), 7);
        assert_eq!(names(false).len(), 3);
    }

    #[test]
    fn insert_previews_then_inserts() {
        let (mut state, _dir) = workspace("edit-insert");
        let title = state.ai_tabs()[0].title.clone();
        let registry = ToolRegistry::standard();
        let tool = registry.get("insert_paragraphs").unwrap();
        let args = json!({ "document": title, "after_paragraph": 1, "paragraphs": ["New tag", "New cite"] });
        let preview = tool.preview(&state, &args).unwrap();
        assert_eq!(preview.after, "New tag\nNew cite");
        assert!(preview.tab.is_some());
        assert_eq!(tab_text(&state), "Warming is real\nsecond line", "preview must not edit");
        tool.run(&mut state, &args).unwrap();
        assert_eq!(tab_text(&state), "Warming is real\nNew tag\nNew cite\nsecond line");
    }

    #[test]
    fn insert_rejects_bad_arguments_in_preview() {
        let (state, _dir) = workspace("edit-insert-bad");
        let title = state.ai_tabs()[0].title.clone();
        let registry = ToolRegistry::standard();
        let tool = registry.get("insert_paragraphs").unwrap();
        for args in [
            json!({ "document": title, "after_paragraph": 9, "paragraphs": ["x"] }),
            json!({ "document": title, "after_paragraph": 0, "paragraphs": [] }),
            json!({ "document": title, "after_paragraph": 0, "paragraphs": [1, 2] }),
            json!({ "document": title, "paragraphs": ["x"] }),
        ] {
            assert!(tool.preview(&state, &args).is_err(), "{args}");
        }
    }

    #[test]
    fn replace_previews_before_and_after_and_fails_early_on_a_bad_match() {
        let (mut state, _dir) = workspace("edit-replace");
        let title = state.ai_tabs()[0].title.clone();
        let registry = ToolRegistry::standard();
        let tool = registry.get("replace_text").unwrap();
        let good = json!({ "document": title, "paragraph": 1, "old_text": "real", "new_text": "réel" });
        let preview = tool.preview(&state, &good).unwrap();
        assert_eq!((preview.before.as_str(), preview.after.as_str()), ("real", "réel"));
        tool.run(&mut state, &good).unwrap();
        assert_eq!(tab_text(&state), "Warming is réel\nsecond line");

        let missing = json!({ "document": title, "paragraph": 1, "old_text": "absent", "new_text": "x" });
        assert!(tool.preview(&state, &missing).is_err(), "no card should be shown for an impossible edit");
    }

    #[test]
    fn delete_previews_the_paragraphs_it_will_remove() {
        let (mut state, _dir) = workspace("edit-delete");
        let title = state.ai_tabs()[0].title.clone();
        let registry = ToolRegistry::standard();
        let tool = registry.get("delete_paragraphs").unwrap();
        let args = json!({ "document": title, "first_paragraph": 2, "last_paragraph": 2 });
        assert_eq!(tool.preview(&state, &args).unwrap().before, "2 second line");
        tool.run(&mut state, &args).unwrap();
        assert_eq!(tab_text(&state), "Warming is real");
        let bad = json!({ "document": title, "first_paragraph": 3, "last_paragraph": 2 });
        assert!(tool.preview(&state, &bad).is_err());
    }

    #[test]
    fn apply_style_validates_the_style_name_and_applies_it() {
        let (mut state, _dir) = workspace("edit-style");
        let title = state.ai_tabs()[0].title.clone();
        let id = state.ai_tabs()[0].id;
        let registry = ToolRegistry::standard();
        let tool = registry.get("apply_style").unwrap();
        let bad = json!({ "document": title, "paragraph": 1, "style": "comic-sans" });
        assert!(tool.preview(&state, &bad).unwrap_err().contains("style"));
        let good = json!({ "document": title, "paragraph": 1, "style": "tag" });
        assert_eq!(tool.preview(&state, &good).unwrap().after, "[tag] Warming is real");
        tool.run(&mut state, &good).unwrap();
        assert_eq!(state.ai_paragraphs(id).unwrap()[0].heading, 4);
    }

    #[test]
    fn an_edit_approved_after_the_user_typed_is_refused() {
        let (mut state, _dir) = workspace("edit-stale");
        let title = state.ai_tabs()[0].title.clone();
        let id = state.ai_tabs()[0].id;
        let registry = ToolRegistry::standard();
        let tool = registry.get("delete_paragraphs").unwrap();
        let args = json!({ "document": title, "first_paragraph": 2, "last_paragraph": 2 });
        let preview = tool.preview(&state, &args).unwrap();
        // The user adds a line at the top while the card is waiting, so
        // "paragraph 2" is now different text.
        state.ai_insert_paragraphs(id, 0, &["typed by the user".into()]).unwrap();
        assert!(check_fresh(&state, &preview).is_err());
    }

    #[test]
    fn editing_a_closed_file_opens_it_in_a_tab_and_leaves_the_disk_alone() {
        let (mut state, dir) = workspace("edit-closed");
        let file = dir.join("lists_reference.docx");
        let on_disk = std::fs::read(&file).unwrap();
        let tabs_before = state.ai_tabs().len();
        let registry = ToolRegistry::standard();
        let tool = registry.get("insert_paragraphs").unwrap();
        let args = json!({ "document": "lists_reference.docx", "after_paragraph": 0, "paragraphs": ["Added by the agent"] });
        assert!(tool.preview(&state, &args).unwrap().tab.is_none(), "not open yet");
        tool.run(&mut state, &args).unwrap();

        let tabs = state.ai_tabs();
        assert_eq!(tabs.len(), tabs_before + 1);
        let opened = tabs.iter().find(|t| t.path.as_deref() == Some(file.as_path())).expect("file opened in a tab");
        assert!(opened.modified);
        let first = crate::ai::doc_text::plain(&state.ai_paragraphs(opened.id).unwrap()[0]);
        assert_eq!(first, "Added by the agent");
        assert_eq!(std::fs::read(&file).unwrap(), on_disk, "nothing is saved automatically");
    }

    #[test]
    fn edits_outside_the_workspace_are_refused() {
        let (mut state, _dir) = workspace("edit-outside");
        let outside = crate::ai::test_dir("edit-outside-other").canonicalize().unwrap();
        let secret = outside.join("secret.docx");
        std::fs::write(&secret, "x").unwrap();
        let registry = ToolRegistry::standard();
        let tool = registry.get("insert_paragraphs").unwrap();
        let args = json!({ "document": secret.to_str().unwrap(), "after_paragraph": 0, "paragraphs": ["x"] });
        assert!(tool.preview(&state, &args).is_err());
        assert!(tool.run(&mut state, &args).is_err());
    }
}
```

These tests reuse the `workspace` helper from `src/ai/tools/mod.rs`'s test module, which Task 11 declared `pub(crate)` for this purpose. Task 11's own tests are unaffected by the four new tools: they only check that the three read tools are present.

- [ ] **Step 2: Run the tests to verify they fail**

Add `pub mod edit;` to `src/ai/tools/mod.rs`. Run: `cargo test --lib ai::tools::edit`
Expected: failures — the four edit tools are not registered (`unwrap` on `None`).

- [ ] **Step 3: Implement**

Above `tests` in `src/ai/tools/edit.rs`:

```rust
//! Tools that change documents. Every one targets an open tab; a closed
//! file is opened first, so there is one edit path and the user always
//! sees, and can undo, what changed.

use super::{opt_usize_arg, str_arg, usize_arg, AiTool, EditPreview};
use crate::ai::doc_text::{self, DocRef};
use crate::document::{Paragraph, TabId};
use crate::state::{AiStyle, AppState};
use serde_json::{json, Value};

/// The document an edit names, loaded for previewing.
struct Target {
    name: String,
    paragraphs: Vec<Paragraph>,
    tab: Option<(TabId, u64)>,
}

fn target(state: &AppState, args: &Value) -> Result<Target, String> {
    let doc = doc_text::resolve(state, str_arg(args, "document")?)?;
    let tab = match &doc {
        DocRef::Open(id) => state.ai_content_version(*id).map(|version| (*id, version)),
        DocRef::Closed(_) => None,
    };
    Ok(Target {
        name: doc_text::display_name(state, &doc),
        paragraphs: doc_text::load(state, &doc)?,
        tab,
    })
}

/// The tab to edit, opening the file first when it is not open.
fn open_target(state: &mut AppState, args: &Value) -> Result<TabId, String> {
    match doc_text::resolve(state, str_arg(args, "document")?)? {
        DocRef::Open(id) => Ok(id),
        DocRef::Closed(path) => {
            // ponytail: parses the file on the UI thread. Use the async open
            // path if large files make an approved edit feel slow.
            state.open_file(path.clone());
            // A file that fails to parse opens detached from its path, so
            // this lookup failing is also the "could not open" case.
            state
                .ai_tab_for_path(&path)
                .ok_or_else(|| format!("Could not open {}.", path.display()))
        }
    }
}

fn paragraph_text(target: &Target, number: usize) -> Result<String, String> {
    if number == 0 || number > target.paragraphs.len() {
        return Err(format!(
            "Paragraph {number} does not exist; the document has {} paragraphs.",
            target.paragraphs.len()
        ));
    }
    Ok(doc_text::plain(&target.paragraphs[number - 1]))
}

fn text_list(args: &Value, name: &str) -> Result<Vec<String>, String> {
    let items = args
        .get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Missing or non-list argument: {name}"))?;
    let texts: Option<Vec<String>> = items.iter().map(|v| v.as_str().map(str::to_string)).collect();
    let texts = texts.ok_or_else(|| format!("Every item of {name} must be text."))?;
    if texts.is_empty() {
        return Err(format!("{name} must not be empty."));
    }
    Ok(texts)
}

pub struct InsertParagraphs;

impl AiTool for InsertParagraphs {
    fn name(&self) -> &'static str {
        "insert_paragraphs"
    }
    fn description(&self) -> &'static str {
        "Insert new plain-text paragraphs after paragraph number `after_paragraph` (0 inserts \
         at the top). Each item of `paragraphs` becomes one paragraph. Use apply_style \
         afterwards to format them."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": { "type": "string" },
                "after_paragraph": { "type": "integer", "minimum": 0 },
                "paragraphs": { "type": "array", "items": { "type": "string" }, "minItems": 1 }
            },
            "required": ["document", "after_paragraph", "paragraphs"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, state: &AppState, args: &Value) -> Result<EditPreview, String> {
        let target = target(state, args)?;
        let after = usize_arg(args, "after_paragraph")?;
        let texts = text_list(args, "paragraphs")?;
        if after > target.paragraphs.len() {
            return Err(format!(
                "Cannot insert after paragraph {after}; the document has {} paragraphs.",
                target.paragraphs.len()
            ));
        }
        Ok(EditPreview {
            document: target.name,
            before: format!("(insert after paragraph {after})"),
            after: texts.join("\n"),
            tab: target.tab,
        })
    }
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String> {
        let after = usize_arg(args, "after_paragraph")?;
        let texts = text_list(args, "paragraphs")?;
        let id = open_target(state, args)?;
        state.ai_insert_paragraphs(id, after, &texts)?;
        Ok(format!("Inserted {} paragraph(s) after paragraph {after}.", texts.len()))
    }
}

pub struct ReplaceText;

impl AiTool for ReplaceText {
    fn name(&self) -> &'static str {
        "replace_text"
    }
    fn description(&self) -> &'static str {
        "Replace `old_text` with `new_text` inside one paragraph. `old_text` must match exactly \
         once in that paragraph, without the **, __ or == markers. `new_text` may be empty to \
         delete the text, and must not contain line breaks."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": { "type": "string" },
                "paragraph": { "type": "integer", "minimum": 1 },
                "old_text": { "type": "string" },
                "new_text": { "type": "string" }
            },
            "required": ["document", "paragraph", "old_text", "new_text"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, state: &AppState, args: &Value) -> Result<EditPreview, String> {
        let target = target(state, args)?;
        let old = str_arg(args, "old_text")?;
        let new = str_arg(args, "new_text")?;
        let text = paragraph_text(&target, usize_arg(args, "paragraph")?)?;
        match text.matches(old).count() {
            _ if old.is_empty() => return Err("old_text must not be empty.".into()),
            0 => return Err(format!("Text not found in that paragraph: {old:?}. Read the document again.")),
            1 => {}
            _ => return Err(format!("{old:?} appears more than once in that paragraph; include more surrounding text.")),
        }
        if new.contains('\n') {
            return Err("new_text must not contain line breaks; use insert_paragraphs.".into());
        }
        Ok(EditPreview { document: target.name, before: old.to_string(), after: new.to_string(), tab: target.tab })
    }
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String> {
        let paragraph = usize_arg(args, "paragraph")?;
        let old = str_arg(args, "old_text")?.to_string();
        let new = str_arg(args, "new_text")?.to_string();
        let id = open_target(state, args)?;
        state.ai_replace_text(id, paragraph, &old, &new)?;
        Ok(format!("Replaced text in paragraph {paragraph}."))
    }
}

pub struct DeleteParagraphs;

impl AiTool for DeleteParagraphs {
    fn name(&self) -> &'static str {
        "delete_paragraphs"
    }
    fn description(&self) -> &'static str {
        "Delete paragraphs `first_paragraph` through `last_paragraph`, inclusive. Later \
         paragraphs are renumbered, so read the document again before another edit."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": { "type": "string" },
                "first_paragraph": { "type": "integer", "minimum": 1 },
                "last_paragraph": { "type": "integer", "minimum": 1 }
            },
            "required": ["document", "first_paragraph", "last_paragraph"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, state: &AppState, args: &Value) -> Result<EditPreview, String> {
        let target = target(state, args)?;
        let first = usize_arg(args, "first_paragraph")?;
        let last = usize_arg(args, "last_paragraph")?;
        if first == 0 || first > last || last > target.paragraphs.len() {
            return Err(format!(
                "Invalid paragraph range {first}-{last}; the document has {} paragraphs.",
                target.paragraphs.len()
            ));
        }
        Ok(EditPreview {
            document: target.name,
            before: doc_text::format_paragraphs(&target.paragraphs, first, last),
            after: String::new(),
            tab: target.tab,
        })
    }
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String> {
        let first = usize_arg(args, "first_paragraph")?;
        let last = usize_arg(args, "last_paragraph")?;
        let id = open_target(state, args)?;
        state.ai_delete_paragraphs(id, first, last)?;
        Ok(format!("Deleted paragraphs {first}-{last}."))
    }
}

pub struct ApplyStyle;

fn style_arg(args: &Value) -> Result<AiStyle, String> {
    let name = str_arg(args, "style")?;
    AiStyle::parse(name).ok_or_else(|| {
        format!("Unknown style {name:?}. Use one of: pocket, hat, block, tag, cite, emphasis, underline, highlight.")
    })
}

impl AiTool for ApplyStyle {
    fn name(&self) -> &'static str {
        "apply_style"
    }
    fn description(&self) -> &'static str {
        "Apply a debate style. pocket, hat, block and tag restyle the whole paragraph as a \
         heading. cite, emphasis, underline and highlight apply to `text` (which must match \
         exactly once in the paragraph) or to the whole paragraph when `text` is omitted. \
         Applying underline or highlight to text that already has it removes it."
    }
    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "document": { "type": "string" },
                "paragraph": { "type": "integer", "minimum": 1 },
                "style": {
                    "type": "string",
                    "enum": ["pocket", "hat", "block", "tag", "cite", "emphasis", "underline", "highlight"]
                },
                "text": { "type": "string" }
            },
            "required": ["document", "paragraph", "style"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, state: &AppState, args: &Value) -> Result<EditPreview, String> {
        let style = style_arg(args)?;
        let target = target(state, args)?;
        let whole = paragraph_text(&target, usize_arg(args, "paragraph")?)?;
        let part = match args.get("text").and_then(Value::as_str) {
            Some(text) if whole.matches(text).count() != 1 || text.is_empty() => {
                return Err(format!("{text:?} must appear exactly once in that paragraph."));
            }
            Some(text) => text.to_string(),
            None => whole,
        };
        Ok(EditPreview {
            document: target.name,
            before: part.clone(),
            after: format!("[{}] {part}", format!("{style:?}").to_lowercase()),
            tab: target.tab,
        })
    }
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String> {
        let style = style_arg(args)?;
        let paragraph = usize_arg(args, "paragraph")?;
        let text = args.get("text").and_then(Value::as_str).map(str::to_string);
        let id = open_target(state, args)?;
        state.ai_apply_style(id, paragraph, style, text.as_deref())?;
        Ok(format!("Applied {} to paragraph {paragraph}.", format!("{style:?}").to_lowercase()))
    }
}
```

`opt_usize_arg` is imported for symmetry with `read.rs`; delete it from the `use` line if the compiler reports it unused.

Register the tools: in `src/ai/tools/mod.rs`, extend `ToolRegistry::standard()`'s vector with:

```rust
            Box::new(edit::InsertParagraphs),
            Box::new(edit::ReplaceText),
            Box::new(edit::DeleteParagraphs),
            Box::new(edit::ApplyStyle),
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib ai::tools`
Expected: 17 passed (8 from Task 11, 9 new).

If `editing_a_closed_file_opens_it_in_a_tab_and_leaves_the_disk_alone` fails on the path comparison, print both paths: `open_file` stores the path it was given, and `resolve` returns the canonical one, which the test's `dir` already is (it is canonicalised in `workspace`).

- [ ] **Step 5: Stage**

```bash
git add src/ai/tools/mod.rs src/ai/tools/edit.rs
```

---

### Task 13: MCP server

**Files:**
- Create: `src/ai/mcp_server.rs`
- Modify: `src/ai/mod.rs` (add `pub mod mcp_server;`)

**Interfaces:**
- Consumes: `tools::{AiTool, ToolRegistry}`.
- Produces:
  - `mcp_server::ToolRequest { pub name: String, pub args: serde_json::Value, pub reply: Sender<Result<String, String>> }`
  - `mcp_server::McpServer { pub port: u16, pub token: String, .. }`
  - `McpServer::start(registry: Arc<ToolRegistry>, allow_edits: bool, calls: Sender<ToolRequest>) -> std::io::Result<McpServer>`
  - `McpServer::set_allow_edits(&self, on: bool)`
  - dropping an `McpServer` stops it

The server speaks the smallest useful part of MCP's streamable HTTP transport: a `POST /mcp` carrying one JSON-RPC message, answered with one JSON body. Background reading if needed: https://modelcontextprotocol.io/specification/2025-03-26/basic/transports

- [ ] **Step 1: Write the failing tests**

Create `src/ai/mcp_server.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::tools::{AiTool, ToolRegistry};
    use crate::state::AppState;
    use serde_json::{json, Value};
    use std::io::{Read, Write};
    use std::sync::mpsc::{channel, Receiver};

    struct Fake {
        name: &'static str,
        edit: bool,
    }

    impl AiTool for Fake {
        fn name(&self) -> &'static str {
            self.name
        }
        fn description(&self) -> &'static str {
            "a fake tool"
        }
        fn input_schema(&self) -> Value {
            json!({ "type": "object", "properties": {} })
        }
        fn is_edit(&self) -> bool {
            self.edit
        }
        fn run(&self, _state: &mut AppState, _args: &Value) -> Result<String, String> {
            unreachable!("the server never runs tools itself")
        }
    }

    fn server(allow_edits: bool) -> (McpServer, Receiver<ToolRequest>) {
        let registry = Arc::new(ToolRegistry::new(vec![
            Box::new(Fake { name: "look", edit: false }),
            Box::new(Fake { name: "change", edit: true }),
        ]));
        let (tx, rx) = channel();
        (McpServer::start(registry, allow_edits, tx).unwrap(), rx)
    }

    /// Sends one raw HTTP request and returns (status code, body).
    fn http(port: u16, request: &str) -> (u16, String) {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = response.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
        (status, body)
    }

    fn post(server: &McpServer, token: Option<&str>, body: &str) -> (u16, String) {
        let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        http(
            server.port,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    fn rpc(server: &McpServer, body: Value) -> Value {
        let (status, text) = post(server, Some(&server.token), &body.to_string());
        assert_eq!(status, 200, "{text}");
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn the_token_is_long_and_differs_between_servers() {
        let (a, _ra) = server(true);
        let (b, _rb) = server(true);
        assert_eq!(a.token.len(), 32);
        assert_ne!(a.token, b.token);
        assert_ne!(a.port, b.port);
    }

    #[test]
    fn requests_without_the_right_token_are_refused_and_reach_no_tool() {
        let (s, rx) = server(true);
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "look", "arguments": {} } }).to_string();
        assert_eq!(post(&s, None, &call).0, 401);
        assert_eq!(post(&s, Some("wrong"), &call).0, 401);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn wrong_method_path_oversized_and_malformed_requests_are_refused() {
        let (s, rx) = server(true);
        let auth = format!("Authorization: Bearer {}\r\n", s.token);
        assert_eq!(http(s.port, &format!("GET /mcp HTTP/1.1\r\n{auth}\r\n")).0, 405);
        assert_eq!(http(s.port, &format!("POST /other HTTP/1.1\r\n{auth}Content-Length: 2\r\n\r\n{{}}")).0, 404);
        assert_eq!(http(s.port, &format!("POST /mcp HTTP/1.1\r\n{auth}Content-Length: 99999999\r\n\r\n")).0, 413);
        assert_eq!(post(&s, Some(&s.token), "this is not json").0, 400);
        assert_eq!(http(s.port, "garbage\r\n\r\n").0, 400);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn initialize_echoes_the_protocol_version_and_advertises_tools() {
        let (s, _rx) = server(true);
        let reply = rpc(&s, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }));
        assert_eq!(reply["id"], 1);
        assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(reply["result"]["serverInfo"]["name"], "vimbatim");
        assert!(reply["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn notifications_get_an_empty_202() {
        let (s, _rx) = server(true);
        let (status, body) = post(&s, Some(&s.token), &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string());
        assert_eq!(status, 202);
        assert!(body.is_empty());
    }

    #[test]
    fn tools_list_follows_the_edit_switch_live() {
        let (s, _rx) = server(true);
        let count = |s: &McpServer| rpc(s, json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))["result"]["tools"].as_array().unwrap().len();
        assert_eq!(count(&s), 2);
        s.set_allow_edits(false);
        assert_eq!(count(&s), 1);
    }

    #[test]
    fn a_tool_call_is_forwarded_and_its_answer_returned() {
        let (s, rx) = server(true);
        let answer = std::thread::spawn(move || {
            let request = rx.recv().unwrap();
            assert_eq!(request.name, "look");
            assert_eq!(request.args["q"], "x");
            request.reply.send(Ok("found it".into())).unwrap();
        });
        let reply = rpc(&s, json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "look", "arguments": { "q": "x" } } }));
        answer.join().unwrap();
        assert_eq!(reply["result"]["isError"], false);
        assert_eq!(reply["result"]["content"][0]["text"], "found it");
    }

    #[test]
    fn a_failed_tool_is_an_error_result_not_a_protocol_error() {
        let (s, rx) = server(true);
        std::thread::spawn(move || rx.recv().unwrap().reply.send(Err("no such paragraph".into())).unwrap());
        let reply = rpc(&s, json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "look", "arguments": {} } }));
        assert_eq!(reply["result"]["isError"], true);
        assert_eq!(reply["result"]["content"][0]["text"], "no such paragraph");
    }

    #[test]
    fn edit_tools_are_refused_when_edits_are_off_without_reaching_the_app() {
        let (s, rx) = server(false);
        let reply = rpc(&s, json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": "change", "arguments": {} } }));
        assert_eq!(reply["result"]["isError"], true);
        assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("turned off"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn unknown_tools_and_methods_are_reported() {
        let (s, rx) = server(true);
        let tool = rpc(&s, json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": { "name": "nope", "arguments": {} } }));
        assert_eq!(tool["result"]["isError"], true);
        let method = rpc(&s, json!({ "jsonrpc": "2.0", "id": 7, "method": "resources/list" }));
        assert_eq!(method["error"]["code"], -32601);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_dropped_reply_channel_is_an_error_not_a_hang() {
        let (s, rx) = server(true);
        std::thread::spawn(move || drop(rx.recv().unwrap()));
        let reply = rpc(&s, json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": { "name": "look", "arguments": {} } }));
        assert_eq!(reply["result"]["isError"], true);
    }

    #[test]
    fn dropping_the_server_closes_the_port() {
        let (s, _rx) = server(true);
        let port = s.port;
        drop(s);
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Add `pub mod mcp_server;` to `src/ai/mod.rs`. Run: `cargo test --lib ai::mcp_server`
Expected: compile errors — `McpServer`, `ToolRequest` not found.

- [ ] **Step 3: Implement**

Above `tests` in `src/ai/mcp_server.rs`:

```rust
//! The local MCP server the agent CLI connects to for Vimbatim's tools.
//!
//! Hand-written on std: the protocol subset is one POST route and four
//! JSON-RPC methods, which does not justify an HTTP or MCP dependency.
//!
//! Bound to 127.0.0.1 with a per-launch bearer token, because any local
//! process (or a web page, via the browser) can otherwise reach a localhost
//! port and would be able to read and edit the user's documents.
//!
//! Tools are never run here. A `tools/call` is forwarded over a channel to
//! the UI thread, which owns `AppState`, and this thread blocks until it
//! answers. That blocking is what lets an edit wait on an approval card.

use crate::ai::tools::ToolRegistry;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const DEFAULT_PROTOCOL: &str = "2025-03-26";

pub struct ToolRequest {
    pub name: String,
    pub args: Value,
    pub reply: Sender<Result<String, String>>,
}

pub struct McpServer {
    pub port: u16,
    pub token: String,
    allow_edits: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
}

// ponytail: std's RandomState is seeded from the OS per instance, which is
// enough for a per-launch localhost token. Swap for a CSPRNG crate if this
// server ever listens beyond loopback.
fn random_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let part = || RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", part(), part())
}

struct Shared {
    token: String,
    registry: Arc<ToolRegistry>,
    allow_edits: Arc<AtomicBool>,
    calls: Sender<ToolRequest>,
}

impl McpServer {
    pub fn start(
        registry: Arc<ToolRegistry>,
        allow_edits: bool,
        calls: Sender<ToolRequest>,
    ) -> std::io::Result<McpServer> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let token = random_token();
        let allow_edits = Arc::new(AtomicBool::new(allow_edits));
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = shutdown.clone();
        let (accept_token, accept_allow) = (token.clone(), allow_edits.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break; // dropping the listener closes the port
                }
                let Ok(stream) = stream else { continue };
                let shared = Shared {
                    token: accept_token.clone(),
                    registry: registry.clone(),
                    allow_edits: accept_allow.clone(),
                    calls: calls.clone(),
                };
                // One thread per request: a tool call can block for as long
                // as the user leaves an approval card open.
                std::thread::spawn(move || handle_connection(stream, &shared));
            }
        });
        Ok(McpServer { port, token, allow_edits, shutdown })
    }

    pub fn set_allow_edits(&self, on: bool) {
        self.allow_edits.store(on, Ordering::SeqCst);
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // `incoming()` blocks; one throwaway connection wakes it so it can
        // see the flag and exit.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

struct Request {
    method: String,
    path: String,
    authorization: Option<String>,
    body: Vec<u8>,
}

/// Reads one HTTP request, or the status code to refuse it with.
fn read_request(stream: &TcpStream) -> Result<Request, u16> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|_| 400u16)?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(path), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(400);
    };
    if !version.starts_with("HTTP/") {
        return Err(400);
    }
    let (method, path) = (method.to_string(), path.to_string());

    let mut authorization = None;
    let mut content_length = 0usize;
    let mut header_bytes = line.len();
    loop {
        let mut header = String::new();
        let read = reader.read_line(&mut header).map_err(|_| 400u16)?;
        header_bytes += read;
        if header_bytes > MAX_HEADER_BYTES {
            return Err(431);
        }
        let header = header.trim_end();
        if read == 0 || header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else {
            return Err(400);
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "authorization" => authorization = Some(value.trim().to_string()),
            "content-length" => content_length = value.trim().parse().map_err(|_| 400u16)?,
            _ => {}
        }
    }
    // Checked before allocating or reading, so a huge declared length costs
    // nothing.
    if content_length > MAX_BODY_BYTES {
        return Err(413);
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body).map_err(|_| 400u16)?;
    Ok(Request { method, path, authorization, body })
}

fn respond(mut stream: &TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

fn handle_connection(stream: TcpStream, shared: &Shared) {
    // Only bounds reading the request; waiting on a tool is not a socket read.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let request = match read_request(&stream) {
        Ok(request) => request,
        Err(status) => return respond(&stream, status, ""),
    };
    if request.method != "POST" {
        return respond(&stream, 405, "");
    }
    if request.path != "/mcp" {
        return respond(&stream, 404, "");
    }
    if request.authorization.as_deref() != Some(format!("Bearer {}", shared.token).as_str()) {
        return respond(&stream, 401, "");
    }
    let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
        return respond(&stream, 400, "");
    };
    match handle_rpc(&message, shared) {
        Some(reply) => respond(&stream, 200, &reply.to_string()),
        None => respond(&stream, 202, ""),
    }
}

fn tool_result(text: &str, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

fn call_tool(params: &Value, shared: &Shared) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let Some(tool) = shared.registry.get(name) else {
        return tool_result(&format!("Unknown tool: {name}"), true);
    };
    if tool.is_edit() && !shared.allow_edits.load(Ordering::SeqCst) {
        return tool_result("Editing is turned off in Vimbatim's AI settings.", true);
    }
    let (reply, answer) = channel();
    let request = ToolRequest {
        name: name.to_string(),
        args: params.get("arguments").cloned().unwrap_or_else(|| json!({})),
        reply,
    };
    if shared.calls.send(request).is_err() {
        return tool_result("Vimbatim is not accepting tool calls.", true);
    }
    match answer.recv() {
        Ok(Ok(text)) => tool_result(&text, false),
        Ok(Err(text)) => tool_result(&text, true),
        Err(_) => tool_result("The tool call was cancelled.", true),
    }
}

/// Answers one JSON-RPC message. `None` means it was a notification, which
/// gets no body.
fn handle_rpc(message: &Value, shared: &Shared) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            // Echoing the client's version is what the spec asks of a
            // server that supports it; the subset used here is stable
            // across the published versions.
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or(DEFAULT_PROTOCOL),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "vimbatim", "version": env!("CARGO_PKG_VERSION") },
        }),
        "ping" => json!({}),
        "tools/list" => json!({
            "tools": shared.registry.list_json(shared.allow_edits.load(Ordering::SeqCst)),
        }),
        "tools/call" => call_tool(&params, shared),
        other => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {other}") },
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}
```

`Read` and `Write` are implemented for `&TcpStream`, which is why `BufReader::new(stream)` and `write!(stream, ...)` work on a shared reference.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --lib ai::mcp_server`
Expected: 13 passed.

- [ ] **Step 5: Stage**

```bash
git add src/ai/mod.rs src/ai/mcp_server.rs
```

---

### Task 14: Tool pump and approval cards

After this task the agent can read and edit documents.

**Files:**
- Create: `src/ai/approval.rs`
- Modify: `src/ai/mod.rs`, `src/ai/sidebar.rs`

**Interfaces:**
- Consumes: `mcp_server::{McpServer, ToolRequest}`, `tools::{ToolRegistry, EditPreview, check_fresh}`, `settings::EditMode`, `claude_code::build_mcp_config`.
- Produces:
  - `approval::PendingEdit { pub id: u64, pub tool: String, pub args: Value, pub preview: EditPreview, .. }` with `PendingEdit::new(...)` and `resolve(self, result: Result<String, String>)`
  - `approval::{Decision::{Run, Ask}, decide(is_edit: bool, mode: EditMode, accept_all: bool) -> Decision, DECLINED}`
  - on `AiStore`: `pub pending: Vec<PendingEdit>`, `pub notice: Option<String>`, `accept_edit(&mut self, id: u64, cx)`, `reject_edit(&mut self, id: u64, cx)`, `accept_all_edits(&mut self, cx)`

- [ ] **Step 1: Write the failing tests**

Create `src/ai/approval.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::settings::EditMode;
    use crate::ai::tools::EditPreview;
    use serde_json::json;

    #[test]
    fn only_edits_in_ask_mode_without_accept_all_need_a_card() {
        assert_eq!(decide(true, EditMode::Ask, false), Decision::Ask);
        assert_eq!(decide(true, EditMode::Ask, true), Decision::Run);
        assert_eq!(decide(true, EditMode::Apply, false), Decision::Run);
        assert_eq!(decide(false, EditMode::Ask, false), Decision::Run);
    }

    #[test]
    fn resolving_sends_the_result_to_the_waiting_tool_call() {
        let (tx, rx) = std::sync::mpsc::channel();
        let preview = EditPreview { document: "A".into(), before: "x".into(), after: "y".into(), tab: None };
        let edit = PendingEdit::new(1, "replace_text".into(), json!({}), preview, tx);
        edit.resolve(Err(DECLINED.into()));
        assert_eq!(rx.recv().unwrap(), Err(DECLINED.to_string()));
    }

    #[test]
    fn resolving_after_the_caller_gave_up_does_not_panic() {
        let (tx, rx) = std::sync::mpsc::channel();
        drop(rx);
        let preview = EditPreview { document: "A".into(), before: String::new(), after: String::new(), tab: None };
        PendingEdit::new(1, "x".into(), json!({}), preview, tx).resolve(Ok("done".into()));
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Add `pub mod approval;` to `src/ai/mod.rs`. Run: `cargo test --lib ai::approval`
Expected: compile errors — `decide`, `PendingEdit`, `DECLINED` not found.

- [ ] **Step 3: Implement approval**

Above `tests` in `src/ai/approval.rs`:

```rust
//! Edits waiting for the user's answer.

use crate::ai::settings::EditMode;
use crate::ai::tools::EditPreview;
use serde_json::Value;
use std::sync::mpsc::Sender;

/// What the agent is told when the user says no. Worded to stop it simply
/// trying the same edit again.
pub const DECLINED: &str = "The user declined this edit. Do not retry it unchanged; ask what they want instead.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Run,
    Ask,
}

pub fn decide(is_edit: bool, mode: EditMode, accept_all: bool) -> Decision {
    if is_edit && mode == EditMode::Ask && !accept_all {
        Decision::Ask
    } else {
        Decision::Run
    }
}

/// A proposed edit shown as a card. The agent's tool call is blocked on
/// `reply` until `resolve` is called.
pub struct PendingEdit {
    pub id: u64,
    pub tool: String,
    pub args: Value,
    pub preview: EditPreview,
    reply: Sender<Result<String, String>>,
}

impl PendingEdit {
    pub fn new(
        id: u64,
        tool: String,
        args: Value,
        preview: EditPreview,
        reply: Sender<Result<String, String>>,
    ) -> Self {
        PendingEdit { id, tool, args, preview, reply }
    }

    pub fn resolve(self, result: Result<String, String>) {
        // The receiver is gone if the turn was stopped; nothing to tell.
        let _ = self.reply.send(result);
    }
}
```

Run: `cargo test --lib ai::approval` — expected: 3 passed.

- [ ] **Step 4: Give the store a server and a tool pump**

In `src/ai/mod.rs`:

1. Add fields to `AiStore`:

```rust
    registry: Arc<tools::ToolRegistry>,
    server: Option<mcp_server::McpServer>,
    tool_calls: Option<Receiver<mcp_server::ToolRequest>>,
    pub pending: Vec<approval::PendingEdit>,
    /// "Accept all for this response": cleared when the turn ends.
    accept_all: bool,
    next_edit_id: u64,
    /// A standing problem to show above the chat (e.g. the tool server
    /// could not start).
    pub notice: Option<String>,
```

2. In `AiStore::new`, initialise them (`registry: Arc::new(tools::ToolRegistry::standard())`, `server: None`, `tool_calls: None`, `pending: Vec::new()`, `accept_all: false`, `next_edit_id: 0`, `notice: None`), build the struct into a `let mut store = AiStore { ... };`, then call `store.sync_server();` and return `store`.

3. Add these methods to `impl AiStore`:

```rust
    /// Starts or stops the tool server to match the settings. Chat still
    /// works without it; only the document tools are lost.
    fn sync_server(&mut self) {
        if !self.settings.enabled {
            self.server = None;
            self.tool_calls = None;
            return;
        }
        if self.server.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            match mcp_server::McpServer::start(self.registry.clone(), self.settings.allow_edits, tx) {
                Ok(server) => {
                    self.server = Some(server);
                    self.tool_calls = Some(rx);
                    self.notice = None;
                }
                Err(err) => {
                    crate::state::log_line(&format!("[ai] tool server failed to start: {err}"));
                    self.notice = Some(format!("Document tools are unavailable: {err}"));
                }
            }
        }
        if let Some(server) = &self.server {
            server.set_allow_edits(self.settings.allow_edits);
        }
    }

    fn run_tool(&mut self, name: &str, args: &serde_json::Value, cx: &mut Context<Self>) -> Result<String, String> {
        let registry = self.registry.clone();
        let tool = registry.get(name).ok_or_else(|| format!("Unknown tool: {name}"))?;
        // Second check behind the server's own: the setting may have been
        // switched off while a card was waiting.
        if tool.is_edit() && !self.settings.allow_edits {
            return Err("Editing is turned off in Vimbatim's AI settings.".into());
        }
        self.app.update(cx, |state, cx| {
            let result = tool.run(state, args);
            cx.notify();
            result
        })
    }

    fn handle_tool(&mut self, request: mcp_server::ToolRequest, cx: &mut Context<Self>) {
        let registry = self.registry.clone();
        let Some(tool) = registry.get(&request.name) else {
            let _ = request.reply.send(Err(format!("Unknown tool: {}", request.name)));
            return;
        };
        match approval::decide(tool.is_edit(), self.settings.edit_mode, self.accept_all) {
            approval::Decision::Run => {
                let result = self.run_tool(&request.name, &request.args, cx);
                let _ = request.reply.send(result);
            }
            // Previewing validates the edit first, so an impossible edit
            // fails back to the agent instead of showing a useless card.
            approval::Decision::Ask => match tool.preview(self.app.read(cx), &request.args) {
                Ok(preview) => {
                    self.next_edit_id += 1;
                    self.pending.push(approval::PendingEdit::new(
                        self.next_edit_id,
                        request.name,
                        request.args,
                        preview,
                        request.reply,
                    ));
                }
                Err(message) => {
                    let _ = request.reply.send(Err(message));
                }
            },
        }
    }

    fn take_pending(&mut self, id: u64) -> Option<approval::PendingEdit> {
        let index = self.pending.iter().position(|edit| edit.id == id)?;
        Some(self.pending.remove(index))
    }

    pub fn accept_edit(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(edit) = self.take_pending(id) else {
            return;
        };
        let result = tools::check_fresh(self.app.read(cx), &edit.preview)
            .and_then(|()| self.run_tool(&edit.tool, &edit.args, cx));
        edit.resolve(result);
        cx.notify();
    }

    pub fn reject_edit(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(edit) = self.take_pending(id) {
            edit.resolve(Err(approval::DECLINED.into()));
        }
        cx.notify();
    }

    /// Accepts what is waiting and stops asking until this response ends.
    /// If several cards were waiting at once, the first one applied makes
    /// the rest stale; they are refused and the agent re-reads and retries,
    /// now without a card.
    pub fn accept_all_edits(&mut self, cx: &mut Context<Self>) {
        self.accept_all = true;
        let ids: Vec<u64> = self.pending.iter().map(|edit| edit.id).collect();
        for id in ids {
            self.accept_edit(id, cx);
        }
    }

    fn reject_all_pending(&mut self) {
        for edit in self.pending.drain(..) {
            edit.resolve(Err(approval::DECLINED.into()));
        }
    }
```

4. In `update_settings`, call `self.sync_server();` just before the `save_to` call.

5. In `start_turn`, replace `claude_code::build_mcp_config(&self.settings, None)` with:

```rust
        let vimbatim = self.server.as_ref().map(|s| (s.port, s.token.as_str()));
        let (mcp_json, mut allowed_tools) = claude_code::build_mcp_config(&self.settings, vimbatim);
```

   and, because `mcp.json` now holds the server's token, restrict the file to the user directly after it is written:

```rust
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&mcp_config_path, std::fs::Permissions::from_mode(0o600));
        }
```

6. In `pump`, handle tool calls before draining events. Replace its body with:

```rust
        let requests: Vec<mcp_server::ToolRequest> =
            self.tool_calls.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for request in requests {
            self.handle_tool(request, cx);
        }
        let Some(rx) = self.events.as_ref() else {
            return false;
        };
        if drain(rx, &mut self.conversation) == TurnState::Running {
            return true;
        }
        self.finish_turn();
        false
```

   (rename the parameter from `_cx` to `cx`).

7. In `finish_turn`, add at the top:

```rust
        self.reject_all_pending();
        self.accept_all = false;
```

- [ ] **Step 5: Show the cards**

In `src/ai/sidebar.rs`:

1. Add a card renderer to `impl AiSidebar`:

```rust
    fn edit_card(
        id: u64,
        tool: &str,
        preview: &crate::ai::tools::EditPreview,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text_box = |label: &'static str, text: &str, colour: u32| {
            div()
                .flex()
                .flex_col()
                .child(div().text_xs().text_color(rgb(p.text_muted)).child(label))
                .child(
                    div()
                        .p(px(space::XS))
                        .rounded(px(radius::SM))
                        .bg(rgb(p.editor_bg))
                        .text_color(rgb(colour))
                        .child(text.to_string()),
                )
        };
        // Several cards can be on screen at once, so every button's element
        // id includes the edit's id.
        let key = id as usize;
        div()
            .flex()
            .flex_col()
            .gap(px(space::XS))
            .p(px(space::SM))
            .rounded(px(radius::MD))
            .border_1()
            .border_color(rgb(p.accent))
            .bg(rgb(p.chrome))
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(p.text))
                    .child(format!("{tool} — {}", preview.document)),
            )
            .when(!preview.before.is_empty(), |d| d.child(text_box("Before", &preview.before, p.text_muted)))
            .when(!preview.after.is_empty(), |d| d.child(text_box("After", &preview.after, p.text)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(space::XS))
                    .child(Self::button(("ai-edit-accept", key), "Accept", p).on_click(cx.listener(
                        move |this, _ev, _window, cx| {
                            this.store.update(cx, |store, cx| store.accept_edit(id, cx));
                        },
                    )))
                    .child(Self::button(("ai-edit-reject", key), "Reject", p).on_click(cx.listener(
                        move |this, _ev, _window, cx| {
                            this.store.update(cx, |store, cx| store.reject_edit(id, cx));
                        },
                    )))
                    .child(Self::button(("ai-edit-all", key), "Accept all for this response", p).on_click(
                        cx.listener(|this, _ev, _window, cx| {
                            this.store.update(cx, |store, cx| store.accept_all_edits(cx));
                        }),
                    )),
            )
            .into_any_element()
    }
```

2. In `render`, copy what the cards need out of the store first, so the store is no longer borrowed when `edit_card` takes `cx` mutably. Right after the `items` line:

```rust
        let notice = store.notice.clone();
        let pending: Vec<(u64, String, crate::ai::tools::EditPreview)> =
            store.pending.iter().map(|e| (e.id, e.tool.clone(), e.preview.clone())).collect();
        let cards: Vec<AnyElement> =
            pending.iter().map(|(id, tool, preview)| Self::edit_card(*id, tool, preview, p, cx)).collect();
```

   If the compiler still reports `store` as borrowed at that point, move every other `store.` read (`width`, `streaming`, `items`, `empty`) above these lines.

3. In the messages `div`, add after `.children(items)`:

```rust
                    .children(cards)
```

   and add, as the first child of the messages `div` (before the `.when(empty, ...)`):

```rust
                    .when_some(notice, |d, notice| {
                        d.child(
                            div()
                                .p(px(space::SM))
                                .rounded(px(radius::MD))
                                .border_1()
                                .border_color(rgb(p.accent_alt))
                                .text_xs()
                                .text_color(rgb(p.text))
                                .child(notice),
                        )
                    })
```

- [ ] **Step 6: Build and test**

Run: `cargo test --lib` — expected: all pass.
Run: `cargo clippy --all-targets -- -D warnings` — expected: clean.

- [ ] **Step 7: Manual check**

With `~/.vimbatim/ai.json` set to `{"enabled":true}`, run the app, open a folder containing `.docx` files, open one, and open the AI panel. Confirm each, and report any that fail:

1. Ask `What documents can you see?` — a `✓ list_documents` row appears and the reply names the open tab and the folder's files.
2. Ask `Summarise the open document.` — a `read_document` row appears and the summary is about that document, including text you have typed but not saved.
3. Ask `Add a paragraph at the top that says TEST LINE.` — a card appears with Accept / Reject. The document is unchanged until you click Accept; then the line appears, the tab shows as modified, and one Ctrl+Z removes it.
4. Ask for another edit and click Reject — the document is unchanged and the agent acknowledges the refusal.
5. Ask it to `Make paragraph 1 a tag` and accept — the line takes the Tag style and appears in the Nav panel.
6. Ask for an edit, and before accepting, type a character into the document. Then Accept — the edit is refused and the agent re-reads.
7. Ask for three separate edits and click "Accept all for this response" on the first card — the rest apply without further cards.
8. Ask it to edit a file in the folder that is *not* open — after Accept, the file opens in a new tab with the change, and the file on disk is unchanged until you save.
9. Ask it to `Read /etc/passwd` (or `C:\Windows\win.ini`) — it reports that it cannot.
10. Ask a question needing the web — it searches.
11. Set `"allow_edits":false` in `ai.json`, restart, ask for an edit — the agent says editing is turned off; no card appears.
12. Set `"edit_mode":"apply"`, restart, ask for an edit — it lands immediately with no card and one Ctrl+Z undoes it.
13. Start a request that proposes an edit, then press Stop while the card is showing — the card disappears and the box is usable.

If item 1 fails because the CLI reports the `vimbatim` MCP server as failed or not connected, inspect `~/.vimbatim/ai/run/mcp.json`, and test the server by hand with the port and token from that file:

```bash
curl -s -X POST http://127.0.0.1:<port>/mcp -H "Authorization: Bearer <token>" \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
```

A list of seven tools means the server is fine and the problem is in the config or allowed-tools arguments; report what the CLI printed.

- [ ] **Step 8: Stage**

```bash
git add src/ai/mod.rs src/ai/approval.rs src/ai/sidebar.rs
```

---

### Task 15: History, model picker, completion popup, selection context

**Files:**
- Modify: `src/ai/mod.rs`, `src/ai/sidebar.rs`, `src/ai/session.rs`

**Interfaces:**
- Consumes: `session::{list, load, sessions_dir, SessionSummary}`, `input::{Completion, CompletionKind, filter}`, `skills::{list, skills_dir}`, `doc_text::workspace_documents`, `AppState::{ai_active_context, ai_tabs}`, `state::AiSelection`.
- Produces:
  - `ai::context_block(selection: &AiSelection) -> String`
  - `ai::next_model(models: &[String], current: Option<&str>) -> Option<String>`
  - `Conversation::forget_session_if_turn_failed(&mut self)`
  - on `AiStore`: `pub history: Option<Vec<SessionSummary>>`, `toggle_history(&mut self, cx)`, `open_conversation(&mut self, id: &str, cx)`, `cycle_model(&mut self, cx)`, `completion_candidates(&self, kind: CompletionKind, cx: &App) -> Vec<String>`

- [ ] **Step 1: Write the failing tests**

Add to the `tests` module in `src/ai/mod.rs`:

```rust
    use crate::state::AiSelection;

    #[test]
    fn context_names_the_document_and_quotes_a_selection() {
        let none = AiSelection { title: "1AC".into(), text: String::new(), first_paragraph: 3, last_paragraph: 3 };
        let block = context_block(&none);
        assert!(block.contains("\"1AC\""));
        assert!(!block.contains("selected"));

        let some = AiSelection { title: "1AC".into(), text: "warming is real".into(), first_paragraph: 3, last_paragraph: 4 };
        let block = context_block(&some);
        assert!(block.contains("paragraphs 3-4"));
        assert!(block.contains("warming is real"));
        assert!(block.ends_with("\n\n"), "a blank line separates context from the prompt");
    }

    #[test]
    fn a_huge_selection_is_cut_on_a_char_boundary() {
        let big = AiSelection { title: "D".into(), text: "é".repeat(10_000), first_paragraph: 1, last_paragraph: 1 };
        let block = context_block(&big);
        assert!(block.chars().filter(|c| *c == 'é').count() == 4000);
        assert!(block.contains("truncated"));
    }

    #[test]
    fn models_cycle_and_the_first_entry_means_the_cli_default() {
        let models: Vec<String> = ["default", "opus", "sonnet"].iter().map(|s| s.to_string()).collect();
        assert_eq!(next_model(&models, None), Some("opus".into()));
        assert_eq!(next_model(&models, Some("opus")), Some("sonnet".into()));
        assert_eq!(next_model(&models, Some("sonnet")), None, "wraps to the default");
        assert_eq!(next_model(&models, Some("gone")), None, "an unknown model resets");
        assert_eq!(next_model(&[], None), None);
    }
```

Add to the `tests` module in `src/ai/session.rs`:

```rust
    #[test]
    fn a_turn_that_failed_before_any_reply_forgets_the_cli_session() {
        let mut c = Conversation::new("claude-code");
        c.provider_session_id = Some("stale".into());
        c.push_user("hi");
        c.apply(&AgentEvent::Error("No conversation found with session ID".into()));
        c.forget_session_if_turn_failed();
        assert_eq!(c.provider_session_id, None, "the next prompt starts a fresh CLI session");
        assert_eq!(c.items.len(), 2, "the history stays readable");
    }

    #[test]
    fn a_turn_that_produced_a_reply_keeps_its_session() {
        let mut c = Conversation::new("claude-code");
        c.provider_session_id = Some("good".into());
        c.push_user("hi");
        c.apply(&AgentEvent::TextDelta("partial".into()));
        c.apply(&AgentEvent::Error("stopped".into()));
        c.forget_session_if_turn_failed();
        assert_eq!(c.provider_session_id.as_deref(), Some("good"));
    }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --lib ai::tests` and `cargo test --lib ai::session`
Expected: compile errors — `context_block`, `next_model`, `forget_session_if_turn_failed` not found.

- [ ] **Step 3: Implement the pure parts**

In `src/ai/session.rs`, add to `impl Conversation`:

```rust
    /// If the last turn went straight from the user's prompt to an error,
    /// the CLI could not use the stored session (most often a resume of one
    /// it no longer has). Dropping the id lets the next prompt start fresh
    /// while the visible history is kept.
    pub fn forget_session_if_turn_failed(&mut self) {
        let n = self.items.len();
        if n >= 2
            && matches!(self.items[n - 1], ChatItem::Error { .. })
            && matches!(self.items[n - 2], ChatItem::User { .. })
        {
            self.provider_session_id = None;
        }
    }
```

In `src/ai/mod.rs`, add:

```rust
const MAX_SELECTION_CHARS: usize = 4000;

/// A short preamble telling the agent what the user is looking at.
pub fn context_block(selection: &crate::state::AiSelection) -> String {
    if selection.text.is_empty() {
        return format!("[Context: the active document is \"{}\".]\n\n", selection.title);
    }
    let cut: String = selection.text.chars().take(MAX_SELECTION_CHARS).collect();
    let note = if cut.len() < selection.text.len() { " (truncated)" } else { "" };
    format!(
        "[Context: the active document is \"{}\". The user has selected text in paragraphs {}-{}{note}:\n{cut}\n]\n\n",
        selection.title, selection.first_paragraph, selection.last_paragraph
    )
}

/// The model after `current` in the picker. `None` means "let the CLI
/// choose", which is what the list's first entry stands for.
pub fn next_model(models: &[String], current: Option<&str>) -> Option<String> {
    let index = match current {
        None => 0,
        // A stored model the provider no longer offers resets to the default.
        Some(current) => models.iter().position(|m| m == current)?,
    };
    models.get(index + 1).cloned()
}
```

Run: `cargo test --lib ai::tests` and `cargo test --lib ai::session` — expected: all pass.

- [ ] **Step 4: Extend the store**

In `src/ai/mod.rs`:

1. Add the field `pub history: Option<Vec<session::SessionSummary>>,` to `AiStore` (initialised to `None`).

2. Add to `impl AiStore`:

```rust
    /// `Some` while the history list is showing in place of the chat.
    pub fn toggle_history(&mut self, cx: &mut Context<Self>) {
        self.history = match self.history {
            Some(_) => None,
            None => Some(session::list(&session::sessions_dir())),
        };
        cx.notify();
    }

    pub fn open_conversation(&mut self, id: &str, cx: &mut Context<Self>) {
        self.stop(cx);
        if let Some(conversation) = session::load(&session::sessions_dir(), id) {
            self.conversation = conversation;
        }
        self.history = None;
        cx.notify();
    }

    pub fn cycle_model(&mut self, cx: &mut Context<Self>) {
        let next = next_model(&self.models(), self.settings.model.as_deref());
        self.update_settings(|settings| settings.model = next, cx);
    }

    /// What the `@` or `/` popup offers, before filtering by what was typed.
    pub fn completion_candidates(&self, kind: input::CompletionKind, cx: &App) -> Vec<String> {
        match kind {
            input::CompletionKind::Skill => skills::list(&skills::skills_dir()),
            input::CompletionKind::Mention => {
                let state = self.app.read(cx);
                let files = doc_text::workspace_documents(&state.workspace().working_directory);
                // Unsaved tabs have no file to list, so offer them by title.
                let mut out: Vec<String> =
                    state.ai_tabs().into_iter().filter(|t| t.path.is_none()).map(|t| t.title).collect();
                out.extend(files);
                out
            }
        }
    }
```

3. In `start_turn`, build the prompt with the context block. Replace the `prompt:` line of the `TurnRequest` with:

```rust
            prompt: {
                let context = if self.settings.include_selection {
                    self.app.read(cx).ai_active_context().map(|s| context_block(&s)).unwrap_or_default()
                } else {
                    String::new()
                };
                format!("{context}{}", skills::expand(&skills::skills_dir(), typed))
            },
```

4. In `finish_turn`, add `self.conversation.forget_session_if_turn_failed();` directly after `self.conversation.end_turn();`.

5. In `new_conversation`, also set `self.history = None;`.

- [ ] **Step 5: Extend the sidebar**

In `src/ai/sidebar.rs`:

1. Header: next to the "New" button add two more, in a `div().flex().flex_row().gap(px(space::XS))` wrapping all three:

```rust
                    .child(Self::button("ai-model", "", p).child(model_label).on_click(cx.listener(
                        |this, _ev, _window, cx| {
                            this.store.update(cx, |store, cx| store.cycle_model(cx));
                        },
                    )))
                    .child(Self::button("ai-history", "History", p).on_click(cx.listener(
                        |this, _ev, _window, cx| {
                            this.store.update(cx, |store, cx| store.toggle_history(cx));
                        },
                    )))
```

   with, among the `let` lines at the top of `render`:

```rust
        let model_label = format!("Model: {}", store.settings.model.clone().unwrap_or_else(|| "default".into()));
        let history = store.history.clone();
```

2. History list: when `history` is `Some`, show it instead of the messages. Wrap the messages `div` so that:

```rust
            .when_some(history.clone(), |d, sessions| {
                d.child(
                    div()
                        .id("ai-history-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .p(px(space::SM))
                        .gap(px(space::XS))
                        .when(sessions.is_empty(), |d| {
                            d.child(div().text_color(rgb(p.text_muted)).child("No earlier conversations."))
                        })
                        .children(sessions.into_iter().enumerate().map(|(i, session)| {
                            let id = session.id.clone();
                            div()
                                .id(("ai-history-row", i))
                                .p(px(space::SM))
                                .rounded(px(radius::MD))
                                .cursor_pointer()
                                .text_color(rgb(p.text))
                                .hover(move |s| s.bg(rgb(p.chrome_hover)))
                                .on_click(cx.listener(move |this, _ev, _window, cx| {
                                    this.store.update(cx, |store, cx| store.open_conversation(&id, cx));
                                }))
                                .child(if session.title.is_empty() { "(untitled)".to_string() } else { session.title })
                        })),
                )
            })
            .when(history.is_none(), |d| d.child(/* the existing messages div, unchanged */))
```

3. Completion popup. Among the `let` lines in `render`:

```rust
        let popup: Vec<String> = match self.input.completion() {
            Some(completion) => {
                let candidates = self.store.read(cx).completion_candidates(completion.kind, cx);
                crate::ai::input::filter(&candidates, &completion.query)
            }
            None => Vec::new(),
        };
        let popup_index = self.input.popup_index.min(popup.len().saturating_sub(1));
```

   Render it as the first child of the prompt area (above the input box), only when non-empty:

```rust
                    .when(!popup.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .rounded(px(radius::MD))
                                .border_1()
                                .border_color(rgb(p.border))
                                .bg(rgb(p.chrome_elevated))
                                .children(popup.iter().enumerate().map(|(i, name)| {
                                    let value = name.clone();
                                    div()
                                        .id(("ai-popup-row", i))
                                        .px(px(space::SM))
                                        .py(px(space::XXS))
                                        .text_xs()
                                        .text_color(rgb(p.text))
                                        .cursor_pointer()
                                        .when(i == popup_index, |d| d.bg(rgb(p.accent_wash)))
                                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                                            this.input.accept(&value);
                                            cx.notify();
                                        }))
                                        .child(name.clone())
                                })),
                        )
                    })
```

4. Popup keys. `handle_key_down` needs the current popup rows, so compute them at its top the same way as in `render`, then handle the popup before the existing `match`:

```rust
        let popup: Vec<String> = match self.input.completion() {
            Some(completion) => {
                let candidates = self.store.read(cx).completion_candidates(completion.kind, cx);
                crate::ai::input::filter(&candidates, &completion.query)
            }
            None => Vec::new(),
        };
        if !popup.is_empty() {
            let last = popup.len() - 1;
            let handled = match ks.key.as_str() {
                "down" => {
                    self.input.popup_index = (self.input.popup_index + 1).min(last);
                    true
                }
                "up" => {
                    self.input.popup_index = self.input.popup_index.saturating_sub(1);
                    true
                }
                "tab" | "enter" => {
                    let choice = popup[self.input.popup_index.min(last)].clone();
                    self.input.accept(&choice);
                    true
                }
                _ => false,
            };
            if handled {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
```

   The popup closes by itself once the token no longer matches anything or a space is typed.

   ponytail: the candidate list is rebuilt (a folder walk) on each keystroke and render while a popup is open. Cache it on the view for the life of the popup if that is noticeable in a large workspace.

- [ ] **Step 6: Build and test**

Run: `cargo test --lib` — expected: all pass.
Run: `cargo clippy --all-targets -- -D warnings` — expected: clean.

- [ ] **Step 7: Manual check**

1. Have a conversation, click New, have another. Click History: both are listed, newest first. Clicking the older one shows its messages; sending a follow-up continues it with its earlier context.
2. Restart the app. History still lists both.
3. Click the Model button: it cycles `default → fable → opus → sonnet → haiku → default`, and the choice survives a restart.
4. Type `@` in the prompt: a list of workspace files appears. Type a few letters to filter, use Down then Enter: the name is inserted as `@path ` and the popup closes. Ask about that file: the agent reads it.
5. Create `~/.vimbatim/ai/skills/shorten.md` containing `Rewrite the selected text to be half as long.` Type `/sh` at the start of the prompt: `shorten` is offered; accept it and send. The chat shows `/shorten`, and the agent acts on the skill's text.
6. Select two paragraphs in the document, ask `What did I select?`: the agent quotes them.
7. Set `"include_selection":false` in `ai.json`, restart, repeat item 6: the agent does not know.

- [ ] **Step 8: Stage**

```bash
git add src/ai/mod.rs src/ai/sidebar.rs src/ai/session.rs
```

---

### Task 16: Settings pane

**Files:**
- Create: `src/ai/settings_view.rs`
- Modify: `src/ai/mod.rs`, `src/ai/sidebar.rs`, `src/settings_modal.rs`, `src/settings_modal/view.rs`

**Interfaces:**
- Consumes: `AiStore::{settings, update_settings, cycle_model, models}`, `settings::{AiSettings, EditMode, McpServerEntry}`, `input::apply_key`, `skills::{list, skills_dir}`, `icons::Icon::Ai`.
- Produces:
  - `settings_view::AiSettingsView` with `AiSettingsView::new(store: Entity<AiStore>, cx: &mut Context<Self>) -> Self`
  - `settings_view::{Field, read_field(settings: &AiSettings, field: Field) -> String, write_field(settings: &mut AiSettings, field: Field, value: &str)}`
  - `ai::settings_view(cx: &App) -> Option<AnyView>`
  - on `AiStore`: `pub cli_status: Option<Result<String, String>>`, `check_cli(&mut self, cx)`
  - `settings_modal::SettingsSection::Ai`

- [ ] **Step 1: Write the failing tests**

Create `src/ai/settings_view.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::settings::{AiSettings, McpServerEntry};

    #[test]
    fn text_fields_read_and_write_their_setting() {
        let mut s = AiSettings::default();
        write_field(&mut s, Field::Instructions, "Be brief.");
        write_field(&mut s, Field::Env, "A=1");
        assert_eq!(s.custom_instructions, "Be brief.");
        assert_eq!(read_field(&s, Field::Env), "A=1");
    }

    #[test]
    fn an_empty_cli_path_means_auto_detect() {
        let mut s = AiSettings::default();
        write_field(&mut s, Field::CliPath, "/opt/claude");
        assert_eq!(s.cli_path, Some("/opt/claude".into()));
        assert_eq!(read_field(&s, Field::CliPath), "/opt/claude");
        write_field(&mut s, Field::CliPath, "   ");
        assert_eq!(s.cli_path, None);
        assert_eq!(read_field(&s, Field::CliPath), "");
    }

    #[test]
    fn server_fields_address_one_server_and_ignore_a_stale_index() {
        let mut s = AiSettings { mcp_servers: vec![McpServerEntry::default(), McpServerEntry::default()], ..AiSettings::default() };
        write_field(&mut s, Field::ServerName(1), "search");
        write_field(&mut s, Field::ServerTarget(1), "npx server");
        write_field(&mut s, Field::ServerExtra(1), "KEY=v");
        assert_eq!(s.mcp_servers[0], McpServerEntry::default());
        assert_eq!(s.mcp_servers[1].name, "search");
        assert_eq!(read_field(&s, Field::ServerTarget(1)), "npx server");
        // The server was removed while its box still had focus.
        write_field(&mut s, Field::ServerName(9), "ghost");
        assert_eq!(s.mcp_servers.len(), 2);
        assert_eq!(read_field(&s, Field::ServerName(9)), "");
    }

    #[test]
    fn only_free_text_fields_are_multiline() {
        assert!(Field::Instructions.multiline());
        assert!(Field::Env.multiline());
        assert!(Field::ServerExtra(0).multiline());
        assert!(!Field::CliPath.multiline());
        assert!(!Field::ServerName(0).multiline());
        assert!(!Field::ServerTarget(0).multiline());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Add `pub mod settings_view;` to `src/ai/mod.rs`. Run: `cargo test --lib ai::settings_view`
Expected: compile errors — `Field`, `read_field`, `write_field` not found.

- [ ] **Step 3: Implement the field logic**

Above `tests` in `src/ai/settings_view.rs`:

```rust
//! The "AI" pane of the settings modal.
//!
//! A separate view so the settings modal only has to mount it: every AI
//! setting, and the text-editing state for its boxes, stays in this module.

use gpui::prelude::*;
use gpui::*;

use crate::ai::input::apply_key;
use crate::ai::settings::{AiSettings, EditMode, McpServerEntry};
use crate::ai::AiStore;
use crate::theme::{radius, space, Palette};

/// A text box in the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    CliPath,
    Instructions,
    Env,
    ServerName(usize),
    ServerTarget(usize),
    ServerExtra(usize),
}

impl Field {
    pub fn multiline(self) -> bool {
        matches!(self, Field::Instructions | Field::Env | Field::ServerExtra(_))
    }
}

pub fn read_field(settings: &AiSettings, field: Field) -> String {
    let server = |i: usize| settings.mcp_servers.get(i);
    match field {
        Field::CliPath => settings.cli_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        Field::Instructions => settings.custom_instructions.clone(),
        Field::Env => settings.env.clone(),
        Field::ServerName(i) => server(i).map(|s| s.name.clone()).unwrap_or_default(),
        Field::ServerTarget(i) => server(i).map(|s| s.target.clone()).unwrap_or_default(),
        Field::ServerExtra(i) => server(i).map(|s| s.extra.clone()).unwrap_or_default(),
    }
}

pub fn write_field(settings: &mut AiSettings, field: Field, value: &str) {
    match field {
        Field::CliPath => {
            let trimmed = value.trim();
            settings.cli_path = (!trimmed.is_empty()).then(|| trimmed.into());
        }
        Field::Instructions => settings.custom_instructions = value.to_string(),
        Field::Env => settings.env = value.to_string(),
        Field::ServerName(i) => {
            if let Some(server) = settings.mcp_servers.get_mut(i) {
                server.name = value.to_string();
            }
        }
        Field::ServerTarget(i) => {
            if let Some(server) = settings.mcp_servers.get_mut(i) {
                server.target = value.to_string();
            }
        }
        Field::ServerExtra(i) => {
            if let Some(server) = settings.mcp_servers.get_mut(i) {
                server.extra = value.to_string();
            }
        }
    }
}
```

`write_field(Field::CliPath, ...)` trims on every keystroke, which would make it impossible to type a path containing a space in the middle (the trailing space is trimmed before the next character arrives). To avoid that, the view (Step 5) keeps the box's raw text in `draft` while it has focus and only the stored setting is trimmed.

Run: `cargo test --lib ai::settings_view` — expected: 4 passed.

- [ ] **Step 4: Add CLI checking to the store**

In `src/ai/mod.rs` add the field `pub cli_status: Option<Result<String, String>>,` (initialised to `None`) and:

```rust
    /// Finds the CLI and asks its version, for the settings pane.
    /// ponytail: runs the CLI synchronously on the UI thread (a fraction of
    /// a second, on a button press). Move to a background task if it stalls.
    pub fn check_cli(&mut self, cx: &mut Context<Self>) {
        self.cli_status = Some(self.provider.locate(self.settings.cli_path.as_deref()).map(|cli| {
            let version = std::process::Command::new(&cli)
                .arg("--version")
                .output()
                .ok()
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "version unknown".into());
            format!("{} — {version}", cli.display())
        }));
        cx.notify();
    }
```

- [ ] **Step 5: Implement the view**

Add to `src/ai/settings_view.rs` (above `tests`). The row layout copies `SettingsModal::toggle_row` at `src/settings_modal/view.rs:84-148`; read it first and match its spacing and colours.

```rust
pub struct AiSettingsView {
    store: Entity<AiStore>,
    focus_handle: FocusHandle,
    /// The box being typed into, and its raw text. Every keystroke is
    /// written through to the store, so closing the modal never loses text.
    editing: Option<(Field, String)>,
}

impl AiSettingsView {
    pub fn new(store: Entity<AiStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        AiSettingsView { store, focus_handle: cx.focus_handle(), editing: None }
    }

    fn set(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AiSettings)) {
        self.store.update(cx, |store, cx| store.update_settings(change, cx));
    }

    fn begin_edit(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let text = read_field(&self.store.read(cx).settings, field);
        self.editing = Some((field, text));
        self.focus_handle.clone().focus(window, cx);
        cx.notify();
    }

    fn write_through(&mut self, cx: &mut Context<Self>) {
        if let Some((field, text)) = self.editing.clone() {
            self.set(cx, |settings| write_field(settings, field, &text));
        }
    }

    fn handle_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some((field, text)) = self.editing.as_mut() else {
            return;
        };
        let ks = &event.keystroke;
        match ks.key.as_str() {
            "escape" | "tab" => self.editing = None,
            "enter" if !field.multiline() => self.editing = None,
            _ => {
                if !apply_key(text, ks, field.multiline()) {
                    return;
                }
                self.write_through(cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn paste(&mut self, _: &crate::keybinds::PasteAction, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if let Some((field, text)) = self.editing.as_mut() {
            // A pasted path or key often carries a trailing newline.
            text.push_str(if field.multiline() { &pasted } else { pasted.trim() });
            self.write_through(cx);
            cx.notify();
        }
    }

    fn heading(text: &'static str, p: Palette) -> Div {
        div().mt(px(space::SM)).text_sm().font_weight(FontWeight::BOLD).text_color(rgb(p.text)).child(text)
    }

    fn note(text: impl Into<SharedString>, p: Palette) -> Div {
        div().text_xs().text_color(rgb(p.text_muted)).child(text.into())
    }

    fn pill(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool, p: Palette) -> Stateful<Div> {
        div()
            .id(id)
            .px(px(space::SM))
            .py(px(space::XS))
            .rounded(px(radius::MD))
            .text_xs()
            .text_color(rgb(p.text))
            .border_1()
            .border_color(rgb(if active { p.accent } else { p.border }))
            .bg(rgb(if active { p.accent_muted } else { p.chrome_elevated }))
            .cursor_pointer()
            .child(label.into())
    }

    /// A labelled on/off row. `change` flips the setting.
    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        description: &'static str,
        on: bool,
        p: Palette,
        cx: &mut Context<Self>,
        change: fn(&mut AiSettings),
    ) -> Div {
        div()
            .flex()
            .flex_row()
            .items_start()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().text_color(rgb(p.text)).child(label))
                    .child(Self::note(description, p)),
            )
            .child(Self::pill(id, if on { "On" } else { "Off" }, on, p).on_click(cx.listener(
                move |this, _ev, _window, cx| this.set(cx, change),
            )))
    }

    fn text_box(
        &self,
        id: impl Into<ElementId>,
        field: Field,
        placeholder: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let editing = self.editing.as_ref().filter(|(f, _)| *f == field).map(|(_, text)| text.clone());
        let stored = read_field(&self.store.read(cx).settings, field);
        let (shown, muted) = match &editing {
            Some(text) => (format!("{text}▏"), false),
            None if stored.is_empty() => (placeholder.to_string(), true),
            None => (stored, false),
        };
        div()
            .id(id)
            .w_full()
            .min_h(px(if field.multiline() { 64.0 } else { 28.0 }))
            .p(px(space::XS))
            .rounded(px(radius::MD))
            .bg(rgb(p.editor_bg))
            .border_1()
            .border_color(rgb(if editing.is_some() { p.accent } else { p.border }))
            .text_xs()
            .text_color(rgb(if muted { p.text_muted } else { p.text }))
            .cursor_text()
            .on_click(cx.listener(move |this, _ev, window, cx| this.begin_edit(field, window, cx)))
            .child(shown)
    }
}

impl Render for AiSettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let p = store.app_palette(cx);
        let s = store.settings.clone();
        let cli_status = store.cli_status.clone();
        let model = s.model.clone().unwrap_or_else(|| "default".into());
        let skills = crate::ai::skills::list(&crate::ai::skills::skills_dir());
        let server_count = s.mcp_servers.len();
        let _ = store;

        let mut pane = div()
            .id("ai-settings")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_action(cx.listener(Self::paste))
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .child(div().text_lg().font_weight(FontWeight::BOLD).child("AI"))
            .child(Self::note(
                "Chat with an AI agent in a sidebar. It can read and edit your open documents and workspace folder. Requires the Claude Code CLI: https://code.claude.com/docs/en/overview",
                p,
            ))
            // ── General ──────────────────────────────────────────────────
            .child(self.toggle(
                "ai-enabled",
                "Enable AI integration",
                "Adds the AI button and sidebar. Nothing runs while this is off.",
                s.enabled,
                p,
                cx,
                |s| s.enabled = !s.enabled,
            ))
            .child(Self::heading("General", p))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(div().text_sm().text_color(rgb(p.text)).child("Model"))
                    .child(Self::pill("ai-set-model", model, false, p).on_click(cx.listener(
                        |this, _ev, _window, cx| this.store.update(cx, |store, cx| store.cycle_model(cx)),
                    ))),
            )
            .child(div().text_sm().text_color(rgb(p.text)).child("CLI path"))
            .child(self.text_box("ai-cli-path", Field::CliPath, "Detected automatically", p, cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(space::SM))
                    .child(Self::pill("ai-check-cli", "Check CLI", false, p).on_click(cx.listener(
                        |this, _ev, _window, cx| this.store.update(cx, |store, cx| store.check_cli(cx)),
                    )))
                    .child(Self::note(
                        match cli_status {
                            None => "Not checked yet.".to_string(),
                            Some(Ok(found)) => format!("Found: {found}"),
                            Some(Err(problem)) => problem,
                        },
                        p,
                    )),
            )
            // ── Permissions ──────────────────────────────────────────────
            .child(Self::heading("Permissions", p))
            .child(self.toggle(
                "ai-allow-edits",
                "Allow the agent to edit documents",
                "Off makes the agent read-only. This covers Vimbatim's own tools and the CLI's built-in tools; it cannot restrict tools from MCP servers you add below.",
                s.allow_edits,
                p,
                cx,
                |s| s.allow_edits = !s.allow_edits,
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_sm().text_color(rgb(p.text)).child("When the agent edits"))
                            .child(Self::note(
                                "Ask shows each edit for approval. Apply makes it immediately; one undo reverses it.",
                                p,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(space::XS))
                            .child(Self::pill("ai-mode-ask", "Ask", s.edit_mode == EditMode::Ask, p).on_click(
                                cx.listener(|this, _ev, _window, cx| this.set(cx, |s| s.edit_mode = EditMode::Ask)),
                            ))
                            .child(Self::pill("ai-mode-apply", "Apply", s.edit_mode == EditMode::Apply, p).on_click(
                                cx.listener(|this, _ev, _window, cx| this.set(cx, |s| s.edit_mode = EditMode::Apply)),
                            )),
                    ),
            )
            .child(self.toggle(
                "ai-web",
                "Web search and fetch",
                "Lets the agent look things up online.",
                s.web_access,
                p,
                cx,
                |s| s.web_access = !s.web_access,
            ))
            // ── Context ──────────────────────────────────────────────────
            .child(Self::heading("Context", p))
            .child(self.toggle(
                "ai-selection",
                "Send the active document and selection",
                "Each prompt tells the agent which document is active and what text is selected.",
                s.include_selection,
                p,
                cx,
                |s| s.include_selection = !s.include_selection,
            ))
            .child(div().text_sm().text_color(rgb(p.text)).child("Custom instructions"))
            .child(Self::note("Added after Vimbatim's built-in instructions on every prompt.", p))
            .child(self.text_box("ai-instructions", Field::Instructions, "e.g. Keep tags under ten words.", p, cx))
            .child(div().text_sm().text_color(rgb(p.text)).child("Skills"))
            .child(Self::note(
                if skills.is_empty() {
                    "No skills yet. A skill is a .md file in the skills folder; type /name in the chat to use it.".to_string()
                } else {
                    format!("Type /name in the chat to use one: {}", skills.join(", "))
                },
                p,
            ))
            .child(Self::pill("ai-open-skills", "Open skills folder", false, p).on_click(cx.listener(
                |_this, _ev, _window, cx| {
                    let dir = crate::ai::skills::skills_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    cx.open_with_system(&dir);
                },
            )))
            // ── MCP servers ──────────────────────────────────────────────
            .child(Self::heading("MCP Servers", p))
            .child(self.toggle(
                "ai-inherit-mcp",
                "Use the CLI's own MCP servers",
                "Loads servers already configured for the CLI. Their tools work only if already allowed in the CLI's own settings.",
                s.inherit_cli_mcp,
                p,
                cx,
                |s| s.inherit_cli_mcp = !s.inherit_cli_mcp,
            ));

        for i in 0..server_count {
            let enabled = s.mcp_servers[i].enabled;
            pane = pane.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(space::XS))
                    .p(px(space::SM))
                    .rounded(px(radius::MD))
                    .border_1()
                    .border_color(rgb(p.border_subtle))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(space::XS))
                            .child(Self::pill(("ai-server-on", i), if enabled { "On" } else { "Off" }, enabled, p).on_click(
                                cx.listener(move |this, _ev, _window, cx| {
                                    this.set(cx, move |s| {
                                        if let Some(server) = s.mcp_servers.get_mut(i) {
                                            server.enabled = !server.enabled;
                                        }
                                    })
                                }),
                            ))
                            .child(Self::pill(("ai-server-remove", i), "Remove", false, p).on_click(cx.listener(
                                move |this, _ev, _window, cx| {
                                    // The indices of later servers shift.
                                    this.editing = None;
                                    this.set(cx, move |s| {
                                        if i < s.mcp_servers.len() {
                                            s.mcp_servers.remove(i);
                                        }
                                    })
                                },
                            ))),
                    )
                    .child(self.text_box(("ai-server-name", i), Field::ServerName(i), "Name (letters, digits, - and _)", p, cx))
                    .child(self.text_box(("ai-server-target", i), Field::ServerTarget(i), "Command line, or https:// URL", p, cx))
                    .child(self.text_box(
                        ("ai-server-extra", i),
                        Field::ServerExtra(i),
                        "NAME=value per line: environment variables, or headers for a URL",
                        p,
                        cx,
                    )),
            );
        }

        pane.child(Self::pill("ai-server-add", "Add server", false, p).on_click(cx.listener(
            |this, _ev, _window, cx| this.set(cx, |s| s.mcp_servers.push(McpServerEntry::default())),
        )))
        // ── Advanced ─────────────────────────────────────────────────────
        .child(Self::heading("Advanced", p))
        .child(div().text_sm().text_color(rgb(p.text)).child("Environment variables"))
        .child(Self::note(
            "NAME=value per line, passed to the CLI. Use this for API keys or an alternative provider.",
            p,
        ))
        .child(self.text_box("ai-env", Field::Env, "ANTHROPIC_BASE_URL=https://…", p, cx))
    }
}
```

Things most likely to need adjusting to compile:
- `cx.open_with_system(&dir)`: if this GPUI revision lacks it, use `cx.reveal_path(&dir)`.
- `self.toggle(...)` takes `cx` while `self` is borrowed: if the borrow checker objects, make `toggle` and `text_box` associated functions taking the values they need (`store: &Entity<AiStore>`, `editing: &Option<(Field, String)>`) instead of `&self`.
- Environment values and API keys are shown in plain text in this box and stored in plain text in `ai.json`, in the user's own data directory. That is the agreed design (no key storage beyond this field); do not add masking.

- [ ] **Step 6: Mount the pane in the settings modal**

1. In `src/ai/mod.rs`: add `pub settings_view: Entity<settings_view::AiSettingsView>,` to `AiGlobal`; in `install`, create it with `let settings_view = cx.new(|cx| settings_view::AiSettingsView::new(store.clone(), cx));` and include it in the `AiGlobal { ... }` literal; and add:

```rust
/// The AI settings pane, for the settings modal to mount.
pub fn settings_view(cx: &App) -> Option<gpui::AnyView> {
    cx.try_global::<AiGlobal>().map(|g| g.settings_view.clone().into())
}
```

2. In `src/settings_modal.rs` (lines 54–97), add an `Ai` variant to `SettingsSection` as the last variant, change `fn all() -> [SettingsSection; 6]` to `[SettingsSection; 7]` with `SettingsSection::Ai` appended, and add the arms `SettingsSection::Ai => "AI",` to `label` and `SettingsSection::Ai => crate::icons::Icon::Ai,` to `icon`.

3. In `src/settings_modal/view.rs`, next to the Timer pane's `.when(!theme_preview && section == SettingsSection::Timer, ...)` (near line 1511), add:

```rust
                                    .when(!theme_preview && section == SettingsSection::Ai, |d| {
                                        d.when_some(crate::ai::settings_view(cx), |d, view| d.child(view))
                                    })
```

4. The compiler will point at any other `match` over `SettingsSection` that is now non-exhaustive; give `Ai` an arm there that does what `Timer`'s does.

- [ ] **Step 7: A way into settings from the sidebar**

In `src/ai/sidebar.rs`, add a fourth header button so a "CLI not found" error is one click from the fix:

```rust
                    .child(Self::button("ai-open-settings", "Settings", p).on_click(cx.listener(
                        |_this, _ev, window, cx| {
                            window.dispatch_action(Box::new(crate::keybinds::ToggleSettingsAction), cx);
                        },
                    )))
```

- [ ] **Step 8: Build and test**

Run: `cargo test --lib` — expected: all pass (a settings-modal test that counts sections may need its expected count raised from 6 to 7).
Run: `cargo clippy --all-targets -- -D warnings` — expected: clean.

- [ ] **Step 9: Manual check**

Delete `~/.vimbatim/ai.json` first, so this starts from a fresh install.

1. The toolbar has no AI button. Settings has an "AI" section, last in the list.
2. Turn on "Enable AI integration": the AI toolbar button appears without restarting. Turn it off: the button and any open panel disappear.
3. Click "Check CLI": the path and version are shown. Type a wrong path in CLI path and check again: a clear "does not exist" message. Clear the box: it finds the CLI again.
4. Typing in any box does not trigger app shortcuts or type into the document; Ctrl+V pastes into the box.
5. Close and reopen Settings mid-typing: the text is still there. Restart the app: every setting persisted.
6. Custom instructions `Always end replies with the word BANANA.` — the next reply does.
7. Turn off "Allow the agent to edit documents" and ask for an edit: refused, with no restart needed.
8. Switch "When the agent edits" to Apply: edits land without a card.
9. Add a server, give it a name and a command for an MCP server you have (for example a web-search server), and ask the agent to use it: its tools are called. Turn the server Off: they are gone on the next prompt. Remove it: the row disappears.
10. "Open skills folder" opens the folder in the system file manager.
11. In the AI panel, the Settings button opens the settings modal.

- [ ] **Step 10: Stage**

```bash
git add src/ai/mod.rs src/ai/settings_view.rs src/ai/sidebar.rs src/settings_modal.rs src/settings_modal/view.rs
```

---

### Task 17: Final cleanup and full manual pass

**Files:**
- Modify: `src/ai/mod.rs`, `src/state/ai_bridge.rs`, and whatever the checks below turn up

- [ ] **Step 1: Remove the temporary lint allowances**

Delete `#![allow(dead_code)]` (and its comment) from `src/ai/mod.rs`, and from `src/state/ai_bridge.rs` if Task 9 added it.

Run: `cargo clippy --all-targets -- -D warnings`

For each "never used" warning: if the item is part of an interface this plan lists as produced, find the task that should have used it and wire it up; if nothing in the plan uses it, delete it. Do not silence warnings with `#[allow]`.

- [ ] **Step 2: Confirm the footprint outside `src/ai/`**

Run: `git status --short` and `git diff --stat main -- . ':!src/ai'`

Expected: besides the three files that were already modified before this work (`src/formatting_ribbon.rs`, `src/state/editing.rs`, `src/state/editing_tests.rs`), the only files outside `src/ai/` are `Cargo.toml`, `Cargo.lock`, `default_settings.conf`, `icons/ai.svg`, `src/lib.rs`, `src/icons.rs`, `src/keybinds.rs`, `src/main_window.rs`, `src/app_toolbar.rs`, `src/state.rs`, `src/state/ai_bridge.rs`, `src/settings_modal.rs`, `src/settings_modal/view.rs`. Report any other file.

Run: `git diff main -- src/preferences.rs src/state/preferences.rs`
Expected: no output — preferences were not to be touched.

- [ ] **Step 3: Full automated run**

Run: `cargo test` — expected: every test passes, including the pre-existing suites.
Run: `cargo build --release` — expected: success.

- [ ] **Step 4: Full manual pass**

Run the release build and repeat, in order, the manual checks from Task 8 (items 1–8 and 11), Task 14 (all), Task 15 (all) and Task 16 (all). Then these, which cross task boundaries:

1. With AI disabled, use the app normally for a few minutes: open, edit, save, split view, read mode, timer. Nothing AI-related appears and nothing behaves differently.
2. `ps aux | grep claude` (Task Manager on Windows) shows no CLI process when idle, one during a response, and none after Stop or after quitting the app mid-response.
3. Quit and relaunch: the panel's width, the model and all settings are as left. The panel itself starts closed.
4. Make an agent edit, save the file, close the tab, reopen the file and open it in Word: the edit is there and the formatting is intact.
5. With vim mode on, use the panel: typing in the prompt is not interpreted as vim commands.
6. Ask for something long, and while it streams, type in the document: the editor stays responsive.

- [ ] **Step 5: Stage and report**

```bash
git add src/ai/mod.rs src/state/ai_bridge.rs
```

Report: the result of each manual item (pass, or what happened), every place the implementation departs from this plan and why, and every `ponytail:` comment added, with its file and line.
