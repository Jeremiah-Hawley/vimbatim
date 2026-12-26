use crate::state::PromptKind;
use gpui::prelude::*;
use gpui::*;

use crate::theme::{color, radius, space};
use crate::{
    document::TabId,
    state::{AppState, Pane, TabKind},
};

/// What is being dragged to a pane or to the tab bar.
#[derive(Clone)]
pub enum Dragged {
    Tab(TabId),
    File(std::path::PathBuf),
}

/// Drag payload of a tab or of a file in the sidebar, also the drag preview.
#[derive(Clone)]
pub struct PaneDrag {
    what: Dragged,
    title: String,
    /// Cursor offset within the dragged tab at the moment drag started.
    /// Used to position the ghost so it doesn't jump away from the cursor.
    offset: Point<Pixels>,
}

impl PaneDrag {
    pub fn new(what: Dragged, title: String) -> Self {
        Self {
            what,
            title,
            offset: Point::default(),
        }
    }

    /// For `on_drag`.
    pub fn preview(&self, offset: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<Self> {
        let offset = match self.what {
            Dragged::Tab(_) => offset,
            // A row is as wide as the sidebar: keep the preview near the cursor.
            Dragged::File(_) => Point::default(),
        };
        let ghost = Self {
            offset,
            ..self.clone()
        };
        cx.new(|_| ghost)
    }

    /// Dropped on a pane's content.
    pub fn drop_on_pane(&self, pane: Pane, state: &Entity<AppState>, cx: &mut App) {
        match &self.what {
            Dragged::Tab(id) => state.update(cx, |s, cx| {
                s.move_to_pane(*id, pane);
                cx.notify();
            }),
            Dragged::File(path) => {
                state.update(cx, |s, _| s.make_room(pane));
                Self::open(path, state, cx);
            }
        }
    }

    /// Dropped among a pane's tabs.
    fn drop_on_bar(
        &self,
        pane: Pane,
        before: Option<TabId>,
        state: &Entity<AppState>,
        cx: &mut App,
    ) {
        match &self.what {
            Dragged::Tab(id) => state.update(cx, |s, cx| {
                s.place_tab(*id, pane, before);
                cx.notify();
            }),
            Dragged::File(path) => {
                state.update(cx, |s, _| s.focus_pane(pane));
                Self::open(path, state, cx);
            }
        }
    }

    fn open(path: &std::path::Path, state: &Entity<AppState>, cx: &mut App) {
        let load = crate::app::command::AppEffect::LoadDocument(path.to_path_buf());
        crate::main_window::MainWindow::handle_app_effects(state.clone(), vec![load], cx);
        state.update(cx, |_, cx| cx.notify());
    }
}

impl Render for PaneDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Render at the cursor offset so the ghost tracks the mouse naturally.
        div().pl(self.offset.x).pt(self.offset.y).child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(36.0))
                .px(px(space::MD))
                .bg(rgb(color::EDITOR_BG))
                .text_sm()
                .text_color(rgb(color::TEXT))
                .border_1()
                .border_color(rgb(color::ACCENT))
                .shadow_md()
                .child(self.title.clone()),
        )
    }
}

/// Width of the divider between the panes.
pub const SPLIT_DIVIDER_W: f32 = 4.0;

/// The tab bar at the top of the window.
pub struct TabBar {
    state: Entity<AppState>,
    /// Id of the tab currently being renamed via double-click, if any.
    /// `None` means every tab renders its plain (non-editable) title.
    renaming_tab_id: Option<TabId>,
    rename_buffer: String,
    /// Focus for the inline rename input.
    rename_focus: FocusHandle,
    /// Right-click menu state (view-only).
    context_menu: Option<TabContextMenu>,
    /// Each pane's tabs, and what was on top at which width when last scrolled into view.
    pub(crate) scroll: [(ScrollHandle, Option<(TabId, f32)>); 2],
}

/// What a tab-bar right-click landed on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TabContextTarget {
    /// Held by id: the Save As dialog is async and tabs can move.
    Tab(TabId),
    /// The "+" button — only "Open Last Closed Tab" applies.
    NewTabButton,
}

