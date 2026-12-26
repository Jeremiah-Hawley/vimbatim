use super::vim_motion::{
    char_left, char_right, clamp_to_char_boundary, line_end, line_start, word_backward,
};
use super::*;
use crate::app::command::AppCommand;
use crate::app::repository::{SettingsRepository, WorkspaceRepository};
use crate::app::store::SettingsStore;
use crate::blocks::Target;
use crate::document::VertAlign;
use crate::document_ops::{
    backspace_boundary, delete_boundary, is_structural, plain_blank_paragraph, remap_folds,
    BoundaryAction,
};

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// `(plain text, rich metadata)` for writing `paras` to the clipboard.
pub(super) fn clipboard_text(paras: &[Paragraph]) -> (String, String) {
    let plain = paras
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    let runs = crate::document_ops::runs_in_range(paras, 0, plain.len());
    let attrs = crate::document_ops::paragraph_attrs_in_range(paras, 0, plain.len());
    (
        plain,
        crate::rich_clipboard::encode_with_lengths(&runs, &attrs),
    )
}

/// The heading a listed block `(paragraph index, text)` is at now. The file may have changed since
/// it was listed, so go by the text.
fn find_block(paragraphs: &[Paragraph], (at, text): &(usize, String)) -> Option<usize> {
    let headings = crate::outline_cache::headings(paragraphs).into_iter();
    let same = headings.filter(|(_, _, t)| t == text).map(|(i, _, _)| i);
    same.min_by_key(|i| i.abs_diff(*at))
}

/// Where the changed part ends in `new`; `None` if the text is the same.
fn change_end(old: &str, new: &str) -> Option<usize> {
    if old == new {
        return None;
    }
    // Whole blocks first: comparing slices is many times faster than comparing bytes one by one.
    const BLOCK: usize = 4096;
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let blocks = a.chunks_exact(BLOCK).zip(b.chunks_exact(BLOCK));
    let start = BLOCK * blocks.take_while(|(x, y)| x == y).count();
    let bytes = a[start..].iter().zip(&b[start..]);
    let start = start + bytes.take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    let blocks = a.rchunks_exact(BLOCK).zip(b.rchunks_exact(BLOCK));
    let tail = BLOCK * blocks.take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[..a.len() - tail], &b[..b.len() - tail]);
    let bytes = a.iter().rev().zip(b.iter().rev());
    Some(new.len() - tail - bytes.take_while(|(x, y)| x == y).count())
}

#[cfg(test)]
#[test]
fn change_end_finds_the_same_place_as_comparing_every_byte() {
    let text = "abcdefghij".repeat(1500);
    for at in [0, 1, 4095, 4096, 4097, 9000, text.len() - 1, text.len()] {
        let inserted = format!("{}XYZ{}", &text[..at], &text[at..]);
        assert_eq!(change_end(&text, &inserted), Some(at + 3), "{at}");
        assert_eq!(change_end(&inserted, &text), Some(at), "{at}");
    }
    assert_eq!(change_end(&text, &text), None);
}

impl AppState {
    /// One undo step; a blank target line is replaced.
    pub(crate) fn insert_paragraphs_into(
        &mut self,
        tab: TabId,
        at: usize,
        paragraphs: Vec<Paragraph>,
    ) -> bool {
        let Some(t) = self.workspace.tabs.iter().find(|t| t.id == tab) else {
            return false;
        };
        let doc_paras = t.document.paragraphs();
        if paragraphs.is_empty() || at > doc_paras.len() {
            return false;
        }
        let blank = crate::document_ops::is_blank_document(doc_paras);
        if self
            .ai_insert_formatted(tab, if blank { 0 } else { at }, paragraphs)
            .is_err()
        {
            return false;
        }
        if blank {
            let t = self
                .workspace
                .tabs
                .iter_mut()
                .find(|t| t.id == tab)
                .unwrap();
            t.document.edit_structure(|p| {
                p.pop();
            });
            t.cursor = 0;
            t.selection = None;
        }
        true
    }

