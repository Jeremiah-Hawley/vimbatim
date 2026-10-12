# AI Integration Sidebar — Design

Date: 2026-10-10
Branch: `ai-integration` (off `staging`)
Reference: the Claudian Obsidian plugin (github.com/YishenTu/claudian)

## Goal

A right-hand sidebar where the user chats with an AI agent CLI. The agent can
read, search and edit the documents in the open workspace folder and open
tabs, use the web, and connect to MCP servers. The feature is off by default,
lives in its own module, and is built so later features (other CLIs, the
agent opening tabs and files) are additions rather than rewrites.

## Decisions (agreed with the user)

| Topic | Decision |
|---|---|
| Document access | Vimbatim runs a local MCP server exposing docx-aware tools. The CLI's built-in file tools are not used. |
| Provider | Claude Code CLI only in v1, behind a provider trait so Codex and ACP clients can be added. |
| Edit flow | Each edit needs approval by default (card in the chat). A setting switches to apply-live, one undo step per edit. |
| Closed files | An edit to a file not open in a tab opens it in a tab first, then follows the same edit path. |
| Edit power | Text plus debate formatting: pocket, hat, block, tag, cite, emphasis, underline, highlight. No fonts, sizes, colours or lists. |
| Built-in CLI tools | Web search and web fetch only, behind a setting. Write, Edit, Bash and the rest are always disallowed. |
| File scope | Workspace folder plus any open tab. Other paths are refused. |
| User MCP servers | Both: inherit the CLI's own configured servers (toggle) and a Vimbatim-managed list in settings. |
| Sidebar | Toolbar button and rebindable keybind; drag-resizable; width remembered; independent of the left sidebar; hidden in read mode. |
| Rendering | Basic markdown (paragraphs, bold, italic, inline code, code blocks, bullet lists, headings). Tool calls as one-line status rows. |
| Auth | The CLI's own login. Settings hold a CLI path override and custom environment variables. No API key field. |
| Sessions | One global conversation list. One active chat at a time, with New and History. |
| V1 extras | Session history, `@` file mentions, selection as context, model picker, Stop button. |
| Custom system prompt | A `custom_instructions` setting, appended after Vimbatim's default system prompt on every turn. |
| Skills | Simple storage: one markdown file per skill in a skills folder, inserted into the prompt with `/name`. |
| Default | Master switch, default off. While off: no button, no sidebar, no process, no server. |
| Dependencies | `serde` and `serde_json` only. HTTP, JSON-RPC and markdown are hand-written on the standard library. |

Out of scope for v1: inline edit in the document, the CLI's own slash
commands and skill system, a skill editor inside Vimbatim, plan mode, multiple chat tabs, image attachments, in-document diff preview,
editing closed files in the background, the agent opening tabs on request.

## Architecture

```
 AiSidebar (view) ── AiStore (entity: settings, conversation, pending approvals)
      │                    │
      │ prompt             │ AgentEvent stream
      ▼                    │
 AgentProvider trait ──────┘
      │  (ClaudeCodeProvider: spawns `claude -p …`, parses stream-json)
      ▼
   claude CLI ──HTTP JSON-RPC──▶ McpServer (127.0.0.1, random port, token)
                                     │ ToolRequest over a channel
                                     ▼
                              ToolRegistry ──▶ AppState (via state/ai_bridge.rs)
```

One CLI process per turn. The first turn has no session id; the CLI reports
one in its first event, and later turns pass it back with `--resume`. Stop
kills the child process.

The MCP server runs on a background thread. A tool call arrives as an HTTP
request, is forwarded over a channel to the UI thread, and the HTTP thread
blocks on a reply channel. This is what lets an edit wait for the user: the
reply is only sent when the approval card is accepted or rejected.

## Module layout

All new code is under `src/ai/`.

