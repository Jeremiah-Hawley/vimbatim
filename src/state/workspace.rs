use super::*;
use crate::app::error::AppError;
use crate::app::repository::{DocumentRepository, WorkspaceRepository};
use crate::app::store::{DocumentStore, WorkspaceFs};

pub(super) fn toggle_dir_expanded(tree: &mut [FileNode], target: &Path) {
    for node in tree {
        if let FileNode::Dir {
            path,
            expanded,
            children,
            ..
        } = node
        {
            if path == target {
                *expanded = !*expanded;
                if *expanded && children.is_empty() {
                    *children = WorkspaceFs.scan_directory(path).unwrap_or_default();
                }
                return;
            }
            toggle_dir_expanded(children, target);
        }
    }
}

pub(super) fn collect_expanded_dirs(tree: &[FileNode]) -> Vec<PathBuf> {
    let mut expanded_dirs = Vec::new();
    for node in tree {
        if let FileNode::Dir {
            path,
            expanded,
            children,
            ..
        } = node
        {
            if *expanded {
                expanded_dirs.push(path.clone());
                expanded_dirs.extend(collect_expanded_dirs(children));
            }
        }
    }
    expanded_dirs
}

pub(super) fn restore_expanded_dirs(tree: &mut [FileNode], dirs: &[PathBuf]) {
    let mut sorted = dirs.to_vec();
    sorted.sort_by_key(|path| path.components().count());
    for dir in &sorted {
        toggle_dir_expanded(tree, dir);
    }
}

/// Starts a chat's line in the session file; the others are paths.
const CHAT_ENTRY: &str = "chat:";
/// Starts the session file's last line when the window was split: how many of the tabs are the first
/// pane's, which one is on top in each pane, and the first pane's share of the width.
const SPLIT_ENTRY: &str = "split:";

fn read_split(entry: &str) -> Option<(usize, usize, usize, f32)> {
    let mut parts = entry.strip_prefix(SPLIT_ENTRY)?.split(':');
    let mut number = || parts.next()?.parse().ok();
    let (second, left, right) = (number()?, number()?, number()?);
    let ratio: f32 = parts.next()?.parse().ok()?;
    ratio.is_finite().then_some((second, left, right, ratio))
}

impl AppState {
    pub(crate) fn set_recovery_entries(&mut self, entries: Vec<RecoveryEntry>) {
        self.recovery.pending_entries = entries;
    }

    pub fn new_tab(&mut self) {
        self.push_empty_tab();
        self.show_in_focused_pane(self.workspace.tabs.len() - 1);
    }

    // ── Tabs and panes: a tab is a document in `tabs` or anything else in `views` ──

    /// Every tab, in the order shown. Positions in it are what the tab bar's functions take.
    pub fn strip(&self) -> Vec<TabId> {
        let docs = self.workspace.tabs.iter().map(|t| t.id);
        let open: Vec<TabId> = docs
            .chain(self.workspace.views.iter().map(|v| v.id))
            .collect();
        let mut strip = self.workspace.tab_order.clone();
        strip.retain(|id| open.contains(id));
        for id in open {
            if !strip.contains(&id) {
                strip.push(id);
            }
        }
        // The first pane's tabs, then the second's.
        strip.sort_by_key(|&id| self.pane_of(id) == Pane::Secondary);
        strip
    }

    /// The pane whose tabs this one is among.
    pub fn pane_of(&self, id: TabId) -> Pane {
        match self.workspace.split_view && self.workspace.second_tabs.contains(&id) {
            true => Pane::Secondary,
            false => Pane::Primary,
        }
    }

    pub fn pane_tabs(&self, pane: Pane) -> Vec<TabId> {
        let mut tabs = self.strip();
        tabs.retain(|&id| self.pane_of(id) == pane);
        tabs
    }

    pub fn strip_tabs(&self) -> Vec<StripTab> {
        let tab = |id| match self.view_kind(id) {
            Some(kind) => StripTab {
                id,
                title: match kind {
                    TabKind::Pdf(path) => {
                        let name = path.file_name().unwrap_or_default();
                        name.to_string_lossy().into_owned()
                    }
                    TabKind::Chat(_) => "AI chat".into(),
                },
                modified: false,
                kind: Some(kind.clone()),
                pane: self.pane_of(id),
                shown: self.is_on_screen(id),
            },
            None => {
                let doc = self.workspace.tabs.iter().find(|t| t.id == id);
                StripTab {
                    id,
                    title: doc.map(|t| t.title.clone()).unwrap_or_default(),
                    modified: doc.is_some_and(|t| t.document.is_modified),
                    kind: None,
                    pane: self.pane_of(id),
                    shown: self.is_on_screen(id),
                }
            }
        };
        self.strip().into_iter().map(tab).collect()
    }

    /// `None` for a document.
    pub fn view_kind(&self, id: TabId) -> Option<&TabKind> {
        let view = self.workspace.views.iter().find(|v| v.id == id);
        view.map(|v| &v.kind)
    }

    /// The tab a pane shows, of any kind.
    pub fn pane_tab_id(&self, pane: Pane) -> Option<TabId> {
        let w = &self.workspace;
        match pane {
            Pane::Primary => match w.primary_tab_id {
                Some(id) if self.view_kind(id).is_some() => Some(id),
                Some(id) if w.focused_pane == Pane::Secondary => {
                    self.tab_index(id).is_some().then_some(id)
                }
                _ => w.tabs.get(w.active_tab).map(|t| t.id),
            },
            Pane::Secondary => w.secondary_tab_id.filter(|&id| {
                w.split_view && (self.view_kind(id).is_some() || self.tab_index(id).is_some())
            }),
        }
    }

    pub fn is_on_screen(&self, id: TabId) -> bool {
        [Pane::Primary, Pane::Secondary]
            .iter()
            .any(|&p| self.pane_tab_id(p) == Some(id))
    }

    fn panes(&self) -> (Option<TabId>, Option<TabId>) {
        (
            self.pane_tab_id(Pane::Primary),
            self.pane_tab_id(Pane::Secondary),
        )
    }

    /// Position in the strip of the focused pane's tab.
    pub fn focused_position(&self) -> usize {
        let id = self.pane_tab_id(self.workspace.focused_pane);
        let strip = self.strip();
        strip.iter().position(|&t| Some(t) == id).unwrap_or(0)
    }

    /// The one place that decides what is on screen, and with it which document commands act on.
    fn set_panes(&mut self, primary: Option<TabId>, secondary: Option<TabId>, focus: Pane) {
        let focus = match secondary {
            Some(_) => focus,
            None => Pane::Primary,
        };
        let (first, second) = match focus {
            Pane::Primary => (primary, secondary),
            Pane::Secondary => (secondary, primary),
        };
        let doc = |id: Option<TabId>| id.and_then(|id| self.tab_index(id));
        let active = doc(first).or(doc(second));
        self.workspace.active_tab = active.unwrap_or(NO_DOCUMENT);
        if let Some(i) = active {
            self.workspace.last_document = Some(self.workspace.tabs[i].id);
        }
        // A tab shown in a pane is one of its tabs.
        let second = &mut self.workspace.second_tabs;
        match secondary {
            Some(id) if !second.contains(&id) => second.push(id),
            Some(_) => {}
            None => second.clear(),
        }
        second.retain(|&id| Some(id) != primary);
        self.workspace.primary_tab_id = primary;
        self.workspace.secondary_tab_id = secondary;
        self.workspace.split_view = secondary.is_some();
        self.workspace.focused_pane = focus;
    }

    /// Shows a tab in the focused pane, given what the panes showed.
    fn show_over(&mut self, panes: (Option<TabId>, Option<TabId>), id: TabId) {
        // Reading mode only shows documents.
        if self.ui.read_mode && self.view_kind(id).is_some() {
            self.ui.read_mode = false;
            self.ui.sidebar_visible = self.ui.sidebar_before_read_mode;
        }
        match self.workspace.focused_pane {
            Pane::Primary => self.set_panes(Some(id), panes.1, Pane::Primary),
            Pane::Secondary => self.set_panes(panes.0, Some(id), Pane::Secondary),
        }
        self.focus_editor();
    }

    /// Shows a document, by index in `tabs`, in the focused pane.
    pub(super) fn show_in_focused_pane(&mut self, idx: usize) {
        if let Some(id) = self.workspace.tabs.get(idx).map(|t| t.id) {
            self.show_over(self.panes(), id);
        }
    }

    /// Shows a tab in the pane it belongs to, and focuses that pane.
    pub fn switch_to(&mut self, id: TabId) {
        if !self.strip().contains(&id) {
            return;
        }
        let panes = self.panes();
        self.workspace.focused_pane = self.pane_of(id);
        self.show_over(panes, id);
        self.persist_session();
    }

    /// For a tab that is already open but was asked for again. In a pane showing an untouched blank
    /// tab, as after a split, it was wanted there.
    fn bring(&mut self, id: TabId) {
        let pane = self.workspace.focused_pane;
        let blank = self.pane_tab_id(pane).filter(|&b| self.is_blank(b));
        match blank.is_some() && self.workspace.split_view {
            true => self.move_to_pane(id, pane),
            false => self.switch_to(id),
        }
    }

    fn is_blank(&self, id: TabId) -> bool {
        self.tab_index(id)
            .is_some_and(|i| self.workspace.tabs[i].is_blank_new_tab())
    }

    /// Swaps a document for another in the same place.
    fn replace_tab(&mut self, idx: usize, tab: Tab) {
        let old = self.workspace.tabs[idx].id;
        let mut order = self.strip();
        for id in order.iter_mut().filter(|id| **id == old) {
            *id = tab.id;
        }
        self.workspace.tab_order = order;
        self.workspace.tabs[idx] = tab;
    }

