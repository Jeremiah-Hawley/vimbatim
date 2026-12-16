use gpui::prelude::*;
use gpui::*;

use crate::state::AppState;
use crate::theme::Palette;

/// Launch-time "we recovered unsaved changes" prompt, shown whenever
/// `AppState.recovery.pending_entries` is non-empty (filled by `AppState::new` from
/// `recovery::scan_recovery_dir`).
///
/// Mirrors `close_confirm.rs`'s backdrop+centred-panel convention: this view
/// is always fully constructed and `MainWindow` conditionally mounts it, so
/// `render()` can assume the list is non-empty (the empty branch below is a
/// defensive fallback, not an expected path).
///
/// Entries are shown one at a time rather than as a list: acting on one pops
/// it and the next renders, which reuses a single panel and needs no per-row
/// UI. See the recovery spec.
///
/// Deliberately has no backdrop-click-to-dismiss, unlike close_confirm:
/// dismissing this prompt would silently strand the recovered work, and
/// there is no "ask me later" option. The user must pick one of the three.
pub struct RecoveryPrompt {
    state: Entity<AppState>,
}

impl RecoveryPrompt {
    pub fn new(state: Entity<AppState>) -> Self {
        RecoveryPrompt { state }
    }
}

impl Render for RecoveryPrompt {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let p = state.current_palette();