| File | Responsibility | Depends on |
|---|---|---|
| `mod.rs` | Module declarations, `AiStore` entity, public entry points used by existing code | everything below |
| `settings.rs` | `AiSettings` struct; load and save `ai.json` in `recovery::app_data_dir()` | serde |
| `provider.rs` | `AgentProvider` trait, `TurnRequest`, `AgentEvent`, `TurnHandle` | nothing |
| `claude_code.rs` | Claude Code adaptor: argument building, process spawn, stream-json line parser | `provider`, `settings` |
| `mcp_server.rs` | Localhost HTTP listener, JSON-RPC `initialize` / `tools/list` / `tools/call` | `tools` (types only) |
| `tools/mod.rs` | `AiTool` trait, `ToolRegistry`, `ToolContext`, `ToolOutcome` | `doc_text` |
| `tools/*.rs` | One file per tool | `tools/mod.rs`, `state::ai_bridge` |
| `doc_text.rs` | Paragraphs to numbered annotated text; path scope check | `document` |
| `approval.rs` | `PendingEdit`, accept / reject / accept-all | `tools` |
| `session.rs` | Conversation model; load, save and list JSON files in `app_data_dir()/ai/sessions/` | serde |
| `skills.rs` | List and load skill files from `app_data_dir()/ai/skills/` | nothing |
| `markdown.rs` | Markdown text to a `Vec<Block>` | nothing |
| `input.rs` | Prompt box: text, cursor, one completion popup used for both `@` mentions and `/` skills | nothing |
| `sidebar.rs` | The right panel view | most of the above |
| `settings_view.rs` | The AI pane of the settings modal | `settings` |

Plus one file outside `src/ai/`: `src/state/ai_bridge.rs`, an `impl AppState`
block. It must live there because the tab list and `push_undo_snapshot` are
private to the `state` module. It holds only the few document operations the
tools need, addressed by tab id and paragraph range rather than by the
cursor.

### Changes to existing files

| File | Change |
|---|---|
| `Cargo.toml` | Add `serde` (with `derive`) and `serde_json` |
| `src/lib.rs` | `mod ai;` |
| `src/state.rs` | `mod ai_bridge;` |
| `src/main_window.rs` | Create `AiStore` and `AiSidebar`; render the sidebar on the right of the editor area; right-edge resize drag; handle the toggle action |
| `src/app_toolbar.rs` | One toggle button, shown only when AI is enabled |
| `src/keybinds.rs`, `default_settings.conf` | One `ToggleAiSidebar` action, unbound by default |
| `src/command_palette.rs` | One palette entry |
| `src/settings_modal.rs`, `src/settings_modal/view.rs` | One `SettingsSection::Ai` variant and one `.when` that delegates to `ai::settings_view` |
| `src/icons.rs` | One icon |

`preferences.rs` and the `settings.conf` parser are not changed. AI settings
are nested data (a server list, an env map) that the key=value format cannot
hold, so they are stored in `ai.json`.

## Provider interface

```rust
pub struct TurnRequest {
    pub prompt: String,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub cwd: PathBuf,
    pub system_prompt_path: PathBuf,
    pub mcp_config_path: PathBuf,
    pub strict_mcp: bool,
    pub builtin_tools: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub enum AgentEvent {
    SessionStarted(String),
    TextDelta(String),
    ToolStarted { id: String, name: String, summary: String },
    ToolFinished { id: String, is_error: bool },
    Done,
    Error(String),
}

pub trait AgentProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn models(&self) -> Vec<String>;
    fn locate(&self, override_path: Option<&Path>) -> Result<PathBuf, String>;
    fn start_turn(
        &self,
        cli: &Path,
        request: TurnRequest,
        events: std::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<Box<dyn TurnHandle>, String>;
}

pub trait TurnHandle: Send {
    fn cancel(&mut self);
}
```

The sidebar only ever sees `AgentEvent`. A new CLI is a new file
implementing `AgentProvider`.

### Claude Code adaptor

Command line:

```
claude -p --output-format stream-json --verbose
       --include-partial-messages
       --mcp-config <file> [--strict-mcp-config]
       --tools <built-in list> --allowedTools <list>
       --append-system-prompt-file <file>
       [--model <m>] [--resume <session-id>]
```

- The prompt is written to the process's standard input, and the MCP config
  and system prompt are passed as files under `app_data_dir()/ai/run/`. This
  avoids argument quoting problems, which matter most on Windows where the
  CLI is a `.cmd` shim.

- `--strict-mcp-config` is passed when "inherit the CLI's MCP servers" is off.
- Allowed tools: `mcp__vimbatim`, one `mcp__<name>` per Vimbatim-managed
  server, and `WebSearch` / `WebFetch` when web access is on. With
  inheritance on, tools from inherited servers that the user has not already
  allowed in the CLI's own configuration are denied, because a headless run
  cannot prompt.