    /// Opens a tab that isn't a document, or switches to it if it is open already.
    pub fn open_view(&mut self, kind: TabKind) -> TabId {
        if let Some(id) = self
            .workspace
            .views
            .iter()
            .find(|v| v.kind == kind)
            .map(|v| v.id)
        {
            self.bring(id);
            return id;
        }
        let id = TabId(self.workspace.next_tab_id);
        self.workspace.next_tab_id += 1;
        let panes = self.panes();
        let mut order = self.strip();
        // Like a document, it takes the place of an untouched blank tab.
        let blank = self
            .pane_tab_index(self.workspace.focused_pane)
            .filter(|&i| self.workspace.tabs[i].is_blank_new_tab());
        match blank {
            Some(i) => {
                let old = self.workspace.tabs.remove(i).id;
                for slot in order.iter_mut().filter(|slot| **slot == old) {
                    *slot = id;
                }
            }
            None => order.push(id),
        }
        self.workspace.tab_order = order;
        self.workspace.views.push(ViewTab { id, kind });
        self.show_over(panes, id);
        self.persist_session();
        id
    }

    /// Splits, with a tab on one side and the others on the other side.
    fn split_with(&mut self, id: TabId, side: Pane) {
        let shown = self.pane_tab_id(Pane::Primary);
        // It can't be beside itself: then the last document, else any other tab, else a new one.
        let beside = shown.filter(|&t| t != id).or_else(|| {
            let last = self.workspace.last_document;
            last.filter(|&d| d != id && self.tab_index(d).is_some())
                .or(self.strip().into_iter().find(|&t| t != id))
        });
        let beside = beside.unwrap_or_else(|| self.push_empty_tab());
        match side {
            Pane::Secondary => self.set_panes(Some(beside), Some(id), side),
            Pane::Primary => {
                self.workspace.second_tabs = self.strip();
                self.set_panes(Some(id), Some(beside), side);
            }
        }
        self.focus_editor();
        self.persist_session();
    }

    /// Moves a tab to a pane and shows it there, splitting if need be. A pane left without tabs
    /// closes.
    pub fn move_to_pane(&mut self, id: TabId, pane: Pane) {
        let from = self.pane_of(id);
        if !self.strip().contains(&id) {
            return;
        }
        if !self.workspace.split_view {
            return self.split_with(id, pane);
        }
        if from == pane {
            return self.switch_to(id);
        }
        // An untouched blank tab only held the place.
        let blank = self.pane_tab_id(pane).filter(|&b| self.is_blank(b));
        let stays = self.after_leaving(id);
        if let Some(i) = blank.and_then(|b| self.tab_index(b)) {
            self.workspace.tabs.remove(i);
        }
        match (stays, pane) {
            (None, _) => self.set_panes(Some(id), None, Pane::Primary),
            (stays, Pane::Primary) => self.set_panes(Some(id), stays, pane),
            (stays, Pane::Secondary) => self.set_panes(stays, Some(id), pane),
        }
        self.focus_editor();
        self.persist_session();
    }

    /// What its pane shows once this tab is gone: the same as now, or the next tab if this one is on
    /// top. `None` if it is the pane's only tab.
    fn after_leaving(&self, id: TabId) -> Option<TabId> {
        let pane = self.pane_of(id);
        let mut tabs = self.pane_tabs(pane);
        let at = tabs.iter().position(|&t| t == id)?;
        tabs.remove(at);
        let shown = self.pane_tab_id(pane).filter(|&t| t != id);
        shown.or(tabs.get(at).or(tabs.last()).copied())
    }

    pub fn move_to_other_pane(&mut self, id: TabId) {
        let other = match (self.workspace.split_view, self.pane_of(id)) {
            (true, Pane::Secondary) => Pane::Primary,
            _ => Pane::Secondary,
        };
        self.move_to_pane(id, other);
    }

    /// Focuses a pane so that the next file opened goes there, splitting if need be.
    pub fn make_room(&mut self, pane: Pane) {
        if self.workspace.split_view {
            self.focus_pane(pane);
        } else {
            let blank = self.push_empty_tab();
            self.split_with(blank, pane);
        }
    }

    /// Drops a dragged tab among a pane's tabs: before another one, or at the end.
    pub fn place_tab(&mut self, id: TabId, pane: Pane, before: Option<TabId>) {
        if before == Some(id) || !self.strip().contains(&id) {
            return;
        }
        if self.pane_of(id) != pane {
            self.move_to_pane(id, pane);
        }
        let strip = self.strip();
        let position = |id: TabId| strip.iter().position(|&t| t == id);
        let end = position(*self.pane_tabs(self.pane_of(id)).last().unwrap_or(&id));
        let to = before.and_then(position).or(end.map(|i| i + 1));
        if let (Some(from), Some(to)) = (position(id), to) {
            self.move_tab(from, to);
        }
        self.persist_session();
    }

    /// With no document on screen, puts the last one beside the focused tab.
    fn show_a_document(&mut self) {
        if self.workspace.tabs.get(self.workspace.active_tab).is_some() {
            return;
        }
        let focus = self.workspace.focused_pane;
        let Some(view) = self.pane_tab_id(focus) else {
            return;
        };
        if !self.workspace.split_view {
            return self.split_with(view, Pane::Secondary);
        }
        let last = self.workspace.last_document;
        let last = last.filter(|&d| self.tab_index(d).is_some());
        let doc = last.or(self.workspace.tabs.last().map(|t| t.id));
        let doc = Some(doc.unwrap_or_else(|| self.push_empty_tab()));
        match focus {
            Pane::Primary => self.set_panes(Some(view), doc, focus),
            Pane::Secondary => self.set_panes(doc, Some(view), focus),
        }
    }

    /// Focuses the document on screen, if there is one.
    pub fn focus_document(&mut self) {
        let shown = [self.workspace.focused_pane, Pane::Primary, Pane::Secondary];
        if let Some(pane) = shown
            .into_iter()
            .find(|&p| self.pane_tab_index(p).is_some())
        {
            self.focus_pane(pane);
        }
    }

    /// The open chat's conversation changed.
    /// ponytail: one chat, so one chat tab; give this the old id once there can be several.
    pub fn set_chat_id(&mut self, new: &str) -> bool {
        let chats = self
            .workspace
            .views
            .iter_mut()
            .filter_map(|v| match &mut v.kind {
                TabKind::Chat(id) if id != new => Some(id),
                _ => None,
            });
        let changed = chats.map(|id| *id = new.to_string()).count() > 0;
        if changed {
            self.persist_session();
        }
        changed
    }

    /// Takes the chat out of its tab, for the sidebar to show. `false` if it wasn't in one.
    pub fn close_chat_tab(&mut self) -> bool {
        let Some((id, _)) = self.chat_tab() else {
            return false;
        };
        if self.strip().len() == 1 {
            self.push_empty_tab();
        }
        self.close_tab_id(id);
        true
    }

    pub fn chat_tab(&self) -> Option<(TabId, &str)> {
        self.workspace.views.iter().find_map(|v| match &v.kind {
            TabKind::Chat(id) => Some((v.id, id.as_str())),
            _ => None,
        })
    }

    /// The speech doc: the marked tab if open, else the newest tab titled "speech".
    pub fn speech_tab_id(&self) -> Option<TabId> {
        let tabs: Vec<_> = self
            .workspace
            .tabs
            .iter()
            .map(|t| (t.id, t.title.as_str()))
            .collect();
        crate::speech_doc::pick_speech_tab(&tabs, self.workspace.speech_tab)
    }

    pub fn is_speech_tab(&self, id: TabId) -> bool {
        self.speech_tab_id() == Some(id)
    }