    /// The active tab's id, non-empty selection (ordered) and the tag
    /// paragraph above its start, for Extract Card / Extract Undertag.
    fn extract_target(&self) -> Option<(TabId, (usize, usize), usize)> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (a, b) = tab.selection.filter(|(a, b)| a != b)?;
        let sel = (a.min(b), a.max(b));
        let at = crate::document_ops::heading_at_or_above(
            tab.document.paragraphs(),
            tab.document.resolve_position(sel.0).0,
        )?;
        Some((tab.id, sel, at))
    }

    /// Copies the selected body text into a new card below the current one,
    /// under a copy of its tag and cite. One undo step; source and selection stay.
    pub fn extract_card(&mut self) {
        let Some((id, sel, card)) = self.extract_target() else {
            return self.info("Select body text inside one card");
        };
        let paras = self.workspace.tabs[self.workspace.active_tab]
            .document
            .paragraphs();
        match crate::cutting::extract_card(paras, card, sel) {
            Ok((at, new)) => {
                self.insert_paragraphs_into(id, at, new);
                self.info("Extracted card");
            }
            Err(e) => self.info(e),
        }
    }

    /// Copies the selection as a new undertag beneath the card's tag. One undo step.
    pub fn extract_undertag(&mut self) {
        let (Some((id, _, card)), Some(runs)) = (self.extract_target(), self.copy_selection_runs())
        else {
            return self.info("Select text inside a card");
        };
        let paras = self.workspace.tabs[self.workspace.active_tab]
            .document
            .paragraphs();
        if paras[card].heading != 4 {
            return self.info("Extract Undertag needs the cursor in a card");
        }
        let quotes = self.preferences.extract_undertag_quotes;
        let (at, p) = crate::cutting::extract_undertag(paras, card, runs, quotes);
        self.insert_paragraphs_into(id, at, vec![p]);
        self.info("Extracted undertag");
    }

    /// Inserts `paragraphs` at the active tab's cursor as one undo step.
    pub(crate) fn insert_at_cursor(&mut self, paragraphs: Vec<Paragraph>) -> bool {
        let Some(tab) = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.id)
        else {
            return false;
        };
        let at = self.cursor_insert_index(tab);
        self.insert_paragraphs_into(tab, at, paragraphs)
    }

    /// Parks the selection, else the cursor's card, on the session-only shelf.
    pub(crate) fn send_to_dropzone(&mut self) {
        let Some(p) = self.copy_source() else {
            return self.info("Put the cursor in a card or select text");
        };
        // ponytail: shelf is unbounded; cap it if sessions park hundreds.
        self.ui
            .dropzone
            .push((crate::document_ops::shelf_label(&p), p));
        self.info("Sent to dropzone");
    }

    pub(crate) fn clear_dropzone(&mut self) {
        self.ui.dropzone.clear();
    }

    /// Saves the selection, else the cursor's card, as a Quick Card in the current profile.
    pub(crate) fn add_quick_card(&mut self, name: &str) {
        let Some(card) = self.copy_source() else {
            return self.info("Put the cursor in a card or select text");
        };
        let profile = self.preferences.quick_card_profile.clone();
        let style = self.new_doc_style();
        match crate::quick_cards::save(&self.quick_cards_root, &profile, name.trim(), &card, style)
        {
            Ok(()) => self.info(format!("Saved Quick Card {}", name.trim())),
            Err(e) => self.info(e),
        }
    }

    /// The current profile's folder, created so the OS file manager can open it.
    pub(crate) fn quick_cards_dir(&self) -> PathBuf {
        let d =
            crate::quick_cards::dir(&self.quick_cards_root, &self.preferences.quick_card_profile);
        std::fs::create_dir_all(&d).ok();
        d
    }

    /// Opens the tab bar's one-line prompt for a Quick Card name.
    pub(crate) fn ask_quick_card_name(&mut self) {
        self.ui.prompt_kind = PromptKind::QuickCard;
        self.ui.speech_prompt = Some(String::new());
    }

    /// Replaces the word ending at the cursor with the Quick Card of that name, one undo step.
    pub(crate) fn expand_quick_card(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let content = tab.document.content();
        let cur = tab.cursor.min(content.len());
        if !content.is_char_boundary(cur) {
            return;
        }
        let line = content[..cur].rsplit('\n').next().unwrap_or("");
        let Some((_, word)) = crate::quick_cards::word_before(line) else {
            return self.info("No Quick Card named (put the cursor right after the word)");
        };
        let (start, word) = (cur - word.len(), word.to_string());
        let profile = &self.preferences.quick_card_profile;
        let Some(card) = crate::quick_cards::load(&self.quick_cards_root, profile, &word) else {
            return self.info(format!("No Quick Card named {word}"));
        };
        if self.refuse_table_in(start, cur) {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (paras, end) =
            crate::quick_cards::expand_into(tab.document.paragraphs(), start, cur, &card);
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        tab.document.replace_paragraphs(paras);
        tab.cursor = end;
        tab.selection = None;
        tab.document.is_modified = true;
    }

    /// A file's paragraphs: the open tab's (unsaved edits included) when one has the file, else the cache.
    pub(crate) fn paragraphs_for_path(
        &mut self,
        path: &Path,
    ) -> Result<Arc<Vec<Paragraph>>, String> {
        if let Some(t) = self
            .workspace
            .tabs
            .iter()
            .find(|t| t.file_path.as_deref() == Some(path))
        {
            return Ok(Arc::new(t.document.paragraphs().to_vec()));
        }
        self.outline_cache.get_or_parse(path)
    }

    /// Inserts the section under `heading` (a paragraph index in that file) at the cursor.
    pub(crate) fn insert_from_file(&mut self, path: &Path, heading: usize) -> bool {
        let section = match self.paragraphs_for_path(path) {
            Ok(p) => {
                let mut section = crate::outline_cache::section(&p, heading);
                crate::document_ops::strip_note_refs(&mut section);
                section
            }
            Err(e) => {
                self.info(format!("Could not read {}: {e}", path.display()));
                return false;
            }
        };
        if section.is_empty() {
            self.info("That heading is no longer in the file");
            return false;
        }
        self.insert_at_cursor(section)
    }

    /// The files and folders in the user's block groups.
    pub(crate) fn block_entries(&self) -> Vec<crate::blocks::Entry> {
        let home = std::env::home_dir();
        crate::blocks::parse_entries(&self.preferences.tub_files, home.as_deref())
    }

    pub(crate) fn block_groups(&self) -> Vec<String> {
        let mut groups: Vec<String> = Vec::new();
        for g in self.block_entries().into_iter().filter_map(|e| e.group) {
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
        groups
    }

    /// Asks which block group `path` should go in.
    pub(crate) fn ask_block_group(&mut self, path: PathBuf) {
        self.ui.prompt_kind = PromptKind::BlockGroup(path);
        self.ui.speech_prompt = Some(String::new());
    }

    pub(crate) fn ask_block_group_for_open_file(&mut self) {
        let tab = self.workspace.tabs.get(self.workspace.active_tab);
        match tab.and_then(|t| t.file_path.clone()) {
            Some(path) => self.ask_block_group(path),
            None => self.info("Save this file before adding it to a block group"),
        }
    }

    /// `name` is a group, or `group/alias`.
    pub(crate) fn add_to_block_group(&mut self, name: &str, path: &Path) {
        let entry = match crate::blocks::named_entry(name, path) {
            Ok(entry) => entry,
            Err(e) => return self.info(e),
        };
        let before = self.block_entries();
        self.put_block_entry(entry);
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.trim();
        if self.block_entries() == before {
            self.info(format!("{file} is already in {name}"));
        } else {
            self.info(format!("Added {file} to {name}"));
        }
    }

    /// Adds `entry`, or gives the one already there its alias.
    fn put_block_entry(&mut self, mut entry: crate::blocks::Entry) {
        let mut entries = self.block_entries();
        let mut groups = self.block_groups().into_iter();
        let typed = entry.group.as_ref().map(|g| g.to_lowercase());
        // Groups ignore case, so keep the spelling in use.
        if let Some(g) = groups.find(|g| Some(g.to_lowercase()) == typed) {
            entry.group = Some(g);
        }
        let mut same = entries.iter_mut();
        match same.find(|e| e.group == entry.group && e.path == entry.path) {
            Some(e) => e.alias = entry.alias.or(e.alias.take()),
            None => entries.push(entry),
        }
        self.save_block_entries(&entries);
    }

    fn save_block_entries(&mut self, entries: &[crate::blocks::Entry]) {
        let home = std::env::home_dir();
        self.set_tub_files(&crate::blocks::entries_text(entries, home.as_deref()));
    }

    /// Renames a group or a file; `group/name` also moves the file to that group, and `group/`
    /// goes back to the file's own name. The file on disk keeps its name.
    pub(crate) fn rename_block(&mut self, target: &Target, name: &str) -> Result<(), String> {
        let mut entries = self.block_entries();
        match target {
            Target::Group(old) => {
                let new = crate::blocks::named_entry(name, Path::new(""))?;
                if new.alias.is_some() || new.group.is_none() {
                    return Err("A group name can't contain /".into());
                }
                for e in entries.iter_mut().filter(|e| e.group.as_ref() == Some(old)) {
                    e.group = new.group.clone();
                }
                self.save_block_entries(&entries);
            }
            Target::File { group, path, .. } => {
                let in_group = format!("{}/{name}", group.as_deref().unwrap_or_default());
                let renamed = !name.contains('/') && !crate::blocks::is_folder(path);
                let name = if renamed { &in_group } else { name };
                let mut new = crate::blocks::named_entry(name, path)?;
                let mut at = entries.iter();
                let Some(i) = at.position(|e| e.group == *group && e.path == *path) else {
                    // It came with a folder, so the name needs an entry of its own.
                    self.put_block_entry(new);
                    return Ok(());
                };
                if new.group == *group {
                    entries[i].alias = new.alias;
                    self.save_block_entries(&entries);
                } else {
                    new.alias = new.alias.or(entries.remove(i).alias);
                    self.save_block_entries(&entries);
                    self.put_block_entry(new);
                }
            }
        }
        Ok(())
    }

    /// Takes a file or folder off the block list. Nothing on disk changes.
    pub(crate) fn remove_block(&mut self, target: &Target) -> bool {
        let Target::File { group, name, path } = target else {
            self.info("Remove a group's files one at a time, or use Settings > Files");
            return false;
        };
        let mut entries = self.block_entries();
        let before = entries.len();
        entries.retain(|e| !(e.group == *group && e.path == *path));
        let mut rest = entries.iter();
        let folder = rest.find(|e| e.group == *group && path.starts_with(&e.path));
        let folder = folder.map(|e| e.path.file_name().unwrap_or_default().to_string_lossy());
        let message = match folder {
            Some(f) => {
                format!("{name} is in the folder {f}; remove that folder in Settings > Files")
            }
            None => format!("Removed {name} from Insert Block; the file wasn't deleted"),
        };
        let removed = entries.len() < before;
        if removed {
            self.save_block_entries(&entries);
        }
        self.info(message);
        removed
    }

    /// Opens a block file to edit it, at `heading` when there is one.
    pub(crate) fn open_block_file(&mut self, path: &Path, heading: Option<&(usize, String)>) {
        if !path.is_file() {
            return self.info(format!("Could not find {}", path.display()));
        }
        self.open_file(path.to_path_buf());
        let tab = self.workspace.tabs.get(self.workspace.active_tab);
        let line = tab.and_then(|t| find_block(t.document.paragraphs(), heading?));
        if let Some(line) = line {
            self.jump_to_line(line);
        }
    }

    /// Inserts one block at the cursor, or the whole file when `heading` is `None`, and leaves the
    /// cursor after it so the next one follows.
    pub(crate) fn insert_block(&mut self, path: &Path, heading: Option<&(usize, String)>) -> bool {
        let paras = match self.paragraphs_for_path(path) {
            Ok(p) => p,
            Err(e) => {
                self.info(format!("Could not read {}: {e}", path.display()));
                return false;
            }
        };
        let mut section = match heading {
            None => paras.to_vec(),
            Some(block) => find_block(&paras, block)
                .map_or(Vec::new(), |i| crate::outline_cache::section(&paras, i)),
        };
        if section.is_empty() {
            self.info("That block is no longer in the file");
            return false;
        }
        crate::document_ops::strip_note_refs(&mut section);
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return false;
        };
        let blank = crate::document_ops::is_blank_document(tab.document.paragraphs());
        let at = if blank {
            0
        } else {
            self.cursor_insert_index(tab.id)
        };
        let last = at + section.len() - 1;
        if !self.insert_at_cursor(section) {
            return false;
        }
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        let index = tab.document.plain_text_index();
        let end = index.paragraph_starts[last + 1];
        // Past the last paragraph there is no newline to step back over.
        let newline = usize::from(last + 1 < tab.document.paragraphs().len());
        tab.cursor = end - newline;
        tab.selection = None;
        tab.pending_scroll_to_cursor = true;
        true
    }

    /// What the scoped palette searches. Reads no files.
    pub(crate) fn palette_sources(&self) -> crate::command_palette::PaletteSources {
        crate::command_palette::PaletteSources {
            dropzone: self
                .ui
                .dropzone
                .iter()
                .map(|(l, p)| (l.clone(), crate::document_ops::shelf_detail(p)))
                .collect(),
            quick_cards: crate::quick_cards::list(
                &self.quick_cards_root,
                &self.preferences.quick_card_profile,
            ),
            files: crate::outline_cache::flatten_files(&self.workspace.file_tree),
        }
    }

    /// Byte range cutting commands act on: a non-empty selection, else the
    /// cursor's card.
    pub fn cutting_target(&self) -> Option<(usize, usize)> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        match tab.selection.filter(|(a, b)| a != b) {
            Some((a, b)) => Some((a.min(b), a.max(b))),
            None => crate::cutting::card_byte_range(tab.document.paragraphs(), tab.cursor),
        }
    }

    /// Runs `f` on a copy of the paragraphs over `cutting_target`; commits as
    /// one undo step only when `f` returns true.
    pub fn edit_target(&mut self, f: impl FnOnce(&mut [Paragraph], usize, usize) -> bool) {
        let Some((start, end)) = self.cutting_target() else {
            return self.info("Put the cursor in a card or select text");
        };
        self.edit_paragraphs(|p| f(p, start, end));
    }

    pub fn shrink_all_cards(&mut self) {
        let small = self.preferences.small_size_half_points;
        self.edit_paragraphs(|p| crate::cutting::shrink_all(p, small));
    }

    pub fn unshrink_all_cards(&mut self) {
        let normal = self.preferences.normal_text_size_half_points;
        self.edit_paragraphs(|p| crate::cutting::unshrink_all(p, normal));
    }

    pub fn smart_shrink_card(&mut self) {
        let small = self.preferences.small_size_half_points;
        self.edit_target(|p, s, e| {
            let r = crate::cutting::para_range(p, s, e);
            crate::cutting::smart_shrink(&mut p[r], small)
        });
    }

    pub fn regrow_card(&mut self) {
        let normal = self.preferences.normal_text_size_half_points;
        self.edit_target(|p, s, e| {
            let r = crate::cutting::para_range(p, s, e);
            crate::cutting::regrow(&mut p[r], normal)
        });
    }

    /// The whole document when the cursor is at the very start with no selection.
    pub fn shrink_pilcrows_target(&mut self) {
        let whole = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .is_some_and(|t| t.cursor == 0 && t.selection.is_none_or(|(a, b)| a == b));
        if whole {
            self.edit_paragraphs(|p| crate::cutting::shrink_pilcrows(p, 0, usize::MAX));
        } else {
            self.edit_target(crate::cutting::shrink_pilcrows);
        }
    }

    /// Inserts `text` with its newlines condensed; one undo step (`insert_str`'s).
    pub fn paste_condensed(&mut self, text: &str) {
        self.insert_str(text);
        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            let end = tab.cursor;
            self.condense_range_raw(end - text.len(), end, CONDENSE_MARKER);
            // Each 1-byte "\n" became the longer marker.
            let grown = text.matches('\n').count() * (CONDENSE_MARKER.len() - 1);
            self.workspace.tabs[self.workspace.active_tab].cursor = end + grown;
        }
    }

    pub fn fix_fake_tags(&mut self) {
        let (normal, tag) = (
            self.preferences.normal_text_size_half_points,
            self.card_size_half_points(CardStyleKind::Tag),
        );
        self.edit_paragraphs(|p| crate::cutting::fix_fake_tags(p, normal, tag) > 0);
    }

    pub fn flip_quotes(&mut self) {
        self.edit_target(crate::cutting::flip_quotes_in_range);
    }

    pub fn fix_formatting_gaps(&mut self) {
        self.edit_target(crate::cutting::fix_formatting_gaps);
    }

    /// The Cite flow's input: the selection, else the cursor's paragraph, as a byte range.
    fn cite_line_range(&self) -> Option<(usize, usize)> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let content = tab.document.content();
        Some(match tab.selection.filter(|(a, b)| a != b) {
            Some((a, b)) => (a.min(b), a.max(b)),
            None => (
                content[..tab.cursor].rfind('\n').map_or(0, |i| i + 1),
                content[tab.cursor..]
                    .find('\n')
                    .map_or(content.len(), |i| tab.cursor + i),
            ),
        })
    }

    pub fn cite_line_is_url(&self) -> bool {
        use crate::cutting::{classify_cite_line, CiteLine};
        let Some((base, end)) = self.cite_line_range() else {
            return false;
        };
        let content = self.workspace.tabs[self.workspace.active_tab]
            .document
            .content();
        let year = jiff::Zoned::now().year() as u16;
        matches!(
            classify_cite_line(&content[base..end], year),
            CiteLine::Url(_)
        )
    }

    pub fn auto_cite(&mut self) {
        self.auto_cite_with_year(jiff::Zoned::now().year() as u16);
    }

    /// One Cite flow: the selection, else the cursor's paragraph.
    pub fn auto_cite_with_year(&mut self, year: u16) {
        use crate::cutting::{classify_cite_line, style_cite_spans, CiteLine};
        let Some((base, end)) = self.cite_line_range() else {
            return;
        };
        let content = self.workspace.tabs[self.workspace.active_tab]
            .document
            .content();
        match classify_cite_line(&content[base..end], year) {
            CiteLine::Url(_) => {} // the AutoCite handler sends URL lines to the AI
            CiteLine::NotACite => self.info("Couldn't find a cite on this line"),
            CiteLine::Spans(spans) => {
                let size = self.preferences.cite_size_half_points;
                // ponytail: spans shifted to absolute offsets and applied as paragraph 0
                // (para_start(.., 0) == 0), so a selection or any paragraph works the same.
                let abs: Vec<_> = spans.iter().map(|r| base + r.start..base + r.end).collect();
                self.edit_paragraphs(|p| {
                    style_cite_spans(p, 0, &abs, size);
                    true
                });
            }
        }
    }

    /// Runs `f` on a copy of the active tab's paragraphs; one undo step when it returns true.
    fn edit_paragraphs(&mut self, f: impl FnOnce(&mut [Paragraph]) -> bool) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let mut paras = tab.document.paragraphs().to_vec();
        if !f(&mut paras) {
            return self.info("Nothing to change");
        }
        self.push_undo_snapshot();
        let doc = &mut self.workspace.tabs[self.workspace.active_tab].document;
        for (new, old) in paras.iter_mut().zip(doc.paragraphs()) {
            if old.table.is_some() {
                *new = old.clone(); // `f` can't reorder, so the rows line up
            }
        }
        doc.replace_paragraphs(paras);
        doc.is_modified = true;
    }

    /// Copies the nearest Cite paragraph above the cursor to the cursor.
    pub fn copy_previous_cite(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let paras = tab.document.paragraphs();
        let at = tab.document.resolve_position(tab.cursor).0;
        let Some(i) = crate::cutting::previous_cite(paras, at) else {
            return self.info("No cite above the cursor");
        };
        let (id, copy) = (tab.id, paras[i].clone());
        let at = self.cursor_insert_index(id);
        self.insert_paragraphs_into(id, at, vec![copy]);
    }

    pub fn reformat_all_cites(&mut self) {
        self.reformat_all_cites_with_year(jiff::Zoned::now().year() as u16);
    }

    pub fn reformat_all_cites_with_year(&mut self, year: u16) {
        let (cite, normal) = (
            self.preferences.cite_size_half_points,
            self.preferences.normal_text_size_half_points,
        );
        self.edit_paragraphs(|p| crate::cutting::reformat_cites(p, year, cite, normal));
    }

    /// Applies `op` to the first letter of each word of the target (or the
    /// letters a matching acronym rule picks).
    fn mark_acronym(&mut self, op: FormatOp) {
        let rules = crate::cutting::parse_acronym_rules(&self.preferences.acronym_rules);
        self.edit_target(|p, start, end| {
            let text: String = crate::document_ops::runs_in_range(p, start, end)
                .iter()
                .map(|r| r.text.as_str())
                .collect();
            let offsets = crate::cutting::acronym_offsets(&text, &rules);
            for &o in &offsets {
                let n = text[o..].chars().next().map_or(0, char::len_utf8);
                apply_formatting(p, start + o, start + o + n, op.clone());
            }
            !offsets.is_empty()
        });
    }

    pub fn emphasize_acronym(&mut self) {
        self.mark_acronym(FormatOp::Emphasis(true));
    }

    pub fn highlight_acronym(&mut self) {
        let color = self.preferences.highlight_color.clone();
        self.mark_acronym(FormatOp::Highlight(Some(color)));
    }

    pub fn underline_acronym(&mut self) {
        self.mark_acronym(FormatOp::Underline(true));
    }

    pub fn highlight_underlined(&mut self) {
        let color = self.preferences.highlight_color.clone();
        self.edit_target(|p, s, e| crate::cutting::highlight_underlined(p, s, e, &color));
    }

    pub fn lock_highlighting(&mut self) {
        self.edit_target(crate::cutting::lock_highlighting);
    }

    /// `(plain, metadata)` for the clipboard: the cursor's card as a gray,
    /// smaller reference copy under a `<<cite FOR REFERENCE>>` heading.
    pub fn create_reference(&self) -> Option<(String, String)> {
        let paras = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)?
            .document
            .paragraphs();
        let h = self.cursor_heading()?;
        let card = &paras[h..crate::document_ops::section_end(paras, h)?];
        let cite = card
            .iter()
            .map(crate::cutting::cite_text)
            .find(|c| !c.is_empty())?;
        let normal = self.preferences.normal_text_size_half_points;
        // ponytail: fixed 3pt shrink; make it a preference if anyone asks
        Some(clipboard_text(&crate::cutting::reference_copy(
            card,
            cite.trim(),
            6,
            normal,
        )))
    }

    /// Underline Mode / Paintbrush: arms `op` for every mouse selection, or
    /// disarms it when it is already the brush.
    pub fn toggle_brush(&mut self, op: FormatOp) {
        self.ui.brush = (self.ui.brush.as_ref() != Some(&op)).then_some(op);
    }

    pub fn toggle_underline_mode(&mut self) {
        self.toggle_brush(FormatOp::Underline(true));
    }

    pub fn toggle_paintbrush(&mut self) {
        let color = self.preferences.highlight_color.clone();
        self.toggle_brush(FormatOp::Highlight(Some(color)));
    }

    /// Mouse-up only: keyboard selections never reach this.
    pub fn apply_brush_to_selection(&mut self) {
        let Some(op) = self.ui.brush.clone() else {
            return;
        };
        let tab = self.workspace.tabs.get(self.workspace.active_tab);
        if tab.and_then(|t| t.selection).is_some_and(|(a, b)| a != b) {
            self.apply_formatting_to_selection(op);
        }
    }

    /// Repair Paragraph Integrity: breaks the paragraph before `phrase`
    /// when it occurs exactly once in the body of card `card`. One undo step.
    pub fn repair_break_at(&mut self, card: usize, phrase: &str) -> bool {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return false;
        };
        let (text, parts) = crate::cutting::card_body(tab.document.paragraphs(), card);
        let Ok(off) = crate::cutting::unique_match(&text, phrase) else {
            return false;
        };
        let &(para, start, doc) = parts.iter().rev().find(|x| x.1 <= off).unwrap();
        let mut paras = tab.document.paragraphs().to_vec();
        if paras[para].table.is_some() {
            self.refuse_table_if(true);
            return false;
        }
        if !crate::cutting::split_paragraph_at_offset(&mut paras, para, off - start) {
            return false; // already starts a paragraph
        }
        let at = doc + off - start; // where the new `\n` goes
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        tab.document.replace_paragraphs(paras);
        tab.document.is_modified = true;
        if tab.cursor > at {
            tab.cursor += 1;
        }
        tab.selection = None;
        true
    }

    pub fn open_repair_integrity(&mut self) {
        let Some(card) = self.cursor_heading() else {
            return self.info("Put the cursor in a card");
        };
        self.ui.find_bar = None; // they share one panel
        self.ui.repair_integrity = Some(RepairState {
            card,
            phrase: String::new(),
        });
        self.refresh_repair_matches();
    }

    pub fn close_repair_integrity(&mut self) {
        self.ui.repair_integrity = None;
        self.clear_similar_selection();
        self.workspace.pending_focus_editor = Some(self.workspace.focused_pane);
    }

    /// Every match of the bar's phrase in its card body, drawn through
    /// `similar_ranges` like "Select similar formatting".
    pub fn refresh_repair_matches(&mut self) {
        let Some(RepairState { card, phrase }) = self.ui.repair_integrity.clone() else {
            return;
        };
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let (text, parts) = crate::cutting::card_body(tab.document.paragraphs(), card);
        let needle = phrase.to_ascii_lowercase();
        // ponytail: non-overlapping, so "aa" in "aaa" shows one hit where
        // `unique_match` counts two; the bar just won't show a check there.
        tab.similar_ranges = if needle.is_empty() {
            Vec::new()
        } else {
            text.to_ascii_lowercase()
                .match_indices(&needle)
                .map(|(off, _)| {
                    let &(_, start, doc) = parts.iter().rev().find(|x| x.1 <= off).unwrap();
                    (doc + off - start, doc + off - start + needle.len())
                })
                .collect()
        };
    }

    /// A keystroke in the repair bar's phrase field.
    pub fn edit_repair_phrase(&mut self, f: impl FnOnce(&mut String)) {
        if let Some(r) = self.ui.repair_integrity.as_mut() {
            f(&mut r.phrase);
        }
        self.refresh_repair_matches();
    }

    /// Enter in the repair bar: break before the phrase, then clear it.
    pub fn submit_repair_integrity(&mut self) {
        let Some(RepairState { card, phrase }) = self.ui.repair_integrity.clone() else {
            return;
        };
        if self.repair_break_at(card, &phrase) {
            if let Some(r) = self.ui.repair_integrity.as_mut() {
                r.phrase.clear();
            }
        } else {
            self.info("Type until exactly one match in the card body");
        }
        self.refresh_repair_matches();
    }

    /// F9: Underline, or the Emphasis style when `f9_applies_emphasis` is on.
    pub fn underline_key(&mut self) {
        if self.preferences.f9_applies_emphasis {
            self.apply_emphasis_style();
        } else {
            self.apply_formatting_to_selection(FormatOp::Underline(true));
        }
    }

    /// Menu entry for `copy_cards_with_cite`: stages the text for the caller to
    /// write to the clipboard (see `take_pending_clipboard_sync`).
    pub fn copy_cards_with_cite_to_clipboard(&mut self) {
        match self.copy_cards_with_cite() {
            Some(c) => self.global_vim.pending_clipboard_sync = Some(c),
            None => self.info("Put the cursor in a card that has a cite"),
        }
    }

    /// `(plain text, rich metadata)` of every card sharing the cursor card's cite.
    pub fn copy_cards_with_cite(&self) -> Option<(String, String)> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let paras = tab.document.paragraphs();
        let h = self.cursor_heading()?;
        let e = crate::document_ops::section_end(paras, h)?;
        let cite = paras[h..e]
            .iter()
            .map(crate::cutting::cite_text)
            .find(|c| !c.is_empty())?;
        let mut out: Vec<Paragraph> = Vec::new();
        for (s, e) in crate::cutting::cards_with_cite(paras, &cite) {
            out.extend_from_slice(&paras[s..e]);
        }
        Some(clipboard_text(&out))
    }

    /// Paragraph index a send into `tab` lands at: the cursor's nearest boundary.
    pub(crate) fn cursor_insert_index(&self, tab: TabId) -> usize {
        self.workspace
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .map_or(0, |t| {
                crate::document_ops::insert_index_for_offset(t.document.paragraphs(), t.cursor)
            })
    }

    /// Selection, else cursor's section; note refs are stripped since it leaves the tab.
    pub(crate) fn copy_source(&self) -> Option<Vec<Paragraph>> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let paras = tab.document.paragraphs();
        let mut out = if let Some((a, b)) = tab.selection.filter(|(a, b)| a != b) {
            crate::document_ops::paragraphs_in_range(paras, a.min(b), a.max(b))
        } else {
            let h = self.cursor_heading()?;
            let end = crate::document_ops::section_end(paras, h)?;
            paras[h..end].to_vec()
        };
        crate::document_ops::strip_note_refs(&mut out);
        Some(out)
    }

    pub fn new() -> Self {
        // A single empty tab; settings, working directory, tree expansion and keybinds are loaded.
        let settings_path = settings_conf_path();
        let settings_path = settings_path.as_path();
        let preferences = SettingsStore::new(settings_path.to_path_buf())
            .load_preferences()
            .unwrap_or_default();
        let working_directory = preferences
            .working_directory
            .clone()
            .unwrap_or_else(default_working_directory);

        let mut file_tree = crate::app::store::WorkspaceFs
            .scan_directory(&working_directory)
            .unwrap_or_default();
        super::workspace::restore_expanded_dirs(&mut file_tree, &preferences.expanded_dirs);
        let keybinds = crate::keybinds::Keybinds::load(settings_path);
        let vim_keybinds = crate::vim_keybinds::VimKeybinds::load(settings_path);
        let vim_enabled = crate::keybinds::load_vim_enabled(settings_path);
        // Missing file means no custom theme was imported.
        let custom_theme = std::fs::read_to_string(custom_theme_path())
            .ok()
            .and_then(|s| crate::theme::parse_custom_theme_toml(&s));
        // `CardStyleKind::font_size` is the one place these defaults live, so
        // an absent settings key and the enum can't disagree.

        let mut ui = UiState {
            welcome_visible: FIRST_LAUNCH.load(Ordering::Relaxed),
            ..Default::default()
        };
        ui.timer.input = format!("{}:00", preferences.speech_time_minutes);
        ui.prep_timer = crate::timer::PrepTimerState::new(preferences.prep_time_minutes);
        ui.prep_timer.set_remaining([
            std::time::Duration::from_secs(preferences.prep_remaining_team_1_seconds),
            std::time::Duration::from_secs(preferences.prep_remaining_team_2_seconds),
        ]);

        let state = AppState {
            workspace: WorkspaceState {
                tabs: vec![Tab::new_empty(TabId(0))],
                active_tab: 0,
                views: Vec::new(),
                tab_order: Vec::new(),
                second_tabs: Vec::new(),
                last_document: None,
                pending_focus_editor: None,
                next_tab_id: 1,
                closed_tabs: Vec::new(),
                working_directory,
                file_tree,
                split_view: false,
                secondary_tab_id: None,
                focused_pane: Pane::Primary,
                primary_tab_id: None,
                split_ratio: 0.5,
                split_dragging: false,
                speech_tab: None,
                pdf_requests: 0,
            },
            ui,
            global_vim: GlobalVimState {
                vim_enabled,
                vim_keybinds,
                ..Default::default()
            },
            preferences,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            copied_file: None,
            search_word_list: load_word_list(&search_word_list_path()),
            autocorrect_entries: crate::autocorrect::parse_autocorrect(
                &std::fs::read_to_string(autocorrect_list_path()).unwrap_or_default(),
            ),
            sidebar_mode: SidebarMode::default(),
            // Recovery is scanned after the window opens, off the UI thread.
            recovery: RecoveryState {
                pending_entries: Vec::new(),
            },
            keybinds,
            custom_theme,
            zoom: 1.0,
            settings_path: settings_path.to_path_buf(),
            versions_root: crate::recovery::app_data_dir().join("versions"),
            quick_cards_root: crate::recovery::app_data_dir().join("quickcards"),
            outline_cache: Default::default(),
            user_dictionary: Rc::new(load_user_dictionary(&user_dictionary_path())),
            auto_open_seen: HashSet::new(),
            auto_open_primed: false,
        };
        state.publish_print_header();
        state
    }

    pub fn remove_hyperlinks(&mut self) {
        self.edit_paragraphs(|p| crate::document_ops::remove_hyperlinks(p) > 0);
    }

    /// Swaps the active tab's styles for the new-document set; the next save
    /// writes them. Not an undo step: it changes the file's package, not text.
    pub fn reset_styles(&mut self) {
        let styles = crate::docx_parser::default_styles_xml(self.new_doc_style());
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let Some(origin) = tab.docx_origin.clone() else {
            self.info("Nothing to reset: this document already uses the default styles");
            return;
        };
        match origin.with_styles_replaced(&styles) {
            Ok(reset) => {
                tab.docx_origin = Some(std::sync::Arc::new(reset));
                tab.document.saved = None; // undo can't bring the old styles back
                tab.document.is_modified = true;
                self.info("Styles reset to the defaults; save to keep them");
            }
            Err(e) => self.push_notification(
                crate::state::NotificationSeverity::Error,
                format!("Couldn't reset styles: {e}"),
            ),
        }
    }

    /// Asks for a folder, then writes style-reset copies of its files into
    /// its `cleaned/` subfolder (see `MainWindow::run_app_effects`).
    pub fn clean_styles_in_folder(&mut self) {
        self.global_vim
            .pending_effects
            .push(crate::app::command::AppEffect::PromptCleanFolder);
    }

    /// New .docx files in the auto-open folder. The first call only records
    /// what is already there.
    pub fn auto_open_scan(&mut self) -> Vec<PathBuf> {
        if self.preferences.auto_open_folder.is_empty() {
            return Vec::new();
        }
        let dir = PathBuf::from(&self.preferences.auto_open_folder);
        let fresh = crate::file_safety::new_docx_files(&dir, &self.auto_open_seen);
        self.auto_open_seen.extend(fresh.iter().cloned());
        if std::mem::replace(&mut self.auto_open_primed, true) {
            fresh
        } else {
            Vec::new()
        }
    }

    pub fn dismiss_welcome(&mut self) {
        self.ui.welcome_visible = false;
    }

    /// Adds to the user dictionary and persists it.
    pub fn add_to_user_dictionary(&mut self, word: &str) {
        // Sibling of whichever settings.conf this state is bound to, so a
        // test's temp settings path carries its dictionary along with it.
        let path = self.settings_path.with_file_name("user_dictionary.txt");
        self.add_to_user_dictionary_at(word, &path);
    }

    /// With an explicit path, for tests.
    pub fn add_to_user_dictionary_at(&mut self, word: &str, path: &Path) {
        let word = word.trim().to_lowercase();
        if word.is_empty() || !Rc::make_mut(&mut self.user_dictionary).insert(word.clone()) {
            return;
        }
        // Best-effort, same as every other settings write in this file — an
        // unwritable directory shouldn't break the in-memory add.
        use std::io::Write;
        let appended = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| writeln!(f, "{word}"));
        if let Err(e) = appended {
            log_line(&format!(
                "[spellcheck] couldn't write {}: {e}",
                path.display()
            ));
        }
    }

    /// Uses the normal selection and insert path, so it is undoable.
    pub fn replace_spell_target(&mut self, target: &SpellTarget, replacement: &str) {
        let original_alignment = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|tab| tab.document.paragraphs().get(target.line))
            .map(|para| para.alignment);
        let runs = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|tab| {
                let line_start = tab
                    .document
                    .content()
                    .lines()
                    .take(target.line)
                    .map(|line| line.len() + 1)
                    .sum::<usize>();
                let line = &tab.document.content()[line_start..];
                let start = line_start
                    + line
                        .char_indices()
                        .nth(target.start_col)
                        .map_or(line.len(), |(i, _)| i);
                let end = line_start
                    + line
                        .char_indices()
                        .nth(target.end_col)
                        .map_or(line.len(), |(i, _)| i);
                let mut runs = runs_in_range(tab.document.paragraphs(), start, end);
                if let Some(mut run) = runs.first().cloned() {
                    run.text = replacement.to_string();
                    runs = vec![run];
                }
                runs
            })
            .unwrap_or_default();
        self.set_cursor_from_line_col(target.line, target.start_col);
        self.extend_selection_to_line_col(target.line, target.end_col);
        self.insert_str_with_runs(replacement, &runs);
        if let Some(alignment) = original_alignment {
            if let Some(para) = self
                .workspace
                .tabs
                .get_mut(self.workspace.active_tab)
                .and_then(|tab| tab.document.paragraphs_mut_slice().get_mut(target.line))
            {
                para.alignment = alignment;
            }
        }
    }

    /// A highlighted word in a tag counts twice (deliberate, conservative).
    pub fn document_stats(&self) -> DocumentStats {
        self.workspace
            .tabs
            .get(self.workspace.active_tab)
            .map_or_else(DocumentStats::default, |tab| {
                crate::state::stats_for(tab.document.paragraphs())
            })
    }

    /// Stats for the cursor's card (`None` above the first heading) and for
    /// everything from the cursor's paragraph to the end.
    pub fn card_and_left_stats(&self) -> (Option<DocumentStats>, DocumentStats) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return (None, DocumentStats::default());
        };
        let p = tab.document.paragraphs();
        let para = tab.document.resolve_position(tab.cursor).0;
        let card = crate::document_ops::heading_at_or_above(p, para).map(|h| {
            crate::state::stats_for(
                &p[h..crate::document_ops::section_end(p, h).unwrap_or(p.len())],
            )
        });
        (card, crate::state::stats_for(&p[para.min(p.len())..]))
    }

    /// What `card_and_left_stats` depends on: the tab, its content version
    /// and the cursor's paragraph. The timer caches its read times on this.
    pub fn read_time_key(&self) -> Option<(usize, u64, usize)> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        Some((
            self.workspace.active_tab,
            tab.document.content_version,
            tab.document.resolve_position(tab.cursor).0,
        ))
    }

    pub fn set_timer_popped_out(&mut self, popped: bool) {
        self.ui.timer_popped_out = popped;
    }

    /// Highlighted plus Tag/Cite runs; `None` when nothing is selected.
    pub fn spoken_words_in_selection(&self) -> Option<usize> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (a, f) = tab.selection?;
        let (start, end) = (a.min(f), a.max(f));
        if start >= end {
            return None;
        }
        Some(
            runs_in_range(tab.document.paragraphs(), start, end)
                .iter()
                .filter(|r| {
                    r.highlight || matches!(r.style, Some(CardStyle::Tag) | Some(CardStyle::Cite))
                })
                .map(|r| count_words(&r.text))
                .sum(),
        )
    }

    /// Sorts the selected sections (at the first heading's level) by heading
    /// text with natural number order, one undo step; a no-op pushes none.
    pub fn alphabetize_selection(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (a, b) = tab.selection.unwrap_or((tab.cursor, tab.cursor));
        let (first, last) = (a.min(b), a.max(b));
        let (first, last) = (
            tab.document.resolve_position(first).0,
            tab.document.resolve_position(last).0,
        );
        let mut sorted = tab.document.paragraphs().to_vec();
        if !crate::document_ops::alphabetize_sections(&mut sorted, first, last) {
            return;
        }
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        tab.document.edit_structure(|p| *p = sorted);
        tab.cursor = clamp_to_char_boundary(&tab.document.content(), tab.cursor);
        tab.document.is_modified = true;
        tab.selection = None;
        // The count is unchanged, so folds don't clear themselves.
        tab.folded_headings.clear();
        tab.fold_version += 1;
    }

    /// Numbers every tag "1. ", "2. " (restarting under each block), one undo step.
    pub fn number_tags(&mut self) {
        self.rewrite_tags(crate::document_ops::number_tags);
    }

    /// Strips the "1. " style numbers from every tag, one undo step.
    pub fn denumber_tags(&mut self) {
        self.rewrite_tags(crate::document_ops::denumber_tags);
    }

    /// Runs `f` on a copy of the paragraphs; only a real change pushes an undo step.
    fn rewrite_tags(&mut self, f: fn(&mut [Paragraph])) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let mut new = tab.document.paragraphs().to_vec();
        f(&mut new);
        if new == tab.document.paragraphs() {
            return;
        }
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        tab.document.paragraphs_mut_slice().clone_from_slice(&new);
        let content = tab.document.content();
        tab.cursor = clamp_to_char_boundary(&content, tab.cursor.min(content.len()));
        tab.selection = None;
        tab.document.is_modified = true;
    }

    /// Delete whole tag paragraphs and tagged runs within mixed paragraphs.
    pub fn delete_tags(&mut self) {
        let is_tag = Self::tag_paragraph_test();
        let any = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| {
                t.document.paragraphs().iter().any(|p| {
                    is_tag(p)
                        || p.runs
                            .iter()
                            .any(|r| r.style == Some(CardStyle::Tag) && !r.text.is_empty())
                })
            })
            .unwrap_or(false);
        // No undo entry for a no-op — Ctrl+Z should undo what the user did.
        if !any {
            return;
        }

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.document.retain_paragraphs(|para| !is_tag(para));
            for para in tab.document.paragraphs_mut_slice() {
                if para.runs.iter().any(|r| r.style == Some(CardStyle::Tag)) {
                    para.runs.retain(|r| r.style != Some(CardStyle::Tag));
                    if para.runs.is_empty() {
                        para.runs = default_paragraphs().remove(0).runs;
                    }
                    if para.heading == CardStyleKind::Tag.heading_level() {
                        para.heading = 0;
                    }
                }
            }
            // Every rich-text-aware function assumes at least one paragraph and
            // one run always exist (`default_paragraphs`).
            if tab.document.paragraphs().is_empty() {
                tab.document.replace_paragraphs(default_paragraphs());
            }
            // The cursor and any selection pointed into text that is gone.
            tab.cursor = clamp_to_char_boundary(
                &tab.document.content(),
                tab.cursor.min(tab.document.content().len()),
            );
            tab.selection = None;
            tab.document.is_modified = true;
        }
    }

    /// Run style marker first, heading level as fallback.
    fn tag_paragraph_test() -> impl Fn(&Paragraph) -> bool {
        let tag_heading = CardStyleKind::Tag.heading_level();
        move |para: &Paragraph| {
            let substantive = || para.runs.iter().filter(|r| !r.text.trim().is_empty());
            // A blank line is never a tag, however its runs are styled.
            if substantive().next().is_none() {
                return false;
            }
            if substantive().any(|r| r.style.is_some()) {
                return substantive().all(|r| r.style == Some(CardStyle::Tag));
            }
            para.heading == tag_heading
        }
    }

    /// Opens the find bar, seeded from the selection.
    pub(super) fn push_undo_snapshot(&mut self) {
        // Call before mutating content. Coalesces rapid edits, clears redo, and always bumps
        // `content_version`.
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        tab.document.remember_saved();
        tab.document.mark_changed();
        // Byte ranges can't follow an edit.
        tab.similar_ranges.clear();
        if std::mem::take(&mut tab.document.typing) {
            tab.document.last_edit_at = None;
        }
        let now = Instant::now();
        let within_coalesce_window = tab
            .document
            .last_edit_at
            .map(|t| now.duration_since(t) < UNDO_COALESCE_WINDOW)
            .unwrap_or(false);
        tab.document.last_edit_at = Some(now);
        if within_coalesce_window {
            return;
        }
        tab.document
            .undo_stack
            .push(tab.document.paragraphs().to_vec());
        let cap = undo_stack_cap_for_snapshot_size(snapshot_byte_estimate(
            &tab.document.content(),
            tab.document.paragraphs(),
        ));
        while tab.document.undo_stack.len() > cap {
            tab.document.undo_stack.remove(0);
        }
        tab.document.redo_stack.clear();
    }

    /// `push_undo_snapshot` for a change of formatting only, which "Select similar" survives.
    fn push_format_snapshot(&mut self) {
        let active = self.workspace.active_tab;
        let similar = self
            .workspace
            .tabs
            .get(active)
            .map(|t| t.similar_ranges.clone());
        self.push_undo_snapshot();
        if let (Some(tab), Some(similar)) = (self.workspace.tabs.get_mut(active), similar) {
            tab.similar_ranges = similar;
        }
    }

    /// Refuses, with a message, an edit of `[start, end)` that would change part of a table.
    /// Deleting whole rows is allowed.
    pub(super) fn refuse_table_edit(&mut self, start: usize, end: usize) -> bool {
        let tab = self.workspace.tabs.get(self.workspace.active_tab);
        self.refuse_table_if(
            tab.is_some_and(|t| t.document.edit_hits_table(start.min(end), start.max(end))),
        )
    }

    /// Refuses, with a message, anything that rewrites or restyles lines touching a table.
    pub(super) fn refuse_table_in(&mut self, start: usize, end: usize) -> bool {
        let tab = self.workspace.tabs.get(self.workspace.active_tab);
        self.refuse_table_if(
            tab.is_some_and(|t| t.document.has_table_in(start.min(end), start.max(end))),
        )
    }

    /// `refuse_table_in` for the selection, else the cursor's line.
    fn refuse_table_line(&mut self) -> bool {
        let tab = self.workspace.tabs.get(self.workspace.active_tab);
        let (a, b) = tab.map_or((0, 0), |t| t.selection.unwrap_or((t.cursor, t.cursor)));
        self.refuse_table_in(a, b)
    }

    fn refuse_table_if(&mut self, hit: bool) -> bool {
        const MESSAGE: &str = "Tables can't be edited yet";
        // Held keys shouldn't stack up copies.
        let shown = self.ui.notifications.iter().any(|n| n.message == MESSAGE);
        if hit && !shown {
            self.info(MESSAGE);
        }
        hit
    }

    /// `refuse_table_edit` for text about to replace the selection or go in at the cursor.
    fn refuse_table_typing(&mut self) -> bool {
        let tab = self.workspace.tabs.get(self.workspace.active_tab);
        let (a, b) = tab.map_or((0, 0), |t| t.selection.unwrap_or((t.cursor, t.cursor)));
        self.refuse_table_edit(a, b)
    }

    /// Enter at either end of a table row opens a blank line beside it.
    fn open_line_beside_table(&mut self) -> bool {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return false;
        };
        let (cursor, content) = (tab.cursor, tab.document.content());
        let para = tab.document.resolve_position(cursor).0;
        if tab.selection.is_some() || tab.document.paragraphs()[para].table.is_none() {
            return false;
        }
        let above = cursor == line_start(&content, cursor);
        if !above && cursor != line_end(&content, cursor) {
            return false;
        }
        self.sync_fold_state();
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        let at = para + usize::from(!above);
        tab.document
            .edit_structure(|p| p.insert(at, plain_blank_paragraph()));
        tab.cursor += usize::from(!above);
        tab.document.is_modified = true;
        tab.folded_headings = remap_folds(&tab.folded_headings, at, true);
        tab.folded_para_count = tab.document.paragraphs().len();
        tab.fold_version = tab.fold_version.wrapping_add(1);
        true
    }

    fn delete_selection_raw(&mut self) {
        // Deletes the selection without an undo snapshot; callers push their own.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            if let Some((a, f)) = tab.selection.take() {
                let (start, end) = (a.min(f), a.max(f));
                buffer_delete_range(&mut tab.document, start, end);
                tab.cursor = start;
                tab.document.is_modified = true;
            }
        }
    }

    /// `push_undo_snapshot` for a typed character: quick typing shares a step up to the end of the
    /// word. In Vim an insert is undone whole, so there only a pause ends the step.
    fn push_typing_snapshot(&mut self, ch: char) {
        let vim = self.global_vim.vim_enabled;
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let index = tab.document.plain_text_index();
            let after_space = index.text[..tab.cursor].ends_with(char::is_whitespace);
            let new_word = ch == '\n' || (after_space && !ch.is_whitespace());
            if !tab.document.typing || (new_word && !vim) {
                tab.document.last_edit_at = None;
            }
            tab.document.typing = false;
        }
        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.document.typing = true;
        }
    }

    pub fn insert_char(&mut self, ch: char) {
        if ch == '\n' && self.open_line_beside_table() {
            return;
        }
        if self.refuse_table_typing() {
            return;
        }
        self.push_typing_snapshot(ch);
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.selection.is_some())
            .unwrap_or(false)
        {
            self.delete_selection_raw();
        }
        // Enter at the start of a non-empty card line puts a body line above it.
        let mut split_above = None;
        if ch == '\n' {
            self.sync_fold_state();
            if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
                let c = tab.document.content();
                let at_start = tab.cursor == 0 || c.as_bytes()[tab.cursor - 1] == b'\n';
                let has_text = c[tab.cursor..].chars().next().is_some_and(|x| x != '\n');
                let para = tab.document.resolve_position(tab.cursor).0;
                split_above =
                    (at_start && has_text && is_structural(&tab.document.paragraphs()[para]))
                        .then_some(para);
            }
        }
        let mut inserted_range = None;
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            let start = tab.cursor;
            if buffer_insert_char(&mut tab.document, tab.cursor, ch) {
                tab.cursor += ch.len_utf8();
                tab.document.is_modified = true;
                inserted_range = Some((start, tab.cursor));
                if let Some(para) = split_above {
                    tab.document.paragraphs_mut_slice()[para] = plain_blank_paragraph();
                    tab.folded_headings = remap_folds(&tab.folded_headings, para, true);
                    tab.folded_para_count = tab.document.paragraphs().len();
                    tab.fold_version = tab.fold_version.wrapping_add(1);
                }
            }
        }
        if let Some((start, end)) = inserted_range {
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                for op in tab.pending_formats.clone() {
                    apply_formatting(tab.document.paragraphs_mut_slice(), start, end, op);
                }
            }
        }
        if ch == ' ' {
            let bullet = self
                .workspace
                .tabs
                .get(self.workspace.active_tab)
                .and_then(|tab| {
                    let line_start = tab.document.content()[..tab.cursor]
                        .rfind('\n')
                        .map_or(0, |p| p + 1);
                    (&tab.document.content()[line_start..tab.cursor] == "- ")
                        .then_some((line_start, tab.cursor))
                });
            if let Some((start, end)) = bullet {
                // The marker conversion is a second logical edit: undo should
                // restore the literal "- " rather than erase the keystroke.
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    tab.document.last_edit_at = None;
                }
                self.push_undo_snapshot();
                buffer_delete_range(
                    &mut self.workspace.tabs[self.workspace.active_tab].document,
                    start,
                    end,
                );
                let tab = &mut self.workspace.tabs[self.workspace.active_tab];
                tab.cursor = start;
                let line = tab.document.resolve_position(start).0;
                tab.document.paragraphs_mut_slice()[line].list = Some(ListItem {
                    kind: ListKind::BulletSolid,
                    level: 0,
                    marker: None,
                });
                tab.document.is_modified = true;
            }
        }
        if let Some(rec) = self.global_vim.vim_insertion_recording.as_mut() {
            rec.push(ch);
        }
        self.autocorrect_after(ch);
    }

    /// Replaces `content[start..end]` as its own undo step and arms the
    /// Backspace-undoes-it shortcut.
    fn replace_before_cursor(&mut self, start: usize, end: usize, with: &str) {
        let typed_end = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map_or(end, |t| t.cursor);
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.document.last_edit_at = None;
        }
        // `.` repeat replays the recording: keep it in step with the conversion.
        if let (Some(rec), Some(tab)) = (
            self.global_vim.vim_insertion_recording.as_mut(),
            self.workspace.tabs.get(self.workspace.active_tab),
        ) {
            let old = &tab.document.plain_text_index().text[start..end];
            if rec.ends_with(old) {
                rec.truncate(rec.len() - old.len());
                rec.push_str(with);
            }
        }
        // Insert first, then delete the old text: deleting a paragraph's whole
        // text first would drop its run formatting (hat/block/tag style).
        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            buffer_insert_str(&mut tab.document, start, with);
            buffer_delete_range(&mut tab.document, start + with.len(), end + with.len());
            tab.selection = None;
            tab.document.is_modified = true;
            tab.cursor = start + with.len();
            tab.autocorrect_version = Some((tab.document.content_version, tab.cursor, typed_end));
        }
    }

    /// Typing aids that run after a typed character (never paste or AI edits).
    fn autocorrect_after(&mut self, ch: char) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        use crate::autocorrect as ac;
        let cursor = tab.cursor;
        // Borrow the cached text: `content()` would copy the whole document
        // on every keystroke.
        let index = tab.document.plain_text_index();
        let before = &index.text[..cursor];
        if !before.ends_with(ch) {
            return; // the "- " bullet conversion already consumed it
        }
        let prev = before.chars().rev().nth(1); // the char before `ch`

        // Each branch computes (start, replacement); the first that fires wins.
        let fix: Option<(usize, String)> =
            if matches!(ch, '\'' | '"') && self.preferences.smart_quotes {
                let q = ac::quote_for(prev, ch);
                Some((cursor - ch.len_utf8(), q.to_string()))
            } else if ch.is_ascii_digit()
                && self.preferences.curl_year_apostrophe
                && prev.is_some_and(|p| ac::year_apostrophe(p, ch))
            {
                Some((cursor - ch.len_utf8() - '‘'.len_utf8(), format!("’{ch}")))
            } else if ch == '-' && ac::is_triple_dash(before) {
                ac::dash_for(&self.preferences.custom_dash).map(|d| (cursor - 3, d.to_string()))
            } else if ch == ' ' || ".,;:!?)".contains(ch) {
                let typed = &before[..cursor - ch.len_utf8()];
                ac::word_before(typed)
                    .and_then(|w| {
                        ac::lookup(&self.autocorrect_entries, w).map(|r| (typed.len() - w.len(), r))
                    })
                    .map(|(start, r)| (start, format!("{r}{ch}")))
            } else {
                None
            };
        // Tags and analytics only: capitalize the first letter of a sentence.
        let fix = fix.or_else(|| {
            let trigger = ch == ' ' || ".,;:!?)".contains(ch);
            let (para, ..) = tab.document.resolve_position(cursor);
            let structural = tab
                .document
                .paragraphs()
                .get(para)
                .is_some_and(crate::document_ops::is_structural);
            if !(self.preferences.auto_capitalize_tags && trigger && structural) {
                return None;
            }
            let line = before.rfind('\n').map_or(0, |i| i + 1);
            let idx = ac::capitalize_target(&before[line..])? + line;
            let first = before[idx..].chars().next()?;
            let upper: String = first.to_uppercase().collect();
            Some((idx, format!("{upper}{}", &before[idx + first.len_utf8()..])))
        });
        if let Some((start, with)) = fix {
            self.replace_before_cursor(start, cursor, &with);
        }
    }

    pub fn backspace(&mut self) {
        // No undo step for a no-op at document start.
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.selection.is_some())
            .unwrap_or(false)
        {
            self.delete_selection(); // already pushes its own undo snapshot
            return;
        }
        let at_document_start = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.cursor == 0)
            .unwrap_or(true);
        if at_document_start {
            return;
        }
        // Right after an autocorrect conversion, Backspace undoes it.
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            if let Some((_, _, typed_end)) = tab
                .autocorrect_version
                .take()
                .filter(|&(v, c, _)| v == tab.document.content_version && c == tab.cursor)
            {
                self.undo();
                self.workspace.tabs[self.workspace.active_tab].cursor = typed_end;
                return;
            }
        }

        // Backspace at the start of a list item removes the list marker.
        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            let (para_idx, run_idx, char_idx) = tab.document.resolve_position(tab.cursor);
            if run_idx == 0
                && char_idx == 0
                && tab
                    .document
                    .paragraphs()
                    .get(para_idx)
                    .is_some_and(|p| p.list.is_some())
            {
                self.push_undo_snapshot();
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(para_idx) {
                        para.list = None;
                    }
                    tab.document.is_modified = true;
                }
                return;
            }
        }

        // Card lines never merge upward: remove an empty line above, else do nothing.
        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            let (para, run_idx, char_idx) = tab.document.resolve_position(tab.cursor);
            if run_idx == 0 && char_idx == 0 {
                match backspace_boundary(tab.document.paragraphs(), para) {
                    BoundaryAction::Nothing => return,
                    BoundaryAction::RemoveAbove => {
                        self.remove_paragraph(para - 1, 1);
                        return;
                    }
                    _ => {}
                }
            }
        }

        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let prev = char_left(&tab.document.content(), tab.cursor);
        if self.refuse_table_edit(prev, tab.cursor) {
            return;
        }
        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            buffer_delete_range(&mut tab.document, prev, tab.cursor);
            tab.cursor = prev;
            tab.document.is_modified = true;
        }
        if let Some(rec) = self.global_vim.vim_insertion_recording.as_mut() {
            rec.pop();
        }
    }

    /// Removes the empty paragraph `idx` as one undo step, moving the cursor
    /// back `cursor_back` bytes (the "\n" that went with it, if it was above).
    fn remove_paragraph(&mut self, idx: usize, cursor_back: usize) {
        self.sync_fold_state();
        self.push_undo_snapshot();
        let tab = &mut self.workspace.tabs[self.workspace.active_tab];
        tab.document.edit_structure(|p| p.remove(idx));
        tab.cursor -= cursor_back;
        tab.document.is_modified = true;
        tab.folded_headings = remap_folds(&tab.folded_headings, idx, false);
        tab.folded_para_count = tab.document.paragraphs().len();
        tab.fold_version = tab.fold_version.wrapping_add(1);
    }

    /// Not recorded for `.` repeat.
    pub fn delete_forward(&mut self) {
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.selection.is_some())
            .unwrap_or(false)
        {
            self.delete_selection(); // already pushes its own undo snapshot
            return;
        }
        let at_document_end = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.cursor >= t.document.content().len())
            .unwrap_or(true);
        if at_document_end {
            return;
        }
        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            if tab.document.content().as_bytes()[tab.cursor] == b'\n' {
                let para = tab.document.resolve_position(tab.cursor).0;
                match delete_boundary(tab.document.paragraphs(), para) {
                    BoundaryAction::Nothing => return,
                    BoundaryAction::RemoveCurrent => return self.remove_paragraph(para, 0),
                    _ => {}
                }
            }
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let next = char_right(&tab.document.content(), tab.cursor);
        if self.refuse_table_edit(tab.cursor, next) {
            return;
        }
        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            buffer_delete_range(&mut tab.document, tab.cursor, next);
            tab.document.is_modified = true;
        }
    }

    pub fn delete_selection(&mut self) {
        // Delete the selection as its own undo step.
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.selection.is_some())
            .unwrap_or(false)
        {
            if self.refuse_table_typing() {
                return;
            }
            self.push_undo_snapshot();
        }
        self.delete_selection_raw();
    }

    pub fn delete_word_backward(&mut self) {
        // Ctrl+Backspace, using the same boundary as vim's `b`.
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.selection.is_some())
            .unwrap_or(false)
        {
            self.delete_selection();
            return;
        }
        let Some((start, cursor)) = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| (word_backward(&t.document.content(), t.cursor), t.cursor))
        else {
            return;
        };
        if start == cursor || self.refuse_table_edit(start, cursor) {
            return;
        }
        self.push_undo_snapshot();
        let mut deleted_chars = 0;
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            deleted_chars = tab.document.content()[start..cursor].chars().count();
            buffer_delete_range(&mut tab.document, start, cursor);
            tab.cursor = start;
            tab.selection = None;
            tab.document.is_modified = true;
        }
        // Trim the `.` recording by what was removed.
        if let Some(rec) = self.global_vim.vim_insertion_recording.as_mut() {
            let rec_chars = rec.chars().count();
            let new_len = rec_chars.saturating_sub(deleted_chars);
            let byte_idx = rec
                .char_indices()
                .nth(new_len)
                .map(|(i, _)| i)
                .unwrap_or(rec.len());
            rec.truncate(byte_idx);
        }
    }

    pub fn apply_formatting_to_line(&mut self, op: FormatOp) {
        if self.refuse_table_line() {
            return;
        }
        // Formats the whole line; an empty line has its run seeded instead.
        let (line_start, line_end) = {
            let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                return;
            };
            let cursor = tab.cursor;

            // Find the start of the current line (after previous newline)
            let line_start = tab.document.content()[..cursor]
                .rfind('\n')
                .map(|pos| pos + 1)
                .unwrap_or(0);

            // Find the end of the current line (next newline or end of content)
            let line_end = tab.document.content()[cursor..]
                .find('\n')
                .map(|pos| cursor + pos)
                .unwrap_or(tab.document.content().len());

            (line_start, line_end)
        };

        let is_line_empty = line_start >= line_end;

        self.push_undo_snapshot();

        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let effective_op = if tab.document.is_uniformly_active(line_start, line_end, &op) {
            toggled_off(&op)
        } else {
            op.clone()
        };
        apply_formatting(
            tab.document.paragraphs_mut_slice(),
            line_start,
            line_end,
            effective_op.clone(),
        );
        // Clear must also reset paragraph heading and alignment.
        if let FormatOp::ClearAll { .. } = effective_op {
            reset_card_style_in_range(tab.document.paragraphs_mut_slice(), line_start, line_end);
            tab.pending_formats.clear();
        }
        // `apply_formatting` ignores empty ranges, so set the empty line's run directly.
        if is_line_empty {
            let (para_idx, _, _) = tab.document.resolve_position(line_start);
            if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(para_idx) {
                for run in para.runs.iter_mut() {
                    apply_format_op(&mut *run, &effective_op);
                }
            }
        }
        tab.document.is_modified = true;
        // Don't arm `pending_formats` here: it leaked card formatting onto later lines.
    }

    pub fn apply_formatting_to_selection(&mut self, op: FormatOp) {
        // Toggles off if already uniformly set; with no selection, also arms `pending_formats`.
        // `similar_ranges` stand in for the selection.
        let ranges: Option<Vec<(usize, usize)>> = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| {
                if !t.similar_ranges.is_empty() {
                    Some(t.similar_ranges.clone())
                } else {
                    t.selection.map(|(a, f)| vec![(a.min(f), a.max(f))])
                }
            });
        match ranges {
            Some(ranges) => {
                self.push_format_snapshot();
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    // Toggle off only if every range already has it.
                    let effective_op = if ranges
                        .iter()
                        .all(|&(s, e)| tab.document.is_uniformly_active(s, e, &op))
                    {
                        toggled_off(&op)
                    } else {
                        op.clone()
                    };
                    let (small, normal) = (
                        self.preferences.small_size_half_points,
                        self.preferences.normal_text_size_half_points,
                    );
                    for &(start, end) in &ranges {
                        apply_formatting(
                            tab.document.paragraphs_mut_same_text(),
                            start,
                            end,
                            effective_op.clone(),
                        );
                        // Underlining a shrunk run restores body size.
                        if matches!(effective_op, FormatOp::Underline(true)) {
                            Self::unshrink_range(
                                tab.document.paragraphs_mut_same_text(),
                                start,
                                end,
                                small,
                                normal,
                            );
                        }
                        // Clear also resets heading and alignment.
                        if let FormatOp::ClearAll { .. } = effective_op {
                            let (first, _, _) = tab.document.resolve_position(start);
                            let (last, _, _) = tab.document.resolve_position(end);
                            let card_paragraphs: Vec<_> = (first..=last)
                                .filter(|&i| tab.document.paragraphs()[i].heading != 0)
                                .collect();
                            reset_card_style_in_range(
                                tab.document.paragraphs_mut_slice(),
                                start,
                                end,
                            );
                            for i in card_paragraphs {
                                for run in &mut tab.document.paragraphs_mut_slice()[i].runs {
                                    apply_format_op(&mut *run, &effective_op);
                                }
                            }
                            tab.pending_formats.clear();
                        }
                    }
                    tab.document.is_modified = true;
                }
            }
            None => {
                let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                    return;
                };
                let cursor = tab.cursor;
                let content_len = tab.document.content().len();

                // Check if pending format matches current op to decide toggle behavior
                let should_toggle_off = tab.pending_formats.contains(&op);

                // Apply to character under cursor if not at end of document
                if cursor < content_len {
                    let next_char_boundary = char_right(&tab.document.content(), cursor);
                    let effective_op = if should_toggle_off {
                        toggled_off(&op)
                    } else {
                        op.clone()
                    };
                    self.push_undo_snapshot();
                    let (small, normal) = (
                        self.preferences.small_size_half_points,
                        self.preferences.normal_text_size_half_points,
                    );
                    if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                        let unshrink = matches!(effective_op, FormatOp::Underline(true));
                        apply_formatting(
                            tab.document.paragraphs_mut_slice(),
                            cursor,
                            next_char_boundary,
                            effective_op,
                        );
                        // Same rule as the selection path above, so underlining
                        // with no selection behaves the same way.
                        if unshrink {
                            Self::unshrink_range(
                                tab.document.paragraphs_mut_slice(),
                                cursor,
                                next_char_boundary,
                                small,
                                normal,
                            );
                        }
                        tab.document.is_modified = true;
                    }
                }

                // Update pending format (same toggle logic as before)
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    if matches!(op, FormatOp::ClearAll { .. }) {
                        tab.pending_formats.clear();
                    }
                    let kind = std::mem::discriminant(&op);
                    tab.pending_formats
                        .retain(|armed| std::mem::discriminant(armed) != kind);
                    if !should_toggle_off {
                        tab.pending_formats.push(op);
                    }
                }
            }
        }
    }

    pub fn clear_formatting(&mut self) {
        // Selection if any, else the current line.
        let default_size = self.preferences.normal_text_size_half_points;
        let has_selection = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.selection.is_some())
            .unwrap_or(false);
        if has_selection {
            self.apply_formatting_to_selection(FormatOp::ClearAll { default_size });
        } else {
            self.apply_formatting_to_line(FormatOp::ClearAll { default_size });
        }
    }

    /// Paste, applying the `paste_condense` setting.
    pub fn paste_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.insert_str(&self.condensed_for_paste(text));
    }

    /// `text` with its line breaks replaced, if the user has that turned on.
    pub(super) fn condensed_for_paste(&self, text: &str) -> String {
        if self.preferences.paste_condense {
            let replacement = if self.preferences.paste_condense_pilcrow {
                "¶"
            } else {
                " "
            };
            text.replace('\n', replacement)
        } else {
            text.to_string()
        }
    }

    /// Card Menu → Standardize highlighting: repaints every highlighted run in
    /// the document to the current highlight color.
    pub fn standardize_highlighting(&mut self) {
        self.standardize_highlights(None);
    }

    /// Leaves runs in `standardize_highlight_exception` alone.
    pub fn standardize_highlighting_with_exception(&mut self) {
        let exception = self.preferences.standardize_highlight_exception.clone();
        let exception = (!exception.is_empty()).then_some(exception);
        self.standardize_highlights(exception.as_deref());
    }

    /// Whole-document; only changes the color of highlighted runs.
    fn standardize_highlights(&mut self, except: Option<&str>) {
        let color = self.preferences.highlight_color.clone();
        let repaints = |run: &Run| {
            run.highlight
                // Lock Highlighting's grey is not highlighting; the parser lowercases fills.
                && !run.highlight_color.eq_ignore_ascii_case(crate::cutting::LOCK_COLOR)
                && run.highlight_color != color
                && except.is_none_or(|e| run.highlight_color != e)
        };

        let nothing_to_do = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| {
                !t.document
                    .paragraphs()
                    .iter()
                    .flat_map(|para| &para.runs)
                    .any(repaints)
            })
            .unwrap_or(true);
        // Pushing an undo entry for a no-op would make Ctrl+Z appear broken.
        if nothing_to_do {
            return;
        }

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            for para in tab.document.paragraphs_mut_slice() {
                for run in &mut para.runs {
                    if repaints(run) {
                        run.highlight_color = color.clone();
                    }
                }
                crate::document_ops::merge_adjacent_same_format_runs(&mut para.runs);
            }
            tab.document.is_modified = true;
        }
    }

    /// Newlines become `CONDENSE_MARKER`.
    pub fn condense_selection(&mut self) {
        self.condense_selection_with(CONDENSE_MARKER);
    }

    /// Newlines become `¶`.
    pub fn condense_with_pilcrows(&mut self) {
        self.condense_selection_with("¶");
    }

    /// Replaces newlines in the selection, keeping run formatting.
    fn condense_selection_with(&mut self, replacement: &str) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let Some((a, f)) = tab.selection else { return };
        let (start, end) = (a.min(f), a.max(f));
        let content = tab.document.content();
        if start >= end || !content[start..end].contains('\n') {
            return;
        }
        if self.refuse_table_in(start, end) {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let skip = crate::cutting::heading_newlines(tab.document.paragraphs(), start, end);
        let ranges = match self.preferences.condense_heading_mode.as_str() {
            "demolish" => vec![(start, end)],
            _ if skip.is_empty() => vec![(start, end)],
            "strict" => {
                return self.info("Selection contains a heading; Condense is set to strict")
            }
            _ => crate::cutting::split_around(start, end, &skip),
        };
        self.push_undo_snapshot();
        let mut new_end = end;
        // Last to first, so earlier offsets stay valid.
        for &(s, e) in ranges.iter().rev() {
            let newlines = content[s..e].matches('\n').count();
            if self.condense_range_raw(s, e, replacement) {
                new_end = new_end + newlines * replacement.len() - newlines;
            }
        }
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.cursor = start;
            tab.selection = Some((start, new_end));
            tab.document.is_modified = true;
        }
    }

    /// Replaces every `\n` in `[start, end)` with `replacement`, keeping each
    /// character's formatting. No snapshot; false when there was no newline.
    fn condense_range_raw(&mut self, start: usize, end: usize, replacement: &str) -> bool {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return false;
        };
        let text = tab.document.content()[start..end].to_string();
        if !text.contains('\n') {
            return false;
        }
        // `runs_in_range` emits an unformatted "\n" run per paragraph boundary, so
        // replacing inside each run matches the condensed text.
        let runs: Vec<Run> = runs_in_range(tab.document.paragraphs(), start, end)
            .into_iter()
            .map(|mut r| {
                r.text = r.text.replace('\n', replacement);
                r
            })
            .collect();
        let condensed = text.replace('\n', replacement);
        buffer_delete_range(&mut tab.document, start, end);
        buffer_insert_str_with_runs(&mut tab.document, start, &condensed, &runs);
        tab.document.is_modified = true;
        true
    }

    /// Inverse of both condense variants.
    pub fn uncondense_selection(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let Some((a, f)) = tab.selection else { return };

        let (start, end) = (a.min(f), a.max(f));
        if start >= end {
            return;
        }

        let selected_text = tab.document.content()[start..end].to_string();
        let uncondensed = uncondense_markers(&selected_text);

        if uncondensed == selected_text || self.refuse_table_in(start, end) {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };

        let uncondensed_runs: Vec<Run> = runs_in_range(tab.document.paragraphs(), start, end)
            .into_iter()
            .map(|mut r| {
                r.text = uncondense_markers(&r.text);
                r
            })
            .collect();

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            buffer_delete_range(&mut tab.document, start, end);
            buffer_insert_str_with_runs(&mut tab.document, start, &uncondensed, &uncondensed_runs);
            tab.cursor = start;
            tab.selection = Some((start, start + uncondensed.len()));
            tab.document.is_modified = true;
        }
    }

    /// Sets the list kind; toggles off if every paragraph already has it.
    pub fn apply_list_style(&mut self, kind: ListKind) {
        if self.refuse_table_line() {
            return;
        }
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (start_para, end_para) = match tab.selection {
            Some((a, f)) => {
                let (start_para, ..) = tab.document.resolve_position(a.min(f));
                let (end_para, ..) = tab.document.resolve_position(a.max(f));
                (start_para, end_para)
            }
            None => {
                let (para_idx, ..) = tab.document.resolve_position(tab.cursor);
                (para_idx, para_idx)
            }
        };

        let already_this_style = (start_para..=end_para).all(|i| {
            tab.document.paragraphs().get(i).map(|p| p.list)
                == Some(Some(ListItem {
                    kind,
                    level: 0,
                    marker: None,
                }))
        });

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            for i in start_para..=end_para {
                if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(i) {
                    para.list = if already_this_style {
                        None
                    } else {
                        Some(ListItem {
                            kind,
                            level: 0,
                            marker: None,
                        })
                    };
                }
            }
            tab.document.is_modified = true;
        }
    }

    pub fn remove_list_formatting(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (start_para, end_para) = match tab.selection {
            Some((a, f)) => {
                let (start_para, ..) = tab.document.resolve_position(a.min(f));
                let (end_para, ..) = tab.document.resolve_position(a.max(f));
                (start_para, end_para)
            }
            None => {
                let (para_idx, ..) = tab.document.resolve_position(tab.cursor);
                (para_idx, para_idx)
            }
        };

        let any = (start_para..=end_para).any(|i| {
            tab.document
                .paragraphs()
                .get(i)
                .map(|p| p.list.is_some())
                .unwrap_or(false)
        });
        if !any {
            return;
        }

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            for i in start_para..=end_para {
                if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(i) {
                    para.list = None;
                }
            }
            tab.document.is_modified = true;
        }
    }

    /// Max level 8, as Word's `w:ilvl`.
    pub fn indent_list_item(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (para_idx, ..) = tab.document.resolve_position(tab.cursor);
        let Some(item) = tab.document.paragraphs().get(para_idx).and_then(|p| p.list) else {
            return;
        };
        if item.level >= 8 {
            return;
        }

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(para_idx) {
                para.list = Some(ListItem {
                    level: item.level + 1,
                    marker: None,
                    ..item
                });
            }
            tab.document.is_modified = true;
        }
    }

    /// At level 0, outdent removes the list.
    pub fn outdent_list_item(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let (para_idx, ..) = tab.document.resolve_position(tab.cursor);
        let Some(item) = tab.document.paragraphs().get(para_idx).and_then(|p| p.list) else {
            return;
        };

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(para_idx) {
                para.list = if item.level == 0 {
                    None
                } else {
                    Some(ListItem {
                        level: item.level - 1,
                        marker: None,
                        ..item
                    })
                };
            }
            tab.document.is_modified = true;
        }
    }

    /// Shared size in half-points (0 = body size), `None` if mixed.
    pub fn selection_font_size_half_points(&self) -> Option<u16> {
        self.selection_uniform(|run| run.size)
    }

    /// Shared `run.font`: `Some(None)` = body font, `None` = mixed.
    pub fn selection_font(&self) -> Option<Option<String>> {
        self.selection_uniform(|run| run.font.clone())
    }

    /// The value `f` reads off every run the selection touches, `None` if
    /// they disagree. See `selection_font_size_half_points` for the range.
    fn selection_uniform<T: PartialEq>(&self, f: impl Fn(&Run) -> T) -> Option<T> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (start, end) = match tab.selection {
            Some((a, f)) if a != f => (a.min(f), a.max(f)),
            // With no selection, report the run before the caret, like Word.
            _ if tab.cursor > 0 => (tab.cursor - 1, tab.cursor),
            _ => (0, 1),
        };

        let (paragraphs, mut cumulative) = tab.document.paragraphs_in(start, end);
        let mut uniform: Option<T> = None;
        for para in paragraphs {
            for run in &para.runs {
                let run_start = cumulative;
                let run_end = cumulative + run.text.len();
                cumulative = run_end;
                if run_start.max(start) >= run_end.min(end) {
                    continue;
                }
                let value = f(run);
                match &uniform {
                    None => uniform = Some(value),
                    Some(seen) if *seen != value => return None,
                    _ => {}
                }
            }
            cumulative += 1; // the paragraph-separating '\n'
        }
        uniform
    }

    /// Applies an explicit font size (half-points) to the selection, or arms it
    /// as the pending format when nothing is selected.
    pub fn set_font_size_half_points(&mut self, half_points: u16) {
        self.apply_formatting_to_selection(FormatOp::FontSize(half_points));
    }

    /// Bounds and step for `AppState.zoom` — 50%-250% in 10% increments,
    /// matching common editors' (VS Code, Word) zoom granularity.
    pub const ZOOM_MIN: f32 = 0.5;
    pub const ZOOM_MAX: f32 = 2.5;
    pub const ZOOM_STEP: f32 = 0.1;

    pub fn zoom_in(&mut self) {
        self.zoom = (self.zoom + Self::ZOOM_STEP).min(Self::ZOOM_MAX);
    }

    pub fn zoom_out(&mut self) {
        self.zoom = (self.zoom - Self::ZOOM_STEP).max(Self::ZOOM_MIN);
    }

    pub fn zoom_reset(&mut self) {
        self.zoom = 1.0;
    }

    pub fn toggle_strikethrough(&mut self) {
        self.apply_formatting_to_selection(FormatOp::Strikethrough(true));
    }

    /// Toggles superscript on the selection (`<w:vertAlign>`).
    pub fn superscript(&mut self) {
        self.apply_formatting_to_selection(FormatOp::VertAlign(VertAlign::Super));
    }

    /// Toggles subscript on the selection.
    pub fn subscript(&mut self) {
        self.apply_formatting_to_selection(FormatOp::VertAlign(VertAlign::Sub));
    }

    /// Restores only runs at exactly the Shrink size.
    fn unshrink_range(
        paragraphs: &mut [Paragraph],
        start: usize,
        end: usize,
        small: u16,
        normal: u16,
    ) {
        if small == normal {
            return;
        }
        let mut cumulative = 0usize;
        for para in paragraphs.iter_mut() {
            for run in &mut para.runs {
                let run_start = cumulative;
                let run_end = cumulative + run.text.len();
                if run_start >= start && run_end <= end && run.size == small {
                    run.size = normal;
                }
                cumulative = run_end;
            }
            cumulative += 1;
        }
    }

    pub fn shrink_text(&mut self) {
        let small_size = self.preferences.small_size_half_points;
        let mut selection = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| t.selection);

        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            let cursor = tab.cursor;
            if selection.is_none() || selection.unwrap().0 == selection.unwrap().1 {
                // With no selection, shrink backwards from the cursor to the
                // nearest preceding card marker.
                let mut start = 0;
                let mut cumulative = 0usize;
                for para in tab.document.paragraphs() {
                    if cumulative >= cursor {
                        break;
                    }
                    let para_len = para.runs.iter().map(|r| r.text.len()).sum::<usize>() + 1; // +1 for newline
                    let is_tag = Self::tag_paragraph_test();
                    let is_analytic = self.analytic_paragraph_test();
                    // Boundary kinds: Tag, Cite, Hat, Pocket, Block, or Analytic
                    let has_style =
                        para.runs
                            .iter()
                            .filter(|r| !r.text.trim().is_empty())
                            .any(|r| {
                                matches!(
                                    r.style,
                                    Some(CardStyle::Cite)
                                        | Some(CardStyle::Hat)
                                        | Some(CardStyle::Pocket)
                                        | Some(CardStyle::Block)
                                        | Some(CardStyle::Tag)
                                        | Some(CardStyle::Analytic)
                                )
                            });
                    let legacy_heading = (1..=4).contains(&para.heading)
                        && para.runs.iter().all(|r| r.style.is_none());
                    if is_tag(para) || is_analytic(para) || has_style || legacy_heading {
                        start = (cumulative + para_len).min(cursor);
                    }
                    cumulative += para_len;
                }
                selection = Some((start, cursor));
            }
        }

        if let Some((a, f)) = selection {
            let (start, end) = (a.min(f), a.max(f));
            if start >= end {
                return;
            }
            let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                return;
            };
            let mut offset = 0;
            let needs_change = tab.document.paragraphs().iter().any(|p| {
                let changed = p.runs.iter().any(|r| {
                    let run_start = offset;
                    offset += r.text.len();
                    run_start < end
                        && offset > start
                        && !r.text.is_empty()
                        && !r.underline
                        && r.size != small_size
                });
                offset += 1;
                changed
            });
            if !needs_change {
                return;
            }
            self.push_undo_snapshot();
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                let (start_para, start_run, start_char) = tab.document.resolve_position(start);
                let (end_para, end_run, end_char) = tab.document.resolve_position(end);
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
                for para in tab.document.paragraphs_mut_slice() {
                    for run in &mut para.runs {
                        let run_start = cumulative;
                        let run_end = cumulative + run.text.len();
                        if run_start >= start && run_end <= end && !run.underline {
                            run.size = small_size;
                        }
                        cumulative = run_end;
                    }
                    cumulative += 1;
                }
                tab.document.is_modified = true;
            }
        }
    }

    pub fn apply_case_to_selection(&mut self, case_type: case_converter::CaseType) {
        let selection = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| t.selection);
        if let Some((a, f)) = selection {
            let (start, end) = (a.min(f), a.max(f));
            if start >= end {
                return;
            }
            self.push_undo_snapshot();
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                map_text_in_range(tab.document.paragraphs_mut_slice(), start, end, |text| {
                    case_converter::apply_case(text, case_type)
                });
                tab.document.is_modified = true;
            }
        }
    }

    /// Collapsing level L hides until the next heading of level L or higher.
    pub fn folded_paragraphs(
        paragraphs: &[Paragraph],
        folded: &std::collections::HashSet<usize>,
    ) -> Vec<bool> {
        let mut hidden = vec![false; paragraphs.len()];
        if folded.is_empty() {
            return hidden;
        }
        // `Some(level)` while inside a collapsed section: hide until a heading
        // at that level or higher closes it.
        let mut hide_until: Option<u8> = None;

        for (i, para) in paragraphs.iter().enumerate() {
            let heading = para.heading;
            if let Some(level) = hide_until {
                // Body text never closes a section, only a heading does.
                if heading != 0 && heading <= level {
                    hide_until = None;
                } else {
                    hidden[i] = true;
                    continue;
                }
            }
            if heading != 0 && folded.contains(&i) {
                hide_until = Some(heading);
            }
        }
        hidden
    }

    /// Drops fold state that can no longer be trusted — see
    /// `Tab.folded_headings`. Called before anything reads or writes it.
    fn sync_fold_state(&mut self) {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        if tab.folded_para_count != tab.document.paragraphs().len() {
            tab.folded_headings.clear();
            tab.folded_para_count = tab.document.paragraphs().len();
            tab.fold_version = tab.fold_version.wrapping_add(1);
        }
    }

    /// Collapses or expands the heading paragraph at `idx`. A no-op on body
    /// text — there is nothing under it to fold.
    pub fn toggle_paragraph_fold(&mut self, idx: usize) {
        self.sync_fold_state();
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        if tab
            .document
            .paragraphs()
            .get(idx)
            .map(|p| p.heading)
            .unwrap_or(0)
            == 0
        {
            return;
        }
        if !tab.folded_headings.remove(&idx) {
            tab.folded_headings.insert(idx);
        }
        tab.fold_version = tab.fold_version.wrapping_add(1);
    }

    /// True when anything is currently collapsed — drives the Fold button's
    /// engaged state and decides which way it toggles.
    pub fn any_folded(&self) -> bool {
        self.workspace
            .tabs
            .get(self.workspace.active_tab)
            .is_some_and(|t| {
                t.folded_para_count == t.document.paragraphs().len()
                    && !t.folded_headings.is_empty()
            })
    }

    /// Collapse all, or expand all if anything is collapsed.
    pub fn toggle_fold(&mut self) {
        self.sync_fold_state();
        let expand = self.any_folded();
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        tab.folded_headings.clear();
        if !expand {
            for (i, para) in tab.document.paragraphs().iter().enumerate() {
                if para.heading != 0 {
                    tab.folded_headings.insert(i);
                }
            }
        }
        tab.folded_para_count = tab.document.paragraphs().len();
        tab.fold_version = tab.fold_version.wrapping_add(1);
    }

    /// Exports `name.md` beside the document and says how it went.
    pub fn wikify_current_tab(&mut self) {
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let Some(path) = &tab.file_path else {
            return self.info("Save the document first, then export it to Wikifi");
        };
        let markdown =
            wikifi_export::export_to_markdown(tab.document.paragraphs(), &tab.document.content());
        match wikifi_export::save_markdown_file(path, &markdown) {
            Ok(()) => {
                let name = path.with_extension("md");
                let name = name.file_name().unwrap_or_default().to_string_lossy();
                self.info(format!("Exported {name}"));
            }
            Err(e) => self.apply_effect(crate::app::command::AppEffect::ShowError(format!(
                "Couldn't export to Wikifi: {e}"
            ))),
        }
    }

    pub fn apply_center_alignment_with_selection(&mut self, selection: Option<(usize, usize)>) {
        // Center alignment for an explicit selection.
        let (start, end) = match selection {
            Some((a, f)) => (a.min(f), a.max(f)),
            None => {
                let cursor = self
                    .workspace
                    .tabs
                    .get(self.workspace.active_tab)
                    .map(|t| t.cursor)
                    .unwrap_or(0);
                (cursor, cursor)
            }
        };

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            apply_paragraph_alignment(
                tab.document.paragraphs_mut_slice(),
                start,
                end,
                Alignment::Center,
            );
            tab.document.is_modified = true;
        }
    }

    pub fn apply_line_alignment(&mut self, alignment: Alignment) {
        if self.refuse_table_line() {
            return;
        }
        // Current line only.
        let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
            return;
        };
        let cursor = tab.cursor;
        let line_start = tab.document.content()[..cursor]
            .rfind('\n')
            .map(|pos| pos + 1)
            .unwrap_or(0);
        let line_end = tab.document.content()[cursor..]
            .find('\n')
            .map(|pos| cursor + pos)
            .unwrap_or(tab.document.content().len());

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            apply_paragraph_alignment(
                tab.document.paragraphs_mut_slice(),
                line_start,
                line_end,
                alignment,
            );
            tab.document.is_modified = true;
        }
    }

    /// Shared by the ribbon and keybinds. Cite and Emphasis apply to the selection, so aren't card
    /// styles.
    pub fn apply_card_style(&mut self, kind: CardStyleKind) {
        if self.refuse_table_line() {
            return;
        }
        let size = self.card_size_half_points(kind);

        self.apply_formatting_to_line(FormatOp::Bold(true));
        self.apply_formatting_to_line(FormatOp::FontSize(size));
        self.apply_formatting_to_line(FormatOp::Style(Some(kind.card_style())));
        self.apply_formatting_to_line(FormatOp::Box(false));
        self.apply_formatting_to_line(FormatOp::DoubleUnderline(false));
        self.apply_formatting_to_line(FormatOp::Underline(false));
        match kind {
            CardStyleKind::Pocket => self.apply_formatting_to_line(FormatOp::Box(true)),
            CardStyleKind::Hat => self.apply_formatting_to_line(FormatOp::DoubleUnderline(true)),
            CardStyleKind::Block => self.apply_formatting_to_line(FormatOp::Underline(true)),
            CardStyleKind::Tag => {}
        }

        // A line can't be both heading and list: two `<w:pStyle>` would be invalid OOXML.
        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            let line_idx = tab.document.content()[..tab.cursor].matches('\n').count();
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(line_idx) {
                    para.heading = kind.heading_level();
                    para.list = None;
                }
            }
        }

        if kind.is_centered() {
            let tab = self.workspace.tabs.get_mut(self.workspace.active_tab);
            if let Some(t) = tab {
                let cursor = t.cursor;
                let line_start = t.document.content()[..cursor]
                    .rfind('\n')
                    .map(|pos| pos + 1)
                    .unwrap_or(0);
                let line_end = t.document.content()[cursor..]
                    .find('\n')
                    .map(|pos| cursor + pos)
                    .unwrap_or(t.document.content().len());
                self.apply_center_alignment_with_selection(Some((line_start, line_end)));
            }
        }
    }

    /// Cite applies to the selection; shared by ribbon and keybind. Analytic is Tag-like but not a
    /// heading, so it stays out of Nav, folding and export.
    pub fn apply_analytic_style(&mut self) {
        if self.refuse_table_line() {
            return;
        }
        let size = self.preferences.tag_size_half_points;
        let color = self.preferences.analytic_color.clone();
        self.apply_formatting_to_line(FormatOp::Bold(true));
        self.apply_formatting_to_line(FormatOp::FontSize(size));
        self.apply_formatting_to_line(FormatOp::Color(Some(color)));
        self.apply_formatting_to_line(FormatOp::Style(Some(CardStyle::Analytic)));

        if let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) {
            let line_idx = tab.document.content()[..tab.cursor].matches('\n').count();
            if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(line_idx) {
                    para.heading = 0;
                }
            }
        }
    }

    /// Undertag (Ctrl+Alt+F8): CardMirror's short note under a tag, in dark
    /// green italic Times New Roman 12pt. Never a heading.
    pub fn apply_undertag_style(&mut self) {
        if self.refuse_table_line() {
            return;
        }
        self.apply_formatting_to_line(FormatOp::Italic(true));
        self.apply_formatting_to_line(FormatOp::FontSize(24));
        self.apply_formatting_to_line(FormatOp::Color(Some("385623".into())));
        self.apply_formatting_to_line(FormatOp::FontFamily(Some("Times New Roman".into())));
        self.apply_formatting_to_line(FormatOp::Style(Some(CardStyle::Undertag)));
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let line_idx = tab.document.content()[..tab.cursor].matches('\n').count();
        if let Some(para) = tab.document.paragraphs_mut_slice().get_mut(line_idx) {
            para.heading = 0;
        }
    }

    /// Recognises analytics: the run marker, else the formatting signature.
    fn analytic_paragraph_test(&self) -> impl Fn(&Paragraph) -> bool {
        let size = self.preferences.tag_size_half_points;
        let color = self.preferences.analytic_color.clone();
        move |para: &Paragraph| {
            // A blank line is never an analytic, however its runs are styled.
            let has_text = !para.runs.iter().all(|r| r.text.trim().is_empty());
            if !has_text {
                return false;
            }
            let substantive = || para.runs.iter().filter(|r| !r.text.trim().is_empty());

            // The marker is authoritative.
            if substantive().any(|r| r.style.is_some()) {
                return substantive().all(|r| r.style == Some(CardStyle::Analytic));
            }

            // No marker (older or foreign files): match what `apply_analytic_style` produces.
            para.heading == 0
                && substantive()
                    .all(|r| r.bold && r.size == size && r.color.as_deref() == Some(color.as_str()))
        }
    }

    /// Removes whole analytic lines.
    pub fn delete_analytics(&mut self) {
        let is_analytic = self.analytic_paragraph_test();
        let any = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.document.paragraphs().iter().any(&is_analytic))
            .unwrap_or(false);
        // No undo entry for a no-op — Ctrl+Z should undo what the user did.
        if !any {
            return;
        }

        self.push_undo_snapshot();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.document.retain_paragraphs(|para| !is_analytic(para));
            // Every rich-text-aware function assumes at least one paragraph and
            // one run always exist (`default_paragraphs`).
            if tab.document.paragraphs().is_empty() {
                tab.document.replace_paragraphs(default_paragraphs());
            }
            // The cursor and any selection pointed into text that is gone.
            tab.cursor = clamp_to_char_boundary(
                &tab.document.content(),
                tab.cursor.min(tab.document.content().len()),
            );
            tab.selection = None;
            tab.document.is_modified = true;
        }
    }

    /// Promotes every analytic to a Tag: drops the color and sets the heading.
    pub fn convert_analytics_to_tags(&mut self) {
        let is_analytic = self.analytic_paragraph_test();

        let any = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.document.paragraphs().iter().any(&is_analytic))
            .unwrap_or(false);
        // No undo entry for a no-op — Ctrl+Z should undo what the user did.
        if !any {
            return;
        }

        self.push_undo_snapshot();
        let tag_heading = CardStyleKind::Tag.heading_level();
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            for para in tab.document.paragraphs_mut_slice() {
                if !is_analytic(para) {
                    continue;
                }
                for run in &mut para.runs {
                    run.color = None;
                    // Retag the marker too, or `tag_paragraph_test` still calls the line Analytic.
                    run.style = Some(CardStyle::Tag);
                }
                para.heading = tag_heading;
                crate::document_ops::merge_adjacent_same_format_runs(&mut para.runs);
            }
            tab.document.is_modified = true;
        }
    }

    /// Sets attributes directly: going through `apply_formatting_to_selection` would toggle off
    /// already-bold text, add several undo steps, and arm `pending_formats`.
    pub fn apply_emphasis_style(&mut self) {
        let ranges: Option<Vec<(usize, usize)>> = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .and_then(|t| {
                if !t.similar_ranges.is_empty() {
                    Some(t.similar_ranges.clone())
                } else {
                    t.selection.map(|(a, f)| vec![(a.min(f), a.max(f))])
                }
            });

        let bold = self.preferences.emphasis_bold;
        let underline = self.preferences.emphasis_underline;
        let boxed = self.preferences.emphasis_box;
        let size = self
            .preferences
            .emphasis_change_size
            .then_some(self.preferences.emphasis_size_half_points);

        let apply_all = |paragraphs: &mut [Paragraph], start: usize, end: usize| {
            if bold {
                apply_formatting(paragraphs, start, end, FormatOp::Bold(true));
            }
            if underline {
                apply_formatting(paragraphs, start, end, FormatOp::Underline(true));
            }
            // Not `FormatOp::Box`, which is Pocket's paragraph-wide box.
            if let Some(size) = size {
                apply_formatting(paragraphs, start, end, FormatOp::FontSize(size));
            }
            apply_formatting(paragraphs, start, end, FormatOp::Emphasis(true));
            if boxed {
                apply_formatting(paragraphs, start, end, FormatOp::EmphasisBox(true));
            }
        };

        match ranges {
            Some(ranges) => {
                self.push_format_snapshot();
                if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                    for &(start, end) in &ranges {
                        apply_all(tab.document.paragraphs_mut_slice(), start, end);
                    }
                    tab.document.is_modified = true;
                }
            }
            None => {
                let Some(tab) = self.workspace.tabs.get(self.workspace.active_tab) else {
                    return;
                };
                let cursor = tab.cursor;
                let content_len = tab.document.content().len();
                if cursor < content_len {
                    let next_char_boundary = char_right(&tab.document.content(), cursor);
                    self.push_undo_snapshot();
                    if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
                        apply_all(
                            tab.document.paragraphs_mut_slice(),
                            cursor,
                            next_char_boundary,
                        );
                        tab.document.is_modified = true;
                    }
                }
            }
        }
    }

    pub fn apply_cite_style(&mut self) {
        self.apply_formatting_to_selection(FormatOp::Bold(true));
        let size = self.preferences.cite_size_half_points;
        self.apply_formatting_to_selection(FormatOp::FontSize(size));
        self.apply_formatting_to_selection(FormatOp::Style(Some(CardStyle::Cite)));
    }

    pub fn undo(&mut self) {
        self.step_history(|d| (&mut d.undo_stack, &mut d.redo_stack));
    }

    pub fn redo(&mut self) {
        self.step_history(|d| (&mut d.redo_stack, &mut d.undo_stack));
    }

    /// Moves one step along the history; `stacks` picks `(from, to)`.
    fn step_history(
        &mut self,
        stacks: impl Fn(&mut DocumentBuffer) -> (&mut Vec<Vec<Paragraph>>, &mut Vec<Vec<Paragraph>>),
    ) {
        let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) else {
            return;
        };
        let doc = &mut tab.document;
        // Skip steps recorded by commands that changed nothing.
        let next = loop {
            match stacks(doc).0.pop() {
                Some(p) if p == doc.paragraphs() => continue,
                Some(p) => break p,
                None => return,
            }
        };
        doc.remember_saved();
        doc.mark_changed();
        let before = doc.plain_text_index();
        let current = doc.replace_paragraphs(next);
        stacks(doc).1.push(current);
        let cap = undo_stack_cap_for_snapshot_size(snapshot_byte_estimate(
            &doc.content(),
            doc.paragraphs(),
        ));
        while stacks(doc).1.len() > cap {
            stacks(doc).1.remove(0);
        }
        // Break the coalescing window so the next edit doesn't merge into an older step.
        doc.last_edit_at = None;
        doc.is_modified = doc.saved.as_deref() != Some(doc.paragraphs());

        let after = doc.plain_text_index();
        if let Some(end) = change_end(&before.text, &after.text) {
            tab.cursor = end;
            tab.pending_reveal_cursor = true;
        }
        tab.cursor = clamp_to_char_boundary(&after.text, tab.cursor);
        tab.selection = None;
        tab.similar_ranges.clear();
        if !tab.document.is_modified {
            tab.last_snapshot_version = tab.document.content_version;
            crate::recovery::delete_snapshot(tab.id);
        }
    }

    pub fn copy_selection(&self) -> Option<String> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (a, f) = tab.selection?;
        let (start, end) = (a.min(f), a.max(f));
        Some(tab.document.content()[start..end].to_string())
    }

    /// Clipboard metadata for the selection, tagged with its document.
    pub fn copy_selection_metadata(&self) -> String {
        crate::rich_clipboard::with_source(
            crate::rich_clipboard::encode_with_lengths(
                &self.copy_selection_runs().unwrap_or_default(),
                &self.copy_selection_paragraph_attrs().unwrap_or_default(),
            ),
            &self.clipboard_source(),
        )
    }

    /// Names the active tab's document in clipboard metadata.
    pub(crate) fn clipboard_source(&self) -> String {
        let tab = self.workspace.tabs.get(self.workspace.active_tab);
        format!(
            "{}:{}:{}",
            std::process::id(),
            tab.map_or(usize::MAX, |t| t.id.0),
            tab.and_then(|t| t.file_path.as_deref())
                .unwrap_or(std::path::Path::new(""))
                .display()
        )
    }

    /// Note refs and comments survive only a paste back into their own document, and a comment
    /// only when its text was cut: a copy would stretch it over everything in between.
    pub(crate) fn decode_clipboard(
        &self,
        metadata: &str,
        text: &str,
    ) -> Option<(String, Vec<Run>, Vec<crate::rich_clipboard::ParagraphAttrs>)> {
        let (mut runs, attrs) = crate::rich_clipboard::decode(metadata, text)?;
        let same_doc =
            crate::rich_clipboard::source(metadata) == Some(self.clipboard_source().as_str());
        if runs.iter().any(|r| !r.comments.is_empty()) {
            let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
            let doc = tab.document.paragraphs().iter().flat_map(|p| &p.runs);
            let in_use: std::collections::HashSet<_> = doc.flat_map(|r| &r.comments).collect();
            for run in &mut runs {
                run.comments.retain(|id| same_doc && !in_use.contains(id));
            }
        }
        if same_doc || runs.iter().all(|r| r.footnote.is_none()) {
            return Some((text.to_string(), runs, attrs));
        }
        let mut p = [Paragraph {
            runs: runs.into(),
            ..Paragraph::default()
        }];
        crate::document_ops::strip_note_refs(&mut p);
        let [Paragraph { runs, .. }] = p;
        Some((
            runs.iter().map(|r| r.text.as_str()).collect(),
            runs.to_vec(),
            attrs,
        ))
    }

    pub fn copy_selection_runs(&self) -> Option<Vec<Run>> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (a, f) = tab.selection?;
        let (start, end) = (a.min(f), a.max(f));
        Some(crate::document_ops::runs_in_range(
            tab.document.paragraphs(),
            start,
            end,
        ))
    }

    /// What each selected paragraph carries besides its runs.
    pub fn copy_selection_paragraph_attrs(
        &self,
    ) -> Option<Vec<crate::rich_clipboard::ParagraphAttrs>> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (a, f) = tab.selection?;
        let (start, end) = (a.min(f), a.max(f));
        Some(crate::document_ops::paragraph_attrs_in_range(
            tab.document.paragraphs(),
            start,
            end,
        ))
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let (a, f) = tab.selection?;
        let (start, end) = (a.min(f), a.max(f));
        let text = tab.document.content()[start..end].to_string();
        self.delete_selection();
        Some(text)
    }

    pub fn insert_str(&mut self, text: &str) {
        // Typing-like insert: `
        // ` splits like Enter. Paste uses `insert_str_with_runs` so the destination line keeps its
        // style. Empty is a no-op.
        if text.is_empty() || self.refuse_table_typing() {
            return;
        }
        self.push_undo_snapshot();
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.selection.is_some())
            .unwrap_or(false)
        {
            self.delete_selection_raw();
        }
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.cursor = clamp_to_char_boundary(&tab.document.content(), tab.cursor);
            buffer_insert_str(&mut tab.document, tab.cursor, text);
            tab.cursor += text.len(); // text is valid UTF-8 so len() == byte count
            tab.document.is_modified = true;
        }
        if let Some(rec) = self.global_vim.vim_insertion_recording.as_mut() {
            rec.push_str(text);
        }
    }

    /// `insert_str` that keeps the pasted runs' formatting.
    pub fn insert_str_with_runs(&mut self, text: &str, runs: &[Run]) {
        self.insert_str_with_runs_and_paragraphs(text, runs, &[]);
    }

    /// Re-applies paragraph attributes afterwards, since `split_paragraph_at` resets them (right
    /// for Enter, wrong for paste).
    pub fn insert_str_with_runs_and_paragraphs(
        &mut self,
        text: &str,
        runs: &[Run],
        paragraph_attrs: &[crate::rich_clipboard::ParagraphAttrs],
    ) {
        if text.is_empty() || self.refuse_table_typing() {
            return;
        }
        self.push_undo_snapshot();
        if self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .map(|t| t.selection.is_some())
            .unwrap_or(false)
        {
            self.delete_selection_raw();
        }
        if let Some(tab) = self.workspace.tabs.get_mut(self.workspace.active_tab) {
            tab.cursor = clamp_to_char_boundary(&tab.document.content(), tab.cursor);
            // Resolve before the insert moves offsets.
            let first_para = tab.document.resolve_position(tab.cursor).0;
            let target =
                crate::document_ops::PasteTarget::at(tab.document.paragraphs(), tab.cursor);
            buffer_insert_str_with_runs(&mut tab.document, tab.cursor, text, runs);
            tab.cursor += text.len();
            tab.pending_reveal_cursor = true;
            tab.document.is_modified = true;

            crate::document_ops::apply_pasted_paragraph_attrs(
                tab.document.paragraphs_mut_slice(),
                first_para,
                text.matches('\n').count() + 1,
                paragraph_attrs,
                target,
            );
        }
        if let Some(rec) = self.global_vim.vim_insertion_recording.as_mut() {
            rec.push_str(text);
        }
    }

    /// Own metadata wins, then HTML, then plain text.
    pub fn paste_clipboard(&mut self, text: &str, metadata: Option<&str>, html: Option<&str>) {
        if let Some((text, runs, paras)) = metadata.and_then(|m| self.decode_clipboard(m, text)) {
            return self.insert_str_with_runs_and_paragraphs(&text, &runs, &paras);
        }
        match html.filter(|h| !h.trim().is_empty()) {
            Some(h) => {
                let size = self.effective_normal_size_half_points();
                let (plain, runs, paras) = crate::html_paste::paragraphs_to_paste(
                    &crate::html_paste::html_to_paragraphs(h, size),
                );
                self.insert_str_with_runs_and_paragraphs(&plain, &runs, &paras);
            }
            None => self.insert_str_with_runs(text, &[]),
        }
    }

    /// `(plain text, HTML)` of the selection, else the cursor's card.
    pub fn rich_text_for_copy(&self) -> Option<(String, String)> {
        let paras = self.copy_source()?;
        Some((
            crate::html_paste::paragraphs_to_paste(&paras).0,
            crate::html_paste::paragraphs_to_html(&paras),
        ))
    }

    /// Width capped to the page; bytes stay on the run until save.
    pub fn insert_picture(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        use crate::document::{Drawing, NewMedia, OBJECT_CHAR};
        const REFUSED: &str = "Only PNG and JPEG pictures can be inserted";
        let ext = crate::picture::image_ext(&bytes).ok_or(REFUSED)?;
        let (w, h) = crate::picture::image_size(&bytes).ok_or(REFUSED)?;
        // ponytail: Letter with 1in margins (6.5in at 96 DPI); read the file's sectPr if A4 users notice
        let (cx, cy) = crate::picture::capped_extent(w, h, 624.0);
        let tab = self
            .workspace
            .tabs
            .get(self.workspace.active_tab)
            .ok_or("No active tab")?;
        let doc_pr = tab
            .document
            .paragraphs()
            .iter()
            .flat_map(|p| {
                crate::docx_parser::raw_xml(p).into_iter().chain(
                    p.runs
                        .iter()
                        .filter_map(|r| Some(&*r.drawing.as_ref()?.xml)),
                )
            })
            .map(crate::picture::max_doc_pr_id)
            .max()
            .unwrap_or(0)
            + 1;
        let run = Run {
            text: OBJECT_CHAR.to_string(),
            drawing: Some(Drawing {
                xml: crate::picture::drawing_xml("", cx, cy, doc_pr).into(),
                embed: None,
                cx,
                cy,
                new_media: Some(std::sync::Arc::new(NewMedia { bytes, ext })),
            }),
            ..Run::default()
        };
        self.insert_str_with_runs_and_paragraphs(&OBJECT_CHAR.to_string(), &[run], &[]);
        Ok(())
    }
}

