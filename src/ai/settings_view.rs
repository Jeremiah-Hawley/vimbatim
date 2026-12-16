use crate::{
    ai::{
        input::apply_key,
        settings::{AiSettings, EditMode, McpServerEntry},
        AiStore,
    },
    keybinds::PasteAction,
    theme::{radius, space, Palette},
};
use gpui::prelude::*;
use gpui::*;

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
        matches!(self, Self::Instructions | Self::Env | Self::ServerExtra(_))
    }
}
pub fn read_field(s: &AiSettings, f: Field) -> String {
    match f {
        Field::CliPath => s
            .cli_override()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
        Field::Instructions => s.custom_instructions.clone(),
        Field::Env => s.env.clone(),
        Field::ServerName(i) => s
            .mcp_servers
            .get(i)
            .map(|x| x.name.clone())
            .unwrap_or_default(),
        Field::ServerTarget(i) => s
            .mcp_servers
            .get(i)
            .map(|x| x.target.clone())
            .unwrap_or_default(),
        Field::ServerExtra(i) => s
            .mcp_servers
            .get(i)
            .map(|x| x.extra.clone())
            .unwrap_or_default(),
    }
}
pub fn write_field(s: &mut AiSettings, f: Field, value: &str) {
    match f {
        Field::CliPath => {
            let v = value.trim();
            let path = (!v.is_empty()).then(|| v.into());
            if s.provider == crate::ai::pi::ID {
                s.pi_cli_path = path
            } else {
                s.cli_path = path
            }
        }
        Field::Instructions => s.custom_instructions = value.into(),
        Field::Env => s.env = value.into(),
        Field::ServerName(i) => {
            if let Some(x) = s.mcp_servers.get_mut(i) {
                x.name = value.into()
            }
        }
        Field::ServerTarget(i) => {
            if let Some(x) = s.mcp_servers.get_mut(i) {
                x.target = value.into()
            }
        }
        Field::ServerExtra(i) => {
            if let Some(x) = s.mcp_servers.get_mut(i) {
                x.extra = value.into()
            }
        }
    }
}
pub struct AiSettingsView {
    store: Entity<AiStore>,
    focus: FocusHandle,
    editing: Option<(Field, String)>,
}
impl AiSettingsView {
    pub fn new(store: Entity<AiStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            focus: cx.focus_handle(),
            editing: None,
        }
    }
    fn set(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut AiSettings)) {
        self.store.update(cx, |s, cx| s.update_settings(f, cx))
    }
    fn start(&mut self, f: Field, w: &mut Window, cx: &mut Context<Self>) {
        let text = read_field(&self.store.read(cx).settings, f);
        self.editing = Some((f, text));
        self.focus.clone().focus(w, cx);
        cx.notify()
    }
    fn paste(&mut self, _: &PasteAction, _: &mut Window, cx: &mut Context<Self>) {
        if let (Some((field, text)), Some(paste)) = (
            self.editing.as_mut(),
            cx.read_from_clipboard().and_then(|item| item.text()),
        ) {
            text.push_str(&paste);
            let field = *field;
            let value = text.clone();
            self.set(cx, move |s| write_field(s, field, &value));
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((field, text)) = self.editing.as_mut() else {
            return;
        };
        match e.keystroke.key.as_str() {
            "escape" | "tab" => self.editing = None,
            "enter" if !field.multiline() => self.editing = None,
            _ => {
                if !apply_key(text, &e.keystroke, field.multiline()) {
                    return;
                }
                let f = *field;
                let value = text.clone();
                self.set(cx, move |s| write_field(s, f, &value));
            }
        }
        cx.stop_propagation();
        cx.notify()
    }
    fn text_field(
        &mut self,
        label: &'static str,
        f: Field,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let editing = self
            .editing
            .as_ref()
            .filter(|(x, _)| *x == f)
            .map(|(_, t)| format!("{t}▏"));
        let stored = read_field(&self.store.read(cx).settings, f);
        let shown = editing.unwrap_or_else(|| {
            if stored.is_empty() {
                format!("{label}…")
            } else {
                stored
            }
        });
        div()
            .id(ElementId::Name(format!("ai-field-{f:?}").into()))
            .p(px(space::SM))
            .rounded(px(radius::MD))
            .bg(rgb(p.editor_bg))
            .border_1()
            .border_color(rgb(p.border))
            .text_xs()
            .child(shown)
            .on_click(cx.listener(move |this, _, w, cx| this.start(f, w, cx)))
    }
    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        p: Palette,
        cx: &mut Context<Self>,
        f: fn(&mut AiSettings),
    ) -> Div {
        div().flex().justify_between().child(label).child(
            div()
                .id(id)
                .px(px(space::SM))
                .cursor_pointer()
                .bg(rgb(p.chrome_elevated))
                .child(if on { "On" } else { "Off" })
                .on_click(cx.listener(move |this, _, _, cx| this.set(cx, f))),
        )
    }
}
impl Render for AiSettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.store.read(cx).settings.clone();
        let p = self.store.read(cx).app_palette(cx);
        let cli = self.store.read(cx).cli_status.clone();
        let pi = settings.provider == crate::ai::pi::ID;
        let mut server_fields: Vec<AnyElement> = Vec::new();
        for (i, server) in settings.mcp_servers.iter().enumerate() {
            server_fields.push(
                div()
                    .flex()
                    .justify_between()
                    .child(format!("Server {}", i + 1))
                    .child(
                        div()
                            .id(ElementId::Name(format!("ai-server-enable-{i}").into()))
                            .cursor_pointer()
                            .child(if server.enabled { "On" } else { "Off" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set(cx, move |s| {
                                    if let Some(server) = s.mcp_servers.get_mut(i) {
                                        server.enabled = !server.enabled
                                    }
                                })
                            })),
                    )
                    .into_any_element(),
            );
            server_fields.push(
                self.text_field("Server name", Field::ServerName(i), p, cx)
                    .into_any_element(),
            );
            server_fields.push(
                self.text_field("URL or command", Field::ServerTarget(i), p, cx)
                    .into_any_element(),
            );
            server_fields.push(
                self.text_field("Headers or environment", Field::ServerExtra(i), p, cx)
                    .into_any_element(),
            );
            server_fields.push(
                div()
                    .id(ElementId::Name(format!("ai-server-remove-{i}").into()))
                    .cursor_pointer()
                    .child("Remove server")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set(cx, move |s| {
                            if i < s.mcp_servers.len() {
                                s.mcp_servers.remove(i);
                            }
                        })
                    }))
                    .into_any_element(),
            );
        }
        div()
            .id("ai-settings-view")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::paste))
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child("AI integration"),
            )
            .child(self.toggle(
                "ai-enabled-setting",
                "Enable AI",
                settings.enabled,
                p,
                cx,
                |s| s.enabled = !s.enabled,
            ))
            .child(self.toggle(
                "ai-edits-setting",
                "Allow document edits",
                settings.allow_edits,
                p,
                cx,
                |s| s.allow_edits = !s.allow_edits,
            ))
            .child(self.toggle(
                "ai-web-setting",
                "Web access",
                settings.web_access,
                p,
                cx,
                |s| s.web_access = !s.web_access,
            ))
            .child(self.toggle(
                "ai-context-setting",
                "Include active document and selection",
                settings.include_selection,
                p,
                cx,
                |s| s.include_selection = !s.include_selection,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(space::XS))
                    .child("Edit approval")
                    .child(
                        div()
                            .id("ai-edit-mode")
                            .cursor_pointer()
                            .child(match settings.edit_mode {
                                EditMode::Ask => "Ask",
                                EditMode::Apply => "Apply",
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set(cx, |s| {
                                    s.edit_mode = if s.edit_mode == EditMode::Ask {
                                        EditMode::Apply
                                    } else {
                                        EditMode::Ask
                                    }
                                })
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(space::XS))
                    .child("Agent")
                    .child(
                        div()
                            .id("ai-provider")
                            .px(px(space::SM))
                            .cursor_pointer()
                            .bg(rgb(p.chrome_elevated))
                            .child(if pi { "Pi" } else { "Claude Code" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set(cx, |s| {
                                    s.provider = if s.provider == crate::ai::pi::ID {
                                        "claude-code".into()
                                    } else {
                                        crate::ai::pi::ID.into()
                                    }
                                })
                            })),
                    ),
            )
            .when(pi, |d| {
                d.child(div().text_xs().text_color(rgb(p.text_muted)).child(
                    "Pi uses its own login and models (set up with `pi /login`); the model menu lists Pi's enabledModels. Vimbatim's document tools reach Pi through an extension. Web access and the managed MCP servers below apply to Claude Code only; with \"Inherit CLI MCP servers\" on, Pi loads your own Pi extensions.",
                ))
            })
            .child(div().child(if pi {
                "Pi CLI path (blank = automatic)"
            } else {
                "Claude Code CLI path (blank = automatic)"
            }))
            .child(self.text_field("CLI path", Field::CliPath, p, cx))
            .child(div().child("Custom instructions"))
            .child(self.text_field("Instructions", Field::Instructions, p, cx))
            .child(div().child("Environment variables (NAME=value per line)"))
            .child(self.text_field("Environment", Field::Env, p, cx))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(space::XS))
                    .child(div().text_xs().child(format!(
                        "Your skills: put name.md files in {} to add /name commands or replace the built-in ones",
                        crate::ai::skills::skills_dir().display()
                    )))
                    .child(
                        div()
                            .id("ai-open-skills")
                            .px(px(space::SM))
                            .cursor_pointer()
                            .bg(rgb(p.chrome_elevated))
                            .child("Open folder")
                            .on_click(|_, _, cx| {
                                cx.open_url(&crate::ai::skills::skills_folder_url())
                            }),
                    ),
            )
            .child(self.toggle(
                "ai-inherit-mcp",
                "Inherit CLI MCP servers, plugins and hooks",
                settings.inherit_cli_mcp,
                p,
                cx,
                |s| s.inherit_cli_mcp = !s.inherit_cli_mcp,
            ))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child("Managed MCP servers"),
            )
            .children(server_fields)
            .child(
                div()
                    .id("ai-server-add")
                    .cursor_pointer()
                    .child("Add MCP server")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set(cx, |s| s.mcp_servers.push(McpServerEntry::default()))
                    })),
            )
            .child(
                div()
                    .id("ai-check-cli")
                    .cursor_pointer()
                    .child("Check CLI")
                    .on_click(
                        cx.listener(|this, _, _, cx| {
                            this.store.update(cx, |s, cx| s.check_cli(cx))
                        }),
                    ),
            )
            .when_some(cli, |d, result| {
                d.child(match result {
                    Ok(s) => s,
                    Err(e) => e,
                })
            })
    }
}