/// Position (window-relative pixels, matching `MouseDownEvent.position`) and
/// target of the open right-click menu.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TabContextMenu {
    position: (f32, f32),
    target: TabContextTarget,
}

impl TabBar {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        TabBar {
            state,
            renaming_tab_id: None,
            rename_buffer: String::new(),
            rename_focus: cx.focus_handle(),
            context_menu: None,
            scroll: Default::default(),
        }
    }

    /// One clickable row of the right-click menu.
    fn menu_item(
        id: &'static str,
        label: &'static str,
        p: crate::theme::Palette,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .h(px(26.0))
            .px(px(space::SM))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_sm()
            .text_color(rgb(p.text))
            .hover(move |s| s.bg(rgb(p.chrome_hover)))
            .on_click(on_click)
            .child(label)
    }

    /// Outside `tab_scroll_area`, which would clip it. Saves by id rather than the global action,
    /// which reads `active_tab` after the await.
    fn render_context_menu(
        &self,
        menu: TabContextMenu,
        p: crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (x, y) = menu.position;
        let state = self.state.clone();

        let panel = div()
            .flex()
            .flex_col()
            .w(px(190.0))
            .bg(rgb(p.chrome))
            .border_1()
            .border_color(rgb(p.border))
            .rounded(px(radius::MD))
            .shadow_lg()
            .py(px(space::XXS))
            .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
            .map(|d| match menu.target {
                TabContextTarget::NewTabButton => d.child(Self::menu_item(
                    "tab-ctx-reopen",
                    "Open Last Closed Tab",
                    p,
                    cx.listener(|this, _ev, _window, cx| {
                        this.context_menu = None;
                        let effects = this.state.update(cx, |s, cx| {
                            let effects =
                                s.execute(crate::app::command::AppCommand::ReopenClosedTab);
                            cx.notify();
                            effects
                        });
                        crate::main_window::MainWindow::handle_app_effects(
                            this.state.clone(),
                            effects,
                            cx,
                        );
                        cx.notify();
                    }),
                )),
                TabContextTarget::Tab(tab_id) => {
                    let save_as_state = state.clone();
                    let is_document = state.read(cx).view_kind(tab_id).is_none();
                    d.when(is_document, |d| {
                        d.child(Self::menu_item(
                            "tab-ctx-save",
                            "Save",
                            p,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.context_menu = None;
                                let state = this.state.clone();
                                let prepared = state.update(cx, |s, cx| {
                                    let prepared = s
                                        .workspace()
                                        .tabs
                                        .iter()
                                        .position(|t| t.id == tab_id)
                                        .map(|idx| s.prepare_save(idx))
                                        .transpose()
                                        .map(|prepared| prepared.flatten());
                                    cx.notify();
                                    prepared
                                });
                                if let Ok(Some((id, paragraphs, origin, path, doc_style))) =
                                    prepared
                                {
                                    cx.spawn(async move |_this, cx| {
                                        let started = std::time::Instant::now();
                                        let result = cx
                                            .background_executor()
                                            .spawn(async move {
                                                crate::app::store::DocumentStore::save_document(
                                                    &paragraphs,
                                                    origin.as_deref(),
                                                    &path,
                                                    doc_style,
                                                )
                                            })
                                            .await;
                                        state.update(cx, |s, cx| {
                                            s.complete_save(id, None, result, started.elapsed());
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                } else if let Err(e) = prepared {
                                    crate::state::log_line(&format!("[save] {e}"));
                                    this.state.update(cx, |s, _| {
                                        s.apply_effect(crate::app::command::AppEffect::ShowError(
                                            format!("Save failed: {e}"),
                                        ));
                                    });
                                }
                                cx.notify();
                            }),
                        ))
                        .child(Self::menu_item("tab-ctx-save-as", "Save As", p, {
                            let s = save_as_state.clone();
                            cx.listener(move |this, _ev, _window, cx| {
                                this.context_menu = None;
                                cx.notify();
                                let (dir, suggested) = {
                                    let st = s.read(cx);
                                    let tab = st.workspace().tabs.iter().find(|t| t.id == tab_id);
                                    let dir = tab
                                        .and_then(|t| t.file_path.as_ref())
                                        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                                        .unwrap_or_else(|| {
                                            st.workspace().working_directory.clone()
                                        });
                                    let suggested = tab
                                        .map(|t| t.title.clone())
                                        .filter(|t| t.ends_with(".docx"))
                                        .unwrap_or_else(|| "Untitled.docx".to_string());
                                    (dir, suggested)
                                };
                                let path_rx = cx.prompt_for_new_path(&dir, Some(&suggested));
                                let s = s.clone();
                                cx.spawn(async move |_this, cx| {
                                    let Ok(Ok(Some(path))) = path_rx.await else {
                                        return; // cancelled, or no picker available
                                    };
                                    let prepared = s.update(cx, |st, cx| {
                                        // Resolved after the await: tabs can be reordered or closed.
                                        let prepared = st
                                            .workspace()
                                            .tabs
                                            .iter()
                                            .position(|t| t.id == tab_id)
                                            .map(|idx| st.prepare_save_as(idx, path))
                                            .transpose()
                                            .map(|prepared| prepared.flatten());
                                        cx.notify();
                                        prepared
                                    });
                                    if let Ok(Some((id, paragraphs, origin, path, doc_style))) =
                                        prepared
                                    {
                                        let started = std::time::Instant::now();
                                        let save_path = path.clone();
                                        let result = cx
                                            .background_executor()
                                            .spawn(async move {
                                                crate::app::store::DocumentStore::save_document(
                                                    &paragraphs,
                                                    origin.as_deref(),
                                                    &save_path,
                                                    doc_style,
                                                )
                                            })
                                            .await;
                                        s.update(cx, |st, cx| {
                                            st.complete_save(
                                                id,
                                                Some(path),
                                                result,
                                                started.elapsed(),
                                            );
                                            cx.notify();
                                        });
                                    } else if let Err(e) = prepared {
                                        crate::state::log_line(&format!("[save as] {e}"));
                                        s.update(cx, |st, _| {
                                            st.apply_effect(
                                                crate::app::command::AppEffect::ShowError(format!(
                                                    "Save As failed: {e}"
                                                )),
                                            );
                                        });
                                    }
                                })
                                .detach();
                            })
                        }))
                        .child(div().h(px(1.0)).my(px(space::XXS)).bg(rgb(p.border_subtle)))
                    })
                    .child(Self::menu_item(
                        "tab-ctx-split",
                        if state.read(cx).workspace().split_view {
                            "Move to Other Pane"
                        } else {
                            "Open in Split Pane"
                        },
                        p,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.context_menu = None;
                            this.state.update(cx, |s, cx| {
                                s.move_to_other_pane(tab_id);
                                cx.notify();
                            });
                            cx.notify();
                        }),
                    ))
                    .child(Self::menu_item(
                        "tab-ctx-close",
                        "Close",
                        p,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.context_menu = None;
                            this.state.update(cx, |s, cx| {
                                // Through `request_close_tab`, so a dirty tab gets
                                // the same Save/Discard/Cancel dialog the × does.
                                if let Some(idx) = s.strip().iter().position(|&t| t == tab_id) {
                                    s.request_close_tab(idx);
                                }
                                cx.notify();
                            });
                            cx.notify();
                        }),
                    ))
                    .child(Self::menu_item(
                        "tab-ctx-close-left",
                        "Close Tabs to the Left",
                        p,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.context_menu = None;
                            this.state.update(cx, |s, cx| {
                                if let Some(idx) = s.strip().iter().position(|&t| t == tab_id) {
                                    s.close_tabs_to_left(idx);
                                }
                                cx.notify();
                            });
                            cx.notify();
                        }),
                    ))
                    .child(Self::menu_item(
                        "tab-ctx-close-right",
                        "Close Tabs to the Right",
                        p,
                        cx.listener(move |this, _ev, _window, cx| {
                            this.context_menu = None;
                            this.state.update(cx, |s, cx| {
                                if let Some(idx) = s.strip().iter().position(|&t| t == tab_id) {
                                    s.close_tabs_to_right(idx);
                                }
                                cx.notify();
                            });
                            cx.notify();
                        }),
                    ))
                }
            })
            .into_any_element();

        deferred(
            anchored()
                .position(point(px(x), px(y)))
                .snap_to_window()
                .child(
                    div()
                        .id("tab-context-menu-dismiss")
                        .on_mouse_down_out(cx.listener(
                            |this, _ev: &MouseDownEvent, _window, cx| {
                                if this.context_menu.take().is_some() {
                                    cx.notify();
                                }
                            },
                        ))
                        .child(panel),
                ),
        )
        .with_priority(1)
        .into_any_element()
    }

    /// Shared right-click handler for both menu targets — records where the
    /// click landed and what it landed on.
    fn open_context_menu(
        &mut self,
        target: TabContextTarget,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        // A right-click abandons any in-progress inline rename, same as
        // switching tabs does.
        self.renaming_tab_id = None;
        self.rename_buffer.clear();
        self.context_menu = Some(TabContextMenu {
            position: (ev.position.x.as_f32(), ev.position.y.as_f32()),
            target,
        });
        cx.notify();
    }

    /// Rename input keys: Escape cancels, Enter commits.
    fn handle_rename_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        match ks.key.as_str() {
            "escape" => {
                self.renaming_tab_id = None;
                self.rename_buffer.clear();
            }
            "enter" => {
                if let Some(id) = self.renaming_tab_id.take() {
                    let title = std::mem::take(&mut self.rename_buffer);
                    self.state.update(cx, |s, cx| {
                        s.rename_tab(id, title);
                        cx.notify();
                    });
                }
            }
            "backspace" => {
                self.rename_buffer.pop();
            }
            _ => {
                if let Some(c) = crate::state::vim_find_target_char(
                    &ks.key,
                    ks.modifiers.shift,
                    ks.key_char.as_deref(),
                ) {
                    self.rename_buffer.push(c);
                }
            }
        }
        cx.notify();
    }
}