- Built-in tools are restricted with `--tools`: `WebSearch,WebFetch` when web
  access is on, an empty list otherwise. Bash, Write, Edit, Read, Glob, Grep
  and the rest are therefore never available.
- Stream parsing: one JSON object per line. `system`/`init` gives the session
  id; `stream_event` text deltas become `TextDelta`; `tool_use` blocks become
  `ToolStarted`; `tool_result` blocks become `ToolFinished`; `result` becomes
  `Done` or `Error`. Unknown lines are ignored.
- The exact flag names and event shapes must be confirmed against the
  installed CLI (`claude --help`, and a recorded sample run) in the first
  adaptor task; the parser is tested against that recorded fixture.

## MCP server

- Binds `127.0.0.1:0`; the port and a random per-launch token go into the
  MCP config passed to the CLI as an HTTP server with an `Authorization`
  header. Requests without the token get 401.
- Implements the minimum of streamable HTTP: `POST` with a JSON-RPC body,
  JSON response. Methods: `initialize`, `notifications/initialized`,
  `tools/list`, `tools/call`, `ping`. Anything else returns method-not-found.
- Started when AI is enabled, stopped when it is disabled or the app exits.
- Request bodies are capped (1 MB) and malformed requests get a 400.

## Tools

```rust
pub trait AiTool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn input_schema(&self) -> serde_json::Value;
    fn is_edit(&self) -> bool;
    /// For edit tools: a human-readable before/after, shown on the card.
    fn preview(&self, state: &AppState, args: &Value) -> Result<EditPreview, String>;
    fn run(&self, state: &mut AppState, args: &Value) -> Result<String, String>;
}
```

`ToolRegistry` holds a `Vec<Box<dyn AiTool>>`. Adding a tool is one new file
and one line registering it. `tools/list` omits edit tools when edits are
disabled, and `tools/call` refuses them as a second check.

| Tool | Edit | Behaviour |
|---|---|---|
| `list_documents` | no | Open tabs (title, path, modified flag) and supported files under the workspace folder |
| `read_document` | no | Numbered annotated text of a document, by path or tab title, with an optional paragraph range |
| `search_documents` | no | Plain-text search across open tabs and workspace files; returns document, paragraph number and line |
| `insert_paragraphs` | yes | Insert plain-text paragraphs after a given paragraph number |
| `replace_text` | yes | Replace an exact text match inside one paragraph; fails if the match is missing or not unique |
| `delete_paragraphs` | yes | Delete an inclusive paragraph range |
| `apply_style` | yes | Apply one of pocket / hat / block / tag / cite to a paragraph, or emphasis / underline / highlight to an exact text match within a paragraph |

Document text format given to the agent, one paragraph per line:

```
12 [tag] Warming causes extinction
13 [cite] Smith 24
14 The **__evidence__** shows ==that warming== is real
```

Paragraph numbers are 1-based. `[pocket] [hat] [block] [tag] [cite]` mark the
paragraph's card style; inline `**bold**`, `__underline__` and `==highlight==`
mark run formatting. This is read-only output; edits go through the tools,
never by parsing this format back.

Every edit tool re-reads the document at run time, so an edit approved after
the document changed fails cleanly with a message the agent can act on
rather than landing in the wrong place.

Scope check: a path is accepted only if, after canonicalisation, it is under
the workspace folder or is the path of an open tab.

## Edit approval

- Ask mode (default): an edit tool call creates a `PendingEdit` holding the
  preview and the reply channel. The sidebar shows a card with the document
  name, before and after text, and Accept / Reject, plus "Accept all for
  this response". Accept runs the tool and replies with its result; Reject
  replies with an error saying the user declined.
- Apply-live mode: the tool runs immediately.
- Either way the edit is a single undo step and marks the tab modified.
  Nothing is saved to disk automatically.
- Stop, or the turn ending, rejects any cards still pending.

## Sessions

`Conversation { id, title, created_at, provider_id, provider_session_id,
messages }` with messages being user text, assistant text, and tool rows.
Saved as one JSON file per conversation after each turn. The title is the
first prompt, truncated. History lists them newest first; choosing one loads
its messages and resumes with its `provider_session_id`. If resume fails the
conversation stays readable and the next prompt starts a fresh CLI session.

## Prompt context