        let Some(entry) = state.recovery().pending_entries.first() else {
            return div();
        };
        let title = entry.title.clone();
        let remaining = state.recovery().pending_entries.len();
        let origin_line = match &entry.original_path {
            Some(path) => format!("Was editing: {}", path.display()),
            None => "This document had never been saved.".to_string(),
        };
        let heading = if remaining > 1 {
            format!("Unsaved changes recovered \u{2014} \u{201c}{title}\u{201d} ({remaining} remaining)")
        } else {
            format!("Unsaved changes recovered \u{2014} \u{201c}{title}\u{201d}")
        };

        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(black().opacity(0.55))
            // Swallows backdrop clicks without dismissing — see the struct
            // doc for why this modal has no cancel path.
            .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
            .child(
                div()
                    .id("recovery-prompt-panel")
                    .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .p(px(20.0))
                    .w(px(440.0))
                    .rounded(px(8.0))
                    .shadow_lg()
                    .bg(rgb(p.editor_bg_raised))
                    .border_1()
                    .border_color(rgb(p.border))
                    .child(
                        div()
                            .text_color(rgb(p.text))
                            .font_weight(FontWeight::BOLD)
                            .child(heading),
                    )
                    .child(div().text_sm().text_color(rgb(p.text)).child(origin_line))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap(px(8.0))
                            .child(recovery_button(
                                "recovery-discard",
                                "Discard",
                                p,
                                cx.listener(|this, _ev, _window, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.discard_recovery();
                                        cx.notify();
                                    });
                                    cx.notify();
                                }),
                            ))
                            .child(recovery_button(
                                "recovery-save-as",
                                "Save As\u{2026}",
                                p,
                                cx.listener(|this, _ev, window, cx| {
                                    // The native picker is async, so the state
                                    // layer hands the entry out and takes it
                                    // back with a destination — a cancelled
                                    // picker leaves the entry in place (this
                                    // closure simply returns without ever
                                    // calling complete_recovery_save_as, so
                                    // recovery queue is untouched and the
                                    // modal keeps showing the same entry).
                                    let Some(entry) =
                                        this.state.update(cx, |s, _| s.take_recovery_for_save_as())
                                    else {
                                        return;
                                    };
                                    // gpui's prompt_for_new_path (unlike
                                    // prompt_for_paths, used elsewhere for
                                    // folder selection) wants a starting
                                    // directory plus a suggested filename —
                                    // reuse the app's own working directory
                                    // rather than inventing a new default.
                                    let directory =
                                        this.state.read(cx).workspace().working_directory.clone();
                                    // Suggest the name *with* .docx so the
                                    // dialog shows it up front — a never-saved
                                    // tab's title is bare ("New Tab"). The
                                    // extension is enforced again on whatever
                                    // comes back, in complete_recovery_save_as.
                                    let suggested = crate::state::with_docx_extension(
                                        std::path::Path::new(&entry.title),
                                    );
                                    let suggested = suggested.to_string_lossy().into_owned();
                                    let dest_rx =
                                        cx.prompt_for_new_path(&directory, Some(&suggested));
                                    let state = this.state.clone();
                                    cx.spawn_in(window, async move |_this, cx| {
                                        let Ok(Ok(Some(dest))) = dest_rx.await else {
                                            return;
                                        };
                                        let destination = crate::state::with_docx_extension(&dest);
                                        let snapshot = entry.snapshot.clone();
                                        let result = cx
                                            .background_executor()
                                            .spawn(async move {
                                                std::fs::copy(&snapshot, &destination)
                                                    .map(|_| ())
                                                    .map_err(|e| format!("Save failed: {e}"))
                                            })
                                            .await;
                                        state.update(cx, |s, cx| {
                                            match result {
                                                Ok(()) => {
                                                    let _ = s.finish_recovery_save_as(&entry);
                                                }
                                                Err(error) => s.apply_effect(
                                                    crate::app::command::AppEffect::ShowError(
                                                        error,
                                                    ),
                                                ),
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }),
                            ))
                            .child(recovery_button(
                                "recovery-resume",
                                "Resume Editing",
                                p,
                                cx.listener(|this, _ev, _window, cx| {
                                    let Some(entry) =
                                        this.state.update(cx, |s, _| s.take_recovery_for_resume())
                                    else {
                                        return;
                                    };
                                    let snapshot = entry.snapshot.clone();
                                    let state = this.state.clone();
                                    cx.spawn(async move |_this, cx| {
                                        let result = cx
                                            .background_executor()
                                            .spawn(async move {
                                                crate::docx_parser::parse_docx(&snapshot)
                                                    .map_err(|e| e.to_string())
                                            })
                                            .await;
                                        state.update(cx, |s, cx| {
                                            s.complete_recovery_resume(entry, result);
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                    cx.notify();
                                }),
                            )),
                    ),
            )
    }
}

/// First-run welcome (`ui.welcome_visible`): `FIRST_LAUNCH.txt` in a
/// scrollable body. A plain function, not a view: it has no state of its own.
pub fn welcome_modal(state: Entity<AppState>, p: Palette) -> impl IntoElement {
    let close_state = state.clone();
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(black().opacity(0.55))
        .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
        .on_scroll_wheel(|_ev, _window, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .p(px(20.0))
                .w(px(560.0))
                .rounded(px(8.0))
                .shadow_lg()
                .bg(rgb(p.editor_bg_raised))
                .border_1()
                .border_color(rgb(p.border))
                .child(
                    div()
                        .text_color(rgb(p.text))
                        .font_weight(FontWeight::BOLD)
                        .child("Welcome to Vimbatim"),
                )
                .child(
                    div()
                        .id("welcome-body")
                        .max_h(px(360.0))
                        .overflow_y_scroll()
                        .text_sm()
                        .text_color(rgb(p.text))
                        .children(
                            include_str!("../FIRST_LAUNCH.txt")
                                .lines()
                                .map(|l| div().min_h(px(16.0)).child(l)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .child(recovery_button(
                            "welcome-open-settings",
                            "Open settings",
                            p,
                            move |_ev, _window, cx| {
                                state.update(cx, |s, cx| {
                                    s.dismiss_welcome();
                                    s.toggle_settings();
                                    cx.notify();
                                });
                            },
                        ))
                        .child(recovery_button(
                            "welcome-close",
                            "Close",
                            p,
                            move |_ev, _window, cx| {
                                close_state.update(cx, |s, cx| {
                                    s.dismiss_welcome();
                                    cx.notify();
                                });
                            },
                        )),
                ),
        )
}

/// One panel button. Same shape as `close_confirm.rs`'s own helper —
/// `on_click` is what `cx.listener(...)` produces at the call site, not the
/// raw closure passed into it.
fn recovery_button(
    id: &'static str,
    label: &'static str,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(14.0))
        .py(px(6.0))
        .rounded(px(4.0))
        .text_sm()
        .cursor_pointer()
        .bg(rgb(p.accent_muted))
        .text_color(rgb(p.text))
        .hover(move |s| s.bg(rgb(p.accent)))
        .on_click(on_click)
        .child(label)
}
