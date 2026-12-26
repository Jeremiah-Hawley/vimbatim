//! AI integration sidebar and provider plumbing.
pub mod approval;
pub mod claude_code;
pub mod doc_text;
pub mod input;
pub mod markdown;
pub mod mcp_server;
pub mod pdf_section;
pub mod pi;
pub mod provider;
pub mod selection;
pub mod session;
pub mod settings;
pub mod settings_view;
pub mod sidebar;
pub mod skills;
pub mod tools;

use crate::state::{AppState, TabKind};
use gpui::{App, AppContext as _, Context, Entity, Global};
use provider::{AgentEvent, AgentProvider, TurnHandle, TurnRequest};
use session::{ChatItem, Conversation};
use settings::AiSettings;
use std::{
    path::PathBuf,
    sync::{
        mpsc::{Receiver, TryRecvError},
        Arc,
    },
    time::Duration,
};

/// `Task` lets an expensive model hand menial work to a cheaper subagent.
pub fn builtin_tools(s: &AiSettings) -> Vec<String> {
    let mut tools = vec!["Task".to_string()];
    if s.web_access {
        tools.extend(["WebSearch".into(), "WebFetch".into()]);
    }
    tools
}
/// The agent CLI named by `settings.provider`; Claude Code unless it's Pi.
pub fn make_provider(settings: &AiSettings) -> Arc<dyn AgentProvider> {
    if settings.provider == pi::ID {
        Arc::new(pi::PiProvider::new(settings.cli_override()))
    } else {
        Arc::new(claude_code::ClaudeCodeProvider)
    }
}
const MAX_SELECTION_CHARS: usize = 4000;
pub fn context_block(selection: &crate::state::AiSelection) -> String {
    if selection.text.is_empty() {
        return format!(
            "[Context: the active document is \"{}\".]\n\n",
            selection.title
        );
    }
    let cut: String = selection.text.chars().take(MAX_SELECTION_CHARS).collect();
    let note = if cut.len() < selection.text.len() {
        " (truncated)"
    } else {
        ""
    };
    format!("[Context: the active document is \"{}\". The user selected paragraphs {}-{}{note}:\n{cut}\n]\n\n", selection.title, selection.first_paragraph, selection.last_paragraph)
}
pub fn skill_label(name: &str) -> &'static str {
    match name {
        "repair-text" => "Repair Text",
        "repair-formatting" => "Repair Formatting",
        "translate" => "Translate",
        "cite" => "Cite From Link",
        "underline-card" => "Auto Underline Card",
        "explain-section" | "cut-section" => "Send Section to AI",
        _ => "this command",
    }
}
pub fn skill_gate(enabled: bool, streaming: bool, name: &str) -> Result<(), String> {
    if !enabled {
        return Err(format!(
            "Turn on AI in Settings → AI to use {}",
            skill_label(name)
        ));
    }
    if streaming {
        return Err("The AI is busy; try again when it finishes".into());
    }
    Ok(())
}
pub fn skill_needs_selection(name: &str) -> bool {
    name == "translate"
}
pub fn compose_prompt(expanded: &str, context: Option<&str>, attach: bool) -> String {
    match context {
        Some(c) if attach => format!("{c}{expanded}"),
        _ => expanded.to_string(),
    }
}
/// Built-in `/` commands, run by Vimbatim itself. They shadow skills of the same name.
pub const COMMANDS: &[(&str, &str)] = &[
    ("clear", "start a new conversation"),
    (
        "compact",
        "summarise the conversation so far to free up context",
    ),
    ("model", "show the model, or set it: /model opus"),
    ("history", "show past conversations"),
    ("help", "list commands and skills"),
];
/// Splits `/name rest` into a built-in command and its argument.
pub fn parse_command(typed: &str) -> Option<(&'static str, &str)> {
    let rest = typed.strip_prefix('/')?;
    let (name, arg) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    COMMANDS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(n, _)| (*n, arg.trim()))
}
pub fn build_system_prompt(custom: &str) -> String {
    let base = "You are an assistant in Vimbatim, a .docx debate editor. Use list_documents, read_document, and search_documents to inspect documents; use Vimbatim edit tools to make changes. Paragraphs are numbered; never read a whole file to find one part: call outline_document, then read_section with a heading's ID, or read_document with a paragraph range, and pass highlights_only when you only need what cards say. Don't repeat document text back in your replies. styles include pocket, hat, block, tag, cite and analytic (the debater's own argument, not a heading); when applying pocket, hat, block, tag or analytic, pass the line's full text as text so a line that moved isn't styled by mistake. Inline **bold**, __underline__ and ==highlight== markers describe formatting; do not type markers into edits. To move or duplicate formatted text use copy_paragraphs, which keeps formatting; insert_paragraphs is plain text only. Read before editing. Only inserting, copying and deleting shift paragraph numbers, and the reply says where things landed; styling never does, so don't re-read after it. Mark up a card body with one mark_card call. The user may be editing while you work: build new material in a new_document tab, then copy it into their file with copy_paragraphs and after_heading. A name beginning with @ refers to a document. Skills hold the user's instructions for debate tasks such as cutting cards: before a task one might cover, call list_skills and load the matching one with read_skill, then follow it.";
    if custom.trim().is_empty() {
        base.into()
    } else {
        format!("{base}\n\nUser instructions:\n{}", custom.trim())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnState {
    Running,
    Finished,
}
pub fn drain(rx: &Receiver<AgentEvent>, c: &mut Conversation) -> TurnState {
    loop {
        match rx.try_recv() {
            Ok(e) => {
                let end = matches!(e, AgentEvent::Done | AgentEvent::Error(_));
                c.apply(&e);
                if end {
                    return TurnState::Finished;
                }
            }
            Err(TryRecvError::Empty) => return TurnState::Running,
            Err(TryRecvError::Disconnected) => {
                c.apply(&AgentEvent::Error("The agent stopped unexpectedly.".into()));
                return TurnState::Finished;
            }
        }
    }
}
const PUMP_INTERVAL: Duration = Duration::from_millis(50);
pub fn run_dir() -> PathBuf {
    crate::recovery::app_data_dir().join("ai/run")
}
pub fn install(
    app: Entity<AppState>,
    cx: &mut App,
) -> (Entity<AiStore>, Entity<sidebar::AiSidebar>) {
    let store = cx.new(|cx| AiStore::new(app, cx));
    let sidebar = cx.new(|cx| sidebar::AiSidebar::new(store.clone(), cx));
    cx.set_global(AiGlobal {
        store: store.clone(),
    });
    let toggled = store.clone();
    cx.on_action(move |_: &crate::keybinds::ToggleAiSidebarAction, cx| {
        toggled.update(cx, |s, cx| {
            // From a tab, the chat goes back to the sidebar.
            let from_tab = s.app.update(cx, |app, cx| {
                cx.notify();
                app.close_chat_tab()
            });
            if from_tab {
                s.visible = false;
            }
            s.toggle_visible();
            cx.notify();
        });
    });
    macro_rules! skill_action {
        ($action:ident, $name:literal) => {
            let s = store.clone();
            cx.on_action(move |_: &crate::keybinds::$action, cx| {
                s.update(cx, |s, cx| s.run_skill_or_report($name, cx));
            });
        };
    }
    skill_action!(AiRepairTextAction, "repair-text");
    skill_action!(AiRepairFormattingAction, "repair-formatting");
    skill_action!(AiTranslateAction, "translate");
    skill_action!(AiUnderlineCardAction, "underline-card");
    (store, sidebar)
}
pub struct AiGlobal {
    pub store: Entity<AiStore>,
}
impl Global for AiGlobal {}
pub fn store(cx: &App) -> Option<Entity<AiStore>> {
    cx.try_global::<AiGlobal>().map(|g| g.store.clone())
}
pub struct AiStore {
    app: Entity<AppState>,
    pub settings: AiSettings,
    settings_path: PathBuf,
    pub visible: bool,
    sidebar_width_dirty: bool,
    pub conversation: Conversation,
    pub streaming: bool,
    provider: Arc<dyn AgentProvider>,
    turn: Option<Box<dyn TurnHandle>>,
    events: Option<Receiver<AgentEvent>>,
    registry: Arc<tools::ToolRegistry>,
    server: Option<mcp_server::McpServer>,
    tool_calls: Option<Receiver<mcp_server::ToolRequest>>,
    pub pending: Vec<approval::PendingEdit>,
    accept_all: bool,
    next_edit_id: u64,
    next_turn_generation: u64,
    turn_generation: u64,
    pub notice: Option<String>,
    pub history: Option<Vec<session::SessionSummary>>,
    pub cli_status: Option<Result<String, String>>,
}
impl AiStore {
    pub fn new(app: Entity<AppState>, _cx: &mut Context<Self>) -> Self {
        let settings_path = settings::settings_path();
        let settings = AiSettings::load_from(&settings_path);
        let provider = make_provider(&settings);
        let conversation = Conversation::new(provider.id());
        let mut store = Self {
            app,
            settings_path,
            settings,
            visible: false,
            sidebar_width_dirty: false,
            conversation,
            streaming: false,
            provider,
            turn: None,
            events: None,
            registry: Arc::new(tools::ToolRegistry::standard()),
            server: None,
            tool_calls: None,
            pending: Vec::new(),
            accept_all: false,
            next_edit_id: 0,
            next_turn_generation: 0,
            turn_generation: 0,
            notice: None,
            history: None,
            cli_status: None,
        };
        store.sync_server();
        store
    }
    fn sync_server(&mut self) {
        if !self.settings.enabled {
            self.server = None;
            self.tool_calls = None;
            return;
        }
        if self.server.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            match mcp_server::McpServer::start(self.registry.clone(), self.settings.allow_edits, tx)
            {
                Ok(server) => {
                    self.server = Some(server);
                    self.tool_calls = Some(rx);
                    self.notice = None;
                }
                Err(err) => {
                    crate::state::log_line(&format!("[ai] MCP server failed: {err}"));
                    self.notice = Some(format!("Document tools are unavailable: {err}"));
                }
            }
        }
        if let Some(server) = &self.server {
            server.set_allow_edits(self.settings.allow_edits);
        }
    }
    fn run_tool(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let registry = self.registry.clone();
        let tool = registry
            .get(name)
            .ok_or_else(|| format!("Unknown tool: {name}"))?;
        if tool.is_edit() && !self.settings.allow_edits {
            return Err("Editing is turned off in Vimbatim's AI settings.".into());
        }
        self.app.update(cx, |state, _| tool.run(state, args))
    }
    fn handle_tool(&mut self, request: mcp_server::ToolRequest, cx: &mut Context<Self>) {
        if self.turn_generation == 0 || request.generation != self.turn_generation {
            let _ = request
                .reply
                .send(Err("This tool call belongs to a stopped turn.".into()));
            return;
        }
        let registry = self.registry.clone();
        let Some(tool) = registry.get(&request.name) else {
            let _ = request
                .reply
                .send(Err(format!("Unknown tool: {}", request.name)));
            return;
        };
        let decision = if tool.always_ask() && !self.accept_all {
            approval::Decision::Ask
        } else {
            approval::decide(tool.is_edit(), self.settings.edit_mode, self.accept_all)
        };
        match decision {
            approval::Decision::Run => {
                let result = self.run_tool(&request.name, &request.args, cx);
                let _ = request.reply.send(result);
            }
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
                Err(e) => {
                    let _ = request.reply.send(Err(e));
                }
            },
        }
    }
    fn take_pending(&mut self, id: u64) -> Option<approval::PendingEdit> {
        let i = self.pending.iter().position(|e| e.id == id)?;
        Some(self.pending.remove(i))
    }
    pub fn accept_edit(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(edit) = self.take_pending(id) {
            let result = tools::check_fresh(self.app.read(cx), &edit.preview)
                .and_then(|()| self.run_tool(&edit.tool, &edit.args, cx));
            edit.resolve(result);
            cx.notify()
        }
    }
    /// What a rejected card answers: most tools report an error, the
    /// permission prompt answers with a deny.
    fn declined(&self, tool: &str) -> Result<String, String> {
        self.registry
            .get(tool)
            .map_or(Err(approval::DECLINED.into()), |t| t.declined())
    }
    pub fn reject_edit(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(edit) = self.take_pending(id) {
            let answer = self.declined(&edit.tool);
            edit.resolve(answer)
        }
        cx.notify()
    }
    pub fn accept_all_edits(&mut self, cx: &mut Context<Self>) {
        self.accept_all = true;
        let ids: Vec<_> = self.pending.iter().map(|e| e.id).collect();
        for id in ids {
            self.accept_edit(id, cx)
        }
    }
    fn reject_all_pending(&mut self) {
        for edit in std::mem::take(&mut self.pending) {
            let answer = self.declined(&edit.tool);
            edit.resolve(answer)
        }
    }
    pub fn app_palette(&self, cx: &App) -> crate::theme::Palette {
        self.app.read(cx).current_palette()
    }
    pub fn check_cli(&mut self, cx: &mut Context<Self>) {
        self.cli_status = Some(
            self.provider
                .locate(self.settings.cli_override())
                .map(|cli| {
                    let version = std::process::Command::new(&cli)
                        .arg("--version")
                        .output()
                        .ok()
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "version unknown".into());
                    format!("{} — {version}", cli.display())
                }),
        );
        cx.notify();
    }
    pub fn toggle_history(&mut self, cx: &mut Context<Self>) {
        self.history = if self.history.is_some() {
            None
        } else {
            Some(session::list(&session::sessions_dir()))
        };
        cx.notify();
    }
    pub fn open_conversation(&mut self, id: &str, cx: &mut Context<Self>) {
        self.stop(cx);
        if let Some(c) = session::load(&session::sessions_dir(), id) {
            self.conversation = c;
        }
        self.history = None;
        cx.notify();
    }
    pub fn completion_candidates(&self, kind: input::CompletionKind, cx: &App) -> Vec<String> {
        match kind {
            input::CompletionKind::Skill => {
                let mut out: Vec<String> = COMMANDS.iter().map(|(n, _)| n.to_string()).collect();
                out.extend(skills::list(&skills::skills_dir()));
                out.sort();
                out.dedup();
                out
            }
            input::CompletionKind::Mention => {
                let mut out: Vec<String> = self
                    .app
                    .read(cx)
                    .ai_tabs()
                    .into_iter()
                    .map(|t| t.title)
                    .collect();
                let root = self.app.read(cx).workspace().working_directory.clone();
                out.extend(doc_text::workspace_documents(&root));
                out.sort();
                out.dedup();
                out
            }
        }
    }
    pub fn models(&self) -> Vec<String> {
        self.provider.models()
    }
    pub fn resize_sidebar(&mut self, width: f32, cx: &mut Context<Self>) {
        self.settings.sidebar_width = settings::clamp_sidebar_width(width);
        self.sidebar_width_dirty = true;
        cx.notify();
    }
    pub fn finish_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_width_dirty {
            if let Err(e) = self.settings.save_to(&self.settings_path) {
                crate::state::log_line(&format!("[ai] could not save ai.json: {e}"));
            }
            self.sidebar_width_dirty = false;
            cx.notify();
        }
    }
    /// Moves the chat from the sidebar to a tab.
    pub fn open_in_tab(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        let chat = TabKind::Chat(self.conversation.id.clone());
        self.app.update(cx, |app, cx| {
            app.open_view(chat);
            cx.notify();
        });
        cx.notify();
    }
    pub fn is_in_tab(&self, cx: &App) -> bool {
        let app = self.app.read(cx);
        app.chat_tab().is_some_and(|(id, _)| app.is_on_screen(id))
    }
    /// How much of the window's right side the sidebar takes up.
    pub fn docked_width(&self, cx: &App) -> f32 {
        match self.is_docked(cx) {
            true => self.settings.sidebar_width,
            false => 0.0,
        }
    }
    pub fn is_docked(&self, cx: &App) -> bool {
        self.settings.enabled && self.visible && !self.is_in_tab(cx)
    }
    pub fn toggle_visible(&mut self) {
        if self.settings.enabled {
            self.visible = !self.visible;
            let _ = self.settings.save_to(&self.settings_path);
            self.sidebar_width_dirty = false;
        }
    }
    pub fn update_settings(
        &mut self,
        change: impl FnOnce(&mut AiSettings),
        cx: &mut Context<Self>,
    ) {
        let before = self.settings.provider.clone();
        change(&mut self.settings);
        self.settings.sidebar_width = settings::clamp_sidebar_width(self.settings.sidebar_width);
        if self.settings.provider != before {
            // Sessions and model names belong to one CLI.
            self.new_conversation(cx);
            self.provider = make_provider(&self.settings);
            self.conversation = Conversation::new(self.provider.id());
            self.settings.model = None;
            self.cli_status = None;
        }
        if !self.settings.enabled {
            self.stop(cx);
            self.visible = false
        }
        self.sync_server();
        if let Err(e) = self.settings.save_to(&self.settings_path) {
            crate::state::log_line(&format!("[ai] could not save ai.json: {e}"))
        }
        self.sidebar_width_dirty = false;
        cx.notify()
    }
    pub fn send(&mut self, typed: String, cx: &mut Context<Self>) {
        let typed = typed.trim().to_string();
        if typed.is_empty() || !self.settings.enabled {
            return;
        }
        if let Some((name, arg)) = parse_command(&typed) {
            self.run_command(name, arg, cx);
            return cx.notify();
        }
        self.begin(&typed, false, self.settings.include_selection, cx)
    }
    pub fn run_skill(&mut self, name: &str, cx: &mut Context<Self>) -> Result<(), String> {
        skill_gate(self.settings.enabled, self.streaming, name)?;
        if skill_needs_selection(name)
            && self
                .app
                .read(cx)
                .ai_active_context()
                .is_none_or(|c| c.text.is_empty())
        {
            return Err("Select the text to translate first".into());
        }
        self.visible = true;
        self.begin(&format!("/{name}"), false, true, cx);
        Ok(())
    }
    pub fn run_skill_or_report(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Err(msg) = self.run_skill(name, cx) {
            self.app.update(cx, |s, cx| {
                s.info(msg);
                cx.notify()
            });
        }
    }
    /// A reply from Vimbatim itself, shown in the chat but never sent.
    fn say(&mut self, text: String) {
        self.conversation.items.push(ChatItem::Assistant { text });
    }
    fn run_command(&mut self, name: &str, arg: &str, cx: &mut Context<Self>) {
        match name {
            "clear" => self.new_conversation(cx),
            "history" => self.toggle_history(cx),
            "compact" if self.conversation.provider_session_id.is_none() => {
                self.say("Nothing to compact yet.".into())
            }
            // The CLI runs its own /compact; it must arrive as the whole
            // prompt, so no skill expansion and no context block.
            "compact" if self.provider.id() == pi::ID => {
                self.say("/compact is only available with Claude Code; Pi compacts long conversations on its own.".into())
            }
            "compact" => self.begin("/compact", true, false, cx),
            "model" => {
                let models = self.models();
                if arg.is_empty() {
                    let now = self.settings.model.as_deref().unwrap_or("default");
                    self.say(format!("Model: {now}. Available: {}.", models.join(", ")))
                } else if models.iter().any(|m| m == arg) {
                    let model = (arg != "default").then(|| arg.to_string());
                    self.update_settings(|s| s.model = model, cx);
                    self.say(format!("Model set to {arg}."))
                } else {
                    self.say(format!(
                        "Unknown model \"{arg}\". Available: {}.",
                        models.join(", ")
                    ))
                }
            }
            _ => {
                let mut help: Vec<String> = COMMANDS
                    .iter()
                    .map(|(n, what)| format!("- `/{n}` — {what}"))
                    .collect();
                help.extend(
                    skills::list(&skills::skills_dir())
                        .into_iter()
                        .filter(|n| parse_command(&format!("/{n}")).is_none())
                        .map(|n| format!("- `/{n}` — skill")),
                );
                self.say(help.join("\n"))
            }
        }
    }
    fn begin(&mut self, typed: &str, raw: bool, force_selection: bool, cx: &mut Context<Self>) {
        self.begin_as(typed, typed, raw, force_selection, cx)
    }
    /// `begin`, with something shorter than the prompt shown in the chat.
    fn begin_as(
        &mut self,
        shown: &str,
        typed: &str,
        raw: bool,
        force_selection: bool,
        cx: &mut Context<Self>,
    ) {
        if self.streaming {
            return;
        }
        self.conversation.push_user(shown);
        match self.start_turn(typed, raw, force_selection, cx) {
            Ok(()) => {
                self.streaming = true;
                self.start_pump(cx)
            }
            Err(e) => {
                self.conversation.apply(&AgentEvent::Error(e));
                self.finish_turn();
            }
        }
        cx.notify()
    }
    fn start_turn(
        &mut self,
        typed: &str,
        raw: bool,
        force_selection: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let cli = self.provider.locate(self.settings.cli_override())?;
        let dir = run_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        self.next_turn_generation += 1;
        self.turn_generation = self.next_turn_generation;
        let local = self
            .server
            .as_ref()
            .map(|s| {
                s.begin_turn(self.turn_generation)
                    .map(|token| (s.port, token))
            })
            .transpose()
            .map_err(|e| e.to_string())?;
        let vimbatim = local.as_ref().map(|(port, token)| (*port, token.as_str()));
        let (mcp, mut allowed) = claude_code::build_mcp_config(&self.settings, vimbatim);
        let mcp_path = dir.join("mcp.json");
        let system_path = dir.join("system.txt");
        std::fs::write(&mcp_path, mcp).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&mcp_path, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::write(
            &system_path,
            build_system_prompt(&self.settings.custom_instructions),
        )
        .map_err(|e| e.to_string())?;
        let builtins = builtin_tools(&self.settings);
        allowed.extend(builtins.iter().cloned());
        let request = TurnRequest {
            prompt: if raw {
                typed.to_string()
            } else {
                let expanded = skills::expand(&skills::skills_dir(), typed);
                let context = self
                    .app
                    .read(cx)
                    .ai_active_context()
                    .map(|s| context_block(&s));
                compose_prompt(&expanded, context.as_deref(), force_selection)
            },
            // A conversation opened from history may belong to the other CLI.
            session_id: self
                .conversation
                .provider_session_id
                .clone()
                .filter(|_| self.conversation.provider_id == self.provider.id()),
            model: self.settings.model.clone(),
            cwd: self.app.read(cx).workspace().working_directory.clone(),
            system_prompt_path: system_path,
            mcp_config_path: mcp_path,
            strict_mcp: !self.settings.inherit_cli_mcp,
            builtin_tools: builtins,
            allowed_tools: allowed,
            permission_tool: vimbatim.map(|_| tools::permission::CLI_NAME.into()),
            vimbatim: local.clone(),
            env: settings::parse_kv_lines(&self.settings.env),
        };
        self.conversation.provider_id = self.provider.id().into();
        let (tx, rx) = std::sync::mpsc::channel();
        self.turn = Some(self.provider.start_turn(&cli, request, tx)?);
        self.events = Some(rx);
        Ok(())
    }
    fn start_pump(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(PUMP_INTERVAL).await;
            let keep = this.update(cx, |this: &mut AiStore, cx| {
                let keep = this.pump(cx);
                cx.notify();
                keep
            });
            if !matches!(keep, Ok(true)) {
                return;
            }
        })
        .detach()
    }
    fn pump(&mut self, cx: &mut Context<Self>) -> bool {
        let requests: Vec<_> = self
            .tool_calls
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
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
    }
    fn finish_turn(&mut self) {
        self.turn_generation = 0;
        if let Some(server) = &self.server {
            server.end_turn();
        }
        if let Some(rx) = &self.tool_calls {
            for request in rx.try_iter() {
                let _ = request.reply.send(Err("The agent turn has ended.".into()));
            }
        }
        self.reject_all_pending();
        self.accept_all = false;
        self.streaming = false;
        self.turn = None;
        self.events = None;
        self.conversation.forget_session_if_turn_failed();
        self.conversation.end_turn();
        if let Err(e) = session::save(&session::sessions_dir(), &self.conversation) {
            crate::state::log_line(&format!("[ai] save conversation failed: {e}"))
        }
    }
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(mut t) = self.turn.take() {
            t.cancel()
        }
        if self.streaming {
            self.finish_turn()
        }
        cx.notify()
    }
    pub fn new_conversation(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        self.conversation = Conversation::new(self.provider.id());
        cx.notify()
    }
}

