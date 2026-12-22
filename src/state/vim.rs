use super::vim_motion::*;
use super::*;

impl AppState {
    pub fn set_vim_last_macro_register(&mut self, register: char) {
        self.global_vim.vim_last_macro_register = Some(register);
    }

    pub fn set_vim_keybind(
        &mut self,
        action: crate::keybinds::KeybindAction,
        old: Option<&str>,
        sequence: String,
        path: &Path,
    ) {
        if let Some(old) = old {
            self.global_vim.vim_keybinds.remove(old);
        }
        self.global_vim.vim_keybinds.add(action, sequence);
        let _ = self.global_vim.vim_keybinds.save_to(path);
    }

    pub fn remove_vim_keybind(&mut self, sequence: &str, path: &Path) {
        self.global_vim.vim_keybinds.remove(sequence);
        let _ = self.global_vim.vim_keybinds.save_to(path);
    }

    pub fn replace_vim_settings(
        &mut self,
        keybinds: crate::vim_keybinds::VimKeybinds,
        enabled: bool,
    ) {
        self.global_vim.vim_keybinds = keybinds;
        self.global_vim.vim_enabled = enabled;
    }

    pub fn clear_vim_keybind_sequence(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_keybind_seq.clear();
        }
    }

    pub fn move_left(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = char_left(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_right(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = char_right(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_down(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = line_down(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_up(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = line_up(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_line_start(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = line_start(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_line_first_nonblank(&mut self) {
        // Whitespace-only lines land at the end, like vim `^`.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = first_nonblank(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_line_end(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = line_end(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_word_forward(&mut self) {
        // A word is a run of alphanumeric/`_` or of punctuation.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = word_forward(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_word_end(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = word_end(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_word_backward(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = word_backward(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_word_forward_big(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = word_forward_big(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_word_end_big(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = word_end_big(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_word_backward_big(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = word_backward_big(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_paragraph_forward(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = paragraph_forward(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_paragraph_backward(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = paragraph_backward(&tab.document.content(), tab.cursor);
        }
    }

    pub fn move_find_char_forward(&mut self, target: char) {
        self.apply_find('f', target, true);
    }

    pub fn move_find_char_backward(&mut self, target: char) {
        self.apply_find('F', target, true);
    }

    pub fn move_till_char_forward(&mut self, target: char) {
        self.apply_find('t', target, true);
    }

    pub fn move_till_char_backward(&mut self, target: char) {
        self.apply_find('T', target, true);
    }

    pub fn repeat_last_find(&mut self) {
        // Doesn't update `last_find`, matching vim.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        if let Some((kind, target)) = tab.last_find {
            self.apply_find(kind, target, false);
        }
    }

    pub fn repeat_last_find_reverse(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        if let Some((kind, target)) = tab.last_find {
            let reversed = match kind {
                'f' => 'F',
                'F' => 'f',
                't' => 'T',
                'T' => 't',
                other => other,
            };
            self.apply_find(reversed, target, false);
        }
    }

    pub(super) fn apply_find(&mut self, kind: char, target: char, remember: bool) {
        // `remember` is true for fresh finds; repeats also need the nudge.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            if let Some(new_pos) = resolve_find_with_nudge(
                &tab.document.content(),
                tab.cursor,
                kind,
                target,
                !remember,
            ) {
                tab.selection = None;
                tab.cursor = new_pos;
                if remember {
                    tab.last_find = Some((kind, target));
                }
            }
        }
    }

    pub fn move_doc_start(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = 0;
        }
    }

    pub fn move_doc_end(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = tab.document.content().len();
        }
    }

    pub fn move_to_line(&mut self, line: usize) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = line_offset(&tab.document.content(), line.saturating_sub(1));
        }
    }

    pub fn extend_left(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = char_left(&tab.document.content(), tab.cursor);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn extend_right(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = char_right(&tab.document.content(), tab.cursor);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn extend_up(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = line_up(&tab.document.content(), tab.cursor);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn extend_down(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = line_down(&tab.document.content(), tab.cursor);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn extend_word_forward(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = word_forward(&tab.document.content(), tab.cursor);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn extend_word_backward(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = word_backward(&tab.document.content(), tab.cursor);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn extend_line_start(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = line_start(&tab.document.content(), tab.cursor);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn extend_line_end(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = line_end(&tab.document.content(), tab.cursor);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn extend_doc_start(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            extend_selection(tab, 0);
        }
    }

    pub fn extend_doc_end(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = tab.document.content().len();
            extend_selection(tab, new_cursor);
        }
    }

    pub fn select_all(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = Some((0, tab.document.content().len()));
            tab.cursor = tab.document.content().len();
        }
    }

    /// Select similar: matches go to `similar_ranges` and `selection` is cleared.
    pub fn select_similar_formatting(&mut self) {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        // Use the selection start (`+ 1`, since a boundary resolves to the earlier run).
        let probe = match tab.selection {
            Some((a, f)) => a.min(f) + 1,
            None => tab.cursor,
        };
        let (para_idx, run_idx, _) = tab.document.resolve_position(probe);
        let Some(target) = tab
            .document
            .paragraphs()
            .get(para_idx)
            .and_then(|p| p.runs.get(run_idx))
        else {
            return;
        };
        tab.similar_ranges = ranges_matching_format(tab.document.paragraphs(), &target.clone());
        tab.selection = None;
    }

    /// Selection, else the whole document.
    pub(super) fn selection_or_whole_document(&self) -> Option<(usize, usize)> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        Some(match tab.selection {
            Some((a, f)) => (a.min(f), a.max(f)),
            None => (0, tab.document.content().len()),
        })
    }

    /// Marker-only: formatting heuristics could strip manual bold. Underline and size are left
    /// alone.
    pub fn remove_emphasis(&mut self) {
        let matches = |r: &Run| r.emphasis;

        let Some((start, end)) = self.selection_or_whole_document() else {
            return;
        };
        if start >= end {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let any = runs_in_range(tab.document.paragraphs(), start, end)
            .iter()
            .any(&matches);
        // No undo entry for a no-op — Ctrl+Z should undo what the user did.
        if !any {
            return;
        }

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let (start_para, start_run, start_char) = tab.document.resolve_position(start);
            let (end_para, end_run, end_char) = tab.document.resolve_position(end);
            // Same end-then-start split order as `apply_formatting`, so the
            // already-resolved start position isn't shifted by the end split.
            crate::document_ops::split_run_at_position(
                tab.document.paragraphs_mut_slice(),
                end_para,
                end_run,
                end_char,
            );
            crate::document_ops::split_run_at_position(
                tab.document.paragraphs_mut_slice(),
                start_para,
                start_run,
                start_char,
            );

            let mut cumulative = 0usize;
            for para in tab.document.paragraphs_mut_slice().iter_mut() {
                for run in para.runs.iter_mut() {
                    let run_start = cumulative;
                    let run_end = cumulative + run.text.len();
                    if run_start >= start && run_end <= end && matches(run) {
                        run.bold = false;
                        run.box_format = false;
                        run.emphasis = false;
                        run.emphasis_boxed = false;
                    }
                    cumulative = run_end;
                }
                cumulative += 1;
                crate::document_ops::merge_adjacent_same_format_runs(&mut para.runs);
            }
            tab.document.is_modified = true;
        }
    }

    /// Clears `underline` (not Hat's double underline) on unhighlighted runs.
    pub fn remove_non_highlighted_underlining(&mut self) {
        let Some((start, end)) = self.selection_or_whole_document() else {
            return;
        };
        if start >= end {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let any = runs_in_range(tab.document.paragraphs(), start, end)
            .iter()
            .any(|r| r.underline && !r.highlight);
        if !any {
            return;
        }

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let (start_para, start_run, start_char) = tab.document.resolve_position(start);
            let (end_para, end_run, end_char) = tab.document.resolve_position(end);
            // Same end-then-start split order as `apply_formatting`, so the
            // already-resolved start position isn't shifted by the end split.
            crate::document_ops::split_run_at_position(
                tab.document.paragraphs_mut_slice(),
                end_para,
                end_run,
                end_char,
            );
            crate::document_ops::split_run_at_position(
                tab.document.paragraphs_mut_slice(),
                start_para,
                start_run,
                start_char,
            );

            let mut cumulative = 0usize;
            for para in tab.document.paragraphs_mut_slice().iter_mut() {
                for run in para.runs.iter_mut() {
                    let run_start = cumulative;
                    let run_end = cumulative + run.text.len();
                    if run_start >= start && run_end <= end && run.underline && !run.highlight {
                        run.underline = false;
                    }
                    cumulative = run_end;
                }
                cumulative += 1;
                crate::document_ops::merge_adjacent_same_format_runs(&mut para.runs);
            }
            tab.document.is_modified = true;
        }
    }

    pub fn remove_blank_lines(&mut self) {
        let is_blank =
            |p: &Paragraph| p.table.is_none() && p.runs.iter().all(|r| r.text.trim().is_empty());
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        // Inclusive line range; `None` means all.
        let line_range = tab.selection.map(|(a, f)| {
            let (start, end) = (a.min(f), a.max(f));
            (
                tab.document.content()[..start].matches('\n').count(),
                tab.document.content()[..end].matches('\n').count(),
            )
        });
        let in_scope =
            |idx: usize| line_range.is_none_or(|(first, last)| idx >= first && idx <= last);
        let any = tab
            .document
            .paragraphs()
            .iter()
            .enumerate()
            .any(|(i, p)| in_scope(i) && is_blank(p));
        if !any {
            return;
        }

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let mut idx = 0usize;
            tab.document.retain_paragraphs(|p| {
                let drop = in_scope(idx) && is_blank(p);
                idx += 1;
                !drop
            });
            // Every rich-text-aware function assumes at least one paragraph
            // and one run always exist (`default_paragraphs`).
            if tab.document.paragraphs().is_empty() {
                tab.document.replace_paragraphs(default_paragraphs());
            }
            tab.cursor = clamp_to_char_boundary(
                &tab.document.content(),
                tab.cursor.min(tab.document.content().len()),
            );
            tab.selection = None;
            tab.document.is_modified = true;
        }
    }

    pub fn remove_pilcrows(&mut self) {
        let Some((start, end)) = self.selection_or_whole_document() else {
            return;
        };
        if start >= end {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        if !tab.document.content()[start..end].contains('¶') {
            return;
        }

        if self.refuse_table_in(start, end) {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };

        let stripped = tab.document.content()[start..end].replace('¶', "");
        // Delete and reinsert the runs to keep their formatting.
        let stripped_runs: Vec<Run> = runs_in_range(tab.document.paragraphs(), start, end)
            .into_iter()
            .map(|mut r| {
                r.text = r.text.replace('¶', "");
                r
            })
            .collect();

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            buffer_delete_range(&mut tab.document, start, end);
            buffer_insert_str_with_runs(&mut tab.document, start, &stripped, &stripped_runs);
            tab.cursor = start + stripped.len();
            tab.selection = None;
            tab.document.is_modified = true;
        }
    }

    /// Ranges are byte offsets that can't follow edits.
    pub fn clear_similar_selection(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.similar_ranges.clear();
        }
    }

    /// For jumps from outside the editor (Nav); it scrolls on next render.
    pub fn jump_to_line(&mut self, line: usize) {
        self.set_cursor_from_line_col(line, 0);
        // Navigation is an external click: return keyboard focus to the pane
        // whose tab was moved, not just the cursor/scroll position.
        self.workspace.pending_focus_editor = Some(self.workspace.focused_pane);
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.pending_scroll_to_cursor = true;
        }
    }

    /// Moves the cursor to the next/previous heading (`level` None = any),
    /// scrolling to it. Does nothing when there is none.
    pub fn jump_heading(&mut self, level: Option<u8>, forward: bool) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let from = tab.document.resolve_position(tab.cursor).0;
        if let Some(i) =
            crate::document_ops::next_heading(tab.document.paragraphs(), from, level, forward)
        {
            self.jump_to_line(i);
        }
    }

    /// Pushes an Info toast.
    pub fn info(&mut self, msg: impl Into<String>) {
        self.push_notification(crate::state::NotificationSeverity::Info, msg.into());
    }

    /// Nav multi-select Delete: removes every section in `headings` (overlaps
    /// merged first) as one undo step, keeping at least one paragraph.
    pub fn delete_sections(&mut self, headings: &[usize]) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let ranges =
            crate::document_ops::merged_section_ranges(tab.document.paragraphs(), headings);
        if ranges.is_empty() {
            return;
        }
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        tab.document.edit_structure(|p| {
            for r in ranges.iter().rev() {
                p.drain(r.clone());
            }
            if p.is_empty() {
                p.push(crate::document_ops::plain_blank_paragraph());
            }
        });
        tab.document.is_modified = true;
        tab.cursor = clamp_to_char_boundary(&tab.document.content(), tab.cursor);
        tab.selection = None;
        // The paragraph count changed, so fold indices are stale.
        tab.folded_headings.clear();
        tab.fold_version += 1;
    }

    /// `(plain text, rich metadata)` for the sections in `headings`, in document order.
    pub fn copy_sections(&self, headings: &[usize]) -> Option<(String, String)> {
        let paras = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)?
            .document
            .paragraphs();
        let ranges = crate::document_ops::merged_section_ranges(paras, headings);
        if ranges.is_empty() {
            return None;
        }
        let all: Vec<_> = ranges.into_iter().flat_map(|r| paras[r].to_vec()).collect();
        Some(super::editing::clipboard_text(&all))
    }

    /// Nav multi-select "Alphabetize N headings": one undo step, none when unchanged.
    pub fn alphabetize_sections_at(&mut self, headings: &[usize]) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let mut sorted = tab.document.paragraphs().to_vec();
        if !crate::document_ops::alphabetize_selected(&mut sorted, headings) {
            return;
        }
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        tab.document.edit_structure(|p| *p = sorted);
        tab.document.is_modified = true;
        tab.selection = None;
        tab.folded_headings.clear();
        tab.fold_version += 1;
    }

    /// Drop a heading's section on a page line: the nav's copy or move.
    pub fn drop_heading_on_line(&mut self, from_line: usize, to_line: usize, copy: bool) -> bool {
        if copy {
            self.copy_heading_section(from_line, to_line).is_some()
        } else {
            self.move_heading_section(from_line, to_line).is_some()
        }
    }

    /// Index of the heading at or above the cursor's paragraph (R5).
    pub fn cursor_heading(&self) -> Option<usize> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let para = tab.document.resolve_position(tab.cursor).0;
        crate::document_ops::heading_at_or_above(tab.document.paragraphs(), para)
    }

    /// Deletes the section under the cursor (heading and contents), one undo step.
    pub fn delete_heading(&mut self) {
        let Some(i) = self.cursor_heading() else {
            return self.info("No heading above the cursor");
        };
        self.select_heading_and_contents(i);
        self.delete_selection();
    }

    /// Moves the cursor's section to the end of the document, one undo step.
    pub fn move_section_to_bottom(&mut self) {
        let Some(i) = self.cursor_heading() else {
            return self.info("No heading above the cursor");
        };
        let Some((start, _)) = self.heading_contents_range(i) else {
            return;
        };
        if self.move_heading_section_to_end(i).is_some() {
            // Deliberate: Verbatim restores the selection start, not the moved heading.
            let tab = &mut self.workspace.tabs[self.workspace.active_tab];
            tab.cursor = clamp_to_char_boundary(&tab.document.content(), start);
            tab.selection = None;
        }
    }

    pub fn heading_contents_range(&self, line: usize) -> Option<(usize, usize)> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        // The same section rule the Nav drag moves by (`section_end`).
        let end = crate::document_ops::section_end(tab.document.paragraphs(), line)?;
        let end_line = (end < tab.document.paragraphs().len()).then_some(end);
        let start = byte_offset_for_line_col(&tab.document.content(), line, 0);
        let end = match end_line {
            // The next section's first byte — which sits just past the '\n'
            // that terminates ours, so that newline is included.
            Some(i) => byte_offset_for_line_col(&tab.document.content(), i, 0),
            None => tab.document.content().len(),
        };
        Some((start, end.max(start)))
    }

    /// Selects the section; the other Nav actions reuse selection operations.
    pub fn select_heading_and_contents(&mut self, line: usize) {
        let Some((start, end)) = self.heading_contents_range(line) else {
            return;
        };
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = Some((start, end));
            tab.cursor = end;
            tab.pending_scroll_to_cursor = true;
        }
    }

    pub fn copy_heading_section(
        &mut self,
        line: usize,
        before: usize,
    ) -> Option<std::ops::Range<usize>> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let before = before.min(tab.document.paragraphs().len());
        let mut probe = tab.document.paragraphs().to_vec();
        crate::document_ops::copy_section(&mut probe, line, before)?;
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        let range = tab
            .document
            .edit_structure(|p| crate::document_ops::copy_section(p, line, before));
        tab.document.is_modified = true;
        let r = range?;
        self.jump_to_line(r.start);
        Some(r)
    }

    /// One undo step; folds follow. Returns what moved so Nav can remap; `None` for a no-op.
    pub fn move_heading_section(
        &mut self,
        line: usize,
        before: usize,
    ) -> Option<crate::document_ops::SectionMove> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        if !crate::document_ops::can_move_section(tab.document.paragraphs(), line, before) {
            return None;
        }
        self.push_undo_snapshot();
        let tab = self.workspace.tabs.get_mut(self.workspace.active_tab)?;
        let moved = tab.document.edit_structure(|paragraphs| {
            crate::document_ops::move_section(paragraphs, line, before)
        })?;
        tab.document.is_modified = true;
        tab.folded_headings = tab
            .folded_headings
            .iter()
            .map(|&folded| moved.new_index(folded))
            .collect();
        tab.fold_version += 1;
        self.jump_to_line(moved.to);
        Some(moved)
    }

    pub fn move_heading_section_to_end(
        &mut self,
        line: usize,
    ) -> Option<crate::document_ops::SectionMove> {
        let end = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)?
            .document
            .paragraphs()
            .len();
        self.move_heading_section(line, end)
    }

    pub fn set_cursor_from_line_col(&mut self, line: usize, col: usize) {
        // Clamped, for clicks.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = None;
            tab.cursor = byte_offset_for_line_col(&tab.document.content(), line, col);
        }
    }

    pub fn extend_selection_to_line_col(&mut self, line: usize, col: usize) {
        // Extends from wherever mouse-down left the cursor.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let new_cursor = byte_offset_for_line_col(&tab.document.content(), line, col);
            extend_selection(tab, new_cursor);
        }
    }

    pub fn select_word_at(&mut self, byte_pos: usize) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (start, end) = text_object_word(&tab.document.content(), byte_pos, true);
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = Some((start, end));
            tab.cursor = end;
        }
    }

    pub fn select_line_at(&mut self, byte_pos: usize) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        if let Some((start, end)) = text_object_paragraph(&tab.document.content(), byte_pos, true) {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.selection = Some((start, end));
                tab.cursor = end;
            }
        }
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return (0, 0);
        };
        let start = line_start(&tab.document.content(), tab.cursor);
        let col = tab.document.content()[start..tab.cursor].chars().count();
        let line_idx = tab.document.content()[..start].matches('\n').count();
        (line_idx, col)
    }

    /// The other pane's tab, so not via the `active_*` helpers.
    pub fn pane_content(&self, pane: Pane) -> String {
        self.pane_tab_index(pane)
            .and_then(|i| self.workspace.tabs.get(i))
            .map(|t| t.document.content().to_owned())
            .unwrap_or_default()
    }

    /// `cursor_line_col` for a specific pane — see `pane_content`.
    pub fn pane_cursor_line_col(&self, pane: Pane) -> (usize, usize) {
        let Some(tab) = self
            .pane_tab_index(pane)
            .and_then(|i| self.workspace.tabs.get(i))
        else {
            return (0, 0);
        };
        let start = line_start(&tab.document.content(), tab.cursor);
        let col = tab.document.content()[start..tab.cursor].chars().count();
        let line_idx = tab.document.content()[..start].matches('\n').count();
        (line_idx, col)
    }

    pub fn active_content(&self) -> String {
        self.workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.document.content().to_owned())
            .unwrap_or_default()
    }

    /// Applies a completed background scan only if the explorer has not been
    /// pointed at another directory while it was running.
    pub fn vim_enter_insert_before_cursor(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_mode = VimMode::Insert;
            tab.selection = None;
            tab.vim_command_buf.clear();
            tab.vim_pending_operator = None;
            tab.vim_pending_text_object_prefix = None;
        }
        self.global_vim.vim_insertion_recording = Some(String::new());
    }

    pub fn vim_enter_insert_line_start(&mut self) {
        self.move_line_first_nonblank();
        self.vim_enter_insert_before_cursor();
    }

    pub fn vim_enter_insert_after_cursor(&mut self) {
        self.move_right();
        self.vim_enter_insert_before_cursor();
    }

    pub fn vim_enter_insert_line_end(&mut self) {
        self.move_line_end();
        self.vim_enter_insert_before_cursor();
    }

    pub fn vim_open_line_below(&mut self) {
        self.move_line_end();
        self.insert_char('\n');
        self.vim_enter_insert_before_cursor();
    }

    pub fn vim_open_line_above(&mut self) {
        // `insert_char` leaves the cursor on the pushed-down line, so step back.
        self.move_line_start();
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let new_line_start = tab.cursor;
        self.insert_char('\n');
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.cursor = new_line_start;
        }
        self.vim_enter_insert_before_cursor();
    }

    pub fn vim_enter_visual(&mut self) {
        // `tab.cursor` must sit at the selection's far edge, where motions read from.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_mode = VimMode::Visual;
            let end = char_right(&tab.document.content(), tab.cursor);
            tab.selection = Some((tab.cursor, end));
            tab.cursor = end;
            tab.vim_command_buf.clear(); // see vim_enter_insert_before_cursor
            tab.vim_pending_operator = None;
            tab.vim_pending_text_object_prefix = None;
        }
    }

    pub fn vim_enter_visual_line(&mut self) {
        // `tab.cursor` stays on the line's last character, not past its `
        // `.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_mode = VimMode::VisualLine;
            let start = line_start(&tab.document.content(), tab.cursor);
            let end = line_end(&tab.document.content(), tab.cursor);
            let end_with_newline = if end < tab.document.content().len() {
                end + 1
            } else {
                end
            };
            tab.selection = Some((start, end_with_newline));
            tab.cursor = end;
            tab.vim_command_buf.clear(); // see vim_enter_insert_before_cursor
            tab.vim_pending_operator = None;
            tab.vim_pending_text_object_prefix = None;
        }
    }

    pub fn vim_enter_replace(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_mode = VimMode::Replace;
            tab.vim_replaced.clear();
            tab.vim_command_buf.clear();
        }
    }

    pub fn vim_enter_search(&mut self, forward: bool) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_mode = VimMode::Search;
            tab.vim_command_buf.clear();
            tab.vim_command_line.clear();
            tab.vim_search_direction = forward;
        }
    }

    pub fn vim_enter_command(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_mode = VimMode::Command;
            tab.vim_command_buf.clear(); // see vim_enter_insert_before_cursor
            tab.vim_command_line.clear();
            tab.vim_command_error = None;
            tab.vim_pending_operator = None;
            tab.vim_pending_text_object_prefix = None;
        }
    }

    pub fn vim_exit_to_normal(&mut self) {
        // Leaving Insert steps back one character, as vim does.
        let was_insert = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.vim_mode == VimMode::Insert)
            .unwrap_or(false);
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_mode = VimMode::Normal;
            tab.selection = None;
            tab.vim_command_buf.clear();
            tab.vim_pending_operator = None;
            tab.vim_pending_text_object_prefix = None;
            // In vim, exiting Insert mode moves cursor back one char to land
            // ON the last character, not after it
            if was_insert && tab.cursor > 0 {
                tab.cursor = char_left(&tab.document.content(), tab.cursor);
            }
        }
        if was_insert {
            if let Some(text) = self.global_vim.vim_insertion_recording.take() {
                self.global_vim.last_change =
                    match self.global_vim.vim_pending_change_before_insert.take() {
                        Some((operator, keys)) => {
                            Some(VimChange::OperatorInsert(operator, keys, text))
                        }
                        None => Some(VimChange::Insertion(text)),
                    };
            }
        }
    }

    // ── Normal-mode count/pending-trigger buffer ─────────────────────

    pub(super) fn push_vim_command_buf_char(&mut self, c: char) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_command_buf.push(c);
        }
    }

    pub(super) fn clear_vim_command_buf(&mut self) {
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_command_buf.clear();
        }
    }

    // ── macro recording/replay: q<register> / @<register> (user-requested, not in the written spec) ────────────

    pub fn vim_is_recording_macro(&self) -> bool {
        self.global_vim.vim_macro_recording.is_some()
    }

    pub fn vim_recording_register(&self) -> Option<char> {
        self.global_vim
            .vim_macro_recording
            .as_ref()
            .map(|(register, _)| *register)
    }

    pub fn vim_macro_record_pending(&self) -> bool {
        self.global_vim.vim_macro_record_pending
    }

    pub fn vim_selected_register(&self) -> Option<char> {
        // Peek, so the view can read the OS clipboard before a `"+p`.
        self.workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| t.vim_selected_register)
    }

    pub fn set_register(&mut self, register: char, text: String, metadata: Option<String>) {
        // Stages the OS clipboard into register `+` before a paste.
        self.global_vim.registers.insert(register, text);
        match metadata {
            Some(meta) => {
                self.global_vim.register_formats.insert(register, meta);
            }
            None => {
                self.global_vim.register_formats.remove(&register);
            }
        }
    }

    /// Effects queued by a command run outside the vim key path (palette, menus).
    pub fn take_pending_effects(&mut self) -> Vec<crate::app::command::AppEffect> {
        std::mem::take(&mut self.global_vim.pending_effects)
    }

    pub fn take_pending_clipboard_sync(&mut self) -> Option<(String, String)> {
        // Text the view should copy to the OS clipboard.
        self.global_vim.pending_clipboard_sync.take()
    }

    /// Keybind action the view should dispatch.
    pub fn take_pending_vim_action(&mut self) -> Option<crate::keybinds::KeybindAction> {
        self.global_vim.pending_vim_action.take()
    }

    pub(super) fn start_macro_recording(&mut self, register: char) {
        // `q<reg>` always overwrites.
        self.global_vim.vim_macro_recording = Some((register, Vec::new()));
    }

    pub fn record_macro_key(&mut self, key: &str, shift: bool, key_char: Option<&str>) {
        if let Some((_, keys)) = self.global_vim.vim_macro_recording.as_mut() {
            keys.push(RecordedVimKey {
                key: key.to_string(),
                shift,
                key_char: key_char.map(str::to_string),
            });
        }
    }

    pub(super) fn stop_macro_recording(&mut self) {
        if let Some((register, keys)) = self.global_vim.vim_macro_recording.take() {
            self.global_vim.vim_macros.insert(register, keys);
        }
    }

    pub fn vim_is_recording_change(&self) -> bool {
        // Checked before dispatch so the completing key is recorded for `.`.
        self.global_vim.vim_change_recording.is_some()
    }

    pub fn record_change_key(&mut self, key: &str, shift: bool, key_char: Option<&str>) {
        if let Some(keys) = self.global_vim.vim_change_recording.as_mut() {
            keys.push(RecordedVimKey {
                key: key.to_string(),
                shift,
                key_char: key_char.map(str::to_string),
            });
        }
    }

    pub fn macro_keys(&self, register: char) -> Option<Vec<RecordedVimKey>> {
        self.global_vim.vim_macros.get(&register).cloned()
    }

    pub fn take_vim_count(&mut self) -> Option<usize> {
        // Takes the count, leaving any pending trigger (used by j/k).
        let tab = self.workspace.tabs.get_mut(self.workspace.active_tab)?;
        let (count, _trigger) = split_vim_command_buf(&tab.vim_command_buf);
        let digit_len = tab
            .vim_command_buf
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .count();
        tab.vim_command_buf.drain(..digit_len);
        count
    }

    pub fn vim_pending_trigger(&self) -> Option<char> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        split_vim_command_buf(&tab.vim_command_buf).1
    }

    pub fn vim_pending_operator(&self) -> Option<char> {
        self.workspace
            .tabs
            .get(self.workspace.active_tab)?
            .vim_pending_operator
    }
}

pub(super) fn extend_selection(tab: &mut Tab, new_cursor: usize) {
    // Anchor is the existing selection's, else the cursor; kept even when zero-width.
    let anchor = tab.selection.map(|(a, _)| a).unwrap_or(tab.cursor);
    tab.selection = Some((anchor, new_cursor));
    tab.cursor = new_cursor;
}
