use super::*;
use crate::blocks::{BlockFile, Outline, Target};

impl AppState {
    /// Display-only: outlines runs and names their formatting on hover.
    pub fn toggle_show_formatting(&mut self) {
        self.ui.show_formatting = !self.ui.show_formatting;
    }

    pub(crate) fn set_sidebar_width(&mut self, width: f32) {
        self.sidebar_width = clamp_sidebar_width(width);
    }

    pub(crate) fn set_sidebar_mode(&mut self, mode: SidebarMode) {
        self.sidebar_mode = mode;
    }

    pub fn notifications(&self) -> &[Notification] {
        &self.ui.notifications
    }

    pub fn find_bar_mut(&mut self) -> Option<&mut FindBar> {
        self.ui.find_bar.as_mut()
    }

    pub fn command_palette_mut(&mut self) -> Option<&mut CommandPaletteState> {
        self.ui.command_palette.as_mut()
    }

    pub fn file_context_menu_mut(&mut self) -> Option<&mut FileContextMenu> {
        self.ui.file_context_menu.as_mut()
    }

    pub fn take_file_context_menu(&mut self) -> Option<FileContextMenu> {
        self.ui.file_context_menu.take()
    }

    pub fn timer_mut(&mut self) -> &mut crate::timer::TimerState {
        &mut self.ui.timer
    }

    pub fn prep_timer_mut(&mut self) -> &mut crate::timer::PrepTimerState {
        &mut self.ui.prep_timer
    }

    pub fn toggle_timer(&mut self) {
        if self.preferences.timer_panel_enabled {
            self.sidebar_mode = if self.sidebar_mode == SidebarMode::Timer {
                SidebarMode::Files
            } else {
                SidebarMode::Timer
            };
            self.ui.sidebar_visible = true;
        } else {
            self.ui.timer.visible = !self.ui.timer.visible;
        }
    }

    pub fn switch_sidebar_mode(&mut self, mode: SidebarMode) {
        self.sidebar_mode = mode;
        self.ui.sidebar_visible = true;
    }

    pub fn push_pending_keybind(&mut self, action: crate::keybinds::KeybindAction) {
        self.ui.pending_keybinds.push(action);
    }

    pub fn take_pending_keybinds(&mut self) -> Vec<crate::keybinds::KeybindAction> {
        std::mem::take(&mut self.ui.pending_keybinds)
    }

    pub fn close_settings(&mut self) {
        self.ui.settings_visible = false;
    }

    pub fn toggle_settings(&mut self) {
        self.ui.settings_visible = !self.ui.settings_visible;
    }

    pub fn close_word_count(&mut self) {
        self.ui.word_count_visible = false;
    }

    pub fn toggle_word_count(&mut self) {
        self.ui.word_count_visible = !self.ui.word_count_visible;
    }

    pub fn show_sidebar(&mut self) {
        self.ui.sidebar_visible = true;
    }

    pub fn close_editor_context_menu(&mut self) {
        self.ui.editor_context_menu = None;
    }

    pub fn open_editor_context_menu(&mut self, menu: EditorContextMenu) {
        if !self.ui.read_mode {
            self.ui.editor_context_menu = Some(menu);
        }
    }

    pub fn open_find_bar(&mut self) {
        // Mutually exclusive with the palette.
        self.ui.command_palette = None;
        let selected = self.copy_selection().filter(|s| !s.contains('\n'));
        let bar = self.ui.find_bar.get_or_insert_with(FindBar::default);
        if let Some(text) = selected {
            bar.query = text;
        }
        bar.focus = FindField::Query;
        // `FindBar` is reused, so clear a stale `list_mode`.
        bar.list_mode = false;
        self.refresh_find_matches();
    }

    /// Opens even with an empty list; the panel says where to edit it.
    pub fn open_search_from_list(&mut self) {
        self.ui.command_palette = None;
        let bar = self.ui.find_bar.get_or_insert_with(FindBar::default);
        bar.list_mode = true;
        bar.focus = FindField::Query;
        self.refresh_find_matches();
    }

    pub fn close_find_bar(&mut self) {
        self.ui.find_bar = None;
        self.workspace.pending_focus_editor = Some(self.workspace.focused_pane);
    }

    /// One word per line; persisted.
    pub fn set_search_word_list(&mut self, text: &str) {
        self.search_word_list = parse_word_list(text);
        save_word_list(&search_word_list_path(), &self.search_word_list);
        self.refresh_find_matches();
    }