#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vimbatim-ai-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod context_tests {
    use super::*;
    #[test]
    fn only_known_slash_commands_are_built_in() {
        assert_eq!(parse_command("/clear"), Some(("clear", "")));
        assert_eq!(parse_command("/model  opus "), Some(("model", "opus")));
        assert_eq!(parse_command("/compact"), Some(("compact", "")));
        assert_eq!(parse_command("/cut-card now"), None);
        assert_eq!(parse_command("/clearly"), None);
        assert_eq!(parse_command("say /clear"), None);
    }
    #[test]
    fn context_is_bounded_and_cli_path_field_round_trips() {
        let selection = crate::state::AiSelection {
            title: "1AC".into(),
            text: "é".repeat(5000),
            first_paragraph: 3,
            last_paragraph: 4,
        };
        let context = context_block(&selection);
        assert!(context.contains("paragraphs 3-4 (truncated)"));
        assert_eq!(
            context.chars().filter(|c| *c == 'é').count(),
            MAX_SELECTION_CHARS
        );
        let mut settings = AiSettings::default();
        settings_view::write_field(
            &mut settings,
            settings_view::Field::CliPath,
            " /opt/claude ",
        );
        assert_eq!(
            settings_view::read_field(&settings, settings_view::Field::CliPath),
            "/opt/claude"
        );
        settings_view::write_field(&mut settings, settings_view::Field::CliPath, " ");
        assert_eq!(settings.cli_path, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::{
        provider::AgentEvent,
        session::{ChatItem, Conversation},
        settings::AiSettings,
    };
    #[test]
    fn system_prompt_keeps_core_instructions_and_appends_custom_text() {
        let base = build_system_prompt("");
        assert!(base.contains("read_document"));
        assert!(base.contains("pocket"));
        assert!(!base.contains("User instructions"));
        let custom = build_system_prompt(" Always answer in French. ");
        assert!(custom.starts_with(&base));
        assert!(custom.contains("User instructions"));
        assert!(custom.trim_end().ends_with("Always answer in French."));
    }
    #[test]
    fn web_tools_follow_the_setting_and_subagents_are_always_on() {
        assert_eq!(
            builtin_tools(&AiSettings::default()),
            vec!["Task", "WebSearch", "WebFetch"]
        );
        let off = AiSettings {
            web_access: false,
            ..AiSettings::default()
        };
        assert_eq!(builtin_tools(&off), vec!["Task"], "subagents stay on");
    }
    #[test]
    fn drain_applies_events_and_finishes_on_terminal_event() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Conversation::new("claude-code");
        tx.send(AgentEvent::TextDelta("Hi".into())).unwrap();
        assert_eq!(drain(&rx, &mut c), TurnState::Running);
        assert_eq!(c.items, vec![ChatItem::Assistant { text: "Hi".into() }]);
        tx.send(AgentEvent::Done).unwrap();
        assert_eq!(drain(&rx, &mut c), TurnState::Finished);
    }
    #[test]
    fn drain_finishes_errors_and_disconnected_channels() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Conversation::new("x");
        tx.send(AgentEvent::Error("boom".into())).unwrap();
        assert_eq!(drain(&rx, &mut c), TurnState::Finished);
        assert_eq!(
            c.items,
            vec![ChatItem::Error {
                text: "boom".into()
            }]
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Conversation::new("x");
        drop(tx);
        assert_eq!(drain(&rx, &mut c), TurnState::Finished);
        assert!(matches!(c.items.last(), Some(ChatItem::Error { .. })));
    }
    #[test]
    fn drain_keeps_queued_events_before_done() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut c = Conversation::new("x");
        tx.send(AgentEvent::TextDelta("a".into())).unwrap();
        tx.send(AgentEvent::TextDelta("b".into())).unwrap();
        tx.send(AgentEvent::Done).unwrap();
        drop(tx);
        assert_eq!(drain(&rx, &mut c), TurnState::Finished);
        assert_eq!(c.items, vec![ChatItem::Assistant { text: "ab".into() }]);
    }

    #[test]
    fn skill_gate_reports_disabled_before_busy_and_names_the_command() {
        let e = skill_gate(false, true, "translate").unwrap_err();
        assert!(e.contains("Turn on AI") && e.contains("Translate"), "{e}");
        assert_eq!(
            skill_gate(true, true, "translate").unwrap_err(),
            "The AI is busy; try again when it finishes"
        );
        assert!(skill_gate(true, false, "translate").is_ok());
    }
    #[test]
    fn only_translate_needs_a_selection() {
        assert!(skill_needs_selection("translate"));
        for n in ["repair-text", "repair-formatting", "underline-card", "cite"] {
            assert!(!skill_needs_selection(n), "{n}");
        }
    }
    #[test]
    fn compose_prompt_attaches_context_only_when_asked() {
        assert_eq!(
            compose_prompt("Do it.", Some("[ctx]\n"), true),
            "[ctx]\nDo it."
        );
        assert_eq!(compose_prompt("Do it.", Some("[ctx]\n"), false), "Do it.");
        assert_eq!(compose_prompt("Do it.", None, true), "Do it.");
    }
    #[gpui::test]
    fn run_skill_when_disabled_returns_the_message_and_reports_it(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let app = cx.new(|_| crate::state::AppState::ai_test_state(&["card text"]));
        let store = cx.new(|cx| AiStore::new(app.clone(), cx));
        store.update(cx, |s, cx| {
            s.settings.enabled = false;
            s.run_skill_or_report("repair-text", cx);
        });
        let msg = app.read_with(cx, |a, _| a.notifications().last().unwrap().message.clone());
        assert!(
            msg.contains("Turn on AI") && msg.contains("Repair Text"),
            "{msg}"
        );
    }
    #[gpui::test]
    fn run_skill_while_busy_is_refused_and_sends_nothing(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let app = cx.new(|_| crate::state::AppState::ai_test_state(&["card text"]));
        let store = cx.new(|cx| AiStore::new(app, cx));
        let err = store.update(cx, |s, cx| {
            s.settings.enabled = true;
            s.streaming = true;
            s.run_skill("repair-text", cx).unwrap_err()
        });
        assert!(err.contains("busy"));
        assert!(store.read_with(cx, |s, _| s.conversation.items.is_empty()));
    }
    #[gpui::test]
    fn translate_without_a_selection_says_so(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let app = cx.new(|_| crate::state::AppState::ai_test_state(&["card text"]));
        let store = cx.new(|cx| AiStore::new(app, cx));
        let err = store.update(cx, |s, cx| {
            s.settings.enabled = true;
            s.run_skill("translate", cx).unwrap_err()
        });
        assert!(err.contains("Select"), "{err}");
    }
    #[gpui::test]
    fn run_skill_shows_the_sidebar_and_sends_the_skill_command_even_with_include_selection_off(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        let app = cx.new(|_| crate::state::AppState::ai_test_state(&["card text"]));
        let store = cx.new(|cx| AiStore::new(app, cx));
        store.update(cx, |s, cx| {
            s.settings.enabled = true;
            s.settings.include_selection = false;
            s.settings.cli_path = Some("/nonexistent/claude".into()); // no real CLI is started
            s.visible = false;
            s.run_skill("repair-text", cx).unwrap();
            assert!(s.visible);
            assert!(s
                .conversation
                .items
                .iter()
                .any(|i| matches!(i, ChatItem::User { text } if text == "/repair-text")));
        });
    }
}
