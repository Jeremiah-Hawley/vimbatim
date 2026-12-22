use super::*;

impl Render for TextEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // One fixed-height div per wrapped visual row; pixel math depends on the uniform height.
        // Honor a focus request (tab switch, file open) for this pane only.
        if self
            .state
            .update(cx, |state, _cx| state.take_pending_editor_focus(self.pane))
        {
            self.focus_handle.clone().focus(window, cx);
        }

        // Nav jump request: always center.
        let pane_idx = self.tab_index(cx);
        let should_scroll = self.state.update(cx, |state, _cx| {
            state.take_pending_scroll_to_cursor(self.pane)
        });
        let reveal = self
            .state
            .update(cx, |state, _cx| state.take_pending_reveal_cursor(self.pane));
        if should_scroll {
            self.scroll_to_cursor_centered(cx);
        } else if reveal {
            self.scroll_to_cursor(cx);
        }

        // Save and restore scroll offsets on tab switch.
        let active_tab_id = self
            .tab_index(cx)
            .and_then(|i| self.state.read(cx).workspace().tabs.get(i))
            .map(|t| t.id.0);
        if self.last_seen_active_tab != active_tab_id {
            if let Some(prev_id) = self.last_seen_active_tab {
                self.tab_scroll_offsets
                    .insert(prev_id, self.scroll_handle.offset());
            }
            let restore = active_tab_id
                .and_then(|id| self.tab_scroll_offsets.get(&id))
                .copied()
                .unwrap_or_default();
            self.scroll_handle.set_offset(restore);
            self.last_seen_active_tab = active_tab_id;
            if self.pane == Pane::Primary {
                self.state.update(cx, |s, _| s.forget_read_page());
            }
        }
        let read_page = self
            .state
            .read(cx)
            .ui()
            .read_mode
            .then(|| self.pin_read_mode_page(window, cx));

        let idx = pane_idx;
        let state = self.state.read(cx);
        let zoom = state.zoom();
        let p = state.current_palette();
        let theme_mode = state.preferences().theme_mode;
        let brush_armed = state.ui().brush.is_some();
        let cursor_style = if state.global_vim().vim_enabled {
            CursorStyle::Block
        } else {
            CursorStyle::Line
        };
        let normal_size_px = state.effective_normal_size_half_points() as f32 / 2.0;
        // Document body font; wrap and click math use the same.
        let body_font: SharedString =
            SharedString::from(body_render_font(state.effective_body_font()).into_owned());
        let line_spacing = state.preferences().line_spacing;
        // Each pane centers its own column (its own bounds).
        let (text_margin, text_area) = text_bounds(
            self.scroll_handle.bounds(),
            state.preferences().max_text_width_px,
        );
        let viewport_width = text_area.size.width.as_f32();
        let reduce_motion = state.preferences().reduce_motion;
        let dragging = state.workspace().split_dragging;
        // Tolerance so sub-pixel jitter doesn't keep the scrollbar visible.
        let scroll_y_now = self.scroll_handle.offset().y.as_f32();
        if self
            .last_scrollbar_offset_y
            .is_none_or(|prev| (prev - scroll_y_now).abs() > 0.5)
        {
            self.last_scrollbar_offset_y = Some(scroll_y_now);
            self.scrollbar_activity = self.scrollbar_activity.wrapping_add(1);
        }
        let scrollbar_activity = self.scrollbar_activity;
        let invisibility = state.ui().invisibility_mode;
        let cite_size = state.preferences().cite_size_half_points;
        let fold_version = idx
            .and_then(|i| state.workspace().tabs.get(i))
            .map(|t| t.fold_version)
            .unwrap_or(0);
        let folds = idx
            .and_then(|i| state.workspace().tabs.get(i))
            .map(|t| t.folded_headings.clone())
            .unwrap_or_default();
        let tab_id = idx
            .and_then(|i| state.workspace().tabs.get(i))
            .map(|t| t.id.0)
            .unwrap_or(usize::MAX);
        let content_version = idx
            .and_then(|i| state.workspace().tabs.get(i))
            .map(|t| t.document.content_version)
            .unwrap_or(0);
        let cache_valid = self.row_cache.as_ref().is_some_and(|c| {
            row_cache_is_valid_for(
                c,
                tab_id,
                content_version,
                viewport_width,
                zoom,
                line_spacing,
                dragging,
                invisibility,
                fold_version,
            )
        });
        // Clone only on a cache miss; wrapping happens after the `state` borrow ends.
        let fresh_content_and_paragraphs = (!cache_valid).then(|| {
            (
                state.pane_content(self.pane).to_string(),
                state
                    .workspace()
                    .tabs
                    .get(idx.unwrap_or(usize::MAX))
                    .map(|t| t.document.paragraphs().to_vec())
                    .unwrap_or_default(),
            )
        });
        let is_new_tab = state
            .workspace()
            .tabs
            .get(idx.unwrap_or(usize::MAX))
            .map(|t| t.is_blank_new_tab())
            .unwrap_or(true);
        let banner_message = state
            .workspace()
            .tabs
            .get(idx.unwrap_or(usize::MAX))
            .and_then(|t| t.banner_message());
        let can_repair = state
            .workspace()
            .tabs
            .get(idx.unwrap_or(usize::MAX))
            .is_some_and(|t| t.can_repair());
        let (cursor_line, cursor_col) = state.pane_cursor_line_col(self.pane);
        // Selection and similar-formatting ranges paint identically; only one is ever non-empty.
        let selections: Vec<(usize, usize)> = state
            .workspace()
            .tabs
            .get(idx.unwrap_or(usize::MAX))
            .into_iter()
            .flat_map(|t| {
                t.selection
                    .map(|(a, f)| (a.min(f), a.max(f)))
                    .into_iter()
                    .chain(t.similar_ranges.iter().copied())
            })
            .collect();
        // Show `-- NORMAL --` so it's distinct from vim off.
        let mode_indicator_text: Option<&'static str> = if state.global_vim().vim_enabled {
            idx.and_then(|i| state.workspace().tabs.get(i))
                .map(|t| match t.vim_mode {
                    VimMode::Normal => "-- NORMAL --",
                    VimMode::Insert => "-- INSERT --",
                    VimMode::Visual => "-- VISUAL --",
                    VimMode::VisualLine => "-- VISUAL LINE --",
                    VimMode::Command => "-- COMMAND --",
                    VimMode::Replace => "-- REPLACE --",
                    VimMode::Search => "-- SEARCH --",
                })
        } else {
            None
        };
        // Pending vim state (or the `:` line), recording notice and last command error.
        let pending_command_text: Option<String> = state
            .workspace()
            .tabs
            .get(idx.unwrap_or(usize::MAX))
            .map(|t| {
                let mut buf = if t.vim_mode == VimMode::Command {
                    format!(":{}", t.vim_command_line)
                } else if t.vim_mode == VimMode::Search {
                    let prefix = if t.vim_search_direction { '/' } else { '?' };
                    format!("{prefix}{}", t.vim_command_line)
                } else {
                    let mut buf = String::new();
                    if let Some(operator) = t.vim_pending_operator {
                        if let Some(count) = t.vim_operator_count {
                            buf.push_str(&count.to_string());
                        }
                        buf.push(operator);
                    }
                    buf.push_str(&t.vim_command_buf);
                    if let Some(inner) = t.vim_pending_text_object_prefix {
                        buf.push(if inner { 'i' } else { 'a' });
                    }
                    if state.vim_macro_record_pending() {
                        buf.push('q');
                    }
                    if self.macro_at_pending {
                        buf.push('@');
                    }
                    if let Some(register) = state.vim_recording_register() {
                        buf.push_str(&format!(" [recording @{register}]"));
                    }
                    buf
                };
                if let Some(err) = &t.vim_command_error {
                    if !buf.is_empty() {
                        buf.push(' ');
                    }
                    buf.push_str(err);
                }
                buf
            })
            .filter(|buf| !buf.is_empty());
        let _ = state;

        let is_focused = self.focus_handle.is_focused(window);

        let rows_rebuilt = fresh_content_and_paragraphs.is_some();
        if let Some((content, paragraphs)) = fresh_content_and_paragraphs {
            let lines = document_lines(&content);
            let line_chars: Vec<Vec<char>> = lines.iter().map(|l| l.chars().collect()).collect();

            // Byte offset of each logical line.
            let mut line_byte_starts: Vec<usize> = Vec::with_capacity(lines.len());
            let mut byte_offset = 0;
            for l in &lines {
                line_byte_starts.push(byte_offset);
                byte_offset += l.len() + 1; // +1 for the '\n' the split() consumed
            }

            // Hit-testing and scrolling use this same row table.
            let (rows, wrap_key) = visual_rows_for_viewport(
                cx,
                &lines,
                viewport_width,
                zoom,
                &paragraphs,
                normal_size_px,
                self.row_cache.as_ref(),
                &body_font,
            );
            let folded_paras = AppState::folded_paragraphs(&paragraphs, &folds);
            let hidden =
                hidden_wrap_rows(&rows, &paragraphs, invisibility, cite_size, &folded_paras);
            let (display_to_wrap, wrap_to_display) = expand_rows_for_display(
                &rows,
                &paragraphs,
                zoom,
                &hidden,
                normal_size_px,
                line_spacing,
                wrap_key.wrap_width_px,
            );
            let pictures = picture_placements(&rows, &paragraphs, &wrap_to_display, &hidden);

            self.row_cache = Some(RowCache {
                tab_id,
                content_version,
                invisibility,
                fold_version,
                viewport_width_bits: viewport_width.to_bits(),
                zoom_bits: zoom.to_bits(),
                line_spacing_bits: line_spacing.to_bits(),
                lines: Rc::new(lines),
                line_chars: Rc::new(line_chars),
                line_byte_starts: Rc::new(line_byte_starts),
                rows: Rc::new(rows),
                paragraphs: Rc::new(paragraphs.to_vec()),
                display_to_wrap: Rc::new(display_to_wrap),
                wrap_to_display: Rc::new(wrap_to_display),
                wrap_key,
                pictures: Rc::new(pictures),
            });
        }
        // Keep the caret in place when the text above it changes height (not in read mode).
        if let Some((cursor_top, viewport_h, max_y, offset_x, ..)) = self.cursor_scroll_geometry(cx)
        {
            let (line, col) = self.state.read(cx).pane_cursor_line_col(self.pane);
            if rows_rebuilt && !self.state.read(cx).ui().read_mode {
                if let Some(y) =
                    caret_anchored_offset(self.caret_anchor, tab_id, line, col, cursor_top, max_y)
                {
                    self.scroll_handle.set_offset(point(offset_x, px(y)));
                }
            }
            let offset_y = self.scroll_handle.offset().y.as_f32();
            self.caret_anchor =
                caret_anchor_if_visible(tab_id, line, col, cursor_top, offset_y, viewport_h);
        }

        let cache = self.row_cache.as_ref().expect(
            "populated just above on a miss; cache_valid guarantees it already existed on a hit",
        );
        let lines = cache.lines.clone();
        let line_chars = cache.line_chars.clone();
        let line_byte_starts = cache.line_byte_starts.clone();
        let rows = cache.rows.clone();
        let paragraphs = cache.paragraphs.clone();
        let display_to_wrap = cache.display_to_wrap.clone();
        let wrap_to_display = cache.wrap_to_display.clone();
        let picture_placements = cache.pictures.clone();
        let max_picture_width_px = cache.wrap_key.wrap_width_px;
        // Footnote ids in order of appearance (a note's number is its index
        // + 1), and the file's note text for the hover.
        let note_ids = Rc::new(crate::document::note_numbers(&paragraphs));
        let note_origin = idx
            .and_then(|i| self.state.read(cx).workspace().tabs.get(i))
            .and_then(|t| t.docx_origin.clone());

        // Decode each picture once per tab; failures cache as `None`.
        let decoded_pictures = {
            let origin = idx
                .and_then(|i| self.state.read(cx).workspace().tabs.get(i))
                .and_then(|t| t.docx_origin.clone());
            let mut decoded = HashMap::new();
            for placement in picture_placements.iter() {
                let Some(key) = crate::editor::layout::picture_key(&placement.drawing) else {
                    continue;
                };
                let drawing = &placement.drawing;
                let entry = self
                    .decoded_pictures
                    .entry((tab_id, key.clone()))
                    .or_insert_with(|| {
                        let bytes = match (&drawing.new_media, &drawing.embed) {
                            (Some(m), _) => m.bytes.clone(),
                            (None, Some(embed)) => {
                                crate::docx_parser::image_bytes(&origin.as_ref()?.raw_zip, embed)?
                            }
                            (None, None) => return None,
                        };
                        let format = picture_format(&bytes)?;
                        Some(Arc::new(Image::from_bytes(format, bytes)))
                    });
                if let Some(image) = entry {
                    decoded.insert(key, image.clone());
                }
            }
            Rc::new(decoded)
        };
        // The row closure below takes `body_font` by move.
        let picture_body_font = body_font.clone();

        // Display-row space, matching the list closure.
        let read_mode = self.state.read(cx).ui().read_mode;
        let cursor_visual_row = (is_focused && !read_mode).then(|| {
            let wrap_row = visual_row_for_line_col(&rows, cursor_line, cursor_col);
            wrap_to_display[wrap_row]
        });

        let list_rows = if let Some(page) = &read_page {
            let slot = row_slot_px(normal_size_px, line_spacing, zoom);
            let pad = if slot > 0.0 {
                (2.0 * self.scroll_handle.bounds().size.height.as_f32() / slot).ceil() as usize + 1
            } else {
                0
            };
            // Only this page's rows, so nothing of the next one shows half cut off below it.
            let mut padded: Vec<_> = (0..)
                .zip(display_to_wrap.iter())
                .map(|(i, row)| row.filter(|_| page.contains(&i)))
                .collect();
            padded.resize(padded.len() + pad, None);
            Rc::new(padded)
        } else {
            display_to_wrap.clone()
        };
        self.list_len.set(list_rows.len());
        let page_label = read_mode.then(|| {
            let ui = self.state.read(cx).ui();
            let page = ui.read_page.unwrap_or(0) + usize::from(self.pane == Pane::Secondary);
            if page < ui.read_page_count {
                format!("Page {} of {}", page + 1, ui.read_page_count)
            } else {
                String::new()
            }
        });

        // The mode indicator must be a sibling of the scroll area, or it perturbs its bounds.
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when_some(banner_message, |d, message| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .py(px(6.0))
                        // Amber, with a pairing per theme mode.
                        .bg(rgb(match theme_mode {
                            ThemeMode::Dark => 0x5a3d1a,
                            ThemeMode::Light => 0xfaecc8,
                        }))
                        .text_color(rgb(match theme_mode {
                            ThemeMode::Dark => 0xf0d9a8,
                            ThemeMode::Light => 0x6b4e10,
                        }))
                        .text_sm()
                        .child(message)
                        .when(can_repair, |d| {
                            d.child(
                                div()
                                    .id("open-repaired-copy")
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .underline()
                                    .child("Open repaired copy")
                                    .on_click(cx.listener(|this, _ev, _window, cx| {
                                        let pane = this.pane;
                                        this.state.update(cx, |s, cx| {
                                            // The button's pane may not hold focus in split view.
                                            s.focus_pane(pane);
                                            s.open_repaired_copy();
                                            cx.notify();
                                        });
                                    })),
                            )
                        })
                        .child(
                            div()
                                .id("dismiss-unsupported-banner")
                                .cursor_pointer()
                                .px(px(8.0))
                                .child("×")
                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                    // Resolve the pane at click time, not render time.
                                    let pane = this.pane;
                                    this.state.update(cx, |s, cx| {
                                        s.dismiss_unsupported_banner(pane);
                                        cx.notify();
                                    });
                                })),
                        ),
                )
            })
            .child(
                div()
                    // `.id()` must come before `.overflow_y_scroll()` because GPUI tracks
                    // scroll position per unique element ID (requires Stateful<Div>).
                    .id("text-editor")
                    .key_context("TextEditor")
                    .when(brush_armed, |d| d.cursor_crosshair())
                    .track_focus(&self.focus_handle)
                    .on_key_down(cx.listener(Self::handle_key_down))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            // Focus the pane first: it repoints `active_tab`.
                            let pane = this.pane;
                            this.state.update(cx, |s, cx| {
                                s.focus_pane(pane);
                                cx.notify();
                            });
                            this.focus_handle.clone().focus(window, cx);
                            let bounds = text_bounds(
                                this.scroll_handle.bounds(),
                                this.state.read(cx).preferences().max_text_width_px,
                            )
                            .1;
                            let scroll_y = this.scroll_handle.offset().y.as_f32();
                            let zoom = this.state.read(cx).zoom();
                            let font_size_px =
                                this.state.read(cx).effective_normal_size_half_points() as f32
                                    / 2.0;
                            let line_spacing = this.state.read(cx).preferences().line_spacing;
                            let paragraphs = {
                                let st = this.state.read(cx);
                                pane_idx
                                    .and_then(|i| st.workspace().tabs.get(i))
                                    .map(|t| t.document.paragraphs().to_vec())
                                    .unwrap_or_default()
                            };
                            let (rows, display_to_wrap, _) =
                                this.cached_or_fresh_row_tables(cx, bounds.size.width.as_f32());
                            let row_height_px = real_row_height_px(
                                &this.uniform_list_scroll_handle,
                                this.list_len.get(),
                                font_size_px,
                                zoom,
                                line_spacing,
                            );
                            let (line, col) = line_col_from_mouse_position(
                                ev.position,
                                bounds,
                                scroll_y,
                                &rows,
                                &display_to_wrap,
                                zoom,
                                font_size_px,
                                &paragraphs,
                                row_height_px,
                                &body_render_font(this.state.read(cx).effective_body_font()),
                            );
                            let m = ev.modifiers;
                            if m.control
                                && m.shift
                                && m.alt
                                && paragraphs.get(line).is_some_and(|p| p.heading != 0)
                            {
                                this.card_drag = Some((line, line));
                                cx.notify();
                                return;
                            }
                            let click_count = ev.click_count;
                            let shift_click = ev.modifiers.shift && click_count == 1;
                            this.state.update(cx, |state, cx| {
                                state.close_editor_context_menu();
                                state.clear_similar_selection();
                                if shift_click {
                                    // Shift+click extends the selection.
                                    state.extend_selection_to_line_col(line, col);
                                } else {
                                    state.set_cursor_from_line_col(line, col);
                                    let byte_pos = pane_idx
                                        .and_then(|i| state.workspace().tabs.get(i))
                                        .map(|t| t.cursor)
                                        .unwrap_or(0);
                                    match click_count {
                                        2 => state.select_word_at(byte_pos),
                                        3 => state.select_line_at(byte_pos),
                                        _ => {}
                                    }
                                }
                                cx.notify();
                            });
                            cx.notify();
                        }),
                    )
                    // ponytail: the selection isn't hit-tested on right-click, so clicking outside
                    // it keeps it; add the test if that bites.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let pane = this.pane;
                            this.state.update(cx, |s, cx| {
                                s.focus_pane(pane);
                                cx.notify();
                            });
                            this.focus_handle.clone().focus(window, cx);
                            let has_selection = {
                                let st = this.state.read(cx);
                                pane_idx
                                    .and_then(|i| st.workspace().tabs.get(i))
                                    .is_some_and(|t| t.selection.is_some())
                            };
                            let bounds = text_bounds(
                                this.scroll_handle.bounds(),
                                this.state.read(cx).preferences().max_text_width_px,
                            )
                            .1;
                            let scroll_y = this.scroll_handle.offset().y.as_f32();
                            let zoom = this.state.read(cx).zoom();
                            let font_size_px =
                                this.state.read(cx).effective_normal_size_half_points() as f32
                                    / 2.0;
                            let line_spacing = this.state.read(cx).preferences().line_spacing;
                            let paragraphs = {
                                let st = this.state.read(cx);
                                pane_idx
                                    .and_then(|i| st.workspace().tabs.get(i))
                                    .map(|t| t.document.paragraphs().to_vec())
                                    .unwrap_or_default()
                            };
                            let (rows, display_to_wrap, _) =
                                this.cached_or_fresh_row_tables(cx, bounds.size.width.as_f32());
                            let row_height_px = real_row_height_px(
                                &this.uniform_list_scroll_handle,
                                this.list_len.get(),
                                font_size_px,
                                zoom,
                                line_spacing,
                            );
                            let (line, col) = line_col_from_mouse_position(
                                ev.position,
                                bounds,
                                scroll_y,
                                &rows,
                                &display_to_wrap,
                                zoom,
                                font_size_px,
                                &paragraphs,
                                row_height_px,
                                &body_render_font(this.state.read(cx).effective_body_font()),
                            );
                            if !has_selection {
                                this.state.update(cx, |state, _cx| {
                                    state.set_cursor_from_line_col(line, col)
                                });
                            }

                            // `suggest` is slow, so only on click.
                            let spell_target = {
                                let st = this.state.read(cx);
                                if !st.preferences().spellcheck_enabled {
                                    None
                                } else {
                                    let content = pane_idx
                                        .and_then(|i| st.workspace().tabs.get(i))
                                        .map(|t| t.document.content())
                                        .unwrap_or_default();
                                    let lines = document_lines(&content);
                                    lines.get(line).and_then(|text| {
                                        crate::spellcheck::misspelled_ranges(
                                            text,
                                            st.user_dictionary(),
                                        )
                                        .into_iter()
                                        .find(|&(s, e)| col >= s && col < e)
                                        .map(
                                            |(start_col, end_col)| {
                                                let word: String = text
                                                    .chars()
                                                    .skip(start_col)
                                                    .take(end_col - start_col)
                                                    .collect();
                                                let suggestions = crate::spellcheck::suggest(&word);
                                                SpellTarget {
                                                    line,
                                                    start_col,
                                                    end_col,
                                                    word,
                                                    suggestions,
                                                }
                                            },
                                        )
                                    })
                                }
                            };

                            this.state.update(cx, |state, cx| {
                                state.open_editor_context_menu(EditorContextMenu {
                                    position: (ev.position.x.as_f32(), ev.position.y.as_f32()),
                                    spell_target,
                                });
                                cx.notify();
                            });
                        }),
                    )
                    // Drag selection with edge auto-scroll; a drag leaving the editor pauses.
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, window, cx| {
                        if !ev.dragging() {
                            // Clear a stuck flag if a release was missed.
                            this.scrollbar_pressed.set(false);
                            this.card_drag = None;
                            return;
                        }
                        // Don't select text during a scrollbar, tab or resize drag.
                        if cx.has_active_drag() || this.scrollbar_pressed.get() {
                            return;
                        }
                        let bounds = text_bounds(
                            this.scroll_handle.bounds(),
                            this.state.read(cx).preferences().max_text_width_px,
                        )
                        .1;
                        let scroll_y = this.scroll_handle.offset().y.as_f32();
                        let zoom = this.state.read(cx).zoom();
                        let font_size_px =
                            this.state.read(cx).effective_normal_size_half_points() as f32 / 2.0;
                        let line_spacing = this.state.read(cx).preferences().line_spacing;
                        let paragraphs = {
                            let st = this.state.read(cx);
                            pane_idx
                                .and_then(|i| st.workspace().tabs.get(i))
                                .map(|t| t.document.paragraphs().to_vec())
                                .unwrap_or_default()
                        };
                        let (rows, display_to_wrap, _) =
                            this.cached_or_fresh_row_tables(cx, bounds.size.width.as_f32());
                        let row_height_px = real_row_height_px(
                            &this.uniform_list_scroll_handle,
                            this.list_len.get(),
                            font_size_px,
                            zoom,
                            line_spacing,
                        );
                        let (line, col) = line_col_from_mouse_position(
                            ev.position,
                            bounds,
                            scroll_y,
                            &rows,
                            &display_to_wrap,
                            zoom,
                            font_size_px,
                            &paragraphs,
                            row_height_px,
                            &body_render_font(this.state.read(cx).effective_body_font()),
                        );
                        if let Some((from, _)) = this.card_drag {
                            this.card_drag = Some((from, line));
                            cx.notify();
                            return;
                        }
                        this.state.update(cx, |state, cx| {
                            state.extend_selection_to_line_col(line, col);
                            cx.notify();
                        });
                        this.auto_scroller.notify(ev.position, window);
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseUpEvent, _window, cx| {
                            this.auto_scroller.stop();
                            if let Some((from, over)) = this.card_drag.take() {
                                let copy = ev.modifiers.secondary() && !ev.modifiers.alt;
                                this.state.update(cx, |s, cx| {
                                    s.drop_heading_on_line(from, over + 1, copy);
                                    cx.notify();
                                });
                                return;
                            }
                            // Underline Mode / Paintbrush (C3, C6): only a mouse
                            // selection reaches this, never Shift+arrows or vim
                            // visual. ponytail: a drag released outside the editor
                            // (on_mouse_up_out) isn't brushed; that handler also fires
                            // for clicks elsewhere, which would brush keyboard selections.
                            if !this.scrollbar_pressed.get() && !cx.has_active_drag() {
                                this.state.update(cx, |s, cx| {
                                    if s.ui().brush.is_some() {
                                        s.apply_brush_to_selection();
                                        cx.notify();
                                    }
                                });
                            }
                            this.scrollbar_pressed.set(false);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, _cx| {
                            this.auto_scroller.stop();
                            this.card_drag = None;
                            this.scrollbar_pressed.set(false);
                        }),
                    )
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    // `min_h_0`: otherwise a flex child grows to its content instead of scrolling.
                    .min_h_0()
                    .bg(rgb(p.editor_bg))
                    // `uniform_list` owns scrolling and padding; click math expects its bounds to
                    // include the padding.
                    .when(is_new_tab, |d| {
                        d.child(
                            div()
                                .text_sm()
                                .text_color(rgb(p.text_faint))
                                .font_family(FONT_FAMILY)
                                .p(px(16.0))
                                .child("Open a file from the sidebar, or start typing…"),
                        )
                    })
                    .child(
                        uniform_list("text-editor-rows", list_rows.len(), {
                            let lines = lines.clone();
                            let selections = selections.clone();
                            let line_chars = line_chars.clone();
                            let line_byte_starts = line_byte_starts.clone();
                            let rows = rows.clone();
                            let paragraphs = paragraphs.clone();
                            let display_to_wrap = list_rows.clone();
                            // `user_dictionary` is an `Rc`: cheap.
                            let spellcheck_enabled =
                                self.state.read(cx).preferences().spellcheck_enabled;
                            let user_dictionary = self.state.read(cx).user_dictionary().clone();
                            let spell_cache = self.spell_cache.clone();
                            let spellcheck_color = crate::editor::color::highlight_color_hex(
                                &self.state.read(cx).preferences().spellcheck_underline_color,
                            );
                            let invisibility_mode = self.state.read(cx).ui().invisibility_mode;
                            let show_formatting = self.state.read(cx).ui().show_formatting;
                            let cite_size_half_points =
                                self.state.read(cx).preferences().cite_size_half_points;
                            let folded_headings = {
                                let st = self.state.read(cx);
                                st.workspace()
                                    .tabs
                                    .get(st.workspace().active_tab)
                                    .map(|t| t.folded_headings.clone())
                                    .unwrap_or_default()
                            };
                            let fold_state = self.state.clone();
                            // Card numbers are display-only, never stored.
                            let drop_after = self.card_drag.map(|(_, over)| over);
                            let card_nums = if self.state.read(cx).preferences().card_numbers {
                                crate::document_ops::card_numbers(&paragraphs)
                            } else {
                                Vec::new()
                            };
                            move |range: std::ops::Range<usize>, _window, _cx| {
                                let note_label = |r: &crate::document::FootnoteRef| {
                                    let label = match r.kind {
                                        crate::document::NoteKind::Footnote => note_ids
                                            .iter()
                                            .position(|id| *id == r.id)
                                            .map_or("?".to_string(), |i| (i + 1).to_string()),
                                        // ponytail: endnotes show a mark, not
                                        // Word's i, ii, iii numbering.
                                        crate::document::NoteKind::Endnote => "*".to_string(),
                                    };
                                    let text = note_origin
                                        .as_ref()
                                        .and_then(|o| o.notes.get(&(r.kind, r.id.clone())))
                                        .cloned()
                                        .unwrap_or_else(|| "(note text not found)".to_string());
                                    (label, text)
                                };
                                let comment_label = |ids: &[String]| {
                                    let text = |id| note_origin.as_ref()?.comments.get(id).cloned();
                                    let texts: Vec<String> = ids.iter().filter_map(text).collect();
                                    match texts.is_empty() {
                                        true => "(comment text not found)".to_string(),
                                        false => texts.join("\n"),
                                    }
                                };
                                range
                                    .map(|display_idx| {
                                        // `None` is a spacer slot above an oversized row; same
                                        // fixed height.
                                        let Some(visual_idx) = display_to_wrap[display_idx] else {
                                            return div()
                                                .h(px(row_slot_px(
                                                    normal_size_px,
                                                    line_spacing,
                                                    zoom,
                                                )))
                                                .into_any_element();
                                        };
                                        let (li, row_start, row_end) = rows[visual_idx];
                                        let chars = &line_chars[li];
                                        let row_text: String =
                                            chars[row_start..row_end].iter().collect();

                                        // `then`, not `then_some`: eager evaluation underflows.
                                        let row_cursor_col = (cursor_visual_row
                                            == Some(display_idx))
                                        .then(|| cursor_col - row_start);

                                        // Clip and rebase selections to this row.
                                        let row_selections: Vec<(usize, usize)> = selections
                                            .iter()
                                            .filter_map(|&(s, e)| {
                                                selection_span_for_line(
                                                    &lines[li],
                                                    line_byte_starts[li],
                                                    s,
                                                    e,
                                                )
                                            })
                                            .filter_map(|(sel_start, sel_end)| {
                                                let clipped_start = sel_start.max(row_start);
                                                let clipped_end = sel_end.min(row_end);
                                                // `then`, not `then_some`: eager evaluation
                                                // underflows.
                                                (clipped_start < clipped_end).then(|| {
                                                    (
                                                        clipped_start - row_start,
                                                        clipped_end - row_start,
                                                    )
                                                })
                                            })
                                            .collect();

                                        // Clip and rebase run spans to this row.
                                        let row_run_spans: Vec<(usize, usize, usize)> = paragraphs
                                            .get(li)
                                            .map(paragraph_run_char_spans)
                                            .unwrap_or_default()
                                            .into_iter()
                                            .filter_map(|(rs, re, run_idx)| {
                                                let clipped_start = rs.max(row_start);
                                                let clipped_end = re.min(row_end);
                                                (clipped_start < clipped_end).then(|| {
                                                    (
                                                        clipped_start - row_start,
                                                        clipped_end - row_start,
                                                        run_idx,
                                                    )
                                                })
                                            })
                                            .collect();

                                        // Memoized per line text.
                                        let row_misspelled: Vec<(usize, usize)> =
                                            if spellcheck_enabled {
                                                spell_ranges_cached(
                                                    &spell_cache,
                                                    &lines[li],
                                                    &user_dictionary,
                                                )
                                                .iter()
                                                .filter_map(|&(ms, me)| {
                                                    let clipped_start = ms.max(row_start);
                                                    let clipped_end = me.min(row_end);
                                                    (clipped_start < clipped_end).then(|| {
                                                        (
                                                            clipped_start - row_start,
                                                            clipped_end - row_start,
                                                        )
                                                    })
                                                })
                                                .collect()
                                            } else {
                                                Vec::new()
                                            };

                                        // Check if previous paragraph also has box_format (for merging boxes)
                                        let prev_has_box = li > 0
                                            && paragraphs.get(li - 1).is_some_and(|p| {
                                                p.runs.iter().any(|r| r.box_format)
                                            });

                                        // Fold marker on a heading's first row, shown on hover.
                                        let row_heading =
                                            paragraphs.get(li).map(|p| p.heading).unwrap_or(0);
                                        let fold_toggle = (row_heading != 0 && row_start == 0)
                                            .then(|| {
                                                let collapsed = folded_headings.contains(&li);
                                                let state = fold_state.clone();
                                                // The card number sits in the fold slot
                                                // and gives way to the marker on hover.
                                                let number =
                                                    card_nums.get(li).copied().flatten().map(|n| {
                                                        div()
                                                            .absolute()
                                                            .top_0()
                                                            .left_0()
                                                            .size_full()
                                                            .flex()
                                                            .items_center()
                                                            .justify_end()
                                                            .text_color(rgb(p.text_faint))
                                                            .group_hover(FOLD_ROW_GROUP, |s| {
                                                                s.text_color(transparent_black())
                                                            })
                                                            .child(n.to_string())
                                                    });
                                                div()
                                                    .id(ElementId::named_usize("fold-toggle", li))
                                                    .relative()
                                                    .w(px(12.0 * zoom))
                                                    .ml(px(-12.0 * zoom))
                                                    .flex_none()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    // Fixed size, independent of the heading's.
                                                    .text_size(px(9.0 * zoom))
                                                    .font_weight(FontWeight::NORMAL)
                                                    .text_color(transparent_black())
                                                    .group_hover(FOLD_ROW_GROUP, move |s| {
                                                        s.text_color(rgb(p.text_muted))
                                                    })
                                                    .cursor_pointer()
                                                    .hover(move |s| s.text_color(rgb(p.text)))
                                                    .on_mouse_down(MouseButton::Left, {
                                                        // Not `cx.listener`: the closure is
                                                        // `'static`.
                                                        move |_ev, _window, cx: &mut App| {
                                                            // Stops the click also placing the
                                                            // caret in the heading.
                                                            cx.stop_propagation();
                                                            state.update(cx, |st, cx| {
                                                                st.toggle_paragraph_fold(li);
                                                                cx.notify();
                                                            });
                                                        }
                                                    })
                                                    .child(if collapsed { "▶" } else { "▼" })
                                                    .children(number)
                                                    .into_any_element()
                                            });

                                        // Marker on a list paragraph's first row; each level
                                        // indents one gutter.
                                        let list_marker = (row_start == 0)
                                            .then(|| paragraphs.get(li).and_then(|para| para.list))
                                            .flatten()
                                            .map(|item| {
                                                let ordinal = list_item_ordinal(&paragraphs, li);
                                                div()
                                                    .id(ElementId::named_usize("list-marker", li))
                                                    .w(px(LIST_GUTTER_PX
                                                        * (item.level as f32 + 1.0)
                                                        * zoom))
                                                    .flex_none()
                                                    .flex()
                                                    .justify_end()
                                                    .pr(px(4.0 * zoom))
                                                    .text_color(rgb(p.text))
                                                    .child(list_marker_text(
                                                        item.marker_kind(),
                                                        ordinal,
                                                    ))
                                                    .into_any_element()
                                            });

                                        let content_el = render_line(
                                            &row_text,
                                            row_cursor_col,
                                            &row_selections,
                                            &row_run_spans,
                                            paragraphs.get(li),
                                            prev_has_box,
                                            zoom,
                                            p,
                                            cursor_style,
                                            &row_misspelled,
                                            spellcheck_color,
                                            invisibility_mode,
                                            cite_size_half_points,
                                            fold_toggle,
                                            list_marker,
                                            max_picture_width_px,
                                            normal_size_px,
                                            &note_label,
                                            &comment_label,
                                            show_formatting.then_some(visual_idx),
                                        );
                                        // Heading size is a default that run formatting overrides;
                                        // overflow goes into the spacer rows.
                                        let heading =
                                            paragraphs.get(li).map(|p| p.heading).unwrap_or(0);
                                        // Row font size and line box, matching the reserved height;
                                        // GPUI's default line height made highlights overlap.
                                        let row_font_px =
                                            line_font_px(paragraphs.get(li), zoom, normal_size_px);
                                        let row_div = div()
                                            .font_family(body_font.clone())
                                            .text_size(px(normal_size_px * zoom))
                                            .line_height(px(text_line_box_px(row_font_px)))
                                            .text_color(rgb(p.text));
                                        let row_div = match heading_font_size_px(heading, zoom) {
                                            Some(size) => row_div
                                                .text_size(px(size))
                                                .font_weight(FontWeight::BOLD),
                                            None => row_div,
                                        };
                                        row_div
                                            // `nowrap`: wrapping is decided up front; rows must
                                            // stay one line high.
                                            .whitespace_nowrap()
                                            // `.h()`, not `.min_h()`: `uniform_list` measures one
                                            // row and applies its height to all.
                                            .h(px(row_slot_px(normal_size_px, line_spacing, zoom)))
                                            // `justify_end` bottom-aligns content. `w_full` is
                                            // required: each row is a Taffy flex root and would
                                            // otherwise hug its content, breaking alignment.
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .justify_end()
                                            // Read-only table rows sit on a raised band.
                                            .when(
                                                paragraphs
                                                    .get(li)
                                                    .is_some_and(|q| q.table.is_some()),
                                                |d| d.bg(rgb(p.editor_bg_raised)),
                                            )
                                            // Marks this row as the hover group the fold
                                            // marker inside it watches.
                                            .group(FOLD_ROW_GROUP)
                                            // Card drag: the drop line under the hovered line.
                                            .when(
                                                drop_after == Some(li) && row_end == chars.len(),
                                                |d| d.border_b_2().border_color(rgb(p.accent)),
                                            )
                                            .child(content_el)
                                            .into_any_element()
                                    })
                                    .collect()
                            }
                        })
                        // Before the scrollbar, so the bar paints on top.
                        .with_decoration(PictureDecoration {
                            placements: picture_placements.clone(),
                            rows: rows.clone(),
                            paragraphs: paragraphs.clone(),
                            decoded: decoded_pictures.clone(),
                            zoom,
                            normal_size_px,
                            body_font: picture_body_font,
                            palette: p,
                            page: read_page,
                        })
                        .with_decoration(ScrollbarDecoration {
                            scroll_handle: self.scroll_handle.clone(),
                            grab_offset: self.scrollbar_grab.clone(),
                            pressed: self.scrollbar_pressed.clone(),
                            activity: scrollbar_activity,
                            margin: text_margin,
                            reduce_motion,
                            track: p.editor_bg_raised,
                            thumb: p.border,
                            thumb_hover: p.text_muted,
                        })
                        .track_scroll(&self.uniform_list_scroll_handle)
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .w_full()
                        // `uniform_list` only constrains the vertical axis.
                        .overflow_x_hidden()
                        // Registered here, not on the thumb, which is rebuilt every frame; keeps
                        // tracking outside the editor.
                        .on_drag_move({
                            let scroll_handle = self.scroll_handle.clone();
                            let grab = self.scrollbar_grab.clone();
                            move |e: &DragMoveEvent<ScrollbarDragPayload>, _window, cx| {
                                let d = e.drag(cx);
                                if d.travel <= 0.0 {
                                    return;
                                }
                                // Where the thumb's *top* would sit if it followed the
                                // pointer, keeping the grab point under the cursor.
                                let thumb_top =
                                    e.event.position.y.as_f32() - grab.get() - d.track_top;
                                let fraction = (thumb_top / d.travel).clamp(0.0, 1.0);
                                let offset = scroll_handle.offset();
                                // Negative Y scrolls down, matching every other scroll
                                // path in this file.
                                scroll_handle
                                    .set_offset(point(offset.x, px(-(fraction * d.max_scroll))));
                                cx.refresh_windows();
                            }
                        })
                        .p(px(16.0))
                        .px(px(16.0 + text_margin))
                        // Thin focus ring so the user can tell where key input lands
                        .border_1()
                        .border_color(if is_focused {
                            rgb(p.accent)
                        } else {
                            rgb(p.editor_bg)
                        }),
                    ), // closes the "text-editor" div's .child(uniform_list...)
            ) // closes the scrollable-editor .child(...) on the wrapper
            .child({
                // Fixed height, so mode changes don't re-wrap.
                let mut line = page_label
                    .clone()
                    .unwrap_or_else(|| mode_indicator_text.unwrap_or("").to_string());
                if let Some(pending) = &pending_command_text {
                    if !line.is_empty() {
                        line.push(' ');
                    }
                    line.push_str(pending);
                }
                div()
                    .h(px(LINE_HEIGHT_PX))
                    .px(px(16.0))
                    .bg(rgb(p.editor_bg))
                    .font_family(FONT_FAMILY)
                    .text_sm()
                    .text_color(rgb(p.text))
                    .flex()
                    .flex_row()
                    .justify_between()
                    .child(line)
                    .when(read_mode && self.pane == Pane::Primary, |d| {
                        d.child(
                            div()
                                .id("exit-read-mode")
                                .cursor_pointer()
                                .text_color(rgb(p.accent))
                                .child("Exit Read Mode (Esc)")
                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.toggle_read_mode();
                                        cx.notify();
                                    });
                                })),
                        )
                    })
                    .child(format!("{}%", (zoom * 100.0).round() as u32))
            })
            .when_some(
                self.state.read(cx).ui().editor_context_menu.clone(),
                |el, menu| {
                    let has_selection = self
                        .state
                        .read(cx)
                        .workspace()
                        .tabs
                        .get(self.tab_index(cx).unwrap_or(usize::MAX))
                        .is_some_and(|t| t.selection.is_some());
                    el.child(render_context_menu(menu, p, has_selection, &self.state))
                },
            )
    }
}