    /// Replaces the autocorrect list from the settings box's raw text and
    /// persists the raw text (so half-typed lines survive until finished).
    pub fn set_autocorrect_list(&mut self, text: &str) {
        self.autocorrect_entries = crate::autocorrect::parse_autocorrect(text);
        if let Err(e) = std::fs::write(autocorrect_list_path(), text) {
            log_line(&format!("[settings] failed to save autocorrect list: {e}"));
        }
    }

    /// The raw autocorrect text the settings box edits.
    pub fn autocorrect_list_text(&self) -> String {
        std::fs::read_to_string(autocorrect_list_path()).unwrap_or_default()
    }

    pub(crate) fn autocorrect_entries(&self) -> &[(String, String)] {
        &self.autocorrect_entries
    }

    // ── Feature toggles: flip and persist here so every caller saves ──

    pub fn open_command_palette(&mut self) {
        self.ui.find_bar = None;
        self.ui.command_palette = Some(CommandPaletteState::default());
    }

    /// Opens Insert Block. The view then finds the files (`blocks_found`) and reads them
    /// (`block_file_read`) in the background.
    pub fn open_blocks(&mut self) {
        self.open_command_palette();
        self.workspace.pending_focus_editor = None;
        if let Some(p) = &mut self.ui.command_palette {
            p.blocks = Some(None);
        }
    }

    /// Fills in the outlines that need no reading, and returns the files that do.
    pub(crate) fn blocks_found(&mut self, mut files: Vec<BlockFile>) -> Vec<PathBuf> {
        let levels = self.preferences.insert_block_levels;
        let mut unread: Vec<PathBuf> = Vec::new();
        for f in files.iter_mut().filter(|f| f.outline == Outline::Reading) {
            let mut tabs = self.workspace.tabs.iter();
            let headings = match tabs.find(|t| t.file_path.as_ref() == Some(&f.path)) {
                // An open tab wins: it has the unsaved edits.
                Some(t) => Some(block_headings(t.document.paragraphs(), levels)),
                None => {
                    let cached = self.outline_cache.get(&f.path, f.stamp);
                    cached.map(|p| block_headings(&p, levels))
                }
            };
            match headings {
                Some(h) => f.outline = Outline::Ready(Arc::new(h)),
                None if !unread.contains(&f.path) => unread.push(f.path.clone()),
                None => {}
            }
        }
        if let Some(p) = &mut self.ui.command_palette {
            if let Some(blocks) = &mut p.blocks {
                let rows = crate::blocks::rows(&files, &p.query).len();
                p.selected = p.selected.min(rows.saturating_sub(1));
                *blocks = Some(files);
            }
        }
        unread
    }

    /// Starts renaming a row of Insert Block. The name starts empty: replacing a long file name is
    /// what this is for.
    pub(crate) fn begin_block_rename(&mut self, target: Target) {
        if let Some(p) = &mut self.ui.command_palette {
            p.renaming = Some((target, String::new()));
        }
    }

    /// Enter while renaming. True when it worked and the list has to be read again; otherwise the
    /// name stays up to be fixed.
    pub(crate) fn finish_block_rename(&mut self) -> bool {
        let palette = self.ui.command_palette.as_ref();
        let Some((target, name)) = palette.and_then(|p| p.renaming.clone()) else {
            return false;
        };
        // Nothing typed means keep the name.
        if !name.trim().is_empty() {
            if let Err(e) = self.rename_block(&target, &name) {
                self.info(e);
                return false;
            }
        }
        if let Some(p) = &mut self.ui.command_palette {
            p.renaming = None;
            p.selected = 0;
            // The old name may be part of the query.
            let group = match (&target, name.split_once('/')) {
                (Target::Group(_), _) => "",
                (Target::File { .. }, Some((g, _))) => g.trim(),
                (Target::File { group, .. }, None) => group.as_deref().unwrap_or_default(),
            };
            p.query = match group {
                "" => String::new(),
                g => format!("{g}/"),
            };
        }
        true
    }