impl TabBar {
    /// Speech doc name input; empty cancels.
    fn handle_speech_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let c =
            crate::state::vim_find_target_char(&ks.key, ks.modifiers.shift, ks.key_char.as_deref());
        self.state.update(cx, |s, cx| {
            s.speech_prompt_key(&ks.key, c);
            cx.notify();
        });
        cx.notify();
    }
}

impl Render for TabBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `.id()` is needed for click state.
        let is_maximized = window.is_maximized();
        let state = self.state.read(cx);
        let p = state.current_palette();
        let tabs = state.strip_tabs();
        let focused_pane = state.workspace().focused_pane;
        // Split, the second pane's tabs start where that pane does.
        let second_x = state.workspace().split_view.then(|| {
            let ai = crate::ai::store(cx).map_or(0.0, |ai| ai.read(cx).docked_width(cx));
            let left = state.panes_left();
            let width = window.viewport_size().width.as_f32() - left - ai;
            left + (width - SPLIT_DIVIDER_W) * state.workspace().split_ratio + SPLIT_DIVIDER_W
        });
        let speech_id = state.speech_tab_id();
        let speech_prompt = state.ui().speech_prompt.clone();
        let prompt_label = match &state.ui().prompt_kind {
            PromptKind::QuickCard => "Quick Card name".to_string(),
            PromptKind::SpeechDoc => "Speech doc name".to_string(),
            PromptKind::BlockGroup(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                match state.block_groups() {
                    groups if groups.is_empty() => format!("New group, or group/name, for {name}"),
                    groups => {
                        format!(
                            "Group, or group/name, for {name} (Tab: {})",
                            groups.join(", ")
                        )
                    }
                }
            }
        };
        let _ = state;
        if speech_prompt.is_some() && !self.rename_focus.is_focused(window) {
            self.rename_focus.focus(window, cx);
        }
        let renaming_tab_id = self.renaming_tab_id;
        let rename_buffer = self.rename_buffer.clone();
        let rename_focus = self.rename_focus.clone();

        let bar = div()
            .flex()
            .flex_row()
            .w_full()
            .h(px(36.0))
            .bg(rgb(p.app_bg))
            .border_b_1()
            .border_color(rgb(p.border_subtle));

        let (mut first_tabs, mut second_tabs) = (Vec::new(), Vec::new());
        for (idx, tab) in tabs.iter().enumerate() {
            let is_active = tab.shown;
            // Only the pane with the keyboard gets the accent.
            let top = if tab.pane == focused_pane {
                p.accent
            } else {
                p.text_faint
            };
            let (id, pane) = (tab.id, tab.pane);
            let title = if tab.modified {
                format!("● {}", tab.title)
            } else {
                tab.title.clone()
            };

            let tab_bg = if is_active {
                rgb(p.editor_bg)
            } else {
                rgb(p.app_bg)
            };
            let tab_text = if is_active {
                rgb(p.text)
            } else {
                rgb(p.text_muted)
            };
            let border = p.border;
            let chrome_hover = p.chrome_hover;
            let chrome_active = p.chrome_active;
            let text = p.text;
            let accent = p.accent;

            // Use stable tab.id (not loop idx) so GPUI doesn't confuse element
            // state when tabs are removed and remaining ones shift positions.
            let tab_id = ElementId::named_usize("tab", tab.id.0);
            let close_id = ElementId::named_usize("tab-close", tab.id.0);
            let rename_input_id = ElementId::named_usize("tab-rename-input", tab.id.0);
            // Raw title, without the modified "● " prefix.
            let tab_id_for_rename = tab.id;
            let is_document = tab.kind.is_none();
            let tab_title_for_rename = tab.title.clone();

            let is_renaming = renaming_tab_id == Some(tab.id);
            let title_area: AnyElement = if is_renaming {
                div()
                    .id(rename_input_id)
                    .track_focus(&rename_focus)
                    .on_key_down(cx.listener(Self::handle_rename_key))
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .text_color(tab_text)
                    // stop_propagation, or the tab's mouse-down re-triggers.
                    .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                    .child(format!("{rename_buffer}\u{258f}")) // trailing "▏" as a simple text-cursor stand-in
                    .into_any_element()
            } else {
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_sm()
                    .text_color(tab_text)
                    .child(title.clone())
                    .into_any_element()
            };

            let element = div()
                .id(tab_id)
                .flex()
                .flex_row()
                .items_center()
                .h_full()
                .min_w(px(96.0))
                .max_w(px(220.0))
                .px(px(space::MD))
                .gap(px(space::SM))
                .bg(tab_bg)
                .cursor_pointer()
                .rounded(px(radius::SM))
                .border_r_1()
                .border_color(rgb(border))
                .when(!is_active, move |d| {
                    d.border_b_1()
                        .border_color(rgb(border))
                        .hover(move |s| s.bg(rgb(chrome_hover)).text_color(rgb(text)))
                        .active(move |s| s.bg(rgb(chrome_active)))
                })
                .when(is_active, move |d| d.border_t_1().border_color(rgb(top)))
                // Highlight this tab's left edge when a dragged tab hovers over it.
                .drag_over::<PaneDrag>(move |style, _, _, _| {
                    style.border_l_2().border_color(rgb(accent))
                })
                // Receive a dropped tab — reorder it into this position.
                .on_drop(cx.listener(move |this, dragged: &PaneDrag, _window, cx| {
                    dragged.drop_on_bar(pane, Some(id), &this.state, cx);
                    cx.notify();
                }))
                // Double-click renames.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 && is_document {
                            this.renaming_tab_id = Some(tab_id_for_rename);
                            this.rename_buffer = tab_title_for_rename.clone();
                            this.rename_focus.clone().focus(window, cx);
                        } else {
                            this.renaming_tab_id = None;
                            this.rename_buffer.clear();
                            this.state.update(cx, |s, cx| {
                                s.dispatch(crate::app::command::AppCommand::SwitchTab(
                                    tab_id_for_rename,
                                ));
                                cx.notify();
                            });
                        }
                        cx.notify();
                    }),
                )
                // Right-click a tab → save / save as / close / close left
                // / close right. Carries the tab's stable id, not `idx`.
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        this.open_context_menu(TabContextTarget::Tab(tab_id_for_rename), ev, cx);
                    }),
                )
                .on_drag(
                    PaneDrag::new(Dragged::Tab(id), title.clone()),
                    PaneDrag::preview,
                )
                .when(matches!(tab.kind, Some(TabKind::Chat(_))), |d| {
                    d.child(crate::icons::icon(
                        crate::icons::Icon::Ai,
                        p.text_muted,
                        14.0,
                    ))
                })
                .child(title_area)
                // Speech doc pill, in the title's own color like the "●" marker.
                .when(speech_id == Some(tab.id), move |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(px(space::XS))
                            .rounded(px(radius::SM))
                            .border_1()
                            .border_color(tab_text)
                            .text_xs()
                            .text_color(tab_text)
                            .child("Speech"),
                    )
                })
                // stop_propagation on mouse-down too: `on_click` alone lets the tab's handler
                // fire first.
                .child(
                    div()
                        .id(close_id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(radius::XS))
                        .text_sm()
                        .text_color(rgb(p.text_muted))
                        .hover(move |s| s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text)))
                        .active(move |s| s.bg(rgb(p.chrome_active)))
                        .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _ev, _window, cx| {
                            cx.stop_propagation();
                            this.state.update(cx, |s, cx| {
                                s.request_close_tab(idx);
                                cx.notify();
                            });
                            cx.notify();
                        }))
                        .child(crate::icons::icon(
                            crate::icons::Icon::TabClose,
                            p.text_muted,
                            12.0,
                        )),
                );
            match pane {
                Pane::Primary => first_tabs.push(element),
                Pane::Secondary => second_tabs.push(element),
            }
        }

        let bar_end = |pane: Pane, id: &'static str, cx: &mut Context<Self>| {
            div()
                .id((id, pane as usize))
                .drag_over::<PaneDrag>(move |style, _, _, _| {
                    style.border_l_2().border_color(rgb(p.accent))
                })
                .on_drop(cx.listener(move |this, dragged: &PaneDrag, _window, cx| {
                    dragged.drop_on_bar(pane, None, &this.state, cx);
                    cx.notify();
                }))
        };

        // Bring the tab on top into view when it changes or the panes are resized, but let the
        // user scroll away from it.
        for pane in [Pane::Primary, Pane::Secondary] {
            let of_pane = || tabs.iter().filter(move |t| t.pane == pane);
            let top = of_pane().position(|t| t.shown);
            let (scroll, last) = &mut self.scroll[pane as usize];
            let now = top.and_then(|i| Some((of_pane().nth(i)?.id, second_x.unwrap_or(0.0))));
            if let (Some(top), true) = (top, *last != now) {
                // After this frame, because the scroll area only then knows its new size.
                let scroll = scroll.clone();
                cx.defer_in(window, move |_, _, cx| {
                    scroll.scroll_to_item(top);
                    cx.notify();
                });
            }
            *last = now;
        }
        let scrolls = [0, 1].map(|i: usize| self.scroll[i].0.clone());

        // One pane's tabs, its "+" and the empty rest of its part of the bar.
        let section = |pane: Pane, tabs: Vec<Stateful<Div>>, cx: &mut Context<Self>| {
            // Outside the scroll area, so it is never squeezed or scrolled away.
            let new_btn = bar_end(pane, "new-tab-btn", cx)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h_full()
                .w(px(36.0))
                .text_color(rgb(p.text_muted))
                .cursor_pointer()
                .text_lg()
                .border_r_1()
                .border_color(rgb(p.border))
                .hover(move |s| s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text)))
                .active(move |s| s.bg(rgb(p.chrome_active)))
                .on_click(cx.listener(move |this, _ev, _window, cx| {
                    this.state.update(cx, |s, cx| {
                        s.focus_pane(pane);
                        s.new_tab();
                        cx.notify();
                    });
                    cx.notify();
                }))
                // Right-click "+" → open the most recently closed tab.
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        this.open_context_menu(TabContextTarget::NewTabButton, ev, cx);
                    }),
                )
                .child(crate::icons::icon(
                    crate::icons::Icon::TabNew,
                    p.text_muted,
                    12.0,
                ));
            // `WindowControlArea::Drag` is how Windows drags; elsewhere `start_window_move` does.
            // The drop target is a child because the drag area is hit-tested as the caption.
            let rest = div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |_ev, window, _cx| {
                    window.start_window_move();
                })
                .child(bar_end(pane, "tab-drop-end", cx).size_full());
            // `min_w_0` lets the tabs shrink, so "+" and the window buttons stay visible.
            let scroll = div()
                .id(("tab-scroll-area", pane as usize))
                .flex()
                .flex_row()
                .h_full()
                .min_w_0()
                .overflow_x_scroll()
                .track_scroll(&scrolls[pane as usize])
                .children(tabs);
            div()
                .flex()
                .flex_row()
                .h_full()
                .min_w_0()
                .child(scroll)
                .child(new_btn)
                .child(rest)
        };
        let first = section(Pane::Primary, first_tabs, cx);
        let second = second_x.map(|x| (x, section(Pane::Secondary, second_tabs, cx)));

        let minimize_btn = div()
            .id("window-minimize-btn")
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .w(px(46.0))
            .flex_none()
            .text_color(rgb(p.text_muted))
            .cursor_pointer()
            .text_lg()
            .border_l_1()
            .border_color(rgb(p.border))
            .hover(move |s| s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text)))
            .active(move |s| s.bg(rgb(p.chrome_active)))
            .on_click(|_ev, window, _cx| {
                window.minimize_window();
            })
            .child(crate::icons::icon(
                crate::icons::Icon::WindowMinimise,
                p.text_muted,
                16.0,
            ));

        // Windows `zoom()` never restores, so use the native `Max` hit area and skip `on_click`
        // there.
        let maximize_btn = div()
            .id("window-maximize-btn")
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .w(px(46.0))
            .flex_none()
            .text_color(rgb(p.text_muted))
            .cursor_pointer()
            .text_lg()
            .border_l_1()
            .border_color(rgb(p.border))
            .hover(move |s| s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text)))
            .active(move |s| s.bg(rgb(p.chrome_active)))
            .window_control_area(WindowControlArea::Max)
            .on_click(|_ev, window, _cx| {
                if !cfg!(target_os = "windows") {
                    window.zoom_window();
                }
            })
            .child(if is_maximized { "❐" } else { "□" });

        // "×" button on the far right closes the entire application.
        let close_btn = div()
            .id("app-close-btn")
            .flex()
            .items_center()
            .justify_center()
            .h_full()
            .w(px(46.0))
            .flex_none()
            .text_color(rgb(p.text_muted))
            .cursor_pointer()
            .text_lg()
            .border_l_1()
            .border_color(rgb(p.border))
            .hover(move |s| s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text)))
            .active(move |s| s.bg(rgb(p.chrome_active)))
            // `pending_close` still `None` means nothing is unsaved: quit now.
            .on_click(cx.listener(|this, _ev, _window, cx| {
                let should_quit = this.state.update(cx, |s, cx| {
                    s.request_close_app();
                    cx.notify();
                    s.ui().pending_close.is_none()
                });
                cx.notify();
                if should_quit {
                    cx.quit();
                }
            }))
            .child(crate::icons::icon(
                crate::icons::Icon::WindowClose,
                p.text_muted,
                16.0,
            ));

        // The context menu is a child of `bar`, not of `tab_scroll_area` —
        // that container is `overflow_x_scroll` and would clip the panel.
        let speech_input = speech_prompt.map(|buf| {
            div()
                .id("speech-doc-input")
                .track_focus(&self.rename_focus)
                .on_key_down(cx.listener(Self::handle_speech_key))
                .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                .flex_none()
                .min_w(px(260.0))
                .px(px(space::SM))
                .flex()
                .items_center()
                .text_sm()
                .text_color(rgb(p.text))
                .bg(rgb(p.editor_bg))
                .border_1()
                .border_color(rgb(p.accent_muted))
                .child(format!("{prompt_label}: {buf}\u{258f}"))
        });
        bar.map(|bar| match second {
            Some((x, second)) => bar
                .child(
                    first
                        .flex_none()
                        .w(px(x))
                        .border_r_1()
                        .border_color(rgb(p.border)),
                )
                .child(second.flex_1()),
            None => bar.child(first.flex_1()),
        })
        .children(speech_input)
        .child(minimize_btn)
        .child(maximize_btn)
        .child(close_btn)
        .when_some(self.context_menu, |el, menu| {
            el.child(self.render_context_menu(menu, p, cx))
        })
    }
}
