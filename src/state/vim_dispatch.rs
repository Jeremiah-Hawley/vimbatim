use super::vim::*;
use super::vim_motion::*;
use super::*;

impl AppState {
    pub fn handle_vim_key(&mut self, key: &str, shift: bool, key_char: Option<&str>) -> bool {
        // Returns false when the caller should handle the key itself.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return false;
        };
        match tab.vim_mode {
            VimMode::Normal => self.handle_vim_normal_key(key, shift, key_char),
            VimMode::Visual | VimMode::VisualLine => {
                self.handle_vim_visual_key(key, shift, key_char)
            }
            VimMode::Command => {
                self.handle_vim_command_key(key, shift, key_char);
                true
            }
            VimMode::Replace => {
                self.handle_vim_replace_key(key, shift, key_char);
                true
            }
            VimMode::Search => {
                self.handle_vim_search_key(key, shift, key_char);
                true
            }
            VimMode::Insert => false,
        }
    }

    pub(super) fn handle_vim_normal_key(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) -> bool {
        // Order matters: any pending state claims the key first (`fq`, `f:`, `dq`), then motions,
        // then `:` and mode switches. Unmapped keys are swallowed.
        // A vim-keybind sequence in progress claims the key; it only starts when nothing else is
        // pending.
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .is_some_and(|t| !t.vim_keybind_seq.is_empty())
        {
            return self.continue_vim_keybind_sequence(key, shift, key_char);
        }

        if let Some(operator) = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| t.vim_pending_operator)
        {
            return self.complete_vim_operator(operator, key, shift, key_char);
        }

        // `r<char>` claims the next key.
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.vim_pending_replace)
            .unwrap_or(false)
        {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_pending_replace = false;
            }
            if key != "escape" {
                if let Some(c) = vim_find_target_char(key, shift, key_char) {
                    self.vim_replace_char(c);
                }
            }
            return true;
        }

        // `gu`/`gU`: must precede the motion handler, which would abandon the pending `g`.
        let pending_trigger = self.vim_pending_trigger();
        // Read before the motion handler clears it: `3dd` is `d3d`.
        let count = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| split_vim_command_buf(&t.vim_command_buf).0);
        if self.is_pending_g_case_trigger(pending_trigger, key) {
            self.start_vim_operator(if shift { 'U' } else { 'u' }, count);
            return true;
        }

        if pending_trigger.is_none() {
            if self.try_handle_vim_register_prefix(key, shift, key_char) {
                return true;
            }
            if self.global_vim.vim_macro_record_pending {
                self.global_vim.vim_macro_record_pending = false;
                if let Some(register) = vim_find_target_char(key, shift, key_char) {
                    self.start_macro_recording(register);
                }
                return true;
            }
            if key == "q" && !shift {
                if self.vim_is_recording_macro() {
                    self.stop_macro_recording();
                } else {
                    self.global_vim.vim_macro_record_pending = true;
                }
                return true;
            }
        }

        // Tab commands must run before the motion dispatcher consumes pending g.
        // gt and 1gt through 9gt
        let pending_trigger = self.vim_pending_trigger();
        if pending_trigger == Some('g') && key == "t" && !shift {
            let buffer = self
                .workspace
                .tabs
                .get(self.workspace.active_tab)
                .map(|t| t.vim_command_buf.clone())
                .unwrap_or_default();
            let count = split_vim_command_buf(&buffer).0;

            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_command_buf.clear();
            }

            if let Some(c) = count {
                // 1-based index
                let target_index = c.saturating_sub(1);
                // Leave alone if out of bounds, matching native vim
                if target_index < self.workspace.tabs.len() {
                    self.set_active_tab(target_index);
                }
            } else {
                // Next tab, wrapping around
                let len = self.workspace.tabs.len();
                if len > 0 {
                    let next_index = (self.workspace.active_tab + 1) % len;
                    self.set_active_tab(next_index);
                }
            }
            return true;
        }

        if let Some(result) = self.handle_vim_motion_key(key, shift, key_char, false) {
            return result;
        }
        if matches_shifted_symbol(key, shift, key_char, ";", ":") {
            self.vim_enter_command();
            return true;
        }

        if matches_shifted_symbol(key, shift, key_char, ".", ">") {
            self.start_vim_operator('>', count);
            return true;
        }
        if matches_shifted_symbol(key, shift, key_char, ",", "<") {
            self.start_vim_operator('<', count);
            return true;
        }
        if matches_shifted_symbol(key, shift, key_char, "`", "~") {
            self.vim_toggle_case_char();
            return true;
        }
        if matches_shifted_symbol(key, shift, key_char, "/", "?") {
            self.vim_enter_search(false);
            return true;
        }
        if key == "/" || key_char == Some("/") {
            self.vim_enter_search(true);
            return true;
        }
        if matches_shifted_symbol(key, shift, key_char, "8", "*") {
            self.vim_search_word_under_cursor(true);
            return true;
        }
        if matches_shifted_symbol(key, shift, key_char, "3", "#") {
            self.vim_search_word_under_cursor(false);
            return true;
        }

        match (key, shift) {
            ("i", false) => {
                self.vim_enter_insert_before_cursor();
                true
            }
            ("i", true) => {
                self.vim_enter_insert_line_start();
                true
            }
            ("a", false) => {
                self.vim_enter_insert_after_cursor();
                true
            }
            ("a", true) => {
                self.vim_enter_insert_line_end();
                true
            }
            ("o", false) => {
                self.vim_open_line_below();
                true
            }
            ("o", true) => {
                self.vim_open_line_above();
                true
            }
            ("v", false) => {
                self.vim_enter_visual();
                true
            }
            ("v", true) => {
                self.vim_enter_visual_line();
                true
            }
            ("d", false) => {
                self.start_vim_operator('d', count);
                true
            }
            ("y", false) => {
                self.start_vim_operator('y', count);
                true
            }
            ("c", false) => {
                self.start_vim_operator('c', count);
                true
            }
            ("p", false) => {
                self.vim_paste_register(false);
                true
            }
            ("p", true) => {
                self.vim_paste_register(true);
                true
            }
            ("x", false) => {
                self.vim_delete_char_forward();
                true
            }
            ("x", true) => {
                self.vim_delete_char_backward();
                true
            }
            ("s", false) => {
                self.vim_substitute_char();
                true
            }
            ("s", true) => {
                self.vim_substitute_line();
                true
            }
            ("j", true) => {
                self.vim_join_lines();
                true
            }
            ("r", false) => {
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    tab.vim_pending_replace = true;
                }
                true
            }
            ("r", true) => {
                self.vim_enter_replace();
                true
            }
            ("n", false) => {
                self.vim_search_next(false);
                true
            }
            ("n", true) => {
                self.vim_search_next(true);
                true
            }
            (".", false) => {
                self.vim_repeat_last_change();
                true
            }
            // Same `undo()` as the app keybind.
            ("u", false) => {
                self.undo();
                true
            }
            // Only here can a fresh vim-keybind sequence start.
            _ => {
                if let Some(c) = vim_find_target_char(key, shift, key_char) {
                    self.dispatch_fresh_vim_keybind_key(c);
                }
                true
            }
        }
    }

    pub(super) fn continue_vim_keybind_sequence(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) -> bool {
        if key == "escape" {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_keybind_seq.clear();
            }
            return true;
        }
        let Some(c) = vim_find_target_char(key, shift, key_char) else {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_keybind_seq.clear();
            }
            return true;
        };
        let seq = {
            let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
                return true;
            };
            tab.vim_keybind_seq.push(c);
            tab.vim_keybind_seq.clone()
        };
        match self.global_vim.vim_keybinds.lookup(&seq) {
            crate::vim_keybinds::VimLookup::Exact(action) => {
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    tab.vim_keybind_seq.clear();
                }
                self.global_vim.pending_vim_action = Some(action);
            }
            crate::vim_keybinds::VimLookup::Prefix => {}
            crate::vim_keybinds::VimLookup::None => {
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    tab.vim_keybind_seq.clear();
                }
            }
        }
        true
    }

    pub(super) fn dispatch_fresh_vim_keybind_key(&mut self, c: char) {
        let seq = c.to_string();
        match self.global_vim.vim_keybinds.lookup(&seq) {
            crate::vim_keybinds::VimLookup::Exact(action) => {
                self.global_vim.pending_vim_action = Some(action);
            }
            crate::vim_keybinds::VimLookup::Prefix => {
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    tab.vim_keybind_seq = seq;
                }
            }
            crate::vim_keybinds::VimLookup::None => {}
        }
    }

    pub(super) fn handle_vim_motion_key(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
        extend: bool,
    ) -> Option<bool> {
        // Normal mode lets arrows/Home/End fall through to the editor; in Visual that would clear
        // the selection. `Some(false)` = needs the view.
        if !extend && matches!(key, "left" | "right" | "home" | "end") {
            return Some(false);
        }
        match self.resolve_vim_motion(key, shift, key_char) {
            MotionResolution::NotAMotion => None,
            MotionResolution::Pending => Some(true),
            MotionResolution::NeedsGpui => Some(false),
            MotionResolution::Resolved { target, .. } => {
                Some(self.apply_vim_motion(extend, target))
            }
        }
    }

    pub(super) fn resolve_vim_motion(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) -> MotionResolution {
        // Shared motion resolution (pending two-key command, then count, then motion) so operators
        // can reuse it. up/down/j/k need the view. Shifted symbols are matched three ways: GPUI
        // reports them inconsistently.
        let buf = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.vim_command_buf.clone())
            .unwrap_or_default();
        let (pending_count, pending_trigger) = split_vim_command_buf(&buf);

        // 1. Complete (or abandon) a pending two-keystroke command.
        if let Some(trigger) = pending_trigger {
            self.clear_vim_command_buf();
            match trigger {
                'g' => {
                    if key == "g" && !shift {
                        let line = pending_count.unwrap_or(1);
                        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
                            let start =
                                line_offset(&tab.document.content(), line.saturating_sub(1));
                            let target = first_nonblank(&tab.document.content(), start);
                            return MotionResolution::Resolved {
                                target,
                                kind: MotionKind::Linewise,
                            };
                        }
                    }
                    // `g$`/`g0`/`g^`: the logical-line versions.
                    else if matches_shifted_symbol(key, shift, key_char, "4", "$") {
                        let target = self
                            .workspace
                            .tabs
                            .get(self.workspace.active_tab)
                            .map(|tab| line_end(&tab.document.content(), tab.cursor))
                            .unwrap_or(0);
                        return MotionResolution::Resolved {
                            target,
                            kind: MotionKind::InclusiveChar,
                        };
                    } else if key == "0" && !shift {
                        let target = self
                            .workspace
                            .tabs
                            .get(self.workspace.active_tab)
                            .map(|tab| line_start(&tab.document.content(), tab.cursor))
                            .unwrap_or(0);
                        return MotionResolution::Resolved {
                            target,
                            kind: MotionKind::ExclusiveChar,
                        };
                    } else if matches_shifted_symbol(key, shift, key_char, "6", "^") {
                        let target = self
                            .workspace
                            .tabs
                            .get(self.workspace.active_tab)
                            .map(|tab| first_nonblank(&tab.document.content(), tab.cursor))
                            .unwrap_or(0);
                        return MotionResolution::Resolved {
                            target,
                            kind: MotionKind::ExclusiveChar,
                        };
                    }
                    // any other key: no other `g...` command exists yet,
                    // so the sequence is simply abandoned.
                }
                'f' | 'F' | 't' | 'T' => {
                    if let Some(target_char) = vim_find_target_char(key, shift, key_char) {
                        let count = pending_count.unwrap_or(1);
                        let mut pos = self
                            .workspace
                            .tabs
                            .get(self.workspace.active_tab)
                            .map(|t| t.cursor)
                            .unwrap_or(0);
                        let mut found = false;
                        for _ in 0..count {
                            let next =
                                self.workspace
                                    .tabs
                                    .get(self.workspace.active_tab)
                                    .and_then(|t| {
                                        resolve_find(
                                            &t.document.content(),
                                            pos,
                                            trigger,
                                            target_char,
                                        )
                                    });
                            match next {
                                Some(p) => {
                                    pos = p;
                                    found = true;
                                }
                                None => break,
                            }
                        }
                        if found {
                            if let Some(tab) =
                                self.workspace.tabs.get_mut(self.workspace.active_tab)
                            {
                                tab.last_find = Some((trigger, target_char));
                            }
                            let kind = find_kind_to_motion_kind(trigger);
                            return MotionResolution::Resolved { target: pos, kind };
                        }
                    }
                }
                _ => {}
            }
            return MotionResolution::Pending;
        }

        // Before count digits: "4" and "6" are also digits.
        if matches_shifted_symbol(key, shift, key_char, "4", "$") {
            self.clear_vim_command_buf();
            let target = self
                .workspace
                .tabs
                .get(self.workspace.active_tab)
                .map(|tab| line_end(&tab.document.content(), tab.cursor))
                .unwrap_or(0);
            return MotionResolution::Resolved {
                target,
                kind: MotionKind::InclusiveChar,
            };
        }
        if matches_shifted_symbol(key, shift, key_char, "6", "^") {
            self.clear_vim_command_buf();
            let target = self
                .workspace
                .tabs
                .get(self.workspace.active_tab)
                .map(|tab| first_nonblank(&tab.document.content(), tab.cursor))
                .unwrap_or(0);
            return MotionResolution::Resolved {
                target,
                kind: MotionKind::ExclusiveChar,
            };
        }
        if matches_shifted_symbol(key, shift, key_char, "[", "{") {
            let count = pending_count.unwrap_or(1);
            self.clear_vim_command_buf();
            let target = self.repeat_motion(count, paragraph_backward);
            return MotionResolution::Resolved {
                target,
                kind: MotionKind::ExclusiveChar,
            };
        }
        if matches_shifted_symbol(key, shift, key_char, "]", "}") {
            let count = pending_count.unwrap_or(1);
            self.clear_vim_command_buf();
            let target = self.repeat_motion(count, paragraph_forward);
            return MotionResolution::Resolved {
                target,
                kind: MotionKind::ExclusiveChar,
            };
        }

        // A leading "0" is a motion, not a count.
        if !shift && key.chars().count() == 1 {
            let c = key.chars().next().unwrap();
            if c.is_ascii_digit() && (c != '0' || pending_count.is_some()) {
                self.push_vim_command_buf_char(c);
                return MotionResolution::Pending;
            }
        }

        // 2b. Keys that start a new two-keystroke command.
        if key == "g" && !shift {
            self.push_vim_command_buf_char('g');
            return MotionResolution::Pending;
        }
        if key == "f" || key == "t" {
            let trigger = if shift {
                key.to_ascii_uppercase().chars().next().unwrap()
            } else {
                key.chars().next().unwrap()
            };
            self.push_vim_command_buf_char(trigger);
            return MotionResolution::Pending;
        }

        // The count is consumed even if the key is unknown.
        let count = pending_count;
        self.clear_vim_command_buf();

        match (key, shift) {
            ("h", false) => {
                let t = self.repeat_motion(count.unwrap_or(1), char_left);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("l", false) => {
                let t = self.repeat_motion(count.unwrap_or(1), char_right);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("w", false) => {
                let t = self.repeat_motion(count.unwrap_or(1), word_forward);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("w", true) => {
                let t = self.repeat_motion(count.unwrap_or(1), word_forward_big);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("b", false) => {
                let t = self.repeat_motion(count.unwrap_or(1), word_backward);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("b", true) => {
                let t = self.repeat_motion(count.unwrap_or(1), word_backward_big);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("e", false) => {
                let t = self.repeat_motion(count.unwrap_or(1), word_end);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::InclusiveChar,
                }
            }
            ("e", true) => {
                let t = self.repeat_motion(count.unwrap_or(1), word_end_big);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::InclusiveChar,
                }
            }
            ("0", false) => {
                let t = self
                    .workspace
                    .tabs
                    .get(self.workspace.active_tab)
                    .map(|tab| line_start(&tab.document.content(), tab.cursor))
                    .unwrap_or(0);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("_", false) => {
                let c = count.unwrap_or(1);
                let t = self
                    .workspace
                    .tabs
                    .get(self.workspace.active_tab)
                    .map(|tab| underscore_motion(&tab.document.content(), tab.cursor, c))
                    .unwrap_or(0);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::Linewise,
                }
            }
            ("g", true) => {
                let line = count.unwrap_or(usize::MAX);
                if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
                    let start = line_offset(&tab.document.content(), line.saturating_sub(1));
                    let target = first_nonblank(&tab.document.content(), start);
                    MotionResolution::Resolved {
                        target,
                        kind: MotionKind::Linewise,
                    }
                } else {
                    MotionResolution::Pending
                }
            }
            // `:` can arrive with shift unset.
            (";", false) if key_char != Some(":") => match self.resolve_repeat_find(false) {
                Some((target, kind)) => MotionResolution::Resolved {
                    target,
                    kind: find_kind_to_motion_kind(kind),
                },
                None => MotionResolution::Pending,
            },
            (",", false) => match self.resolve_repeat_find(true) {
                Some((target, kind)) => MotionResolution::Resolved {
                    target,
                    kind: find_kind_to_motion_kind(kind),
                },
                None => MotionResolution::Pending,
            },
            ("left", _) => {
                let t = self.repeat_motion(1, char_left);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("right", _) => {
                let t = self.repeat_motion(1, char_right);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("home", _) => {
                let t = self
                    .workspace
                    .tabs
                    .get(self.workspace.active_tab)
                    .map(|tab| line_start(&tab.document.content(), tab.cursor))
                    .unwrap_or(0);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::ExclusiveChar,
                }
            }
            ("end", _) => {
                let t = self
                    .workspace
                    .tabs
                    .get(self.workspace.active_tab)
                    .map(|tab| line_end(&tab.document.content(), tab.cursor))
                    .unwrap_or(0);
                MotionResolution::Resolved {
                    target: t,
                    kind: MotionKind::InclusiveChar,
                }
            }
            ("up", _) | ("down", _) | ("j", false) | ("k", false) => MotionResolution::NeedsGpui,
            _ => MotionResolution::NotAMotion,
        }
    }

    pub(super) fn apply_vim_motion(&mut self, extend: bool, target: usize) -> bool {
        // Applies a resolved motion; Normal-mode jumps over more than one line go on the jump list.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            if extend {
                extend_selection(tab, target);
            } else {
                if line_index_for(&tab.document.content(), target)
                    .abs_diff(line_index_for(&tab.document.content(), tab.cursor))
                    > 1
                {
                    let old_cursor = tab.cursor;
                    tab.vim_jump_back.push(old_cursor);
                    tab.vim_jump_forward.clear();
                }
                tab.selection = None;
                tab.cursor = target;
            }
        }
        true
    }

    pub fn vim_jump_backward(&mut self) {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        if let Some(pos) = tab.vim_jump_back.pop() {
            tab.vim_jump_forward.push(tab.cursor);
            tab.cursor = pos.min(tab.document.content().len());
            tab.selection = None;
        }
    }

    pub fn vim_jump_forward(&mut self) {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        if let Some(pos) = tab.vim_jump_forward.pop() {
            tab.vim_jump_back.push(tab.cursor);
            tab.cursor = pos.min(tab.document.content().len());
            tab.selection = None;
        }
    }

    // ── Operators: d/y/c + dd/yy/cc ───────────────────────────────────

    pub(super) fn is_pending_g_case_trigger(
        &mut self,
        pending_trigger: Option<char>,
        key: &str,
    ) -> bool {
        // Detects `gu`/`gU` and clears the pending `g`; what follows differs by mode.
        if pending_trigger == Some('g') && key == "u" {
            self.clear_vim_command_buf();
            true
        } else {
            false
        }
    }

    pub(super) fn try_handle_vim_register_prefix(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) -> bool {
        // `"x` selects the register for the next d/y/c/p; `+` is the system clipboard.
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return false;
        };
        if tab.vim_pending_register_select {
            tab.vim_pending_register_select = false;
            if matches_shifted_symbol(key, shift, key_char, "=", "+") {
                tab.vim_selected_register = Some('+');
            } else if let Some(c) = vim_find_target_char(key, shift, key_char) {
                tab.vim_selected_register = Some(c.to_ascii_lowercase());
            }
            return true;
        }
        if matches_shifted_symbol(key, shift, key_char, "'", "\"") {
            tab.vim_pending_register_select = true;
            return true;
        }
        false
    }

    pub(super) fn take_vim_selected_register(&mut self) -> char {
        self.workspace
            .tabs
            .get_mut(self.workspace.active_tab)
            .and_then(|t| t.vim_selected_register.take())
            .unwrap_or('"')
    }

    /// Rich-clipboard metadata for the range; read before mutating.
    pub(super) fn vim_range_metadata(&self, start: usize, end: usize) -> String {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return String::new();
        };
        crate::rich_clipboard::with_source(
            crate::rich_clipboard::encode_with_lengths(
                &crate::document_ops::runs_in_range(tab.document.paragraphs(), start, end),
                &crate::document_ops::paragraph_attrs_in_range(
                    tab.document.paragraphs(),
                    start,
                    end,
                ),
            ),
            &self.clipboard_source(),
        )
    }

    pub(super) fn write_vim_register(&mut self, text: String, metadata: String, also_yank: bool) {
        // Writes operator text to `"`, `0` (for y) and the named register; `+` also syncs to the OS
        // clipboard.
        let selected = self.take_vim_selected_register();
        if text.is_empty() {
            return;
        }
        self.global_vim.registers.insert('"', text.clone());
        self.global_vim
            .register_formats
            .insert('"', metadata.clone());
        if also_yank {
            self.global_vim.registers.insert('0', text.clone());
            self.global_vim
                .register_formats
                .insert('0', metadata.clone());
        }
        if selected != '"' {
            self.global_vim.registers.insert(selected, text.clone());
            self.global_vim
                .register_formats
                .insert(selected, metadata.clone());
            if selected == '+' {
                self.global_vim.pending_clipboard_sync = Some((text, metadata));
            }
        }
    }

    pub(super) fn vim_paste_register(&mut self, before: bool) {
        // Linewise if the register ends with `
        // `.
        let register = self.take_vim_selected_register();
        let Some(text) = self.global_vim.registers.get(&register).cloned() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        // Empty or unreadable metadata pastes plain.
        let (text, runs, attrs) = self
            .global_vim
            .register_formats
            .get(&register)
            .and_then(|meta| self.decode_clipboard(meta, &text))
            .unwrap_or((text, vec![], vec![]));
        let spanned = text.matches('\n').count() + 1;
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        // A linewise paste below the cursor's line goes in at the start of the next one.
        let content = tab.document.content();
        let lands = match text.ends_with('\n') && !before {
            true => (line_end(&content, tab.cursor) + 1).min(content.len()),
            false => tab.cursor,
        };
        if self.refuse_table_edit(lands, lands) {
            return;
        }
        self.push_undo_snapshot();
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        tab.selection = None;
        if text.ends_with('\n') {
            let insert_at = if before {
                line_start(&tab.document.content(), tab.cursor)
            } else {
                let end = line_end(&tab.document.content(), tab.cursor);
                if end < tab.document.content().len() {
                    end + 1
                } else {
                    tab.document.content().len()
                }
            };
            let needs_leading_newline = insert_at == tab.document.content().len()
                && !tab.document.content().is_empty()
                && !tab.document.content().ends_with('\n');
            let first_para = tab.document.resolve_position(insert_at).0;
            // A leading newline appends rather than splits, so `first_para` keeps its attributes.
            let dest_attrs = (!needs_leading_newline)
                .then(|| {
                    tab.document
                        .paragraphs()
                        .get(first_para)
                        .map(|p| (p.heading, p.alignment))
                })
                .flatten();
            let insertion = if needs_leading_newline {
                format!("\n{}", text)
            } else {
                text
            };
            let mut runs = runs;
            if needs_leading_newline && !runs.is_empty() {
                runs.insert(
                    0,
                    Run {
                        text: "\n".to_string(),
                        ..Run::default()
                    },
                );
            }
            buffer_insert_str_with_runs(&mut tab.document, insert_at, &insertion, &runs);
            let landing_start = insert_at + if needs_leading_newline { 1 } else { 0 };
            crate::document_ops::apply_pasted_paragraph_attrs(
                tab.document.paragraphs_mut_slice(),
                first_para + usize::from(needs_leading_newline),
                spanned,
                &attrs,
                dest_attrs,
            );
            tab.cursor = first_nonblank(&tab.document.content(), landing_start);
        } else {
            let at = if before {
                tab.cursor
            } else {
                char_right(&tab.document.content(), tab.cursor)
            };
            let first_para = tab.document.resolve_position(at).0;
            let dest_attrs = tab
                .document
                .paragraphs()
                .get(first_para)
                .map(|p| (p.heading, p.alignment));
            buffer_insert_str_with_runs(&mut tab.document, at, &text, &runs);
            crate::document_ops::apply_pasted_paragraph_attrs(
                tab.document.paragraphs_mut_slice(),
                first_para,
                spanned,
                &attrs,
                dest_attrs,
            );
            let last_char_start = text.char_indices().last().map(|(i, _)| i).unwrap_or(0);
            tab.cursor = at + last_char_start;
        }
        tab.document.is_modified = true;
    }

    pub(super) fn vim_delete_char_forward(&mut self) {
        // `x` never deletes the newline.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let end = char_right(&tab.document.content(), tab.cursor)
            .min(line_end(&tab.document.content(), tab.cursor));
        if end == tab.cursor {
            return;
        }
        let start = tab.cursor;
        let meta = self.vim_range_metadata(start, end);
        let text = self.delete_vim_range(start, end);
        self.write_vim_register(text, meta, false);
    }

    pub(super) fn vim_delete_char_backward(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let start = char_left(&tab.document.content(), tab.cursor)
            .max(line_start(&tab.document.content(), tab.cursor));
        if start == tab.cursor {
            return;
        }
        let end = tab.cursor;
        let meta = self.vim_range_metadata(start, end);
        let text = self.delete_vim_range(start, end);
        self.write_vim_register(text, meta, false);
    }

    pub(super) fn vim_substitute_char(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let end = char_right(&tab.document.content(), tab.cursor)
            .min(line_end(&tab.document.content(), tab.cursor));
        let start = tab.cursor;
        let meta = self.vim_range_metadata(start, end);
        let text = self.delete_vim_range(start, end);
        self.write_vim_register(text, meta, false);
        self.vim_enter_insert_before_cursor();
    }

    pub(super) fn vim_substitute_line(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let start = line_start(&tab.document.content(), tab.cursor);
        let end = line_end(&tab.document.content(), tab.cursor);
        let meta = self.vim_range_metadata(start, end);
        let text = self.delete_vim_range(start, end);
        self.write_vim_register(text, meta, false);
        self.vim_enter_insert_before_cursor();
    }

    pub(super) fn vim_toggle_case_char(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let end = char_right(&tab.document.content(), tab.cursor)
            .min(line_end(&tab.document.content(), tab.cursor));
        if end == tab.cursor {
            return;
        }
        let start = tab.cursor;
        self.toggle_case_vim_range(start, end);
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.cursor = end;
        }
    }

    pub(super) fn vim_replace_char(&mut self, replacement: char) {
        // `r` leaves the cursor and registers alone.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let end = char_right(&tab.document.content(), tab.cursor)
            .min(line_end(&tab.document.content(), tab.cursor));
        if end == tab.cursor {
            return;
        }
        let cursor = tab.cursor;
        if self.refuse_table_in(cursor, end) {
            return;
        }
        self.overwrite_vim_char(cursor, end, replacement);
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.cursor = cursor;
        }
    }

    /// Replaces the character at `[start, end)` with `c` in the same formatting, as one undo step.
    /// Returns the run it came from, holding just that character.
    fn overwrite_vim_char(&mut self, start: usize, end: usize, c: char) -> Option<Run> {
        self.push_undo_snapshot();
        let tab = self.workspace.tabs.get_mut(self.workspace.active_tab)?;
        let old = runs_in_range(tab.document.paragraphs(), start, end).pop();
        let para = tab.document.resolve_position(start).0;
        let base = tab.document.plain_text_index().paragraph_starts[para];
        replace_in_paragraph(
            &mut tab.document.paragraphs_mut_slice()[para],
            vec![(start - base, end - base, c.to_string())],
        );
        tab.selection = None;
        tab.document.is_modified = true;
        old
    }

    pub(super) fn vim_join_lines(&mut self) {
        // `J`: joins with the next line, without vim's special cases for trailing space or `)`.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let line_end_pos = line_end(&tab.document.content(), tab.cursor);
        if line_end_pos >= tab.document.content().len() {
            return;
        }
        let next_line_start = line_end_pos + 1;
        let next_line_end = line_end(&tab.document.content(), next_line_start);
        let trimmed_start = tab.document.content()[next_line_start..next_line_end]
            .char_indices()
            .find(|(_, c)| *c != ' ' && *c != '\t')
            .map(|(i, _)| next_line_start + i)
            .unwrap_or(next_line_end);
        self.replace_vim_range(line_end_pos, trimmed_start, |_| " ".to_string());
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.cursor = line_end_pos;
        }
    }

    pub(super) fn start_vim_operator(&mut self, operator: char, count: Option<usize>) {
        self.clear_vim_command_buf();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_pending_operator = Some(operator);
            tab.vim_operator_count = count;
        }
        // `y` isn't a change, so `.` doesn't repeat it.
        if operator != 'y' {
            self.global_vim.vim_change_recording = Some(Vec::new());
        }
    }

    pub(super) fn clear_vim_pending_operator(&mut self) {
        // Clears operator state; must not touch `vim_change_recording`, consumed by the execution
        // that follows.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.vim_pending_operator = None;
            tab.vim_pending_text_object_prefix = None;
        }
    }

    /// Once the count after the operator is finished, multiplies in the one before it
    /// (`2d3w` = `d6w`) and rewrites the `.` recording to match.
    fn fold_vim_operator_count(&mut self, key: &str, shift: bool) {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let (typed, trigger) = split_vim_command_buf(&tab.vim_command_buf);
        let is_digit = !shift && key.len() == 1 && key.as_bytes()[0].is_ascii_digit();
        if trigger.is_some() || (is_digit && (key != "0" || typed.is_some())) {
            return;
        }
        let Some(before) = tab.vim_operator_count.take() else {
            return;
        };
        // `0` is a motion here; a count in front of it would turn it into a digit.
        if key == "0" {
            return;
        }
        tab.vim_command_buf = before.saturating_mul(typed.unwrap_or(1)).to_string();
        let digits = tab.vim_command_buf.chars().map(|c| RecordedVimKey {
            key: c.to_string(),
            shift: false,
            key_char: None,
        });
        if let Some(keys) = self.global_vim.vim_change_recording.as_mut() {
            // The current key is already recorded.
            let current = keys.pop();
            *keys = digits.chain(current).collect();
        }
    }

    pub(super) fn complete_vim_operator(
        &mut self,
        operator: char,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) -> bool {
        // Completes `d{motion}`, `dd` or `d{i/a}{object}`. Doubled keys and prefixes are checked
        // before the motion table, unless `f`/`t`/`g` is waiting for its key (`dfd`).
        if let Some(inner) = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| t.vim_pending_text_object_prefix)
        {
            self.clear_vim_pending_operator();
            self.clear_vim_command_buf();
            if let Some(object_char) = vim_find_target_char(key, shift, key_char) {
                let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                    return true;
                };
                if let Some((start, end)) =
                    resolve_vim_text_object(&tab.document.content(), tab.cursor, object_char, inner)
                {
                    self.execute_vim_operator_range(
                        operator,
                        start,
                        end,
                        MotionKind::ExclusiveChar,
                    );
                }
            }
            return true;
        }

        self.fold_vim_operator_count(key, shift);
        let no_trigger = self.vim_pending_trigger().is_none();
        // `>`/`<`/`U` are shifted keys, so match them specially.
        let doubled = match operator {
            _ if !no_trigger => false,
            'U' => key == "u" && shift,
            '>' => matches_shifted_symbol(key, shift, key_char, ".", ">"),
            '<' => matches_shifted_symbol(key, shift, key_char, ",", "<"),
            _ => key == operator.to_string() && !shift,
        };
        if doubled {
            let count = self.take_vim_count().unwrap_or(1);
            self.clear_vim_pending_operator();
            let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                return true;
            };
            let (start, end) =
                vim_operator_doubled_range(operator, tab.cursor, count, &tab.document.content());
            self.execute_vim_operator_range(operator, start, end, MotionKind::Linewise);
            return true;
        }

        // Whole logical lines, unlike plain j/k, which step by wrapped row in the view.
        let down = matches!((key, shift), ("j", false) | ("down", _));
        if no_trigger && (down || matches!((key, shift), ("k", false) | ("up", _))) {
            let count = self.take_vim_count().unwrap_or(1);
            self.clear_vim_pending_operator();
            let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                return true;
            };
            let content = tab.document.content();
            let mut target = line_start(&content, tab.cursor);
            for _ in 0..count {
                let next = if down {
                    line_end(&content, target) + 1
                } else {
                    target.wrapping_sub(1)
                };
                if next > content.len() {
                    break;
                }
                target = line_start(&content, next);
            }
            // No line that way: nothing happens, as in vim.
            if target == line_start(&content, tab.cursor) {
                self.global_vim.vim_change_recording = None;
                return true;
            }
            let kind = MotionKind::Linewise;
            let (start, end) =
                vim_operator_motion_range(operator, tab.cursor, target, kind, &content);
            self.execute_vim_operator_range(operator, start, end, kind);
            return true;
        }

        if no_trigger && (key == "i" || key == "a") && !shift {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_pending_text_object_prefix = Some(key == "i");
            }
            return true;
        }

        match self.resolve_vim_motion(key, shift, key_char) {
            MotionResolution::Pending => true,
            MotionResolution::Resolved { target, kind } => {
                self.clear_vim_pending_operator();
                let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                    return true;
                };
                let (start, end) = vim_operator_motion_range(
                    operator,
                    tab.cursor,
                    target,
                    kind,
                    &tab.document.content(),
                );
                self.execute_vim_operator_range(operator, start, end, kind);
                true
            }
            MotionResolution::NeedsGpui | MotionResolution::NotAMotion => {
                self.clear_vim_pending_operator();
                // Nothing ran, so nothing for `.`.
                self.global_vim.vim_change_recording = None;
                true
            }
        }
    }

    pub(super) fn execute_vim_operator_range(
        &mut self,
        operator: char,
        start: usize,
        end: usize,
        kind: MotionKind,
    ) {
        // Applies an operator to a resolved range.
        if matches!(operator, 'd' | 'c') && self.refuse_table_edit(start, end) {
            self.global_vim.vim_change_recording = None;
            return;
        }
        // The range's formatting, read before `d`/`c` delete the runs it
        // describes. Only the three register-writing operators pay for it.
        let meta = matches!(operator, 'd' | 'y' | 'c')
            .then(|| self.vim_range_metadata(start, end))
            .unwrap_or_default();
        match operator {
            'd' => {
                let text = self.delete_vim_range(start, end);
                self.write_vim_register(text, meta, false);
            }
            'y' => {
                let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                    return;
                };
                let text = tab.document.content()[start..end].to_string();
                let landing = if kind == MotionKind::Linewise {
                    first_nonblank(&tab.document.content(), start)
                } else {
                    start
                };
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    tab.cursor = landing;
                    tab.selection = None;
                }
                self.write_vim_register(text, meta, true);
            }
            'c' => {
                let text = self.delete_vim_range(start, end);
                self.write_vim_register(text, meta, false);
                self.vim_enter_insert_before_cursor();
            }
            '>' => self.indent_vim_range(start, end, true),
            '<' => self.indent_vim_range(start, end, false),
            'U' => self.change_case_vim_range(start, end, true),
            'u' => self.change_case_vim_range(start, end, false),
            _ => {}
        }
        // `c` commits its `.` recording when Insert exits.
        if let Some(keys) = self.global_vim.vim_change_recording.take() {
            if operator == 'c' {
                self.global_vim.vim_pending_change_before_insert = Some((operator, keys));
            } else {
                self.global_vim.last_change = Some(VimChange::Operator(operator, keys));
            }
        }
    }

    pub(super) fn replace_vim_range(
        &mut self,
        start: usize,
        end: usize,
        transform: impl FnOnce(&str) -> String,
    ) -> String {
        // Shared in-place rewrite with undo; returns the original text, caller sets the cursor.
        // New text takes one format, so rewrites that keep the text use `map_vim_range`.
        if self.refuse_table_edit(start, end) {
            return String::new();
        }
        self.push_undo_snapshot();
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return String::new();
        };
        let original = tab.document.content()[start..end].to_string();
        let replacement = transform(&original);
        buffer_delete_range(&mut tab.document, start, end);
        buffer_insert_str(&mut tab.document, start, &replacement);
        tab.selection = None;
        tab.document.is_modified = true;
        original
    }

    /// One undo step rewriting `[start, end)` in place, run by run.
    fn map_vim_range(&mut self, start: usize, end: usize, f: impl Fn(&str) -> String) {
        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            map_text_in_range(tab.document.paragraphs_mut_slice(), start, end, f);
            tab.cursor = start;
            tab.selection = None;
            tab.document.is_modified = true;
        }
    }

    pub(super) fn indent_vim_range(&mut self, start: usize, end: usize, indent: bool) {
        // Indent unit is a tab; unindent removes a tab or up to 4 spaces.
        self.push_undo_snapshot();
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let segment = tab.document.content()[start..end].to_string();
        let first = tab.document.resolve_position(start).0;
        let paragraphs = tab.document.paragraphs_mut_slice();
        for (line, para) in segment
            .strip_suffix('\n')
            .unwrap_or(&segment)
            .split('\n')
            .zip(&mut paragraphs[first..])
        {
            if para.table.is_some() {
                continue;
            }
            let edit = if indent {
                (0, 0, "\t".to_string())
            } else {
                let strip = if line.starts_with('\t') {
                    1
                } else {
                    line.chars().take(4).take_while(|c| *c == ' ').count()
                };
                if strip == 0 {
                    continue;
                }
                (0, strip, String::new())
            };
            replace_in_paragraph(para, vec![edit]);
        }
        tab.selection = None;
        tab.document.is_modified = true;
        tab.cursor = first_nonblank(&tab.document.content(), start);
    }

    pub(super) fn change_case_vim_range(&mut self, start: usize, end: usize, upper: bool) {
        self.map_vim_range(start, end, |segment| {
            if upper {
                segment.to_uppercase()
            } else {
                segment.to_lowercase()
            }
        });
    }

    pub(super) fn delete_vim_range(&mut self, start: usize, end: usize) -> String {
        let text = self.replace_vim_range(start, end, |_| String::new());
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.cursor = start;
        }
        text
    }

    pub fn vim_move_to_line_first_nonblank(&mut self, line: usize, extend: bool) {
        // For H/M/L: the view resolves the line number.
        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            let start = line_offset(&tab.document.content(), line);
            let target = first_nonblank(&tab.document.content(), start);
            self.apply_vim_motion(extend, target);
        }
    }

    pub(super) fn repeat_motion(&self, count: usize, motion: fn(&str, usize) -> usize) -> usize {
        // f/F/t/T need their own loop so a failed search stops early.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return 0;
        };
        let mut pos = tab.cursor;
        for _ in 0..count {
            pos = motion(&tab.document.content(), pos);
        }
        pos
    }

    pub(super) fn resolve_repeat_find(&self, reverse: bool) -> Option<(usize, char)> {
        // `;`/`,` target; the returned char is the effective find kind.
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (kind, target_char) = tab.last_find?;
        let kind = if reverse {
            match kind {
                'f' => 'F',
                'F' => 'f',
                't' => 'T',
                'T' => 't',
                k => k,
            }
        } else {
            kind
        };
        resolve_find_with_nudge(&tab.document.content(), tab.cursor, kind, target_char, true)
            .map(|pos| (pos, kind))
    }

    pub(super) fn handle_vim_visual_key(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) -> bool {
        // Order: Escape/toggle, text objects, operators (act immediately on the selection,
        // including `gu`), `o`, `:`, then motions.
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .is_some_and(|t| !t.vim_keybind_seq.is_empty())
        {
            return self.continue_vim_keybind_sequence(key, shift, key_char);
        }

        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return true;
        };
        let mode = tab.vim_mode;
        if key == "escape" {
            self.vim_exit_to_normal();
            return true;
        }

        if let Some(inner) = tab.vim_pending_text_object_prefix {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_pending_text_object_prefix = None;
            }
            if let Some(object) = vim_find_target_char(key, shift, key_char) {
                self.vim_visual_select_object(object, inner);
            }
            return true;
        }

        let pending_trigger = self.vim_pending_trigger();
        if pending_trigger.is_none() {
            match (mode, key, shift) {
                (VimMode::Visual, "v", false) => {
                    self.vim_exit_to_normal();
                    return true;
                }
                (VimMode::VisualLine, "v", true) => {
                    self.vim_exit_to_normal();
                    return true;
                }
                _ => {}
            }
        }
        if self.is_pending_g_case_trigger(pending_trigger, key) {
            self.execute_vim_visual_operator(if shift { 'U' } else { 'u' });
            return true;
        }
        if pending_trigger.is_none() {
            if self.try_handle_vim_register_prefix(key, shift, key_char) {
                return true;
            }
            if let Some(operator) = resolve_vim_visual_operator_key(key, shift, key_char) {
                self.execute_vim_visual_operator(operator);
                return true;
            }
            if key == "o" && !shift {
                self.vim_visual_swap_ends();
                return true;
            }
            if (key == "i" || key == "a") && !shift {
                self.clear_vim_command_buf();
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    tab.vim_pending_text_object_prefix = Some(key == "i");
                }
                return true;
            }
            // The selection stays visible while the command is typed.
            if matches_shifted_symbol(key, shift, key_char, ";", ":") {
                self.vim_enter_command();
                return true;
            }
        }

        if let Some(res) = self.handle_vim_motion_key(key, shift, key_char, true) {
            return res;
        }

        if let Some(c) = vim_find_target_char(key, shift, key_char) {
            self.dispatch_fresh_vim_keybind_key(c);
        }
        true
    }

    /// `viw` and friends: a fresh one-character selection becomes the object; a longer one grows by
    /// it (`viwiw`).
    fn vim_visual_select_object(&mut self, object: char, inner: bool) {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let content = tab.document.content();
        let (anchor, focus) = tab.selection.unwrap_or((tab.cursor, tab.cursor));
        let (lo, hi) = (anchor.min(focus), anchor.max(focus));
        let fresh = hi <= char_right(&content, lo);
        let from = if fresh || focus < anchor {
            if fresh {
                lo
            } else {
                char_left(&content, focus)
            }
        } else if matches!(object, 'w' | 's' | 'p') {
            focus
        } else {
            char_left(&content, focus)
        };
        let Some((start, end)) = resolve_vim_text_object(&content, from, object, inner) else {
            return;
        };
        if start >= end {
            return;
        }
        let (start, end) = if fresh {
            (start, end)
        } else {
            (start.min(lo), end.max(hi))
        };
        let backward = !fresh && focus < anchor;
        tab.selection = Some(if backward { (end, start) } else { (start, end) });
        tab.cursor = if backward { start } else { end };
    }

    pub(super) fn vim_visual_operator_range(
        &self,
        operator: char,
    ) -> Option<(usize, usize, MotionKind)> {
        // Re-snaps to line bounds: a charwise motion can leave a VisualLine selection unaligned.
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (a, f) = tab.selection?;
        let (min, max) = (a.min(f), a.max(f));
        if tab.vim_mode != VimMode::VisualLine && !operator_forces_linewise(operator) {
            return Some((min, max, MotionKind::ExclusiveChar));
        }
        let last_included =
            clamp_to_char_boundary(&tab.document.content(), max.saturating_sub(1).max(min));
        let start = line_start(&tab.document.content(), min);
        let line_end_pos = line_end(&tab.document.content(), last_included);
        let (start, end) =
            linewise_bounds_for_operator(operator, start, line_end_pos, &tab.document.content());
        Some((start, end, MotionKind::Linewise))
    }

    pub(super) fn execute_vim_visual_operator(&mut self, operator: char) {
        // `c` already enters Insert, so don't exit afterwards.
        let Some((start, end, kind)) = self.vim_visual_operator_range(operator) else {
            return;
        };
        if operator == '~' {
            self.toggle_case_vim_range(start, end);
        } else {
            self.execute_vim_operator_range(operator, start, end, kind);
        }
        if operator != 'c' {
            self.vim_exit_to_normal();
        }
    }

    pub(super) fn toggle_case_vim_range(&mut self, start: usize, end: usize) {
        // `~` flips each character's case.
        self.map_vim_range(start, end, |segment| {
            segment
                .chars()
                .map(|c| {
                    if c.is_uppercase() {
                        single_char(c.to_lowercase()).unwrap_or(c)
                    } else if c.is_lowercase() {
                        single_char(c.to_uppercase()).unwrap_or(c)
                    } else {
                        c
                    }
                })
                .collect()
        });
    }

    pub(super) fn vim_visual_swap_ends(&mut self) {
        // `o` swaps the selection ends.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            if let Some((a, f)) = tab.selection {
                tab.selection = Some((f, a));
                tab.cursor = a;
            }
        }
    }

    pub(super) fn capture_vim_line_input(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) -> VimLineInput {
        // Text capture shared by `:` and `/`; Backspace on empty cancels.
        if key == "escape" {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_command_line.clear();
            }
            return VimLineInput::Cancelled;
        }
        if key == "enter" {
            let line = self
                .workspace
                .tabs
                .get(self.workspace.active_tab)
                .map(|t| t.vim_command_line.clone())
                .unwrap_or_default();
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_command_line.clear();
            }
            return VimLineInput::Dispatch(line);
        }
        if key == "backspace" {
            let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
                return VimLineInput::Consumed;
            };
            if tab.vim_command_line.pop().is_none() {
                return VimLineInput::Cancelled;
            }
            return VimLineInput::Consumed;
        }
        if let Some(c) = vim_find_target_char(key, shift, key_char) {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_command_line.push(c);
            }
        }
        VimLineInput::Consumed
    }

    pub(super) fn handle_vim_command_key(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) {
        match self.capture_vim_line_input(key, shift, key_char) {
            VimLineInput::Dispatch(line) => {
                // Exit the source tab before a command can activate another tab.
                self.vim_exit_to_normal();
                self.dispatch_vim_command(&line);
            }
            VimLineInput::Cancelled => self.vim_exit_to_normal(),
            VimLineInput::Consumed => {}
        }
    }

    pub(super) fn handle_vim_search_key(&mut self, key: &str, shift: bool, key_char: Option<&str>) {
        match self.capture_vim_line_input(key, shift, key_char) {
            VimLineInput::Dispatch(pattern) => {
                let forward = self
                    .workspace
                    .tabs
                    .get(self.workspace.active_tab)
                    .map(|t| t.vim_search_direction)
                    .unwrap_or(true);
                self.dispatch_vim_search(&pattern, forward);
                self.vim_exit_to_normal();
            }
            VimLineInput::Cancelled => self.vim_exit_to_normal(),
            VimLineInput::Consumed => {}
        }
    }

    pub(super) fn dispatch_vim_command(&mut self, line: &str) {
        // Errors go to `vim_command_error`.
        let set_error = |state: &mut Self, msg: String| {
            if let Some(tab) = state.workspace.tabs.get_mut(state.workspace.active_tab) {
                tab.vim_command_error = Some(msg);
            }
        };

        // Check for custom bound colon commands
        let colon_line = format!(":{}", line.trim());
        if !crate::vim_keybinds::VimKeybinds::is_reserved_first_key(&colon_line) {
            if let crate::vim_keybinds::VimLookup::Exact(action) =
                self.global_vim.vim_keybinds.lookup(&colon_line)
            {
                self.global_vim.pending_vim_action = Some(action);
                return;
            }
        }

        match line {
            "w" => {
                if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
                    self.global_vim
                        .pending_effects
                        .push(crate::app::command::AppEffect::PerformSave(tab.id));
                }
            }
            "tabnew" => self.new_tab(),
            "wa" => {
                self.global_vim.pending_effects.extend(
                    self.workspace
                        .tabs
                        .iter()
                        .map(|tab| crate::app::command::AppEffect::PerformSave(tab.id)),
                );
            }
            "q" => {
                let modified = self
                    .workspace
                    .tabs
                    .get(self.workspace.active_tab)
                    .map(|t| t.document.is_modified)
                    .unwrap_or(false);
                if modified {
                    set_error(self, "E37: No write since last change".to_string());
                } else {
                    self.close_tab(self.workspace.active_tab);
                }
            }
            "q!" => self.close_tab(self.workspace.active_tab),
            "wq" | "x" => {
                if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
                    self.global_vim
                        .pending_effects
                        .push(crate::app::command::AppEffect::PerformSave(tab.id));
                }
                self.close_tab(self.workspace.active_tab);
            }
            "set vim" => self.global_vim.vim_enabled = true,
            "set novim" => self.global_vim.vim_enabled = false,
            "noh" | "nohl" | "nohlsearch" => {
                self.close_find_bar();
                self.global_vim.last_search = None;
                self.clear_similar_selection();
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    tab.selection = None;
                }
            }
            _ => {
                if let Some(path) = line.strip_prefix("e ") {
                    let path = self.workspace.working_directory.join(path.trim());
                    self.global_vim
                        .pending_effects
                        .push(crate::app::command::AppEffect::LoadDocument(path));
                } else if let Ok(count) = line.parse::<usize>() {
                    if count >= 1 {
                        self.vim_move_to_line_first_nonblank(count - 1, false);
                    }
                } else if let Some(rest) = line.strip_prefix("%s") {
                    if let Err(e) = self.dispatch_vim_substitute(rest) {
                        set_error(self, e);
                    }
                } else {
                    set_error(self, format!("E492: Not an editor command: {}", line));
                }
            }
        }
    }

    pub(super) fn vim_repeat_last_change(&mut self) {
        let Some(change) = self.global_vim.last_change.clone() else {
            return;
        };
        // The replay records itself without its keys, so put the original back afterwards.
        let original = change.clone();
        match change {
            VimChange::Operator(operator, keys) => {
                self.start_vim_operator(operator, None);
                for k in &keys {
                    self.complete_vim_operator(operator, &k.key, k.shift, k.key_char.as_deref());
                }
            }
            VimChange::OperatorInsert(operator, keys, text) => {
                self.start_vim_operator(operator, None);
                for k in &keys {
                    self.complete_vim_operator(operator, &k.key, k.shift, k.key_char.as_deref());
                }
                self.insert_str(&text);
                self.vim_exit_to_normal();
            }
            VimChange::Insertion(text) => {
                self.insert_str(&text);
            }
        }
        self.global_vim.last_change = Some(original);
    }

    pub(super) fn dispatch_vim_search(&mut self, pattern: &str, forward: bool) {
        // Plain text search with wraparound, not regex.
        if pattern.is_empty() {
            return;
        }
        self.global_vim.last_search = Some((pattern.to_string(), forward));
        let cursor = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.cursor)
            .unwrap_or(0);
        self.jump_to_search_match_from(pattern, forward, cursor);
    }

    pub(super) fn jump_to_search_match_from(&mut self, pattern: &str, forward: bool, from: usize) {
        // Wraps around (vim `wrapscan`).
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let content = &tab.document.content();
        let found = if forward {
            let start = char_right(content, from);
            content[start..]
                .find(pattern)
                .map(|i| start + i)
                .or_else(|| content.find(pattern))
        } else {
            content[..from]
                .rfind(pattern)
                .or_else(|| content.rfind(pattern))
        };
        if let Some(pos) = found {
            self.apply_vim_motion(false, pos);
        }
    }

    pub(super) fn vim_search_next(&mut self, reverse: bool) {
        let Some((pattern, forward)) = self.global_vim.last_search.clone() else {
            return;
        };
        let effective_forward = if reverse { !forward } else { forward };
        let cursor = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.cursor)
            .unwrap_or(0);
        self.jump_to_search_match_from(&pattern, effective_forward, cursor);
    }

    pub(super) fn vim_search_word_under_cursor(&mut self, forward: bool) {
        // Search starts past (or before) the word so it doesn't match itself.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (start, end) = text_object_word(&tab.document.content(), tab.cursor, true);
        if start == end {
            return;
        }
        let word = tab.document.content()[start..end].to_string();
        self.global_vim.last_search = Some((word.clone(), forward));
        let from = if forward { end } else { start };
        self.jump_to_search_match_from(&word, forward, from);
    }

    pub(super) fn dispatch_vim_substitute(&mut self, rest: &str) -> Result<(), String> {
        // Delimiter is always `/`; without `g`, first match per line.
        let mut parts = rest.splitn(4, '/');
        let _ = parts.next(); // text before the first '/', always empty
        let pattern = parts.next().ok_or("E486: Pattern not found")?;
        let replacement = parts.next().ok_or("E486: Pattern not found")?;
        let flags = parts.next().unwrap_or("");
        let global = flags.contains('g');
        let case_insensitive = flags.contains('i');

        let pattern_src = if case_insensitive {
            format!("(?i){}", pattern)
        } else {
            pattern.to_string()
        };
        let re = regex::Regex::new(&pattern_src).map_err(|e| format!("E486: {}", e))?;

        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return Ok(());
        };
        // Per changed paragraph: (start, end, replacement) within its text, in order.
        let content = tab.document.content();
        let mut edits = Vec::new();
        for (i, line) in content.split('\n').enumerate() {
            if tab.document.paragraphs()[i].table.is_some() {
                continue;
            }
            let limit = if global { usize::MAX } else { 1 };
            let mut line_edits = Vec::new();
            for caps in re.captures_iter(line).take(limit) {
                let m = caps.get(0).expect("group 0 is the whole match");
                let mut text = String::new();
                caps.expand(replacement, &mut text);
                if text != m.as_str() {
                    line_edits.push((m.start(), m.end(), text));
                }
            }
            if !line_edits.is_empty() {
                edits.push((i, line_edits));
            }
        }

        if !edits.is_empty() {
            self.push_undo_snapshot();
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                let paragraphs = tab.document.paragraphs_mut_slice();
                for (i, line_edits) in edits {
                    if let Some(para) = paragraphs.get_mut(i) {
                        replace_in_paragraph(para, line_edits);
                    }
                }
                tab.document.is_modified = true;
                tab.cursor = tab.cursor.min(tab.document.content().len());
                while !tab.document.content().is_char_boundary(tab.cursor) {
                    tab.cursor -= 1;
                }
                tab.selection = None;
            }
        }
        Ok(())
    }

    pub(super) fn handle_vim_replace_key(
        &mut self,
        key: &str,
        shift: bool,
        key_char: Option<&str>,
    ) {
        if key == "escape" {
            self.vim_exit_to_normal();
            return;
        }
        if key == "backspace" {
            self.vim_replace_mode_backspace();
            return;
        }
        if let Some(c) = vim_find_target_char(key, shift, key_char) {
            self.vim_replace_mode_type_char(c);
        }
    }

    pub(super) fn vim_replace_mode_type_char(&mut self, c: char) {
        // Appends at end of line.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        if self.refuse_table_in(tab.cursor, tab.cursor) {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        if tab.cursor < line_end(&tab.document.content(), tab.cursor) {
            let end = char_right(&tab.document.content(), tab.cursor);
            let cursor = tab.cursor;
            let old = self.overwrite_vim_char(cursor, end, c);
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.cursor = cursor + c.len_utf8();
                tab.vim_replaced.push((cursor, c, old));
            }
        } else {
            let cursor = tab.cursor;
            self.insert_char(c);
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                tab.vim_replaced.push((cursor, c, None));
            }
        }
    }

    /// Puts back what the last `R` keystroke overwrote; before the start of the typing, just moves
    /// left.
    fn vim_replace_mode_backspace(&mut self) {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let cursor = tab.cursor;
        let last = tab.vim_replaced.pop().filter(|(at, typed, _)| {
            at + typed.len_utf8() == cursor
                && tab.document.content().get(*at..cursor) == Some(typed.encode_utf8(&mut [0; 4]))
        });
        let Some((at, _, old)) = last else {
            tab.vim_replaced.clear();
            tab.cursor = char_left(&tab.document.content(), cursor);
            return;
        };
        self.push_undo_snapshot();
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        // Insert first: a paragraph emptied in between would lose its style.
        if let Some(old) = old {
            buffer_insert_str_with_runs(
                &mut tab.document,
                cursor,
                &old.text,
                std::slice::from_ref(&old),
            );
        }
        buffer_delete_range(&mut tab.document, at, cursor);
        tab.cursor = at;
        tab.document.is_modified = true;
    }
}