    /// Keeps the highlight on the row it was on; results may arrive while the user is choosing.
    pub(crate) fn block_file_read(
        &mut self,
        path: &Path,
        stamp: Option<crate::file_safety::DiskStamp>,
        parsed: Result<Vec<Paragraph>, String>,
    ) {
        let levels = self.preferences.insert_block_levels;
        let read = self
            .outline_cache
            .get_or_parse_with(path, stamp, |_| parsed)
            .map(|p| Arc::new(block_headings(&p, levels)));
        let Some(palette) = &mut self.ui.command_palette else {
            return;
        };
        let Some(Some(files)) = &mut palette.blocks else {
            return;
        };
        let chosen = (palette.selected > 0)
            .then(|| crate::blocks::rows(files, &palette.query))
            .and_then(|rows| rows.into_iter().nth(palette.selected));
        for f in files.iter_mut().filter(|f| f.path == path) {
            f.outline = match &read {
                Ok(headings) => Outline::Ready(headings.clone()),
                Err(_) => Outline::Problem("couldn't be read"),
            };
        }
        if let Some(chosen) = chosen {
            let rows = crate::blocks::rows(files, &palette.query);
            let same = |r: &crate::blocks::Row| r.pick == chosen.pick && r.label == chosen.label;
            palette.selected = rows.iter().position(same).unwrap_or(0);
        }
    }

    pub(crate) fn blocks_mut(&mut self) -> Option<&mut Option<Vec<BlockFile>>> {
        self.ui.command_palette.as_mut()?.blocks.as_mut()
    }

    /// Changes the palette's query, which moves the highlight back to the best match. True when
    /// this typed the `v ` that enters Insert Block.
    pub(crate) fn edit_palette_query(&mut self, typed: Option<char>) -> bool {
        let Some(p) = &mut self.ui.command_palette else {
            return false;
        };
        p.selected = 0;
        let Some(blocks) = &p.blocks else {
            match typed {
                Some(ch) => p.query.push(ch),
                None => _ = p.query.pop(),
            }
            if p.dive.is_none() && p.query == "v " {
                self.open_blocks();
                return true;
            }
            return false;
        };
        let files = blocks.as_deref().unwrap_or_default();
        p.query = match typed {
            Some('/') => crate::blocks::accept_slash(files, &p.query)
                .unwrap_or_else(|| format!("{}/", p.query)),
            Some(ch) => format!("{}{ch}", p.query),
            None => crate::blocks::step_back(files, &p.query),
        };
        false
    }

    /// Enters a file's outline; the palette reads "Reading…" until `finish_dive`.
    pub fn begin_dive(&mut self, path: PathBuf, saved_query: String) {
        if let Some(p) = &mut self.ui.command_palette {
            p.query.clear();
            p.selected = 0;
            p.dive = Some(DiveState {
                path,
                headings: None,
                saved_query,
            });
        }
    }

    pub fn finish_dive(&mut self, headings: Vec<(usize, u8, String)>) {
        if let Some(d) = self
            .ui
            .command_palette
            .as_mut()
            .and_then(|p| p.dive.as_mut())
        {
            d.headings = Some(headings);
        }
    }

    /// Leaves the outline and restores the query it was entered from.
    pub fn end_dive(&mut self) {
        if let Some(p) = &mut self.ui.command_palette {
            if let Some(d) = p.dive.take() {
                p.query = d.saved_query;
                p.selected = 0;
            }
        }
    }

    pub fn close_command_palette(&mut self) {
        self.ui.command_palette = None;
        self.workspace.pending_focus_editor = Some(self.workspace.focused_pane);
    }

    pub fn search_word_list_text(&self) -> String {
        self.search_word_list.join("\n")
    }

    pub fn refresh_find_matches(&mut self) {
        let Some(bar) = self.ui.find_bar.as_ref() else {
            return;
        };
        let query = bar.query.clone();
        let list_mode = bar.list_mode;
        // Cloned up front so the `self.workspace.tabs` borrow below doesn't overlap the
        // word list's own `&self` borrow.
        let words = self.search_word_list.clone();
        let whole_words = self.preferences.search_list_whole_words;

        let (count, current) = match self.workspace.tabs.get(self.workspace.active_tab) {
            // Match ends come from the matcher: list matches differ in length.
            Some(tab) if list_mode && !words.is_empty() => {
                let matches = list_matches(&tab.document.content(), &words, whole_words);
                let cursor = tab.cursor;
                // 1-based, like the single-needle branch; 0 means "the cursor
                // isn't sitting on a match".
                let current = matches
                    .iter()
                    .position(|&(start, end)| start < cursor && cursor <= end)
                    .map_or(0, |i| i + 1);
                (matches.len(), current)
            }
            Some(tab) if !list_mode && !query.is_empty() => {
                let cursor = tab.cursor;
                let mut count = 0;
                let mut current = 0;
                let mut at = 0;
                while let Some(pos) = find_from(&tab.document.content(), &query, at) {
                    count += 1;
                    // The match the cursor currently sits on or just past —
                    // `find_next` leaves the caret at the match's end.
                    if pos < cursor && cursor <= pos + query.len() {
                        current = count;
                    }
                    at = pos + query.len().max(1);
                }
                (count, current)
            }
            _ => (0, 0),
        };
        if let Some(bar) = self.ui.find_bar.as_mut() {
            bar.match_count = count;
            bar.current_match = current;
        }
    }