    /// Shows the speech doc in the right pane beside the active tab.
    pub fn arrange_speech_doc(&mut self) {
        let Some(sp) = self.speech_tab_id() else {
            return self.info("No speech doc yet");
        };
        let Some(active) = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.id)
        else {
            return;
        };
        if sp == active {
            return self.info("The speech doc is already the active tab");
        }
        self.set_panes(Some(active), Some(sp), Pane::Primary);
    }

    /// Toggles the active tab as the marked speech doc.
    pub fn mark_speech_doc(&mut self) {
        let Some(id) = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.id)
        else {
            return;
        };
        self.workspace.speech_tab = (self.workspace.speech_tab != Some(id)).then_some(id);
    }

    /// Opens the tab bar's "speech doc name" input.
    pub fn ask_speech_info(&mut self) {
        self.ui.speech_prompt = Some(String::new());
    }

    /// One keystroke in the speech doc name input. Enter creates the doc
    /// (an empty name cancels), Escape cancels.
    pub fn speech_prompt_key(&mut self, key: &str, ch: Option<char>) {
        let Some(mut buf) = self.ui.speech_prompt.take() else {
            return;
        };
        match key {
            "escape" => {
                self.ui.prompt_kind = PromptKind::SpeechDoc;
                return;
            }
            "enter" => {
                let kind = std::mem::take(&mut self.ui.prompt_kind);
                if buf.trim().is_empty() {
                    return;
                }
                match kind {
                    PromptKind::QuickCard => self.add_quick_card(&buf),
                    PromptKind::BlockGroup(path) => self.add_to_block_group(&buf, &path),
                    PromptKind::SpeechDoc => {
                        if let Err(e) = self.new_speech_doc(&buf, &jiff::Zoned::now().datetime()) {
                            self.apply_effect(crate::app::command::AppEffect::ShowError(format!(
                                "New speech doc failed: {e}"
                            )));
                        }
                    }
                }
                return;
            }
            "backspace" => {
                buf.pop();
            }
            "tab" => {
                if let PromptKind::BlockGroup(_) = self.ui.prompt_kind {
                    let typed = buf.trim().to_lowercase();
                    let mut groups = self.block_groups().into_iter();
                    if let Some(g) = groups.find(|g| g.to_lowercase().starts_with(&typed)) {
                        buf = g;
                    }
                }
            }
            _ => buf.extend(ch),
        }
        self.ui.speech_prompt = Some(buf);
    }

    pub fn new_speech_doc(
        &mut self,
        info: &str,
        now: &jiff::civil::DateTime,
    ) -> Result<(), AppError> {
        let dir = match self.preferences.speech_folder.as_str() {
            "" => self.workspace.working_directory.clone(),
            d => PathBuf::from(d),
        };
        let path = dir.join(crate::round_files::speech_file_name(info, now));
        // Never overwrite: a same-named file from this hour is just reopened.
        if !path.exists() {
            DocumentStore.save_new_docx(&default_paragraphs(), &path, &self.new_doc_style())?;
            self.refresh_file_tree();
        }
        self.open_file(path.clone());
        self.workspace.speech_tab = self
            .workspace
            .tabs
            .iter()
            .find(|t| t.file_path.as_ref() == Some(&path))
            .map(|t| t.id);
        Ok(())
    }

    /// Sends the selection or current section to the speech doc (at its
    /// cursor, or its end). Inside the speech doc it drops a reading marker.
    pub fn send_to_speech(&mut self, at_end: bool) {
        let active = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.id);
        let sp = self.speech_tab_id();
        if sp.is_some() && sp == active {
            let now = jiff::Zoned::now().strftime("%H:%M").to_string();
            return self.insert_reading_marker(&now);
        }
        let Some(paras) = self.copy_source() else {
            return self.info("Put the cursor in a card first");
        };
        let sp = sp.unwrap_or_else(|| {
            let id = self.push_empty_tab();
            self.workspace.tabs.last_mut().unwrap().title = "Speech".into();
            self.workspace.speech_tab = Some(id);
            id
        });
        let Some(i) = self.tab_index(sp) else { return };
        let at = if at_end {
            self.workspace.tabs[i].document.paragraphs().len()
        } else {
            self.cursor_insert_index(sp)
        };
        let n = paras.len();
        if self.insert_paragraphs_into(sp, at, paras) {
            // Park the cursor after the cards so the next send lands below.
            if !at_end {
                let t = &mut self.workspace.tabs[i];
                let p = t.document.paragraphs();
                let end: usize = p[..(at + n).min(p.len())]
                    .iter()
                    .map(|q| q.runs.iter().map(|r| r.text.len()).sum::<usize>() + 1)
                    .sum();
                t.cursor = end.min(t.document.content().len());
            }
            let title = self.workspace.tabs[i].title.clone();
            self.info(format!("Sent to {title}"));
        }
    }

    /// Inserts a red "~ Marked HH:MM ~ " run at the cursor as one undo step.
    pub fn insert_reading_marker(&mut self, time: &str) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        if self.refuse_table_edit(tab.cursor, tab.cursor) {
            return;
        }
        self.push_undo_snapshot();
        self.insert_marker_at_cursor(time);
    }

    fn insert_marker_at_cursor(&mut self, time: &str) {
        let text = crate::speech_doc::marker_text(time);
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        crate::document_ops::buffer_insert_str_with_runs(
            &mut tab.document,
            tab.cursor,
            &text,
            &[crate::speech_doc::marker_run(time)],
        );
        tab.cursor += text.len();
        tab.document.is_modified = true;
    }

    /// The folder holding the active tab's saved file, for "Open Share Room".
    pub fn share_room_folder(&self) -> Option<std::path::PathBuf> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        Some(tab.file_path.as_ref()?.parent()?.to_path_buf())
    }

    #[allow(clippy::type_complexity)]
    pub fn prepare_copy(
        &mut self,
        kind: crate::round_files::CopyKind,
    ) -> Result<
        (
            Vec<Paragraph>,
            Option<Arc<DocxOrigin>>,
            PathBuf,
            crate::docx_parser::NewDocStyle,
        ),
        String,
    > {
        use crate::round_files::{copy_path, marked_cards, read_doc, send_doc, CopyKind};
        let tab = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .ok_or("No active tab")?;
        let source = tab.file_path.as_ref().ok_or("Save the document first")?;
        let p = tab.document.paragraphs();
        let pf = &self.preferences;
        let (mut paras, prefix) = match kind {
            CopyKind::Send => (send_doc(p), &pf.send_prefix),
            CopyKind::Read => (read_doc(p, pf.cite_size_half_points), &pf.read_prefix),
            CopyKind::Marked => (marked_cards(p), &pf.marked_prefix),
        };
        if paras.is_empty() && kind == CopyKind::Marked {
            return Err("No marked cards".into());
        }
        let path = copy_path(source, prefix);
        if &path == source {
            return Err("Set a file name prefix for copies first".into());
        }
        // Copies go to other people; comments are for the author.
        for run in paras.iter_mut().flat_map(|p| &mut p.runs) {
            run.comments.clear();
        }
        Ok((paras, tab.docx_origin.clone(), path, self.new_doc_style()))
    }

    /// On a marker, removes it. Elsewhere, drops a marker at the cursor and
    /// removes the card's old one (a card holds one). One undo step.
    pub fn toggle_reading_marker(&mut self, time: &str) {
        use crate::round_files::{is_marker, marker_run_range, remove_markers};
        if self.ui.read_mode {
            self.cursor_to_read_page();
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (cursor, p) = (tab.cursor, tab.document.paragraphs());
        if tab.document.has_table_in(cursor, cursor) {
            self.refuse_table_in(cursor, cursor);
            return;
        }
        if let Some((start, end)) = marker_run_range(p, cursor) {
            self.push_undo_snapshot();
            let tab = &mut self.workspace.tabs[self.workspace.active_tab];
            crate::document_ops::buffer_delete_range(&mut tab.document, start, end);
            tab.cursor = start;
            tab.document.is_modified = true;
            return;
        }
        // Only the enclosing card's (heading 4) old marker goes; on a
        // Pocket/Hat/Block line or outside any heading, nothing is removed.
        let at =
            crate::document_ops::heading_at_or_above(p, tab.document.resolve_position(cursor).0)
                .filter(|&h| p[h].heading == 4);
        let (first, last) = at.map_or((0, 0), |h| {
            (h, crate::document_ops::section_end(p, h).unwrap_or(p.len()))
        });
        // Bytes of old markers that sit before the cursor, so it can be shifted back.
        let mut base = 0;
        let mut shift = 0;
        for (i, para) in p.iter().enumerate() {
            for r in &para.runs {
                base += r.text.len();
                if (first..last).contains(&i) && is_marker(r) && base <= cursor {
                    shift += r.text.len();
                }
            }
            base += 1;
        }
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        remove_markers(
            &mut tab.document.paragraphs_mut_slice()[first..last],
            0,
            last - first,
        );
        tab.cursor = cursor - shift;
        self.insert_marker_at_cursor(time);
    }

    /// Cuts the cursor card's body to a cite request, in place. One undo step.
    pub fn cite_request_card(&mut self) {
        let Some(h) = self.cursor_heading() else {
            return self.info("Put the cursor in a card first");
        };
        let p = self.workspace.tabs[self.workspace.active_tab]
            .document
            .paragraphs();
        let end = crate::document_ops::section_end(p, h).unwrap_or(p.len());
        let Some(cut) = (p[h].heading == 4)
            .then(|| crate::round_files::cite_request(&p[h + 1..end]))
            .flatten()
        else {
            return self.info("Nothing to cut: not a card, or 50 words or fewer");
        };
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        tab.document.edit_structure(|v| {
            v.splice(h + 1..end, cut);
        });
        tab.cursor = super::vim_motion::clamp_to_char_boundary(&tab.document.content(), tab.cursor);
        tab.selection = None;
        tab.document.is_modified = true;
    }

    /// Opens a new unsaved tab holding a cite request of every card.
    pub fn cite_request_doc(&mut self) {
        let Some(src) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let paras = crate::round_files::cite_request_doc(src.document.paragraphs());
        let title = format!("{} (cite request)", src.title);
        let id = self.push_empty_tab();
        let idx = self.tab_index(id).unwrap();
        let tab = &mut self.workspace.tabs[idx];
        tab.document.replace_paragraphs(paras);
        tab.document.is_modified = true;
        tab.title = title;
        self.show_in_focused_pane(idx);
    }

    pub(super) fn push_empty_tab(&mut self) -> TabId {
        let id = TabId(self.workspace.next_tab_id);
        self.workspace.tabs.push(Tab::new_empty(id));
        self.workspace.next_tab_id += 1;
        id
    }

    // ── Split view ───────────────────────────────

    /// Enters or leaves reading mode, resetting transient editor UI on entry.
    pub fn toggle_read_mode(&mut self) {
        let active = self.workspace.tabs.get(self.workspace.active_tab);
        let active = active.map(|t| t.id);
        if active.is_none() && !self.ui.read_mode {
            return self.info("Reading mode needs a document");
        }
        self.ui.read_mode = !self.ui.read_mode;
        if self.ui.read_mode {
            self.ui.sidebar_before_read_mode = self.ui.sidebar_visible;
            self.set_panes(active, None, Pane::Primary);
            self.ui.sidebar_visible = false;
            self.ui.read_page = None;
            self.ui.find_bar = None;
            self.ui.editor_context_menu = None;
        } else {
            self.ui.sidebar_visible = self.ui.sidebar_before_read_mode;
        }
        self.workspace.pending_focus_editor = Some(self.workspace.focused_pane);
    }

    /// `None` when the split is closed or the tab is gone.
    pub fn tab_index(&self, id: TabId) -> Option<usize> {
        self.workspace.tabs.iter().position(|tab| tab.id == id)
    }

    pub fn take_pending_editor_focus(&mut self, pane: Pane) -> bool {
        if self.workspace.pending_focus_editor == Some(pane) {
            self.workspace.pending_focus_editor = None;
            true
        } else {
            false
        }
    }

    pub fn take_pending_scroll_to_cursor(&mut self, pane: Pane) -> bool {
        let Some(idx) = self.pane_tab_index(pane) else {
            return false;
        };
        std::mem::take(&mut self.workspace.tabs[idx].pending_scroll_to_cursor)
    }

    pub fn take_pending_reveal_cursor(&mut self, pane: Pane) -> bool {
        self.pane_tab_index(pane)
            .is_some_and(|i| std::mem::take(&mut self.workspace.tabs[i].pending_reveal_cursor))
    }

    pub fn dismiss_unsupported_banner(&mut self, pane: Pane) {
        if let Some(idx) = self.pane_tab_index(pane) {
            self.workspace.tabs[idx].banner_dismissed = true;
        }
    }

    pub fn end_split_drag(&mut self) -> bool {
        let dragged = std::mem::take(&mut self.workspace.split_dragging);
        if dragged {
            self.persist_session();
        }
        dragged
    }

    pub fn even_split(&mut self) {
        self.workspace.split_ratio = 0.5;
        self.persist_session();
    }

    /// Where the panes start in the window: after the sidebar, when one is showing.
    pub fn panes_left(&self) -> f32 {
        let timer = self.preferences.timer_panel_enabled && self.sidebar_mode == SidebarMode::Timer;
        if self.ui.timer.visible || (timer && self.ui.sidebar_visible) {
            self.sidebar_width.max(280.0)
        } else if self.ui.sidebar_visible {
            self.sidebar_width
        } else {
            0.0
        }
    }

    pub fn update_split_drag(&mut self, ratio: f32) -> bool {
        if self.workspace.split_ratio == ratio && self.workspace.split_dragging {
            return false;
        }
        self.workspace.split_ratio = ratio;
        self.workspace.split_dragging = true;
        true
    }

    /// The document a pane shows, as an index in `tabs`; `None` when it shows something else.
    pub fn pane_tab_index(&self, pane: Pane) -> Option<usize> {
        // Reading mode shows the first pane's document as two pages.
        let pane = match self.ui.read_mode {
            true => Pane::Primary,
            false => pane,
        };
        self.pane_tab_id(pane).and_then(|id| self.tab_index(id))
    }

    pub fn focus_pane(&mut self, pane: Pane) {
        let (primary, secondary) = self.panes();
        if pane == Pane::Secondary && (self.ui.read_mode || secondary.is_none()) {
            return;
        }
        self.set_panes(primary, secondary, pane);
        self.focus_editor();
    }

    /// Splits with a new blank tab. Already split, it only focuses the second pane.
    pub fn open_split(&mut self) {
        self.make_room(Pane::Secondary);
    }

    /// The Split button. A PDF or a chat goes beside the last document; beside a document goes a
    /// blank tab.
    pub fn toggle_split(&mut self) {
        let shown = self.pane_tab_id(Pane::Primary);
        match shown.filter(|&id| self.view_kind(id).is_some()) {
            _ if self.workspace.split_view => self.close_split(),
            Some(view) => self.split_with(view, Pane::Secondary),
            None => self.open_split(),
        }
    }

    /// Puts all tabs back in one pane. The focused tab stays on screen, unless it is an untouched
    /// blank one: those go away.
    pub fn close_split(&mut self) {
        let (Some(primary), Some(secondary)) = self.panes() else {
            return;
        };
        let (keep, other) = match self.workspace.focused_pane {
            Pane::Primary => (primary, secondary),
            Pane::Secondary => (secondary, primary),
        };
        let (keep, other) = match self.is_blank(keep) {
            true => (other, keep),
            false => (keep, other),
        };
        let blank = self.tab_index(other).filter(|_| self.is_blank(other));
        if let Some(i) = blank {
            self.workspace.tabs.remove(i);
        }
        self.set_panes(Some(keep), None, Pane::Primary);
        self.focus_editor();
        self.persist_session();
    }

    /// Opens a PDF in a tab of its own.
    pub fn open_pdf(&mut self, path: PathBuf) {
        self.workspace.pdf_requests += 1;
        self.open_view(TabKind::Pdf(path));
    }

    /// Puts text selected in the PDF at the document's cursor. `runs` has its marks, or is empty.
    pub fn insert_from_pdf(&mut self, text: &str, runs: &[crate::document::Run]) {
        self.show_a_document();
        if runs.is_empty() {
            self.paste_text(text);
        } else {
            let mut runs = runs.to_vec();
            for run in &mut runs {
                run.text = self.condensed_for_paste(&run.text);
            }
            self.insert_str_with_runs(&self.condensed_for_paste(text), &runs);
        }
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.pending_reveal_cursor = true;
        }
        self.focus_document();
    }

    /// Gives the keyboard to the focused pane.
    pub fn focus_editor(&mut self) {
        self.workspace.pending_focus_editor = Some(self.workspace.focused_pane);
    }

    pub fn switch_active_pane(&mut self) {
        let other = match self.workspace.focused_pane {
            Pane::Primary => Pane::Secondary,
            Pane::Secondary => Pane::Primary,
        };
        self.focus_pane(other);
    }

    /// Synchronous compatibility path for tests and non-GPUI callers.
    pub fn open_file(&mut self, path: PathBuf) {
        let result = DocumentStore.load_document(&path);
        self.complete_open_file(path, result);
    }

    /// Opens `path` without leaving the tab the user is working in.
    pub fn open_file_in_background(&mut self, path: PathBuf) {
        let prev = self.pane_tab_id(self.workspace.focused_pane);
        self.open_file(path);
        if let Some(id) = prev {
            self.switch_to(id);
        }
    }

    /// Applies a document load result on the UI thread.
    pub fn complete_open_file(
        &mut self,
        path: PathBuf,
        result: Result<(Vec<Paragraph>, DocxOrigin), crate::app::error::AppError>,
    ) {
        // Every way of opening a file ends here or in `complete_open_file_in_current_tab`.
        if is_pdf(&path) {
            self.open_pdf(path);
            return;
        }
        // Only .docx (guarded here since `:e` also reaches this). Unparseable files open detached.
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("docx"))
        {
            let message = format!("Not a .docx file: {}", path.display());
            log_line(&format!("[open] {message}"));
            self.apply_effect(crate::app::command::AppEffect::ShowError(message));
            return;
        }
        let open = self.workspace.tabs.iter();
        let mut open = open.filter(|t| t.file_path.as_deref() == Some(&path));
        if let Some(id) = open.next().map(|t| t.id) {
            self.bring(id);
            return;
        }
        let load_error = result.as_ref().err().cloned();
        let tab = tab_from_loaded_docx(TabId(self.workspace.next_tab_id), &path, result);
        self.workspace.next_tab_id += 1;
        if let Some(error) = load_error {
            self.apply_effect(crate::app::command::AppEffect::ReportError(error));
        }
        if tab.opened_detached {
            self.apply_effect(crate::app::command::AppEffect::ShowError(format!(
                "Could not open {}; it was opened as a detached blank document.",
                path.display()
            )));
        }

        // Reuse an untouched blank tab, in place so other indices stay valid.
        let reuse = self
            .pane_tab_index(self.workspace.focused_pane)
            .filter(|&i| {
                self.workspace
                    .tabs
                    .get(i)
                    .is_some_and(|t| t.is_blank_new_tab())
            });
        match reuse {
            Some(idx) => {
                self.replace_tab(idx, tab);
                self.show_in_focused_pane(idx);
            }
            None => {
                self.workspace.tabs.push(tab);
                self.show_in_focused_pane(self.workspace.tabs.len() - 1);
            }
        }
        self.persist_session();
    }

    pub fn save_active_tab(&mut self) -> Result<(), String> {
        self.save_tab(self.workspace.active_tab)
    }

    /// Re-points the tab; `is_modified` is forced so the save isn't skipped.
    pub fn save_active_tab_as(&mut self, path: PathBuf) -> Result<(), String> {
        self.save_tab_as(self.workspace.active_tab, path)
    }

    /// By index: the file dialog is async and `active_tab` may move.
    pub fn prepare_save_as(
        &mut self,
        idx: usize,
        path: PathBuf,
    ) -> Result<
        Option<(
            TabId,
            Vec<Paragraph>,
            Option<Arc<DocxOrigin>>,
            PathBuf,
            crate::docx_parser::NewDocStyle,
        )>,
        String,
    > {
        let path = with_docx_extension(&path);
        let (tab_id, paragraphs, origin) = {
            let tab = self.workspace.tabs.get_mut(idx).ok_or("No active tab")?;
            if tab.is_saving {
                return Ok(None);
            }
            tab.is_saving = true;
            tab.saving_version = Some(tab.document.content_version);
            (
                tab.id,
                tab.document.paragraphs().to_vec(),
                tab.docx_origin.clone(),
            )
        };
        Ok(Some((
            tab_id,
            paragraphs,
            origin,
            path,
            self.new_doc_style(),
        )))
    }

    pub fn save_tab_as(&mut self, idx: usize, path: PathBuf) -> Result<(), String> {
        // Core synchronous save-as for non-GPUI paths
        let Some((tab_id, paragraphs, origin, path, doc_style)) =
            self.prepare_save_as(idx, path)?
        else {
            return Ok(());
        };
        let save_started = Instant::now();
        let result = DocumentStore::save_document(&paragraphs, origin.as_deref(), &path, doc_style);

        let elapsed = save_started.elapsed();
        self.complete_save(tab_id, Some(path), result.clone(), elapsed);

        result.map_err(|e| format!("Save failed: {e}"))
    }

    pub fn prepare_save(
        &mut self,
        idx: usize,
    ) -> Result<
        Option<(
            TabId,
            Vec<Paragraph>,
            Option<Arc<DocxOrigin>>,
            PathBuf,
            crate::docx_parser::NewDocStyle,
        )>,
        String,
    > {
        let mut conflict_note = None;
        let (tab_id, paragraphs, origin, path) = {
            let tab = self.workspace.tabs.get_mut(idx).ok_or("No active tab")?;
            let Some(path) = tab.file_path.clone() else {
                if tab.opened_detached {
                    tab.banner_dismissed = false;
                }
                return Ok(None); // nothing to save yet
            };
            if tab.is_saving || !tab.document.is_modified {
                return Ok(None);
            }
            tab.is_saving = true;
            tab.saving_version = Some(tab.document.content_version);
            let mut path = path;
            // Changed on disk since we opened/saved it: write a conflicted copy, never the file.
            if crate::file_safety::is_conflict(
                tab.disk_stamp,
                crate::file_safety::disk_stamp(&path),
            ) {
                let date = jiff::Zoned::now().strftime("%Y-%m-%d").to_string();
                path = crate::file_safety::conflict_copy_path(&path, &date, |p| p.exists());
                tab.file_path = Some(path.clone());
                tab.document.saved = None;
                tab.title = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into();
                tab.disk_stamp = None;
                conflict_note = Some(tab.title.clone());
            }
            (
                tab.id,
                tab.document.paragraphs().to_vec(),
                tab.docx_origin.clone(),
                path,
            )
        };
        if let Some(name) = conflict_note {
            self.info(format!(
                "File changed on disk; saved a conflicted copy: {name}"
            ));
        }
        Ok(Some((
            tab_id,
            paragraphs.to_vec(),
            origin,
            path,
            self.new_doc_style(),
        )))
    }

    pub fn complete_save(
        &mut self,
        tab_id: TabId,
        save_as_path: Option<PathBuf>,
        result: Result<(), crate::app::error::AppError>,
        elapsed: Duration,
    ) {
        match result {
            Ok(()) => {
                let save_as = save_as_path.is_some();
                if let Some(tab) = self.workspace.tabs.iter_mut().find(|t| t.id == tab_id) {
                    if let Some(path) = save_as_path {
                        tab.file_path = Some(path.clone());
                        tab.title = path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("Untitled")
                            .to_string();
                    }
                    if let Some(p) = &tab.file_path {
                        self.auto_open_seen.insert(p.clone());
                    }
                    tab.disk_stamp = tab
                        .file_path
                        .as_deref()
                        .and_then(crate::file_safety::disk_stamp);
                    let saved_version = tab.saving_version.take();
                    tab.is_saving = false;
                    tab.recovered = false;
                    if saved_version == Some(tab.document.content_version) {
                        tab.document.is_modified = false;
                        tab.last_snapshot_version = tab.document.content_version;
                        crate::recovery::delete_snapshot(tab_id);
                    } else {
                        tab.document.is_modified = true;
                    }
                    // The file now holds what was saved, which may not be the current text.
                    tab.document.saved = None;
                    log_save_cost(tab.document.paragraphs(), elapsed);
                }
                if save_as {
                    self.persist_session();
                }
            }
            Err(e) => {
                if let Some(tab) = self.workspace.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.is_saving = false;
                    tab.saving_version = None;
                    // Not due again until the next edit: no retry loop every tick.
                    tab.document.last_change_at = None;
                }
                self.apply_effect(crate::app::command::AppEffect::ReportError(e));
            }
        }
    }

    /// Tabs whose idle, unsaved edits should be autosaved now.
    pub fn autosave_due(&self, now: Instant) -> Vec<TabId> {
        let every = Duration::from_secs(self.preferences.autosave_seconds.into());
        self.workspace
            .tabs
            .iter()
            .filter(|t| {
                crate::file_safety::needs_autosave(
                    t.file_path.is_some(),
                    t.document.is_modified,
                    t.is_saving || t.recovered,
                    t.document.last_change_at,
                    now,
                    every,
                )
            })
            .map(|t| t.id)
            .collect()
    }

    /// Recover Previous Version: lists the active file's saved versions.
    pub fn show_version_list(&mut self) {
        let Some(path) = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| t.file_path.clone())
        else {
            return self.info("Save the document first");
        };
        self.ui.version_list = Some(crate::file_safety::list_versions(
            &self.versions_root,
            &path,
        ));
    }

    /// Opens a row of the version list, then closes the list.
    pub fn open_listed_version(&mut self, version: &Path) {
        let title = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        self.ui.version_list = None;
        self.open_version_copy(version, &title);
    }

    pub fn close_version_list(&mut self) {
        self.ui.version_list = None;
    }

    /// Opens a saved version as a new unsaved tab, so it can't overwrite the file.
    pub fn open_version_copy(&mut self, version: &Path, original_title: &str) {
        let (paras, origin) = match DocumentStore.load_document(version) {
            Ok(r) => r,
            Err(e) => return self.apply_effect(crate::app::command::AppEffect::ReportError(e)),
        };
        let stamp = version.file_stem().unwrap_or_default().to_string_lossy();
        let title = crate::file_safety::version_title(original_title, &stamp);
        let id = self.push_empty_tab();
        let idx = self.tab_index(id).unwrap();
        let tab = &mut self.workspace.tabs[idx];
        tab.document.replace_paragraphs(paras);
        tab.docx_origin = Some(Arc::new(origin));
        tab.document.is_modified = true;
        tab.title = title;
        self.show_in_focused_pane(idx);
    }

    pub fn save_tab(&mut self, idx: usize) -> Result<(), String> {
        let Some((tab_id, paragraphs, origin, path, doc_style)) = self.prepare_save(idx)? else {
            return Ok(());
        };
        crate::file_safety::snapshot_before_save(
            &self.versions_root,
            &path,
            self.preferences.keep_versions as usize,
        );
        let save_started = Instant::now();
        let result = DocumentStore::save_document(&paragraphs, origin.as_deref(), &path, doc_style);

        let elapsed = save_started.elapsed();
        self.complete_save(tab_id, None, result.clone(), elapsed);

        result.map_err(|e| format!("Save failed: {e}"))
    }

    pub fn session_path(&self) -> PathBuf {
        self.settings_path.with_file_name("session.txt")
    }

    /// Records the open tabs that can be opened again, and which one is active.
    pub fn persist_session(&self) {
        let entry = |id: &TabId| {
            let entry = match self.view_kind(*id) {
                Some(TabKind::Pdf(path)) => path.clone(),
                Some(TabKind::Chat(chat)) => PathBuf::from(format!("{CHAT_ENTRY}{chat}")),
                None => {
                    let tab = &self.workspace.tabs[self.tab_index(*id)?];
                    tab.file_path.clone()?
                }
            };
            Some((*id, entry))
        };
        let entries: Vec<_> = self.strip().iter().filter_map(entry).collect();
        let focused = self.pane_tab_id(self.workspace.focused_pane);
        let active = entries.iter().position(|(id, _)| Some(*id) == focused);
        let active = active.unwrap_or(0);
        // A tab on top that has no file is skipped: then the pane's first one stands in.
        let second = entries.iter().map(|(id, _)| self.pane_of(*id));
        let second = second.take_while(|&p| p == Pane::Primary).count();
        let split = (0 < second && second < entries.len()).then(|| {
            let at = |pane, first| {
                let shown = self.pane_tab_id(pane);
                let at = entries.iter().position(|(id, _)| Some(*id) == shown);
                at.unwrap_or(first)
            };
            let (left, right) = (at(Pane::Primary, 0), at(Pane::Secondary, second));
            let ratio = self.workspace.split_ratio;
            PathBuf::from(format!("{SPLIT_ENTRY}{second}:{left}:{right}:{ratio}"))
        });
        let paths = entries.into_iter().map(|(_, path)| path);
        let paths: Vec<PathBuf> = paths.chain(split).collect();
        // ponytail: best-effort; a failed write just means no session next launch.
        let _ = std::fs::write(
            self.session_path(),
            crate::file_safety::write_session(&paths, active),
        );
    }

    /// Reopens last session's files; missing ones are skipped with one note.
    pub fn restore_session(&mut self) {
        let Ok(text) = std::fs::read_to_string(self.session_path()) else {
            return;
        };
        let (mut paths, active) = crate::file_safety::read_session(&text);
        let split = paths.last().and_then(|p| read_split(p.to_str()?));
        if split.is_some() {
            paths.pop();
        }
        fn chat(p: &Path) -> Option<&str> {
            p.to_str()?.strip_prefix(CHAT_ENTRY)
        }
        let mut missing = 0;
        let mut opened: Vec<Option<TabId>> = Vec::new();
        // The window waits for these, so read them all at once.
        let files: Vec<_> = std::thread::scope(|scope| {
            let read = |p: &PathBuf| p.exists().then(|| DocumentStore.load_document(p));
            let reading: Vec<_> = paths.iter().map(|p| scope.spawn(move || read(p))).collect();
            let done = reading.into_iter().map(|file| file.join());
            done.map(|file| file.ok().flatten()).collect()
        });
        for (p, file) in paths.iter().zip(files) {
            match (chat(p), file) {
                (Some(id), _) => drop(self.open_view(TabKind::Chat(id.into()))),
                (None, Some(loaded)) => self.complete_open_file(p.clone(), loaded),
                (None, None) => {
                    missing += 1;
                    opened.push(None);
                    continue;
                }
            }
            opened.push(self.pane_tab_id(Pane::Primary));
        }
        if let Some(id) = opened.get(active).copied().flatten() {
            self.switch_to(id);
        }
        if let Some((second, left, right, ratio)) = split.filter(|s| s.0 < opened.len()) {
            let top = |at: usize, all: &[Option<TabId>]| {
                let top = opened.get(at).copied().flatten();
                top.or(all.iter().copied().flatten().next())
            };
            let (first, rest) = opened.split_at(second);
            let tops = top(left, first).zip(top(right, rest));
            // The same tab twice means a file that didn't open.
            if let Some((left, right)) = tops.filter(|(left, right)| left != right) {
                self.workspace.second_tabs = rest.iter().copied().flatten().collect();
                let focus = match active < second {
                    true => Pane::Primary,
                    false => Pane::Secondary,
                };
                self.set_panes(Some(left), Some(right), focus);
                self.workspace.split_ratio = clamp_split_ratio(ratio);
            }
        }
        if !paths.is_empty() {
            self.persist_session();
        }
        if missing > 0 {
            self.info(format!(
                "{missing} file(s) from your last session no longer exist"
            ));
        }
    }

    /// Opens the salvaged text of the active tab's damaged file as a new unsaved tab.
    pub fn open_repaired_copy(&mut self) {
        let Some(path) = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| t.damaged_path.clone())
        else {
            return;
        };
        let Some(lines) = std::fs::read(&path)
            .ok()
            .and_then(|b| crate::file_safety::salvage_text(&b))
        else {
            return self.info("Couldn't recover any text");
        };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let paras = lines
            .iter()
            .map(|l| Paragraph {
                runs: vec![crate::document::Run {
                    text: l.clone(),
                    ..Default::default()
                }]
                .into(),
                ..Default::default()
            })
            .collect();
        let id = self.push_empty_tab();
        let idx = self.tab_index(id).unwrap();
        let tab = &mut self.workspace.tabs[idx];
        tab.document.replace_paragraphs(paras);
        tab.document.is_modified = true;
        tab.title = format!("{stem} (repaired)");
        self.show_in_focused_pane(idx);
    }

    /// By position in the strip. The last tab stays open.
    pub fn close_tab(&mut self, position: usize) {
        let strip = self.strip();
        if strip.len() <= 1 || position >= strip.len() {
            return;
        }
        let id = strip[position];
        let pane = self.pane_of(id);
        let stays = self.after_leaving(id);
        let (primary, secondary) = self.panes();
        match self.tab_index(id) {
            Some(idx) => self.drop_document(idx),
            None => {
                self.workspace.views.retain(|v| {
                    if let (true, TabKind::Pdf(path)) = (v.id == id, &v.kind) {
                        self.workspace.closed_tabs.push(path.clone());
                    }
                    v.id != id
                });
            }
        }
        let focus = self.workspace.focused_pane;
        match (stays, pane) {
            (Some(_), Pane::Primary) => self.set_panes(stays, secondary, focus),
            (Some(_), Pane::Secondary) => self.set_panes(primary, stays, focus),
            // That was the pane's last tab, so the pane closes.
            (None, Pane::Primary) => self.set_panes(secondary, None, focus),
            (None, Pane::Secondary) => self.set_panes(primary, None, focus),
        }
        self.focus_editor();
        self.persist_session();
    }

    fn close_tab_id(&mut self, id: TabId) {
        if let Some(position) = self.strip().iter().position(|&t| t == id) {
            self.close_tab(position);
        }
    }

    /// Takes a closed document off the list. `close_tab` sorts out the panes.
    fn drop_document(&mut self, idx: usize) {
        // A deliberately closed tab has no unsaved work worth recovering.
        let closed_id = self.workspace.tabs.get(idx).map(|t| t.id);
        if let Some(id) = closed_id {
            crate::recovery::delete_snapshot(id);
        }
        // Only a file-backed tab can be reopened — a blank "New Tab" has
        // nothing on disk for `reopen_closed_tab` to load back.
        if let Some(path) = self
            .workspace
            .tabs
            .get(idx)
            .and_then(|t| t.file_path.clone())
        {
            self.workspace.closed_tabs.push(path);
        }
        // M10: a file "New File" just made, never typed in, is removed. The
        // file on disk must also be empty (a save may have outlived an undo).
        if let Some(t) = self.workspace.tabs.get(idx).filter(|t| t.created_empty) {
            let path = t.file_path.clone();
            let untouched = !crate::document_ops::has_any_text(t.document.paragraphs());
            if let Some(path) = path.filter(|_| untouched) {
                if crate::docx_parser::parse_docx(&path)
                    .is_ok_and(|(p, _)| !crate::document_ops::has_any_text(&p))
                {
                    let _ = std::fs::remove_file(&path);
                    self.workspace.closed_tabs.retain(|p| p != &path);
                    self.refresh_file_tree();
                }
            }
        }
        self.workspace.tabs.remove(idx);
    }

    /// Reopens the most recently closed file.
    pub fn reopen_closed_tab(&mut self) {
        if let Some(path) = self.workspace.closed_tabs.pop() {
            self.open_file(path);
        }
    }

    fn is_dirty(&self, id: TabId) -> bool {
        self.tab_index(id)
            .is_some_and(|i| self.workspace.tabs[i].document.is_modified)
    }

    /// By position in the strip. Asks first if dirty.
    pub fn request_close_tab(&mut self, position: usize) {
        match self.strip().get(position) {
            Some(&id) if self.is_dirty(id) => {
                self.ui.pending_close = Some(PendingClose::Tab(id));
            }
            _ => self.close_tab(position),
        }
    }

    /// Closes the clean tabs right away, then asks about each unsaved one in turn.
    fn close_tab_range(&mut self, range: std::ops::Range<usize>) {
        let strip = self.strip();
        let Some(ids) = strip.get(range) else {
            return;
        };
        self.ui.close_queue.clear();
        for &id in ids {
            match self.is_dirty(id) {
                true => self.ui.close_queue.push(id),
                false => self.close_tab_id(id),
            }
        }
        self.ask_next_close();
    }

    fn ask_next_close(&mut self) {
        while !self.ui.close_queue.is_empty() {
            let id = self.ui.close_queue.remove(0);
            if self.workspace.tabs.iter().any(|t| t.id == id) {
                self.ui.pending_close = Some(PendingClose::Tab(id));
                return;
            }
        }
    }

    /// Of the same pane.
    pub fn close_tabs_to_right(&mut self, idx: usize) {
        let first = self.pane_range(idx);
        self.close_tab_range(idx + 1..first.end.max(idx + 1));
    }

    /// Of the same pane.
    pub fn close_tabs_to_left(&mut self, idx: usize) {
        let first = self.pane_range(idx);
        self.close_tab_range(first.start.min(idx)..idx);
    }

    /// The positions of the tabs in the same pane as the one at `position`.
    fn pane_range(&self, position: usize) -> std::ops::Range<usize> {
        let strip = self.strip();
        let first = self.pane_tabs(Pane::Primary).len();
        match strip.get(position).map(|&id| self.pane_of(id)) {
            Some(Pane::Primary) => 0..first,
            Some(Pane::Secondary) => first..strip.len(),
            None => position..position,
        }
    }

    /// Clean: `pending_close` returns to `None` and the caller quits.
    pub fn request_close_app(&mut self) {
        self.ui.close_queue.clear();
        self.ui.pending_close = Some(PendingClose::App);
        if !self.workspace.tabs.iter().any(|t| t.document.is_modified) {
            self.confirm_close_discard();
        }
    }

    /// `false` if any tab couldn't be persisted (no path or write error); those stay open.
    pub fn confirm_close_save(&mut self) -> bool {
        match self.ui.pending_close.take() {
            Some(PendingClose::Tab(id)) => {
                let Some(idx) = self.workspace.tabs.iter().position(|tab| tab.id == id) else {
                    return true;
                };
                let _ = self.save_tab(idx);
                let persisted = self
                    .workspace
                    .tabs
                    .get(idx)
                    .map(|t| !t.document.is_modified)
                    .unwrap_or(true);
                if persisted {
                    self.close_tab_id(id);
                    self.ask_next_close();
                } else {
                    // This tab needs attention before any more questions.
                    self.ui.close_queue.clear();
                }
                persisted
            }
            Some(PendingClose::App) => {
                for idx in 0..self.workspace.tabs.len() {
                    let _ = self.save_tab(idx);
                }
                self.workspace.tabs.iter().all(|t| !t.document.is_modified)
            }
            None => true,
        }
    }

    pub fn confirm_close_discard(&mut self) {
        match self.ui.pending_close.take() {
            Some(PendingClose::Tab(id)) => {
                self.close_tab_id(id);
                self.ask_next_close();
            }
            Some(PendingClose::App) => {
                // Deliberately discarded changes shouldn't be offered for recovery.
                for tab in &self.workspace.tabs {
                    crate::recovery::delete_snapshot(tab.id);
                }
            }
            None => {}
        }
    }

    /// Backs out of a pending close (Cancel button, or the confirm dialog's
    /// backdrop click) — leaves everything untouched.
    pub fn cancel_close(&mut self) {
        self.ui.pending_close = None;
        self.ui.close_queue.clear();
    }

    pub fn open_font_import_modal(&mut self) {
        self.ui.font_import_modal_open = true;
    }

    /// Cancel button, or backdrop click, on the "Add Font" popup.
    pub fn close_font_import_modal(&mut self) {
        self.ui.font_import_modal_open = false;
    }

    pub fn remove_imported_font(&mut self, name: &str) {
        let _ = crate::font_import::remove(name);
    }

    /// The dirty tabs, flattened for the panic hook.
    pub fn dirty_tab_snapshots(&self) -> Vec<TabSnapshot> {
        let doc_style = self.new_doc_style();
        self.workspace
            .tabs
            .iter()
            .filter(|t| t.document.is_modified)
            .map(|t| TabSnapshot {
                id: t.id,
                paragraphs: t.document.paragraphs().to_vec(),
                origin: t.docx_origin.clone(),
                file_path: t.file_path.clone(),
                title: t.title.clone(),
                doc_style,
            })
            .collect()
    }

    pub fn discard_recovery(&mut self) {
        if self.recovery.pending_entries.is_empty() {
            return;
        }
        let entry = self.recovery.pending_entries.remove(0);
        crate::recovery::delete_entry(&entry);
    }

    /// Peek without popping, so a cancelled picker keeps the entry.
    pub fn take_recovery_for_save_as(&mut self) -> Option<RecoveryEntry> {
        self.recovery.pending_entries.first().cloned()
    }

    /// A file copy: the snapshot is already a valid .docx.
    pub fn complete_recovery_save_as(
        &mut self,
        entry: &RecoveryEntry,
        dest: &Path,
    ) -> Result<(), String> {
        let dest = with_docx_extension(dest);
        std::fs::copy(&entry.snapshot, &dest).map_err(|e| format!("Save failed: {e}"))?;
        self.finish_recovery_save_as(entry)
    }

    /// Applies the UI-state half of an already completed recovery copy.
    /// The copy itself belongs on the background executor.
    pub fn finish_recovery_save_as(&mut self, entry: &RecoveryEntry) -> Result<(), String> {
        self.recovery
            .pending_entries
            .retain(|e| e.snapshot != entry.snapshot);
        crate::recovery::delete_entry(entry);
        Ok(())
    }

    /// Reopens with the recovered changes unsaved; the original path isn't re-validated.
    pub fn resume_recovery(&mut self) {
        let Some(entry) = self.take_recovery_for_resume() else {
            return;
        };
        self.complete_recovery_resume(
            entry.clone(),
            parse_docx(&entry.snapshot).map_err(|e| e.to_string()),
        );
    }

    /// Removes the next pending recovery entry before its snapshot is parsed
    /// off the UI thread.
    pub fn take_recovery_for_resume(&mut self) -> Option<RecoveryEntry> {
        (!self.recovery.pending_entries.is_empty()).then(|| self.recovery.pending_entries.remove(0))
    }

    /// Applies a completed recovery parse on the UI thread.
    pub fn complete_recovery_resume(
        &mut self,
        entry: RecoveryEntry,
        result: Result<(Vec<Paragraph>, DocxOrigin), String>,
    ) {
        let Ok((paragraphs, origin)) = result else {
            crate::recovery::delete_entry(&entry);
            self.apply_effect(crate::app::command::AppEffect::ShowError(
                "Could not restore the recovery snapshot.".into(),
            ));
            return;
        };

        // restore_session may already have reopened this file: resume into that tab.
        let existing = entry.original_path.as_ref().and_then(|p| {
            self.workspace
                .tabs
                .iter()
                .position(|t| t.file_path.as_ref() == Some(p))
        });
        let mut tab = match (existing, &entry.original_path) {
            (Some(i), _) => self.workspace.tabs.remove(i),
            (None, Some(path)) => Tab::from_path(TabId(self.workspace.next_tab_id), path.clone()),
            // Never-saved tab: reopen untitled, exactly as it was pre-crash.
            (None, None) => Tab::new_empty(TabId(self.workspace.next_tab_id)),
        };
        tab.document.replace_paragraphs(paragraphs);
        tab.docx_origin = Some(Arc::new(origin));
        if entry.original_path.is_none() {
            tab.title = entry.title.clone();
        }
        // The whole point of Resume: changes are present but unsaved.
        tab.document.is_modified = true;
        // Bump the version or the recovered tab counts as already snapshotted, though its only
        // snapshot is about to be deleted.
        tab.document.content_version += 1;
        tab.document.last_edit_at = Some(Instant::now());
        tab.recovered = true;

        let idx = match existing {
            Some(i) => {
                self.workspace.tabs.insert(i, tab);
                i
            }
            None => {
                self.workspace.next_tab_id += 1;
                self.workspace.tabs.push(tab);
                self.workspace.tabs.len() - 1
            }
        };
        match existing {
            Some(_) => self.switch_to(self.workspace.tabs[idx].id),
            None => self.show_in_focused_pane(idx),
        }

        crate::recovery::delete_entry(&entry);
    }

    /// By positions in the strip. `to` is insert-before, so the length means the end.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        let mut strip = self.strip();
        if from == to || from >= strip.len() || to > strip.len() {
            return;
        }
        let id = strip.remove(from);
        // Taking it out moved everything after it left by one.
        strip.insert(if from < to { to - 1 } else { to }, id);
        let active = self.workspace.tabs.get(self.workspace.active_tab);
        let active = active.map(|t| t.id);
        // Documents stay in the same order in both lists.
        let place = |t: &Tab| strip.iter().position(|&id| id == t.id);
        self.workspace.tabs.sort_by_key(place);
        if let Some(i) = active.and_then(|id| self.tab_index(id)) {
            self.workspace.active_tab = i;
        }
        self.workspace.tab_order = strip;
    }

    /// By position in the strip.
    pub fn set_active_tab(&mut self, position: usize) {
        if let Some(&id) = self.strip().get(position) {
            self.switch_to(id);
        }
    }

    /// Among the focused pane's tabs, wrapping around.
    fn step_tab(&mut self, by: isize) {
        let pane = self.workspace.focused_pane;
        let tabs = self.pane_tabs(pane);
        let at = tabs.iter().position(|&t| Some(t) == self.pane_tab_id(pane));
        let to = at.unwrap_or(0).checked_add_signed(tabs.len() as isize + by);
        if let Some(&id) = to.and_then(|to| tabs.get(to % tabs.len().max(1))) {
            self.switch_to(id);
        }
    }

    pub fn next_tab(&mut self) {
        self.step_tab(1);
    }

    pub fn prev_tab(&mut self) {
        self.step_tab(-1);
    }

    pub fn rename_tab(&mut self, id: TabId, new_title: String) {
        if new_title.trim().is_empty() {
            return;
        }
        if let Some(tab) = self.workspace.tabs.iter_mut().find(|t| t.id == id) {
            tab.title = new_title;
        }
    }

    pub fn toggle_directory_expanded(&mut self, path: &Path) {
        toggle_dir_expanded(&mut self.workspace.file_tree, path);
        let expanded = collect_expanded_dirs(&self.workspace.file_tree);
        let _ = save_expanded_dirs(&self.settings_path, &expanded);
    }

    pub fn complete_recovery_snapshot(&mut self, tab_id: TabId, version: u64, cost: Duration) {
        match self.workspace.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            Some(tab) if tab.document.is_modified => {
                tab.last_snapshot_version = version;
                tab.last_snapshot_cost = Some(cost);
            }
            _ => crate::recovery::delete_snapshot(tab_id),
        }
    }

    pub fn complete_file_tree_scan(&mut self, directory: &PathBuf, mut file_tree: Vec<FileNode>) {
        if &self.workspace.working_directory != directory {
            return;
        }
        let expanded = collect_expanded_dirs(&self.workspace.file_tree);
        restore_expanded_dirs(&mut file_tree, &expanded);
        self.workspace.file_tree = file_tree;
    }

    pub fn refresh_file_tree(&mut self) {
        // A rescan returns everything collapsed, so carry expansion across it.
        let expanded = collect_expanded_dirs(&self.workspace.file_tree);
        self.workspace.file_tree = WorkspaceFs
            .scan_directory(&self.workspace.working_directory)
            .unwrap_or_default();
        restore_expanded_dirs(&mut self.workspace.file_tree, &expanded);
    }

    pub fn set_working_directory(&mut self, dir: PathBuf) {
        self.begin_working_directory(dir);
        self.refresh_file_tree();
    }

    /// Changes the root without scanning; views schedule the scan in the
    /// background and call `complete_file_tree_scan` on completion.
    pub fn begin_working_directory(&mut self, dir: PathBuf) {
        self.workspace.working_directory = dir;
        self.ui.sidebar_visible = true;
        let _ = save_working_directory(&self.settings_path, &self.workspace.working_directory);
    }

    // ── File explorer right-click menu ──

    pub fn open_file_context_menu(&mut self, position: (f32, f32), target: FileContextMenuTarget) {
        self.ui.file_context_menu = Some(FileContextMenu {
            position,
            target,
            confirming_delete: false,
            rename_buffer: None,
        });
    }

    pub fn close_file_context_menu(&mut self) {
        self.ui.file_context_menu = None;
    }

    // ── Nav outline right-click menu ────────────────────────────────────────

    pub fn open_nav_context_menu(&mut self, position: (f32, f32), target: NavContextMenuTarget) {
        self.ui.nav_context_menu = Some(NavContextMenu { position, target });
    }

    pub fn close_nav_context_menu(&mut self) {
        self.ui.nav_context_menu = None;
    }

    pub fn request_context_menu_delete_confirmation(&mut self) {
        if let Some(menu) = self.ui.file_context_menu.as_mut() {
            menu.confirming_delete = true;
        }
    }

    pub fn confirm_context_menu_delete(&mut self) -> Result<(), AppError> {
        let result = match self.ui.file_context_menu.take() {
            Some(FileContextMenu {
                target: FileContextMenuTarget::File(path),
                ..
            }) => WorkspaceFs.remove_file(&path),
            _ => Ok(()),
        };
        self.refresh_file_tree();
        result
    }

    pub fn create_file_at_context_menu_location(&mut self) -> Result<(), AppError> {
        let Some(menu) = self.ui.file_context_menu.take() else {
            return Ok(());
        };
        let dir = match menu.target {
            FileContextMenuTarget::File(path) => path
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| self.workspace.working_directory.clone()),
            FileContextMenuTarget::Dir(path) => path,
            FileContextMenuTarget::Background => self.workspace.working_directory.clone(),
        };
        self.create_new_docx_in(&dir)
    }

    pub fn create_new_docx_in(&mut self, dir: &std::path::Path) -> Result<(), AppError> {
        let path = unique_path_in(dir, "Untitled", "docx");
        crate::app::store::DocumentStore.save_new_docx(
            &default_paragraphs(),
            &path,
            &self.new_doc_style(),
        )?;
        self.refresh_file_tree();
        self.open_file(path.clone());
        if let Some(t) = self
            .workspace
            .tabs
            .iter_mut()
            .find(|t| t.file_path.as_ref() == Some(&path))
        {
            t.created_empty = true;
        }
        Ok(())
    }

    pub fn create_new_file_in_working_directory(&mut self) {
        let dir = self.workspace.working_directory.clone();
        if let Err(e) = self.create_new_docx_in(&dir) {
            let message = format!("Failed to create a file in {}: {e}", dir.display());
            log_line(&format!("[new file] {message}"));
            self.apply_effect(crate::app::command::AppEffect::ShowError(message));
        }
    }

    // ── File explorer right-click file operations ──

    /// Replaces the focused pane's tab; a modified tab is never replaced.
    pub fn open_file_in_current_tab(&mut self, path: PathBuf) {
        let replaceable = self
            .pane_tab_index(self.workspace.focused_pane)
            .filter(|&i| {
                self.workspace
                    .tabs
                    .get(i)
                    .is_some_and(|t| !t.document.is_modified)
            })
            .and_then(|i| self.workspace.tabs.get(i).map(|t| t.id));
        let result = DocumentStore.load_document(&path);
        self.complete_open_file_in_current_tab(path, replaceable, result);
    }

    /// Applies an asynchronously loaded document to the focused clean tab.
    pub fn complete_open_file_in_current_tab(
        &mut self,
        path: PathBuf,
        target_tab_id: Option<TabId>,
        result: Result<(Vec<Paragraph>, DocxOrigin), crate::app::error::AppError>,
    ) {
        let Some(tab_id) = target_tab_id.filter(|_| !is_pdf(&path)) else {
            self.complete_open_file(path, result);
            return;
        };
        let replaceable_idx = self.workspace.tabs.iter().position(|t| t.id == tab_id);
        let Some(idx) = replaceable_idx else {
            self.complete_open_file(path, result);
            return;
        };
        // Ensure the tab still isn't modified
        if self.workspace.tabs[idx].document.is_modified {
            self.complete_open_file(path, result);
            return;
        }
        if self
            .workspace
            .tabs
            .iter()
            .any(|t| t.file_path.as_deref() == Some(&path))
        {
            self.complete_open_file(path, result);
            return;
        }
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("docx"))
        {
            let message = format!("Not a .docx file: {}", path.display());
            log_line(&format!("[open] {message}"));
            self.apply_effect(crate::app::command::AppEffect::ShowError(message));
            return;
        }
        let load_error = result.as_ref().err().cloned();
        let tab = tab_from_loaded_docx(TabId(self.workspace.next_tab_id), &path, result);
        self.workspace.next_tab_id += 1;
        if let Some(error) = load_error {
            self.apply_effect(crate::app::command::AppEffect::ReportError(error));
        }
        if tab.opened_detached {
            self.apply_effect(crate::app::command::AppEffect::ShowError(format!(
                "Could not open {}; it was opened as a detached blank document.",
                path.display()
            )));
        }
        if let Some(old) = self.workspace.tabs.get(idx) {
            crate::recovery::delete_snapshot(old.id);
            if let Some(old_path) = old.file_path.clone() {
                self.workspace.closed_tabs.push(old_path);
            }
        }
        self.replace_tab(idx, tab);
        self.show_in_focused_pane(idx);
    }

    pub fn open_file_in_side_pane(&mut self, path: PathBuf) {
        self.open_split();
        self.open_file(path);
    }

    /// `<name> copy.docx`, not opened.
    pub fn duplicate_file(&mut self, path: &std::path::Path) -> Result<(), AppError> {
        let dir = path
            .parent()
            .ok_or(AppError::Workspace("file has no parent directory".into()))?;
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(AppError::Workspace("file has no name".into()))?;
        let dest = unique_path_in(dir, &format!("{stem} copy"), file_extension(path));
        WorkspaceFs.copy_file(path, &dest)?;
        self.refresh_file_tree();
        Ok(())
    }

    /// "Copy file" — remembers `path` for a later "Paste file". Nothing
    /// touches the filesystem until the paste.
    pub fn copy_file(&mut self, path: PathBuf) {
        self.copied_file = Some((path, false));
    }

    /// Marks the pending paste as a move.
    pub fn cut_file(&mut self, path: PathBuf) {
        self.copied_file = Some((path, true));
    }

    /// Never overwrites; a copy stays on the clipboard, a cut is consumed.
    pub fn paste_file_into(&mut self, dir: &std::path::Path) -> Result<(), AppError> {
        let (src, is_cut) = self
            .copied_file
            .clone()
            .ok_or(AppError::Workspace("nothing copied".into()))?;
        let is_dir = src.is_dir();
        if is_cut {
            if src.parent() == Some(dir) {
                self.copied_file = None;
                return Ok(());
            }
            let canon = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
            if is_dir && canon(dir).starts_with(canon(&src)) {
                return Err(AppError::Workspace(
                    "can't move a folder into itself".into(),
                ));
            }
        }
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(AppError::Workspace("file has no name".into()))?;
        let dest = if is_dir {
            let mut candidate = dir.join(stem);
            let mut counter = 1;
            while candidate.exists() {
                candidate = dir.join(format!("{stem} {counter}"));
                counter += 1;
            }
            candidate
        } else {
            unique_path_in(dir, stem, file_extension(&src))
        };
        if is_cut {
            self.relocate_path(&src, dest, is_dir)?;
            self.copied_file = None;
        } else {
            WorkspaceFs.copy_file(&src, &dest)?;
            self.refresh_file_tree();
        }
        Ok(())
    }

    /// "New folder" — creates the first free "New Folder" / "New Folder 2" /
    /// … inside `dir`.
    pub fn create_new_folder_in(&mut self, dir: &std::path::Path) -> Result<(), AppError> {
        let mut name = "New Folder".to_string();
        let mut counter = 2;
        while dir.join(&name).exists() {
            name = format!("New Folder {counter}");
            counter += 1;
        }
        WorkspaceFs.create_dir(&dir.join(&name))?;
        self.refresh_file_tree();
        Ok(())
    }

    /// Renames in place and re-points open tabs; files keep `.docx` or `.pdf`.
    pub fn rename_path(&mut self, old: &std::path::Path, new_name: &str) -> Result<(), AppError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(AppError::Workspace("name cannot be empty".into()));
        }

        let mut components = std::path::Path::new(trimmed).components();
        let single_segment = matches!(
            (components.next(), components.next()),
            (Some(std::path::Component::Normal(_)), None),
        );
        if !single_segment {
            return Err(AppError::Workspace(
                "name can't contain a path — use Cut File and Paste File to move it".into(),
            ));
        }
        let dir = old
            .parent()
            .ok_or(AppError::Workspace("path has no parent directory".into()))?;
        let is_dir = old.is_dir();
        let new = if is_dir {
            dir.join(trimmed)
        } else if is_pdf(old) {
            let named = dir.join(trimmed);
            if is_pdf(&named) {
                named
            } else {
                dir.join(format!("{trimmed}.pdf"))
            }
        } else {
            with_docx_extension(&dir.join(trimmed))
        };
        if new == old {
            return Ok(());
        }
        self.relocate_path(old, new, is_dir)
    }

    /// Move on disk and re-point everything. ponytail: `fs::rename` only, so cross-filesystem moves
    /// fail.
    pub(super) fn relocate_path(
        &mut self,
        old: &std::path::Path,
        new: PathBuf,
        is_dir: bool,
    ) -> Result<(), AppError> {
        if new.exists() {
            return Err(AppError::Workspace(format!(
                "{} already exists",
                new.display()
            )));
        }
        WorkspaceFs.rename(old, &new)?;
        // Closed-tab paths must follow too, or reopening could recreate the file at the old path.
        for path in self.workspace.closed_tabs.iter_mut() {
            if let Ok(rest) = path.strip_prefix(old) {
                *path = new.join(rest);
            }
        }
        for view in self.workspace.views.iter_mut() {
            if let TabKind::Pdf(path) = &mut view.kind {
                if path == old {
                    *path = new.clone();
                } else if let Ok(rest) = path.strip_prefix(old) {
                    *path = new.join(rest);
                }
            }
        }
        if is_dir {
            // Files nested inside the renamed folder didn't rename
            // themselves — only prefix-swap `file_path`, never `title`.
            for tab in self.workspace.tabs.iter_mut() {
                if let Some(rest) = tab
                    .file_path
                    .as_deref()
                    .and_then(|p| p.strip_prefix(old).ok())
                {
                    tab.file_path = Some(new.join(rest));
                }
            }
            // Expansion is matched by absolute path, so swap the prefix.
            let expanded: Vec<PathBuf> = collect_expanded_dirs(&self.workspace.file_tree)
                .into_iter()
                .map(|p| p.strip_prefix(old).map(|rest| new.join(rest)).unwrap_or(p))
                .collect();
            self.workspace.file_tree = WorkspaceFs
                .scan_directory(&self.workspace.working_directory)
                .unwrap_or_default();
            restore_expanded_dirs(&mut self.workspace.file_tree, &expanded);
        } else {
            let title = new
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Untitled")
                .to_string();
            for tab in self
                .workspace
                .tabs
                .iter_mut()
                .filter(|t| t.file_path.as_deref() == Some(old))
            {
                tab.file_path = Some(new.clone());
                tab.title = title.clone();
            }
            self.refresh_file_tree();
        }
        Ok(())
    }

    /// Not recursive.
    pub fn open_all_files_in_dir(&mut self, dir: &std::path::Path) {
        for path in WorkspaceFs
            .scan_directory(dir)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|n| match n {
                FileNode::File { path, .. } if !is_pdf(&path) => Some(path),
                _ => None,
            })
        {
            self.open_file(path);
        }
    }
}