- `@` opens a popup of workspace files and open tabs filtered by what is
  typed; choosing one inserts `@relative/path`. The system prompt tells the
  agent that `@path` names a document it can read with `read_document`.
- Each prompt is prefixed with a short context block: the active document's
  name, and the current selection's text and paragraph range if there is one.
  A setting turns this off.
- The system prompt also explains the document format, the tools, and the
  debate terms (pocket, hat, block, tag, cite). The user's
  `custom_instructions` setting is appended after this default text, never
  replacing it, and is edited in a multi-line box in the settings pane.

## Skills

A skill is a reusable prompt stored as a markdown file:
`app_data_dir()/ai/skills/<name>.md`. The file name (without `.md`) is the
skill's name; the whole file is its text. There is no front matter and no
index file, so users can add, edit, share and delete skills with any file
manager or text editor.

- Typing `/` at the start of the prompt opens the completion popup listing
  skills, filtered by what is typed. Choosing one inserts `/name`.
- On send, a leading `/name` is replaced by that file's contents; any text
  after it is appended as the user's request. The chat shows what the user
  typed (`/name …`), not the expanded text. An unknown `/name` is sent as
  typed.
- The folder is read each time the popup opens, so new files appear without
  a restart. Names are limited to letters, digits, `-` and `_`; other files
  are ignored.
- The settings pane lists the skills found and has an "Open skills folder"
  button. Creating and editing happen in the folder, not in Vimbatim.

Expansion happens in Vimbatim before the prompt reaches the provider, so
skills work the same with any CLI added later.

## Settings (`ai.json`)

| Field | Type | Default |
|---|---|---|
| `enabled` | bool | false |
| `provider` | string | `"claude-code"` |
| `cli_path` | optional path | none (auto-detect on PATH) |
| `model` | optional string | none (CLI default) |
| `allow_edits` | bool | true |
| `edit_mode` | `"ask"` or `"apply"` | `"ask"` |
| `web_access` | bool | true |
| `include_selection` | bool | true |
| `custom_instructions` | string | empty |
| `env` | text, one `NAME=value` per line | empty |
| `inherit_cli_mcp` | bool | true |
| `mcp_servers` | list of `{ name, enabled, target, extra }` | empty |
| `sidebar_width` | number | 360 |

For an MCP server, `target` is either a URL (`http://` or `https://`, an HTTP
server) or a command line split on spaces (a stdio server: first word is the
command, the rest are arguments). `extra` is `NAME=value` lines: environment
variables for a stdio server, request headers for an HTTP one.

The settings pane shows these in groups: General, Permissions, Context, MCP
Servers, Advanced. It shows the detected CLI path and version, or a clear
"not found" message with the install link. Under the edit toggle it states
that the toggle covers Vimbatim's tools and the CLI's built-in tools, and
cannot restrict tools provided by MCP servers the user adds.

## Error handling

| Situation | Behaviour |
|---|---|
| CLI not found | Sidebar shows a message with a button to open AI settings; no spawn attempted |
| CLI exits non-zero or not logged in | Its stderr tail is shown as an error row in the chat |
| Malformed stream line | Ignored; logged with `log_line` |
| MCP server cannot bind | AI stays usable for chat; a notice says document tools are unavailable |
| Tool error | Returned to the agent as an MCP tool error; shown as a failed tool row |
| `ai.json` unreadable | Defaults are used and the bad file is renamed to `ai.json.bad` so it is not overwritten |
| App closed mid-turn | Child process killed, pending edits dropped |

## Testing

Unit tests, no GPUI needed: settings round-trip and defaults; stream parser
against a recorded fixture; argument building for each permission
combination; JSON-RPC handling over a real localhost socket; `doc_text`
formatting; path scope check; markdown parser; session save and load;
skill listing, name filtering and `/name` expansion; system prompt assembly
with and without custom instructions;
registry filtering with edits disabled.

`AppState`-level tests, following the existing in-memory repository pattern:
each bridge operation and each edit tool, including undo restoring the
previous content and stale-edit rejection.

Manual check per phase, with the real CLI, listed in the plan.

## Extension points

- Another CLI: implement `AgentProvider`, register it, add its id to the
  provider setting.
- A new agent ability (open a tab, create a file, save): add a tool file and
  register it. Non-document abilities get their own permission flag on the
  trait when the first one is added.
- In-document diff preview: replaces the card body in `approval.rs`; the
  blocking mechanism is unchanged.