    /// Wraps around like vim `/`.
    pub fn find_next(&mut self, forward: bool) -> bool {
        let Some(bar) = self.ui.find_bar.as_ref() else {
            return false;
        };
        let (query, list_mode) = (bar.query.clone(), bar.list_mode);
        let words = self.search_word_list.clone();
        let whole_words = self.preferences.search_list_whole_words;
        if list_mode {
            if words.is_empty() {
                return false;
            }
        } else if query.is_empty() {
            return false;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return false;
        };

        // Search from the current selection's far edge so repeated Next walks
        // forward instead of re-finding the match already highlighted.
        let from = match tab.selection {
            Some((a, f)) if forward => a.max(f),
            Some((a, f)) => a.min(f),
            None => tab.cursor,
        };
        let found = match (list_mode, forward) {
            (true, true) => find_list_from(&tab.document.content(), &words, whole_words, from)
                .or_else(|| find_list_from(&tab.document.content(), &words, whole_words, 0)),
            (true, false) => rfind_list_before(&tab.document.content(), &words, whole_words, from)
                .or_else(|| {
                    rfind_list_before(
                        &tab.document.content(),
                        &words,
                        whole_words,
                        tab.document.content().len(),
                    )
                }),
            (false, true) => find_from(&tab.document.content(), &query, from)
                .or_else(|| find_from(&tab.document.content(), &query, 0))
                .map(|pos| (pos, pos + query.len())),
            (false, false) => rfind_before(&tab.document.content(), &query, from)
                .or_else(|| {
                    rfind_before(
                        &tab.document.content(),
                        &query,
                        tab.document.content().len(),
                    )
                })
                .map(|pos| (pos, pos + query.len())),
        };

        let Some((start, end)) = found else {
            return false;
        };
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.selection = Some((start, end));
            tab.cursor = end;
            tab.pending_scroll_to_cursor = true;
        }
        self.refresh_find_matches();
        true
    }

    /// No-op unless the selection is a match.
    pub fn replace_current(&mut self) {
        let Some(bar) = self.ui.find_bar.as_ref() else {
            return;
        };
        let (query, replacement) = (bar.query.clone(), bar.replacement.clone());
        if query.is_empty() {
            return;
        }

        let selection_is_match = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| t.selection.map(|(a, f)| (t, a.min(f), a.max(f))))
            .is_some_and(|(tab, start, end)| {
                end <= tab.document.content().len()
                    && end - start == query.len()
                    && tab.document.content()[start..end].eq_ignore_ascii_case(&query)
            });

        if selection_is_match {
            self.replace_selected_match(&replacement);
        }
        self.find_next(true);
        self.refresh_find_matches();
    }

    /// `insert_str` ignores empty text, so replacing with nothing is a delete.
    fn replace_selected_match(&mut self, replacement: &str) {
        if replacement.is_empty() {
            self.delete_selection();
        } else {
            self.insert_str(replacement);
        }
    }

    /// Resume past each replacement so "a" -> "aa" terminates.
    pub fn replace_all(&mut self) -> usize {
        let Some(bar) = self.ui.find_bar.as_ref() else {
            return 0;
        };
        let (query, replacement) = (bar.query.clone(), bar.replacement.clone());
        if query.is_empty() {
            return 0;
        }

        let mut replaced = 0;
        let mut at = 0;
        while let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            let Some(pos) = find_from(&tab.document.content(), &query, at) else {
                break;
            };
            if tab.document.has_table_in(pos, pos) {
                at = pos + query.len(); // read-only
                continue;
            }
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.selection = Some((pos, pos + query.len()));
                tab.cursor = pos + query.len();
            }
            self.replace_selected_match(&replacement);
            replaced += 1;
            at = pos + replacement.len();
        }
        self.refresh_find_matches();
        replaced
    }

    /// Use this, not `theme::palette()`, which can't see the custom theme.
    pub fn theme_palettes(&self) -> (crate::theme::Palette, crate::theme::Palette) {
        if self.preferences.theme == crate::theme::ThemeKind::Custom {
            if let Some(pair) = self.custom_theme {
                return pair;
            }
        }
        (
            crate::theme::palette(self.preferences.theme, crate::theme::ThemeMode::Dark),
            crate::theme::palette(self.preferences.theme, crate::theme::ThemeMode::Light),
        )
    }

    pub fn current_palette(&self) -> crate::theme::Palette {
        if self.preferences.theme == crate::theme::ThemeKind::Custom {
            if let Some((dark, light)) = self.custom_theme {
                return match self.preferences.theme_mode {
                    crate::theme::ThemeMode::Dark => dark,
                    crate::theme::ThemeMode::Light => light,
                };
            }
        }
        crate::theme::palette(self.preferences.theme, self.preferences.theme_mode)
    }

    /// Adopts and persists a valid custom theme; `false` leaves the current one.
    pub fn import_custom_theme(&mut self, content: &str) -> bool {
        let Some(parsed) = crate::theme::parse_custom_theme_toml(content) else {
            return false;
        };
        self.custom_theme = Some(parsed);
        self.preferences.theme = crate::theme::ThemeKind::Custom;
        let _ = std::fs::write(custom_theme_path(), content);
        let _ = crate::theme::save_theme(&settings_conf_path(), self.preferences.theme);
        true
    }

    pub fn toggle_sidebar_mode(&mut self) {
        self.sidebar_mode = if self.sidebar_mode == SidebarMode::Nav {
            SidebarMode::Files
        } else {
            SidebarMode::Nav
        };
        self.ui.sidebar_visible = true;
    }

    pub fn toggle_invisibility_mode(&mut self) {
        // Shows only highlighted text, tags and citations.
        self.ui.invisibility_mode = !self.ui.invisibility_mode;
    }

    pub fn toggle_print_layout(&mut self) {
        self.ui.print_layout = !self.ui.print_layout;
    }

    fn max_read_page(&self) -> usize {
        self.ui.read_page_count.saturating_sub(2)
    }

    /// Moves the spread one page, stopping with the final page on the right.
    pub fn read_mode_page(&mut self, forward: bool) -> bool {
        let current = self.ui.read_page.unwrap_or(0);
        let next = if forward {
            current.saturating_add(1).min(self.max_read_page())
        } else {
            current.saturating_sub(1)
        };
        self.ui.read_page = Some(next);
        if next != current {
            if let Some(&top) = self.ui.read_page_starts.get(next) {
                self.ui.read_top = top;
            }
        }
        next != current
    }

    /// Page turns leave the cursor behind: move it to the top of the left
    /// page unless it is already on the visible spread.
    pub(crate) fn cursor_to_read_page(&mut self) {
        let page = self.ui.read_page.unwrap_or(0);
        let starts = &self.ui.read_page_starts;
        let Some(&top) = starts.get(page) else {
            return;
        };
        let end = starts.get(page + 2).copied().unwrap_or(usize::MAX);
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        if !(top..end).contains(&tab.cursor) {
            tab.cursor = top.min(tab.document.content().len());
            tab.selection = None;
        }
    }

    /// Another tab is showing: its page comes from its own scroll position.
    pub(crate) fn forget_read_page(&mut self) {
        self.ui.read_page = None;
    }

    /// Takes the byte each page now starts at and returns the left page: the one holding the
    /// reader's place, or `scroll_top` if they have no place yet.
    pub(crate) fn sync_read_page(&mut self, scroll_top: usize, starts: Vec<usize>) -> usize {
        if self.ui.read_page.is_none() {
            self.ui.read_top = scroll_top;
        }
        let page = starts.partition_point(|&start| start <= self.ui.read_top);
        self.ui.read_page_count = starts.len().max(1);
        self.ui.read_page_starts = starts;
        let page = page.saturating_sub(1).min(self.max_read_page());
        self.ui.read_page = Some(page);
        page
    }
}

/// The headings Insert Block lists: only the levels turned on in Settings.
fn block_headings(p: &[Paragraph], levels: [bool; 4]) -> Vec<(usize, u8, String)> {
    let mut headings = crate::outline_cache::headings(p);
    headings.retain(|(_, level, _)| levels[usize::from(*level) - 1]);
    headings
}
