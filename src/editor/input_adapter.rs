//! Keyboard input dispatch for the editor.

use super::*;
use crate::editor::input::{InputStrategy, PlainInputStrategy, VimInputStrategy};
use crate::editor::view::real_row_height_px;
use crate::state::{matches_shifted_symbol, vim_find_target_char, VimMode};

impl TextEditor {
    pub(super) fn process_key(
        &mut self,
        key: &str,
        shift: bool,
        control: bool,
        platform: bool,
        key_char: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Shared by live key events and macro replay. Ctrl/Cmd combos pass through to global
        // actions and are not recorded in macros.
        if control || platform {
            self.process_key_ctrl_combo(key, shift, cx);
            return;
        }

        // Record only if recording both before and after dispatch, which excludes `q<reg>` and the
        // closing `q`.
        let was_recording = self.state.read(cx).vim_is_recording_macro();
        // `.` capture appends before dispatch so the completing keystroke is included.
        if self.state.read(cx).vim_is_recording_change() {
            self.state.update(cx, |state, _cx| {
                state.record_change_key(key, shift, key_char)
            });
        }
        self.process_key_plain(key, shift, key_char, window, cx);
        if was_recording && self.state.read(cx).vim_is_recording_macro() {
            self.state.update(cx, |state, _cx| {
                state.record_macro_key(key, shift, key_char)
            });
        }
    }

    fn process_key_ctrl_combo(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        // Ctrl/Cmd keys. Anything with a GPUI keybinding never reaches here (the action stops
        // propagation).
        match key {
            "o" => {
                // Ctrl+O: jump list back. Vim-specific, out of
                // scope for the configurable keybind system.
                self.state
                    .update(cx, |state, _cx| state.vim_jump_backward());
                cx.notify();
                self.scroll_to_cursor(cx);
            }
            "i" => {
                // Ctrl+I: jump list forward. Vim-specific, out of
                // scope for the configurable keybind system.
                self.state.update(cx, |state, _cx| state.vim_jump_forward());
                cx.notify();
                self.scroll_to_cursor(cx);
            }
            // Ctrl+R is vim Redo, Normal mode only.
            "r" => {
                let (vim_enabled, vim_mode) = {
                    let state = self.state.read(cx);
                    let mode = self
                        .tab_index(cx)
                        .and_then(|i| state.workspace().tabs.get(i))
                        .map(|t| t.vim_mode)
                        .unwrap_or(VimMode::Insert);
                    (state.global_vim().vim_enabled, mode)
                };
                if vim_enabled && vim_mode == VimMode::Normal {
                    self.state.update(cx, |state, _cx| {
                        state.dispatch(crate::app::command::AppCommand::Redo);
                    });
                    cx.notify();
                }
            }
            // Ctrl+Left/Right word jump, Ctrl+Home/End document ends; Shift extends.
            "left" => {
                self.state.update(cx, |state, _cx| {
                    if shift {
                        state.extend_word_backward()
                    } else {
                        state.move_word_backward()
                    }
                });
                cx.notify();
            }
            "right" => {
                self.state.update(cx, |state, _cx| {
                    if shift {
                        state.extend_word_forward()
                    } else {
                        state.move_word_forward()
                    }
                });
                cx.notify();
            }
            // Paragraph jump; Shift doesn't extend (there is no `extend_paragraph_*`).
            "up" => {
                self.state
                    .update(cx, |state, _cx| state.move_paragraph_backward());
                cx.notify();
            }
            "down" => {
                self.state
                    .update(cx, |state, _cx| state.move_paragraph_forward());
                cx.notify();
            }
            "home" => {
                self.state.update(cx, |state, _cx| {
                    if shift {
                        state.extend_doc_start()
                    } else {
                        state.move_doc_start()
                    }
                });
                cx.notify();
            }
            "end" => {
                self.state.update(cx, |state, _cx| {
                    if shift {
                        state.extend_doc_end()
                    } else {
                        state.move_doc_end()
                    }
                });
                cx.notify();
            }
            // Ctrl+Backspace deletes the previous word.
            "backspace" => {
                self.state.update(cx, |state, cx| {
                    state.delete_word_backward();
                    cx.notify();
                });
            }
            _ => {} // Ctrl+S, Ctrl+T, Ctrl+W, etc. handled by global actions
        }
        self.scroll_to_cursor(cx);
    }

