use gpui::prelude::*;
use gpui::*;

use crate::state::AppState;
use crate::theme::Palette;

/// "Add Font" popup, mounted while `font_import_modal_open`.
pub struct FontImportModal {
    state: Entity<AppState>,
    error: Option<String>,
    /// Success with a missing bold/italic face; keeps the modal open.
    warning: Option<String>,
}

impl FontImportModal {
    pub fn new(state: Entity<AppState>) -> Self {
        FontImportModal {
            state,
            error: None,
            warning: None,
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.close_font_import_modal();
            cx.notify();
        });
        cx.notify();
    }

    /// The native dialog can't filter by extension.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths_rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let state = self.state.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = paths_rx.await else {
                return;
            };
            let Some(path) = paths.pop() else { return };

            let faces_result = cx
                .background_executor()
                .spawn(async move { crate::font_import::prepare_install(&path) })
                .await;

            let result = state.update(cx, |_s, cx| {
                let result = match faces_result {
                    Ok(faces) => crate::font_import::commit_install_faces(cx, faces),
                    Err(e) => Err(e),
                };
                cx.notify();
                result
            });
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(outcomes) => {
                        this.error = None;
                        this.warning = crate::font_import::missing_style_warning(&outcomes);
                        // Stay open if there is a warning.
                        if this.warning.is_none() {
                            this.state.update(cx, |s, cx| {
                                s.close_font_import_modal();
                                cx.notify();
                            });
                        }
                    }
                    Err(e) => {
                        this.state.update(cx, |state, cx| {
                            state.apply_effect(crate::app::command::AppEffect::ShowError(format!(
                                "Font import failed: {e}"
                            )));
                            cx.notify();
                        });
                        this.error = Some(e);
                        this.warning = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for FontImportModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let p = state.current_palette();
        let theme_mode = state.preferences().theme_mode;

        if !state.ui().font_import_modal_open {
            return div();
        }

        let alert_color = match theme_mode {
            crate::theme::ThemeMode::Dark => 0xf48771,
            crate::theme::ThemeMode::Light => 0xb02a15,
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| this.cancel(cx)),
            )
            .child(
                div()
                    .id("font-import-panel")
                    .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .p(px(20.0))
                    .w(px(380.0))
                    .rounded(px(8.0))
                    .shadow_lg()
                    .bg(rgb(p.editor_bg_raised))
                    .border_1()
                    .border_color(rgb(p.border))
                    .child(
                        div()
                            .text_color(rgb(p.text))
                            .font_weight(FontWeight::BOLD)
                            .child("Import Font"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(p.text_muted))
                            .child("Upload a .ttf, .otf, or a .zip containing one."),
                    )
                    .when_some(self.error.clone(), |d, err| {
                        d.child(div().text_sm().text_color(rgb(alert_color)).child(err))
                    })
                    .when_some(self.warning.clone(), |d, warning| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .children(warning.lines().map(|line| {
                                    div()
                                        .text_sm()
                                        .text_color(rgb(alert_color))
                                        .child(line.to_string())
                                        .into_any_element()
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap(px(8.0))
                            .child(font_import_button(
                                "font-import-cancel",
                                "Cancel",
                                p,
                                cx.listener(|this, _ev, _window, cx| this.cancel(cx)),
                            ))
                            .child(font_import_button(
                                "font-import-browse",
                                "Browse...",
                                p,
                                cx.listener(|this, _ev, window, cx| this.browse(window, cx)),
                            )),
                    ),
            )
    }
}

fn font_import_button(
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