impl AppState {
    pub fn execute(
        &mut self,
        command: crate::app::command::AppCommand,
    ) -> Vec<crate::app::command::AppEffect> {
        use crate::app::command::AppCommand;

        match command {
            AppCommand::ApplyFormatting(op) => {
                self.apply_formatting_to_selection(op);
                vec![]
            }
            AppCommand::ApplyCardStyle(kind) => {
                self.apply_card_style(kind);
                vec![]
            }
            AppCommand::ApplyCiteStyle => {
                self.apply_cite_style();
                vec![]
            }
            AppCommand::ApplyAnalyticStyle => {
                self.apply_analytic_style();
                vec![]
            }
            AppCommand::ApplyEmphasisStyle => {
                self.apply_emphasis_style();
                vec![]
            }
            AppCommand::ClearFormatting => {
                self.clear_formatting();
                vec![]
            }
            AppCommand::ToggleStrikethrough => {
                self.toggle_strikethrough();
                vec![]
            }
            AppCommand::ApplyCaseToSelection(case_type) => {
                self.apply_case_to_selection(case_type);
                vec![]
            }
            AppCommand::ApplyLineAlignment(alignment) => {
                self.apply_line_alignment(alignment);
                vec![]
            }
            AppCommand::ToggleFold => {
                self.toggle_fold();
                vec![]
            }
            AppCommand::ToggleInvisibilityMode => {
                self.toggle_invisibility_mode();
                vec![]
            }
            AppCommand::ToggleSidebarMode => {
                self.toggle_sidebar_mode();
                vec![]
            }
            AppCommand::ToggleSidebar => {
                self.ui.sidebar_visible = !self.ui.sidebar_visible;
                vec![]
            }
            AppCommand::SwitchTab(id) => {
                self.switch_to(id);
                vec![]
            }
            AppCommand::Undo => {
                self.undo();
                vec![]
            }
            AppCommand::Redo => {
                self.redo();
                vec![]
            }
            AppCommand::ClearToast => {
                self.ui.notifications.clear();
                self.ui.show_message_log = false;
                vec![]
            }
            AppCommand::Backspace => {
                self.backspace();
                vec![]
            }
            AppCommand::DeleteForward => {
                self.delete_forward();
                vec![]
            }
            AppCommand::InsertChar(ch) => {
                self.insert_char(ch);
                vec![]
            }
            AppCommand::IndentListItem => {
                let in_list = self
                    .workspace
                    .tabs
                    .get(self.workspace.active_tab)
                    .is_some_and(|t| {
                        let (para_idx, ..) = crate::document_ops::resolve_position(
                            t.document.paragraphs(),
                            t.cursor,
                        );
                        t.document
                            .paragraphs()
                            .get(para_idx)
                            .is_some_and(|p| p.list.is_some())
                    });
                if in_list {
                    self.indent_list_item();
                } else {
                    self.insert_char('\t');
                }
                vec![]
            }
            AppCommand::OutdentListItem => {
                self.outdent_list_item();
                vec![]
            }
            AppCommand::MoveLeft => {
                self.move_left();
                vec![]
            }
            AppCommand::MoveRight => {
                self.move_right();
                vec![]
            }
            AppCommand::ExtendLeft => {
                self.extend_left();
                vec![]
            }
            AppCommand::ExtendRight => {
                self.extend_right();
                vec![]
            }
            AppCommand::Save => self
                .workspace
                .tabs
                .get(self.workspace.active_tab)
                .map(|tab| vec![crate::app::command::AppEffect::PerformSave(tab.id)])
                .unwrap_or_default(),
            AppCommand::SaveAs => self
                .workspace
                .tabs
                .get(self.workspace.active_tab)
                .map(|tab| vec![crate::app::command::AppEffect::PromptSaveAs(tab.id)])
                .unwrap_or_default(),
            AppCommand::OpenFile => vec![crate::app::command::AppEffect::PromptOpenFile],
            AppCommand::OpenFolder => vec![crate::app::command::AppEffect::PromptOpenFolder],
            AppCommand::OpenFileAt(path) => {
                vec![crate::app::command::AppEffect::LoadDocument(path)]
            }
            AppCommand::OpenFileInCurrentTab(path) => {
                let replaceable = self
                    .pane_tab_index(self.workspace().focused_pane)
                    .filter(|&i| {
                        self.workspace()
                            .tabs
                            .get(i)
                            .is_some_and(|t| !t.document.is_modified)
                    })
                    .and_then(|i| self.workspace().tabs.get(i).map(|t| t.id));
                vec![crate::app::command::AppEffect::LoadDocumentInCurrentTab(
                    path,
                    replaceable,
                )]
            }
            AppCommand::RefreshFileTree => {
                vec![crate::app::command::AppEffect::ScanWorkspace(
                    self.workspace.working_directory.clone(),
                )]
            }
            AppCommand::ReopenClosedTab => self
                .workspace
                .closed_tabs
                .pop()
                .map(crate::app::command::AppEffect::LoadDocument)
                .into_iter()
                .collect(),
            command @ AppCommand::VimKey { .. } => self.execute_vim_command(command).1,
        }
    }