    fn process_key_plain(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if key == "escape" && self.state.read(cx).ui().brush.is_some() {
            self.state.update(cx, |state, _cx| {
                let armed = state.ui().brush.clone().unwrap();
                state.toggle_brush(armed); // same brush again disarms it
            });
            cx.notify();
            return;
        }
        if key == "escape" && self.state.read(cx).ui().version_list.is_some() {
            self.state
                .update(cx, |state, _cx| state.close_version_list());
            cx.notify();
            return;
        }
        if key == "escape" && self.state.read(cx).ui().show_message_log {
            self.state
                .update(cx, |state, _cx| state.toggle_message_log());
            cx.notify();
            return;
        }
        let (vim_enabled, vim_mode) = {
            let idx = self.tab_index(cx);
            let state = self.state.read(cx);
            let mode = idx
                .and_then(|i| state.workspace().tabs.get(i))
                .map(|t| t.vim_mode)
                .unwrap_or_default();
            (state.global_vim().vim_enabled, mode)
        };
        if vim_enabled {
            if vim_mode == VimMode::Insert {
                if key == "escape" {
                    self.state
                        .update(cx, |state, _cx| state.vim_exit_to_normal());
                    cx.notify();
                    self.scroll_to_cursor(cx);
                    return;
                }
                // else: fall through to the plain-editor handling below.
            } else {
                // j/k move by visual row, which needs the wrap layout. Not when an operator or find
                // is pending (`dj`, `fj`), nor with shift (`J`).
                let no_pending_motion = self.state.read(cx).vim_pending_trigger().is_none()
                    && self.state.read(cx).vim_pending_operator().is_none();
                let no_pending_trigger = no_pending_motion
                    && self
                        .tab_index(cx)
                        .and_then(|i| self.state.read(cx).workspace().tabs.get(i))
                        .is_none_or(|tab| {
                            tab.vim_keybind_seq.is_empty()
                                && tab.vim_pending_text_object_prefix.is_none()
                                && !tab.vim_pending_replace
                                && !tab.vim_pending_register_select
                        });
                let is_visual = matches!(vim_mode, VimMode::Visual | VimMode::VisualLine);
                if (vim_mode == VimMode::Normal || is_visual)
                    && no_pending_trigger
                    && !shift
                    && (key == "j" || key == "k")
                {
                    let count = self
                        .state
                        .update(cx, |state, _cx| state.take_vim_count())
                        .unwrap_or(1);
                    let delta: isize = if key == "k" { -1 } else { 1 };
                    for _ in 0..count {
                        self.move_cursor_visual_row(cx, delta, is_visual);
                    }
                    cx.notify();
                    self.scroll_to_cursor(cx);
                    return;
                }

                // H/M/L need the viewport. Map pixels through display rows, since oversized rows
                // add spacer rows.
                if (vim_mode == VimMode::Normal || is_visual)
                    && no_pending_trigger
                    && shift
                    && matches!(key, "h" | "m" | "l")
                {
                    let zoom = self.state.read(cx).zoom();
                    let normal_size_px =
                        self.state.read(cx).effective_normal_size_half_points() as f32 / 2.0;
                    let line_spacing = self.state.read(cx).preferences().line_spacing;
                    let viewport_width = text_bounds(
                        self.scroll_handle.bounds(),
                        self.state.read(cx).preferences().max_text_width_px,
                    )
                    .1
                    .size
                    .width
                    .as_f32();
                    let (rows, display_to_wrap, _) =
                        self.cached_or_fresh_row_tables(cx, viewport_width);
                    if !rows.is_empty() && !display_to_wrap.is_empty() {
                        // Display-row indices, so this steps by the display
                        // grid's own pitch, not by a full line of text.
                        let slot_px = real_row_height_px(
                            &self.uniform_list_scroll_handle,
                            display_to_wrap.len(),
                            normal_size_px,
                            zoom,
                            line_spacing,
                        );
                        let viewport_h = self.scroll_handle.bounds().size.height.as_f32()
                            - 2.0 * CONTENT_PADDING_PX;
                        let offset = self.scroll_handle.offset();
                        let last_display_row = display_to_wrap.len() - 1;
                        let top_display = (((-offset.y.as_f32()) / slot_px).floor().max(0.0)
                            as usize)
                            .min(last_display_row);
                        let visible_count = ((viewport_h / slot_px).floor().max(1.0)) as usize;
                        let bottom_display =
                            (top_display + visible_count.saturating_sub(1)).min(last_display_row);
                        let top_row =
                            nearest_wrap_row_for_display_row(&display_to_wrap, top_display);
                        let bottom_row =
                            nearest_wrap_row_for_display_row(&display_to_wrap, bottom_display);
                        let target_row = match key {
                            "h" => top_row,
                            "l" => bottom_row,
                            "m" => top_row + bottom_row.saturating_sub(top_row) / 2,
                            _ => unreachable!(),
                        };
                        let target_line = rows[target_row].0;
                        self.state.update(cx, |state, cx| {
                            state.vim_move_to_line_first_nonblank(target_line, is_visual);
                            cx.notify();
                        });
                        cx.notify();
                        self.scroll_to_cursor(cx);
                        return;
                    }
                }

                // `zz`/`zt`/`zb` need scroll geometry. Claimed only when the sequence buffer holds
                // "z", so other z bindings are unaffected.
                if vim_mode == VimMode::Normal
                    && no_pending_motion
                    && !shift
                    && matches!(key, "z" | "t" | "b")
                {
                    let pending_z = self
                        .tab_index(cx)
                        .and_then(|i| {
                            self.state
                                .read(cx)
                                .workspace()
                                .tabs
                                .get(i)
                                .map(|t| t.vim_keybind_seq == "z")
                        })
                        .unwrap_or(false);
                    if pending_z {
                        self.state
                            .update(cx, |state, _cx| state.clear_vim_keybind_sequence());
                        match key {
                            "z" => self.scroll_to_cursor_centered(cx),
                            "t" => self.scroll_to_cursor_top(cx),
                            "b" => self.scroll_to_cursor_bottom(cx),
                            _ => unreachable!(),
                        }
                        // Scroll helpers don't repaint, so notify here (not inside them: one is
                        // called from `render()`).
                        cx.notify();
                        return;
                    }
                }

                // 0/^/$/Home/End go by visual row, but not as operator targets (`d$` still goes to
                // paragraph end).
                if (vim_mode == VimMode::Normal || is_visual) && no_pending_trigger {
                    // A "0" after count digits is part of the count.
                    let buf_empty = self
                        .tab_index(cx)
                        .and_then(|i| {
                            self.state
                                .read(cx)
                                .workspace()
                                .tabs
                                .get(i)
                                .map(|t| t.vim_command_buf.is_empty())
                        })
                        .unwrap_or(true);
                    let edge = if matches_shifted_symbol(key, shift, key_char, "6", "^") {
                        Some(RowEdge::FirstNonBlank)
                    } else if key == "home" || (key == "0" && !shift && buf_empty) {
                        Some(RowEdge::Start)
                    } else if key == "end" {
                        Some(RowEdge::End)
                    } else {
                        None
                    };
                    if let Some(edge) = edge {
                        self.move_cursor_to_row_edge(cx, edge, is_visual);
                        return;
                    }
                }

                // `@` replay lives here because it re-enters `process_key`. Normal mode only.
                if vim_mode == VimMode::Normal && no_pending_trigger {
                    if self.macro_at_pending {
                        self.macro_at_pending = false;
                        if let Some(register) = vim_find_target_char(key, shift, key_char) {
                            let register = if register == '@' {
                                self.state.read(cx).global_vim().vim_last_macro_register
                            } else {
                                Some(register)
                            };
                            if let Some(register) = register {
                                self.replay_macro(register, window, cx);
                            }
                        }
                        self.scroll_to_cursor(cx);
                        return;
                    }
                    if matches_shifted_symbol(key, shift, key_char, "2", "@") {
                        self.macro_at_pending = true;
                        return;
                    }
                }

                // `"+p`: only this layer can read the OS clipboard, so stage it into the register
                // first.
                if (key == "p") && self.state.read(cx).vim_selected_register() == Some('+') {
                    if let Some(item) = cx.read_from_clipboard() {
                        if let Some(text) = item.text() {
                            // Our rich metadata keeps formatting on `"+p`.
                            let metadata = item.metadata().map(|m| m.to_string());
                            self.state.update(cx, |state, _cx| {
                                state.set_register('+', text.to_string(), metadata)
                            });
                        }
                    }
                }

                let (consumed, effects) = self.state.update(cx, |state, _| match VimInputStrategy
                    .command(key, shift, key_char)
                {
                    Some(command) => state.execute_vim_command(command),
                    None => (false, Vec::new()),
                });
                for effect in effects {
                    match effect {
                        crate::app::command::AppEffect::WriteClipboard { text, metadata } => {
                            cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
                                text, metadata,
                            ));
                        }
                        crate::app::command::AppEffect::DispatchKeybind(action) => {
                            window.dispatch_action(crate::keybinds::action_for(action), cx);
                        }
                        crate::app::command::AppEffect::ShowError(message) => {
                            self.state.update(cx, |state, _| {
                                state.apply_effect(crate::app::command::AppEffect::ShowError(
                                    message,
                                ));
                            });
                        }
                        _ => {
                            crate::main_window::MainWindow::handle_app_effects(
                                self.state.clone(),
                                vec![effect],
                                cx,
                            );
                        }
                    }
                }
                if consumed {
                    cx.notify();
                    self.scroll_to_cursor(cx);
                    return;
                }
                // else: a Normal-mode navigation key fell through — continue
                // below to the same handling the plain editor uses.
            }
        }

        // Up/Down move by visual row; extend with Shift or in Visual mode.
        if key == "up" || key == "down" {
            let vim_visual =
                vim_enabled && matches!(vim_mode, VimMode::Visual | VimMode::VisualLine);
            let delta = if key == "up" { -1 } else { 1 };
            self.move_cursor_visual_row(cx, delta, shift || vim_visual);
            cx.notify();
            self.scroll_to_cursor(cx);
            return;
        }

        // PageUp/PageDown jump between headings when the preference is on
        // (only non-Ctrl keys reach here; read mode pages in `read_mode_key`).
        if (key == "pagedown" || key == "pageup")
            && self.state.read(cx).preferences().page_keys_jump_headings
        {
            self.state.update(cx, |state, cx| {
                state.jump_heading(None, key == "pagedown");
                cx.notify();
            });
            self.scroll_to_cursor(cx);
            return;
        }

        if key == "home" || key == "end" {
            let edge = if key == "home" {
                RowEdge::Start
            } else {
                RowEdge::End
            };
            self.move_cursor_to_row_edge(cx, edge, shift);
            return;
        }

        // Insert mode and Vim-disabled editing share this fallback. Translate
        // here, after Vim routing, so insert keys cannot become VimKey no-ops.
        self.state.update(cx, |state, cx| {
            if PlainInputStrategy.apply(state, key, shift, key_char) {
                cx.notify();
            }
        });
        self.scroll_to_cursor(cx);
    }

    fn replay_macro(&mut self, register: char, window: &mut Window, cx: &mut Context<Self>) {
        // Clone the keys and release the borrow before replaying: nested `state.update` panics.
        self.state.update(cx, |state, _cx| {
            state.set_vim_last_macro_register(register);
        });
        let Some(keys) = self.state.read(cx).macro_keys(register) else {
            return;
        };
        for k in keys {
            self.process_key(
                &k.key,
                k.shift,
                false,
                false,
                k.key_char.as_deref(),
                window,
                cx,
            );
        }
    }
}