/// Replaces ordered, non-overlapping byte ranges of `para`'s text, each taking the formatting of
/// the first character it replaces.
fn replace_in_paragraph(para: &mut Paragraph, edits: Vec<(usize, usize, String)>) {
    // Back to front so earlier offsets stay valid.
    for (start, end, text) in edits.into_iter().rev() {
        let mut target = None;
        let mut pos = 0;
        for (i, run) in para.runs.iter_mut().enumerate() {
            let len = run.text.len();
            if target.is_none() && start < pos + len {
                target = Some((i, start - pos));
            }
            let (from, to) = (start.clamp(pos, pos + len), end.clamp(pos, pos + len));
            run.text.drain(from - pos..to - pos);
            pos += len;
        }
        let (i, at) = target.unwrap_or_else(|| {
            let last = para.runs.len().saturating_sub(1);
            (last, para.runs.get(last).map_or(0, |r| r.text.len()))
        });
        match para.runs.get_mut(i) {
            Some(run) if run.drawing.is_none() && run.footnote.is_none() => {
                run.text.insert_str(at, &text)
            }
            // A picture or note run holds only its object char, so the text gets its own run.
            _ => {
                let at_end = at > 0;
                let run = Run {
                    text,
                    ..Run::default()
                };
                para.runs
                    .insert((i + usize::from(at_end)).min(para.runs.len()), run);
            }
        }
    }
    para.unsupported_xml = None;
    crate::document_ops::merge_adjacent_same_format_runs(&mut para.runs);
}

/// `None` when a case mapping expands (`ß` to `SS`), so `~` keeps the original.
fn single_char(mut mapped: impl Iterator<Item = char>) -> Option<char> {
    mapped.next().filter(|_| mapped.next().is_none())
}