/// A file with bytes we can't parse opens detached, so Ctrl+S can't overwrite it. Missing or empty
/// files stay attached.
pub(super) fn tab_from_loaded_docx(
    id: TabId,
    path: &std::path::Path,
    result: Result<(Vec<Paragraph>, DocxOrigin), crate::app::error::AppError>,
) -> Tab {
    let mut tab = Tab::from_path(id, path.to_path_buf());
    match result {
        Ok((paragraphs, origin)) => {
            tab.document.replace_paragraphs(paragraphs);
            tab.docx_origin = Some(Arc::new(origin));
            tab.disk_stamp = crate::file_safety::disk_stamp(path);
        }
        Err(e) => {
            // Bytes we couldn't read are bytes we must not destroy — but only
            // if there are any. A missing or zero-length file has nothing to
            // lose, so it stays attached and the first save creates it: that
            // is how a `touch`ed placeholder, and a tab reopened after its
            // file was deleted, are meant to work. Anything else is a file
            // holding content this build can't parse, and *that* is the case
            // where staying attached let `save_tab`'s `create_new_docx`
            // branch replace the original with a blank document.
            let holds_content = std::fs::metadata(path).is_ok_and(|m| m.len() > 0);
            if holds_content {
                tab.file_path = None;
                // Say so on screen. Detaching alone left the tab looking like it
                // had opened the file while Save silently did nothing.
                tab.opened_detached = true;
                tab.damaged_path = Some(path.to_path_buf());
            }
            // stderr, matching how every other non-fatal file error in this
            // file reports itself — there's no in-app notification surface.
            log_line(&format!(
                "[open] couldn't read {}: {e}{}",
                path.display(),
                if holds_content {
                    " — opened detached from the file, use Save As to write it"
                } else {
                    ""
                },
            ));
        }
    }
    tab
}

fn file_extension(path: &std::path::Path) -> &'static str {
    if is_pdf(path) {
        "pdf"
    } else {
        "docx"
    }
}

pub fn unique_path_in(dir: &std::path::Path, stem: &str, ext: &str) -> PathBuf {
    let mut candidate = dir.join(format!("{stem}.{ext}"));
    let mut counter = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} {counter}.{ext}"));
        counter += 1;
    }
    candidate
}
