use crate::{
    ai::{
        input::{apply_key, filter, PromptInput},
        markdown::{self, Block, Span},
        selection::{self, TextSelection},
        session::ChatItem,
        AiStore,
    },
    keybinds::{CopyAction, PasteAction, ToggleAiSidebarAction},
    theme::{radius, space, Palette},
};
use gpui::prelude::*;
use gpui::*;
#[derive(Clone)]
pub struct AiResizePayload;
impl Render for AiResizePayload {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}
pub struct AiSidebar {
    store: Entity<AiStore>,
    focus: FocusHandle,
    input: PromptInput,
    scroll: ScrollHandle,
    last_message_len: usize,
    input_scroll: ScrollHandle,
    last_input_len: usize,
    model_menu_open: bool,
    /// Set when a click outside the model menu just closed it; `render`
    /// clears it. Same reopen-race guard as `FormattingRibbon::dismissed`.
    model_menu_dismissed: bool,
    /// Layout of the prompt as last drawn, for mapping a click to a cursor.
    input_layout: TextLayout,
    /// Focus for the chat list, so Ctrl+C there copies the chat selection.
    messages_focus: FocusHandle,
    selection: TextSelection,
    /// Every selectable text block in the last render, in draw order, with
    /// its layout for mapping the mouse to a byte offset.
    blocks: Vec<(String, TextLayout)>,
}
impl AiSidebar {
    pub fn new(store: Entity<AiStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            focus: cx.focus_handle(),
            input: PromptInput::default(),
            scroll: ScrollHandle::new(),
            last_message_len: 0,
            input_scroll: ScrollHandle::new(),
            last_input_len: 0,
            model_menu_open: false,
            model_menu_dismissed: false,
            input_layout: TextLayout::default(),
            messages_focus: cx.focus_handle(),
            selection: TextSelection::default(),
            blocks: Vec::new(),
        }
    }
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.input.take();
        self.store.update(cx, |s, cx| s.send(text, cx));
    }
    fn paste(&mut self, _: &PasteAction, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.input.insert(&text);
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn copy(&mut self, _: &CopyAction, _: &mut Window, cx: &mut Context<Self>) {
        let texts: Vec<String> = self.blocks.iter().map(|(t, _)| t.clone()).collect();
        let text = self.selection.text(&texts);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        cx.stop_propagation();
    }
    /// Blocks are stacked in draw order: take the last one starting above the mouse.
    fn hit(&self, pos: Point<Pixels>) -> Option<selection::Pos> {
        let k = self
            .blocks
            .iter()
            .rposition(|(_, layout)| layout.bounds().top() <= pos.y)
            .or((!self.blocks.is_empty()).then_some(0))?;
        let (Ok(i) | Err(i)) = self.blocks[k].1.index_for_position(pos);
        Some((k, i))
    }
    /// Draws `text` as a selectable block.
    fn selectable(
        &mut self,
        text: String,
        highlights: Vec<(std::ops::Range<usize>, HighlightStyle)>,
        p: Palette,
    ) -> StyledText {
        let selected = self.selection.in_block(self.blocks.len(), &text);
        let styled = StyledText::new(text.clone()).with_highlights(selection::with_selection(
            highlights,
            selected,
            rgb(p.selection).into(),
        ));
        self.blocks.push((text, styled.layout().clone()));
        styled
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(completion) = self.input.completion() {
            let candidates = self
                .store
                .read(cx)
                .completion_candidates(completion.kind, cx);
            let matches = filter(&candidates, &completion.query);
            match e.keystroke.key.as_str() {
                "up" if !matches.is_empty() => {
                    self.input.popup_index = self.input.popup_index.saturating_sub(1);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "down" if !matches.is_empty() => {
                    self.input.popup_index = (self.input.popup_index + 1).min(matches.len() - 1);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                "tab" if !matches.is_empty() => {
                    let i = self.input.popup_index.min(matches.len() - 1);
                    self.input.accept(&matches[i]);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        match e.keystroke.key.as_str() {
            "backspace" => self.input.backspace(),
            "delete" => self.input.delete(),
            "left" => self.input.left(),
            "right" => self.input.right(),
            "up" => self.input.up(),
            "down" => self.input.down(),
            "home" => self.input.home(),
            "end" => self.input.end(),
            "enter" if !e.keystroke.modifiers.shift => self.submit(cx),
            "enter" => self.input.insert("\n"),
            "escape" => self.store.update(cx, |s, cx| s.stop(cx)),
            _ => {
                let mut typed = String::new();
                if !apply_key(&mut typed, &e.keystroke, true) {
                    return;
                }
                self.input.insert(&typed);
            }
        }
        cx.stop_propagation();
        cx.notify()
    }
    fn button(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        p: Palette,
    ) -> Stateful<Div> {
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
            .child(label.into())
    }
    /// Copies a whole message, alongside mouse selection.
    fn copy_button(i: usize, text: &str, p: Palette, cx: &Context<Self>) -> AnyElement {
        let text = text.to_string();
        div()
            .flex()
            .child(
                Self::button(ElementId::Name(format!("ai-copy-{i}").into()), "Copy", p).on_click(
                    cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                    }),
                ),
            )
            .into_any_element()
    }
    fn spans(&mut self, spans: &[Span], p: Palette) -> StyledText {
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
        self.selectable(text, highlights, p)
    }
    fn render_markdown(&mut self, text: &str, p: Palette) -> Vec<AnyElement> {
        markdown::parse(text)
            .into_iter()
            .map(|b| match b {
                Block::Paragraph(s) => div().child(self.spans(&s, p)).into_any_element(),
                Block::Heading(_, s) => div()
                    .font_weight(FontWeight::BOLD)
                    .child(self.spans(&s, p))
                    .into_any_element(),
                Block::Bullet(s) => div()
                    .flex()
                    .flex_row()
                    .gap(px(space::XS))
                    .child("•")
                    // A flex-row child is measured unwrapped unless it may shrink.
                    .child(div().flex_1().min_w_0().child(self.spans(&s, p)))
                    .into_any_element(),
                Block::Table(rows) => div()
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(rgb(p.border))
                    .children(rows.into_iter().enumerate().map(|(i, row)| {
                        div()
                            .flex()
                            .flex_row()
                            .when(i > 0, |d| d.border_t_1().border_color(rgb(p.border)))
                            .when(i == 0, |d| d.font_weight(FontWeight::BOLD))
                            .children(row.into_iter().enumerate().map(|(j, cell)| {
                                // ponytail: equal-width columns; size by content
                                // if lopsided tables read badly.
                                div()
                                    .flex_1()
                                    .flex_basis(px(0.))
                                    .min_w_0()
                                    .px(px(space::XS))
                                    .when(j > 0, |d| d.border_l_1().border_color(rgb(p.border)))
                                    .child(self.spans(&cell, p))
                            }))
                    }))
                    .into_any_element(),
                Block::Code(s) => div()
                    .p(px(space::XS))
                    .bg(rgb(p.editor_bg))
                    .child(self.selectable(s, Vec::new(), p))
                    .into_any_element(),
            })
            .collect()
    }
}
impl Render for AiSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let input_text = StyledText::new(if focused {
            self.input.display()
        } else if self.input.text.is_empty() {
            "Ask about your documents…".into()
        } else {
            self.input.text.clone()
        });
        self.input_layout = input_text.layout().clone();
        let palette = self.store.read(cx).app_palette(cx);
        let store = self.store.read(cx);
        let items = store.conversation.items.clone();
        let width = store.settings.sidebar_width;
        let in_tab = store.is_in_tab(cx);
        let streaming = store.streaming;
        let history = store.history.clone();
        let models = store.models();
        let model = store
            .settings
            .model
            .clone()
            .unwrap_or_else(|| "default".into());
        let pending: Vec<_> = store
            .pending
            .iter()
            .map(|e| (e.id, e.tool.clone(), e.preview.clone()))
            .collect();
        let message_len = items
            .iter()
            .map(|item| match item {
                ChatItem::User { text }
                | ChatItem::Assistant { text }
                | ChatItem::Error { text } => text.len(),
                ChatItem::Tool { summary, .. } => summary.len(),
            })
            .sum::<usize>()
            + items.len()
            + pending.len();
        // Only follow new content: scrolling on every streaming frame pinned
        // the list to the bottom while an edit card waited for an answer.
        if message_len != self.last_message_len {
            self.scroll.scroll_to_bottom();
        }
        self.last_message_len = message_len;
        // Same follow-the-end rule for the prompt box, so a long prompt keeps
        // the line being typed in view.
        // ponytail: only follows a cursor at the end; scroll to the caret via
        // `input_layout.position_for_index` if mid-text edits need it too.
        if self.input.text.len() != self.last_input_len
            && self.input.cursor == self.input.text.len()
        {
            self.input_scroll.scroll_to_bottom();
        }
        self.last_input_len = self.input.text.len();
        self.blocks.clear();
        let mut chat: Vec<AnyElement> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            match item {
                ChatItem::User { text } => {
                    chat.push(
                        div()
                            .p(px(space::SM))
                            .bg(rgb(palette.accent_wash))
                            .child(self.selectable(text.clone(), Vec::new(), palette))
                            .into_any_element(),
                    );
                    chat.push(Self::copy_button(i, text, palette, cx));
                }
                ChatItem::Assistant { text } => {
                    chat.extend(self.render_markdown(text, palette));
                    chat.push(Self::copy_button(i, text, palette, cx));
                }
                ChatItem::Tool {
                    name,
                    summary,
                    status,
                    ..
                } => {
                    let mark = match status {
                        crate::ai::session::ToolStatus::Running => "…",
                        crate::ai::session::ToolStatus::Done => "✓",
                        crate::ai::session::ToolStatus::Failed => "✗",
                    };
                    let line =
                        self.selectable(format!("{mark} {name} {summary}"), Vec::new(), palette);
                    chat.push(
                        div()
                            .text_xs()
                            .text_color(rgb(palette.text_muted))
                            .child(line)
                            .into_any_element(),
                    );
                }
                ChatItem::Error { text } => {
                    let line = self.selectable(text.clone(), Vec::new(), palette);
                    chat.push(
                        div()
                            .text_color(rgb(palette.accent_alt))
                            .child(line)
                            .into_any_element(),
                    );
                }
            }
        }
        let card_texts: Vec<StyledText> = pending
            .iter()
            .map(|(_, tool, preview)| {
                self.selectable(
                    if tool == crate::ai::tools::permission::NAME {
                        format!(
                            "Allow {}?\n{}\n{}",
                            preview.document, preview.before, preview.after
                        )
                    } else {
                        format!(
                            "Approve {tool} — {}\n{}\n→ {}",
                            preview.document, preview.before, preview.after
                        )
                    },
                    Vec::new(),
                    palette,
                )
            })
            .collect();
        // Read before clearing: the button's mouse-down handler below runs in
        // the same dispatch as the menu's `on_mouse_down_out`.
        self.model_menu_dismissed = false;
        let model_picker = div()
            .flex()
            .flex_col()
            .child(
                Self::button("ai-model", format!("{model} ▾"), palette).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if !this.model_menu_dismissed {
                            this.model_menu_open = !this.model_menu_open;
                        }
                        cx.notify()
                    }),
                ),
            )
            .when(self.model_menu_open, |d| {
                let panel = div()
                    .id("ai-model-menu")
                    .occlude()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.model_menu_open = false;
                        this.model_menu_dismissed = true;
                        cx.notify()
                    }))
                    .flex()
                    .flex_col()
                    .min_w(px(120.))
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .p(px(space::XS))
                    .rounded(px(radius::MD))
                    .bg(rgb(palette.chrome_elevated))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .text_xs()
                    .text_color(rgb(palette.text))
                    .children(models.iter().map(|name| {
                        let choice = (name != "default").then(|| name.clone());
                        div()
                            .id(ElementId::Name(format!("ai-model-{name}").into()))
                            .px(px(space::SM))
                            .py(px(space::XS))
                            .rounded(px(radius::MD))
                            .cursor_pointer()
                            .when(*name == model, |d| d.bg(rgb(palette.accent_muted)))
                            .hover(move |s| s.bg(rgb(palette.chrome_active)))
                            .child(name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let choice = choice.clone();
                                this.model_menu_open = false;
                                this.store
                                    .update(cx, |s, cx| s.update_settings(|s| s.model = choice, cx))
                            }))
                    }));
                d.child(
                    deferred(
                        anchored()
                            .snap_to_window()
                            .offset(point(px(0.0), px(2.0)))
                            .child(panel),
                    )
                    .with_priority(100),
                )
            });
        div()
            .id("ai-sidebar")
            .flex()
            .flex_col()
            .h_full()
            .map(|d| match in_tab {
                true => d.w_full(),
                false => d.flex_none().w(px(width)),
            })
            .bg(rgb(palette.sidebar))
            .text_color(rgb(palette.text))
            .border_l_1()
            .border_t_1()
            .border_color(rgb(palette.border))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .p(px(space::SM))
                    .border_b_1()
                    .border_color(rgb(palette.border))
                    .child("AI")
                    .child(
                        div()
                            .flex()
                            .gap(px(space::XS))
                            .child(model_picker)
                            .child(match in_tab {
                                true => Self::button("ai-to-sidebar", "Move to Sidebar", palette)
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(ToggleAiSidebarAction), cx)
                                    }),
                                false => Self::button("ai-to-tab", "Open in Tab", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.store.update(cx, |s, cx| s.open_in_tab(cx))
                                    })),
                            })
                            .child(Self::button("ai-history", "History", palette).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.store.update(cx, |s, cx| s.toggle_history(cx))
                                }),
                            ))
                            .child(Self::button("ai-new", "New", palette).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.store.update(cx, |s, cx| s.new_conversation(cx))
                                },
                            ))),
                    ),
            )
            .child(
                div()
                    .id("ai-messages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .track_focus(&self.messages_focus)
                    .on_action(cx.listener(Self::copy))
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, window, cx| {
                            match this.hit(e.position) {
                                Some(at) => this.selection.start(at),
                                None => this.selection = TextSelection::default(),
                            }
                            this.messages_focus.clone().focus(window, cx);
                            cx.notify()
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                        if !this.selection.dragging {
                            return;
                        }
                        if e.pressed_button != Some(MouseButton::Left) {
                            this.selection.dragging = false;
                            return;
                        }
                        let at = this.hit(e.position);
                        if at.is_some() && at != this.selection.head {
                            this.selection.head = at;
                            cx.notify()
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.selection.dragging = false),
                    )
                    // Mouse moves only reach this list while over it, so a drag
                    // that leaves stops extending; releasing outside ends it.
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.selection.dragging = false),
                    )
                    .flex()
                    .flex_col()
                    .gap(px(space::SM))
                    .p(px(space::SM))
                    .children(chat)
                    .children(history.iter().flatten().map(|entry| {
                        let id = entry.id.clone();
                        div()
                            .id(ElementId::Name(format!("ai-history-{}", id).into()))
                            .p(px(space::XS))
                            .cursor_pointer()
                            .child(if entry.title.is_empty() {
                                "Untitled".to_string()
                            } else {
                                entry.title.clone()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.store.update(cx, |s, cx| s.open_conversation(&id, cx))
                            }))
                            .into_any_element()
                    }))
                    .children(pending.iter().zip(card_texts).map(|((id, _, _), text)| {
                        let id = *id;
                        div()
                            .p(px(space::SM))
                            .border_1()
                            .border_color(rgb(palette.accent))
                            .child(text)
                            .child(
                                div()
                                    .flex()
                                    .gap(px(space::XS))
                                    .child(
                                        Self::button(
                                            ElementId::Name(format!("ai-accept-{id}").into()),
                                            "Accept",
                                            palette,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.store.update(cx, |s, cx| s.accept_edit(id, cx))
                                            }),
                                        ),
                                    )
                                    .child(
                                        Self::button(
                                            ElementId::Name(format!("ai-reject-{id}").into()),
                                            "Reject",
                                            palette,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.store.update(cx, |s, cx| s.reject_edit(id, cx))
                                            }),
                                        ),
                                    ),
                            )
                    }))
                    .when(!pending.is_empty(), |d| {
                        d.child(
                            Self::button("ai-accept-all", "Accept all for this response", palette)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.store.update(cx, |s, cx| s.accept_all_edits(cx))
                                })),
                        )
                    })
                    .when(streaming, |d| d.child("Responding…"))
                    .when_some(store.notice.clone(), |d, n| {
                        d.child(div().text_color(rgb(palette.accent_alt)).child(n))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(space::XS))
                    .p(px(space::SM))
                    .border_t_1()
                    .border_color(rgb(palette.border))
                    .child(
                        div()
                            .id("ai-input")
                            .track_focus(&self.focus)
                            .on_action(cx.listener(Self::paste))
                            .on_key_down(cx.listener(Self::key))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                                    // The first click only focuses, leaving the cursor at the end.
                                    if this.focus.is_focused(window) {
                                        let i = match this
                                            .input_layout
                                            .index_for_position(e.position)
                                        {
                                            Ok(i) | Err(i) => i,
                                        };
                                        this.input.set_cursor(this.input.index_from_display(i));
                                    }
                                    this.focus.clone().focus(window, cx);
                                    cx.notify()
                                }),
                            )
                            .min_h(px(56.))
                            .max_h(px(160.))
                            .overflow_y_scroll()
                            .track_scroll(&self.input_scroll)
                            .p(px(space::SM))
                            .bg(rgb(palette.editor_bg))
                            .border_1()
                            .border_color(rgb(if focused {
                                palette.accent
                            } else {
                                palette.border
                            }))
                            .child(input_text),
                    )
                    .when_some(self.input.completion(), |d, completion| {
                        let candidates = self
                            .store
                            .read(cx)
                            .completion_candidates(completion.kind, cx);
                        let matches = filter(&candidates, &completion.query);
                        d.when(!matches.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .bg(rgb(palette.chrome_elevated))
                                    .children(matches.into_iter().enumerate().map(|(i, value)| {
                                        let value_for_click = value.clone();
                                        div()
                                            .id(ElementId::Name(
                                                format!("ai-completion-{i}").into(),
                                            ))
                                            .px(px(space::SM))
                                            .cursor_pointer()
                                            .child(value)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.input.accept(&value_for_click);
                                                cx.notify()
                                            }))
                                    })),
                            )
                        })
                    })
                    .child(div().flex().justify_end().child(if streaming {
                        Self::button("ai-stop", "Stop", palette).on_click(
                            cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.stop(cx))),
                        )
                    } else {
                        Self::button("ai-send", "Send", palette)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                    })),
            )
            .child(
                div()
                    .id("ai-resize-handle")
                    .absolute()
                    .left(px(-2.))
                    .top(px(0.))
                    .h_full()
                    .w(px(4.))
                    .cursor_col_resize()
                    .on_drag(AiResizePayload, |payload: &AiResizePayload, _, _, cx| {
                        cx.new(|_| payload.clone())
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: its `gpui::*` brings in a `test` macro that shadows
    // the one `#[gpui::test]` expands to.
    use super::{AiSidebar, AiStore, ChatItem};
    use crate::{ai::session::ToolStatus, state::AppState};
    use gpui::{px, AppContext, TestAppContext};

    const WIDTH: f32 = 300.;

    /// GPUI measures flex-row children unwrapped; without `min_w_0` long lines overflow.
    #[gpui::test]
    fn chat_text_stays_inside_the_sidebar(cx: &mut TestAppContext) {
        let long = "word ".repeat(80);
        let unbroken = "x".repeat(200);
        let items = vec![
            ChatItem::User { text: long.clone() },
            ChatItem::Assistant {
                text: format!(
                    "# {long}\n\n{long}\n\n- {long}\n1. {long}\n\n{unbroken}\n\n```\n{long}\n```\n\n\
                     | Card | Claim |\n|---|---|\n| {long} | **{long}** |\n| short | {unbroken} |"
                ),
            },
            ChatItem::Tool {
                id: "t".into(),
                name: "read_document".into(),
                summary: long.clone(),
                status: ToolStatus::Done,
            },
            ChatItem::Error { text: long },
        ];
        let app = cx.new(|_| AppState::new());
        let store = cx.new(|cx| AiStore::new(app, cx));
        store.update(cx, |s, _| {
            s.settings.sidebar_width = WIDTH;
            s.conversation.items = items;
        });
        let (sidebar, cx) = cx.add_window_view(|_, cx| AiSidebar::new(store.clone(), cx));
        cx.run_until_parked();
        sidebar.update(cx, |s, _| {
            assert!(s.blocks.len() > 8, "{} text blocks drawn", s.blocks.len());
            let spills: Vec<String> = s
                .blocks
                .iter()
                .filter(|(_, layout)| layout.bounds().right() > px(WIDTH))
                .map(|(text, layout)| {
                    let start: String = text.chars().take(30).collect();
                    format!("{:?} {start}", layout.bounds().right())
                })
                .collect();
            assert!(
                spills.is_empty(),
                "text past the edge:\n{}",
                spills.join("\n")
            );
        });
    }
}