    pub fn execute_vim_command(
        &mut self,
        command: AppCommand,
    ) -> (bool, Vec<crate::app::command::AppEffect>) {
        let AppCommand::VimKey {
            key,
            shift,
            key_char,
        } = command
        else {
            return (false, Vec::new());
        };
        let handled = self.handle_vim_key(&key, shift, key_char.as_deref());
        let mut effects = Vec::new();
        if let Some((text, metadata)) = self.take_pending_clipboard_sync() {
            effects.push(crate::app::command::AppEffect::WriteClipboard { text, metadata });
        }
        if let Some(action) = self.take_pending_vim_action() {
            effects.push(crate::app::command::AppEffect::DispatchKeybind(action));
        }
        effects.append(&mut self.global_vim.pending_effects);
        (handled, effects)
    }

    pub fn dispatch(&mut self, command: crate::app::command::AppCommand) {
        for effect in self.execute(command) {
            self.apply_effect(effect);
        }
    }

    pub fn toggle_message_log(&mut self) {
        self.ui.show_message_log = !self.ui.show_message_log;
    }

    /// Every toast goes through here; the log keeps the newest 50.
    pub fn push_notification(
        &mut self,
        severity: crate::state::NotificationSeverity,
        message: String,
    ) {
        self.ui.notifications.push(crate::state::Notification {
            severity,
            message,
            created_at: Instant::now(),
        });
        while self.ui.notifications.len() > 50 {
            self.ui.notifications.remove(0);
        }
    }

    pub fn apply_effect(&mut self, effect: crate::app::command::AppEffect) {
        match effect {
            crate::app::command::AppEffect::ReportError(error) => {
                self.push_notification(crate::state::NotificationSeverity::Error, error.to_string())
            }
            crate::app::command::AppEffect::ShowError(message) => {
                self.push_notification(crate::state::NotificationSeverity::Error, message)
            }
            crate::app::command::AppEffect::ShowInfo(message) => self.info(message),
            crate::app::command::AppEffect::WriteClipboard { .. }
            | crate::app::command::AppEffect::DispatchKeybind(_)
            | crate::app::command::AppEffect::PromptOpenFolder
            | crate::app::command::AppEffect::PromptOpenFile
            | crate::app::command::AppEffect::PromptCleanFolder
            | crate::app::command::AppEffect::LoadDocument(_)
            | crate::app::command::AppEffect::LoadDocumentInCurrentTab(_, _)
            | crate::app::command::AppEffect::ScanWorkspace(_)
            | crate::app::command::AppEffect::PromptSaveAs(_)
            | crate::app::command::AppEffect::PerformSave(_) => {}
        }
    }
}

#[cfg(test)]
#[path = "editing_tests.rs"]
pub(crate) mod tests;
