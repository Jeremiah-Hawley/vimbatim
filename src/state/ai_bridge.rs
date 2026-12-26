use super::AppState;
use crate::document::{CardStyle, Paragraph, Run, TabId};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub(crate) struct AiTabInfo {
    pub id: TabId,
    pub title: String,
    pub path: Option<PathBuf>,
    pub modified: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AiStyle {
    Pocket,
    Hat,
    Block,
    Tag,
    Cite,
    Analytic,
    Emphasis,
    Underline,
    Highlight,
}
impl AiStyle {
    pub(crate) fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "pocket" => Self::Pocket,
            "hat" => Self::Hat,
            "block" => Self::Block,
            "tag" => Self::Tag,
            "cite" => Self::Cite,
            "analytic" => Self::Analytic,
            "emphasis" => Self::Emphasis,
            "underline" => Self::Underline,
            "highlight" => Self::Highlight,
            _ => return None,
        })
    }
    pub(crate) fn card(self) -> Option<CardStyle> {
        Some(match self {
            Self::Pocket => CardStyle::Pocket,
            Self::Hat => CardStyle::Hat,
            Self::Block => CardStyle::Block,
            Self::Tag => CardStyle::Tag,
            Self::Cite => CardStyle::Cite,
            Self::Analytic => CardStyle::Analytic,
            _ => return None,
        })
    }
}
#[derive(Clone, Debug)]
pub(crate) struct AiSelection {
    pub title: String,
    pub text: String,
    pub first_paragraph: usize,
    pub last_paragraph: usize,
}
/// Byte range of `want` in `text`: the `occurrence`-th match (1-based), or
/// the only one when `occurrence` is `None`.
pub(crate) fn ai_match(
    text: &str,
    want: &str,
    occurrence: Option<usize>,
) -> Result<(usize, usize), String> {
    if want.is_empty() {
        return Err("Text match must not be empty".into());
    }
    let starts: Vec<usize> = text.match_indices(want).map(|(i, _)| i).collect();
    let start = match occurrence {
        None if starts.len() > 1 => {
            return Err(format!(
                "Text occurs {} times; pass occurrence to pick one",
                starts.len()
            ))
        }
        None => starts.first(),
        Some(n) => n.checked_sub(1).and_then(|i| starts.get(i)),
    }
    .ok_or("Text not found")?;
    Ok((*start, start + want.len()))
}
impl AppState {
    pub(crate) fn ai_tabs(&self) -> Vec<AiTabInfo> {
        self.workspace
            .tabs
            .iter()
            .map(|t| AiTabInfo {
                id: t.id,
                title: t.title.clone(),
                path: t.file_path.clone(),
                modified: t.document.is_modified,
            })
            .collect()
    }
    pub(crate) fn ai_paragraphs(&self, id: TabId) -> Option<&[Paragraph]> {
        self.workspace
            .tabs
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.document.paragraphs())
    }
    pub(crate) fn ai_active_context(&self) -> Option<AiSelection> {
        let tab = self.workspace.tabs.get(self.workspace.active_tab)?;
        let content = tab.document.content();
        let (start, end) = tab
            .selection
            .map(|(a, b)| (a.min(b), a.max(b)))
            .unwrap_or((tab.cursor, tab.cursor));
        let start = crate::state::vim_motion::clamp_to_char_boundary(&content, start);
        let end = crate::state::vim_motion::clamp_to_char_boundary(&content, end).max(start);
        let first = content[..start].matches('\n').count() + 1;
        let last = if end > start {
            content[..end].matches('\n').count() + 1
        } else {
            first
        };
        Some(AiSelection {
            title: tab.title.clone(),
            text: content[start..end].to_string(),
            first_paragraph: first,
            last_paragraph: last,
        })
    }
    pub(crate) fn ai_content_version(&self, id: TabId) -> Option<u64> {
        self.workspace
            .tabs
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.document.content_version)
    }
    pub(crate) fn ai_tab_for_path(&self, path: &Path) -> Option<TabId> {
        let canonical = path.canonicalize().ok()?;
        self.workspace
            .tabs
            .iter()
            .find(|t| {
                t.file_path
                    .as_ref()
                    .is_some_and(|p| p == path || p.canonicalize().is_ok_and(|p| p == canonical))
            })
            .map(|t| t.id)
    }
    fn ai_tab_mut(&mut self, id: TabId) -> Result<&mut super::Tab, String> {
        self.workspace
            .tabs
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| "Document tab is no longer open".into())
    }
    fn ai_snapshot(tab: &mut super::Tab) {
        tab.document.remember_saved();
        tab.document.typing = false;
        tab.document
            .undo_stack
            .push(tab.document.paragraphs().to_vec());
        let cap = super::undo_stack_cap_for_snapshot_size(super::snapshot_byte_estimate(
            &tab.document.content(),
            tab.document.paragraphs(),
        ));
        while tab.document.undo_stack.len() > cap {
            tab.document.undo_stack.remove(0);
        }
        tab.document.redo_stack.clear();
        tab.document.mark_changed();
        tab.document.is_modified = true;
        tab.document.last_edit_at = None;
    }
    fn ai_clamp_position(tab: &mut super::Tab) {
        let content = tab.document.content();
        tab.cursor = crate::state::vim_motion::clamp_to_char_boundary(&content, tab.cursor);
        tab.selection = tab.selection.map(|(a, b)| {
            (
                crate::state::vim_motion::clamp_to_char_boundary(&content, a),
                crate::state::vim_motion::clamp_to_char_boundary(&content, b),
            )
        });
        tab.similar_ranges.clear();
    }
    pub(crate) fn ai_insert_paragraphs(
        &mut self,
        id: TabId,
        after: usize,
        texts: &[String],
    ) -> Result<(), String> {
        if texts.is_empty() {
            return Err("No paragraphs to insert".into());
        }
        let new: Vec<Paragraph> = texts
            .iter()
            .flat_map(|s| s.split('\n'))
            .map(|s| Paragraph {
                runs: vec![Run {
                    text: s.into(),
                    ..Run::default()
                }]
                .into(),
                ..Paragraph::default()
            })
            .collect();
        self.ai_insert_formatted(id, after, new)
    }
    /// Inserts ready-made paragraphs, formatting included, as one undo step.
    pub(crate) fn ai_insert_formatted(
        &mut self,
        id: TabId,
        after: usize,
        new: Vec<Paragraph>,
    ) -> Result<(), String> {
        let tab = self.ai_tab_mut(id)?;
        if after > tab.document.paragraphs().len() {
            return Err("Paragraph position is out of range".into());
        }
        Self::ai_snapshot(tab);
        Self::ai_splice(tab, after, new);
        Ok(())
    }
    /// Inserts at the end of `heading`'s section, outside undo: every undo/redo snapshot gets the
    /// same paragraphs, so the card survives the user's undo.
    pub(crate) fn ai_deliver(
        &mut self,
        id: TabId,
        heading: &str,
        new: Vec<Paragraph>,
    ) -> Result<usize, String> {
        let tab = self.ai_tab_mut(id)?;
        let at = crate::ai::doc_text::heading_end(tab.document.paragraphs(), heading)?;
        let doc = &mut tab.document;
        for snap in doc.undo_stack.iter_mut().chain(doc.redo_stack.iter_mut()) {
            if let Ok(i) = crate::ai::doc_text::heading_end(snap, heading) {
                snap.splice(i..i, new.iter().cloned());
            }
        }
        doc.mark_changed();
        doc.is_modified = true;
        doc.saved = None; // undo keeps the delivery, so it can't get back to the saved text
        Self::ai_splice(tab, at, new);
        Ok(at + 1)
    }
    /// Inserts `new` before paragraph index `at`, moving the cursor and
    /// selection with the text they sit on.
    fn ai_splice(tab: &mut super::Tab, at: usize, new: Vec<Paragraph>) {
        let p = tab.document.paragraphs();
        let offset: usize = p[..at].iter().map(|p| plain_len(p) + 1).sum();
        let grown: usize = new.iter().map(|p| plain_len(p) + 1).sum();
        // Appending after the last paragraph moves nothing.
        let shift = |o: usize| {
            if at < p.len() && o >= offset {
                o + grown
            } else {
                o
            }
        };
        tab.cursor = shift(tab.cursor);
        tab.selection = tab.selection.map(|(a, b)| (shift(a), shift(b)));
        tab.document.edit_structure(|p| {
            p.splice(at..at, new);
        });
        Self::ai_clamp_position(tab);
    }
    /// Opens a blank tab for the agent without switching to it, titled
    /// `Scratch N` (unique, since documents are found by title).
    pub(crate) fn ai_new_scratch_tab(&mut self) -> String {
        let titles: Vec<String> = self
            .workspace
            .tabs
            .iter()
            .map(|t| t.title.clone())
            .collect();
        let title = (1..)
            .map(|n| format!("Scratch {n}"))
            .find(|t| !titles.contains(t))
            .unwrap_or_default();
        let id = self.push_empty_tab();
        if let Ok(tab) = self.ai_tab_mut(id) {
            tab.title = title.clone();
        }
        title
    }
    /// A scratch tab holding `text`, with `runs` as its formatting when there are any. Returns its
    /// title and its number of paragraphs.
    pub(crate) fn ai_new_tab_with(
        &mut self,
        text: &str,
        runs: &[Run],
    ) -> Result<(String, usize), String> {
        let title = self.ai_new_scratch_tab();
        let tab = self.workspace.tabs.last_mut().ok_or("No tab")?;
        crate::document_ops::buffer_insert_str_with_runs(&mut tab.document, 0, text, runs);
        tab.document.mark_changed();
        Ok((title, tab.document.paragraphs().len()))
    }
    fn ai_refuse_table(tab: &super::Tab, paragraph: usize) -> Result<(), String> {
        let row = tab.document.paragraphs().get(paragraph.wrapping_sub(1));
        match row.is_some_and(|p| p.table.is_some()) {
            true => Err(format!(
                "Paragraph {paragraph} is a table row, and tables can't be edited"
            )),
            false => Ok(()),
        }
    }
    /// Swaps in rewritten paragraphs (1-based numbers) as one undo step.
    pub(crate) fn ai_set_paragraphs(
        &mut self,
        id: TabId,
        new: Vec<(usize, Paragraph)>,
    ) -> Result<(), String> {
        let tab = self.ai_tab_mut(id)?;
        let len = tab.document.paragraphs().len();
        if new.iter().any(|(n, _)| *n == 0 || *n > len) {
            return Err("Paragraph number is out of range".into());
        }
        for (n, _) in &new {
            Self::ai_refuse_table(tab, *n)?;
        }
        Self::ai_snapshot(tab);
        tab.document.edit_structure(|p| {
            for (n, paragraph) in new {
                p[n - 1] = paragraph;
            }
        });
        Self::ai_clamp_position(tab);
        Ok(())
    }
    pub(crate) fn ai_replace_text(
        &mut self,
        id: TabId,
        paragraph: usize,
        old: &str,
        new: &str,
    ) -> Result<(), String> {
        if old.is_empty() || new.contains('\n') {
            return Err(
                "Match must be non-empty and replacement must stay within one paragraph".into(),
            );
        }
        let tab = self.ai_tab_mut(id)?;
        let Some(p) = tab.document.paragraphs().get(
            paragraph
                .checked_sub(1)
                .ok_or("Paragraph number starts at 1")?,
        ) else {
            return Err("Paragraph number is out of range".into());
        };
        Self::ai_refuse_table(tab, paragraph)?;
        let text: String = p.runs.iter().map(|r| r.text.as_str()).collect();
        let mut matches = text.match_indices(old);
        let Some((start, _)) = matches.next() else {
            return Err("Text not found".into());
        };
        if matches.next().is_some() {
            return Err("Text occurs more than once".into());
        }
        let end = start + old.len();
        let mut offset = 0;
        let mut inserted = false;
        let mut runs = Vec::new();
        for run in &p.runs {
            let run_start = offset;
            let run_end = offset + run.text.len();
            offset = run_end;
            if run_end <= start || run_start >= end {
                runs.push(run.clone());
                continue;
            }
            let local_start = start.saturating_sub(run_start).min(run.text.len());
            let local_end = end.saturating_sub(run_start).min(run.text.len());
            if local_start > 0 {
                let mut prefix = run.clone();
                prefix.text = run.text[..local_start].to_string();
                runs.push(prefix);
            }
            if !inserted {
                if !new.is_empty() {
                    let mut replacement = run.clone();
                    replacement.text = new.to_string();
                    runs.push(replacement);
                }
                inserted = true;
            }
            if local_end < run.text.len() {
                let mut suffix = run.clone();
                suffix.text = run.text[local_end..].to_string();
                runs.push(suffix);
            }
        }
        Self::ai_snapshot(tab);
        tab.document
            .edit_structure(|p| p[paragraph - 1].runs = runs.into());
        Self::ai_clamp_position(tab);
        Ok(())
    }
    pub(crate) fn ai_delete_paragraphs(
        &mut self,
        id: TabId,
        first: usize,
        last: usize,
    ) -> Result<(), String> {
        let tab = self.ai_tab_mut(id)?;
        let n = tab.document.paragraphs().len();
        if first == 0 || first > last || last > n {
            return Err("Paragraph range is out of bounds".into());
        }
        Self::ai_snapshot(tab);
        tab.document.edit_structure(|p| {
            p.drain(first - 1..last);
            if p.is_empty() {
                p.push(Paragraph {
                    runs: vec![Run::default()].into(),
                    ..Paragraph::default()
                })
            }
        });
        Self::ai_clamp_position(tab);
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn ai_apply_style(
        &mut self,
        id: TabId,
        paragraph: usize,
        style: AiStyle,
        text: Option<&str>,
    ) -> Result<(), String> {
        self.ai_apply_style_at(id, paragraph, style, text, None, false)
    }
    /// `occurrence` (1-based) picks among matches; otherwise the match must be unique.
    pub(crate) fn ai_apply_style_at(
        &mut self,
        id: TabId,
        paragraph: usize,
        style: AiStyle,
        text: Option<&str>,
        occurrence: Option<usize>,
        remove: bool,
    ) -> Result<(), String> {
        if remove && style.card().is_some() {
            return Err("Only underline, highlight and emphasis can be removed".into());
        }
        let highlight_color = if self.preferences.highlight_color.is_empty() {
            "yellow".to_string()
        } else {
            self.preferences.highlight_color.clone()
        };
        let tab = self.ai_tab_mut(id)?;
        if paragraph == 0 || paragraph > tab.document.paragraphs().len() {
            return Err("Paragraph number is out of range".into());
        }
        Self::ai_refuse_table(tab, paragraph)?;
        if text.is_some_and(str::is_empty) {
            return Err("Text match must not be empty".into());
        }
        let p = &tab.document.paragraphs()[paragraph - 1];
        let full: String = p.runs.iter().map(|r| r.text.as_str()).collect();
        let range = text
            .map(|want| ai_match(&full, want, occurrence))
            .transpose()?;
        if style.card().is_none() && range.is_none() {
            return Err("Inline style requires an exact text match".into());
        }
        if style == AiStyle::Emphasis {
            let Some((start, end)) = range else {
                return Err("Emphasis requires an exact text match".into());
            };
            let index = self
                .workspace
                .tabs
                .iter()
                .position(|t| t.id == id)
                .ok_or("Document tab is no longer open")?;
            let content = self.workspace.tabs[index].document.content();
            let paragraph_start = content
                .split_inclusive('\n')
                .take(paragraph - 1)
                .map(str::len)
                .sum::<usize>();
            let old_active = self.workspace.active_tab;
            let (cursor, selection, similar) = {
                let tab = &mut self.workspace.tabs[index];
                let old = (
                    tab.cursor,
                    tab.selection,
                    std::mem::take(&mut tab.similar_ranges),
                );
                tab.selection = Some((paragraph_start + start, paragraph_start + end));
                // Its own undo step: don't coalesce with the user's typing.
                tab.document.last_edit_at = None;
                old
            };
            self.workspace.active_tab = index;
            if remove {
                self.remove_emphasis();
            } else {
                self.apply_emphasis_style();
            }
            let tab = &mut self.workspace.tabs[index];
            tab.document.last_edit_at = None;
            tab.cursor = cursor;
            tab.selection = selection;
            tab.similar_ranges = similar;
            self.workspace.active_tab = old_active;
            return Ok(());
        }
        if style.card().is_some() {
            let (undo_len, version) = (tab.document.undo_stack.len(), tab.document.content_version);
            Self::ai_snapshot(tab);
            let index = self
                .workspace
                .tabs
                .iter()
                .position(|t| t.id == id)
                .ok_or("Document tab is no longer open")?;
            let content = self.workspace.tabs[index].document.content();
            let start = content
                .split_inclusive('\n')
                .take(paragraph - 1)
                .map(str::len)
                .sum::<usize>();
            let end = start + full.len();
            let active = self.workspace.active_tab;
            let (cursor, selection, similar) = {
                let tab = &mut self.workspace.tabs[index];
                let old = (
                    tab.cursor,
                    tab.selection,
                    std::mem::take(&mut tab.similar_ranges),
                );
                tab.cursor = start;
                // A cite may cover only part of its line (`Smith 24` before
                // the bracketed details); other card styles take the line.
                tab.selection = (style == AiStyle::Cite)
                    .then(|| range.map_or((start, end), |(a, b)| (start + a, start + b)));
                old
            };
            self.workspace.active_tab = index;
            match style {
                AiStyle::Pocket => self.apply_card_style(super::CardStyleKind::Pocket),
                AiStyle::Hat => self.apply_card_style(super::CardStyleKind::Hat),
                AiStyle::Block => self.apply_card_style(super::CardStyleKind::Block),
                AiStyle::Tag => self.apply_card_style(super::CardStyleKind::Tag),
                AiStyle::Cite => self.apply_cite_style(),
                AiStyle::Analytic => self.apply_analytic_style(),
                _ => unreachable!(),
            }
            let tab = &mut self.workspace.tabs[index];
            tab.cursor = cursor;
            tab.selection = selection;
            tab.similar_ranges = similar;
            tab.document.undo_stack.truncate(undo_len + 1);
            tab.document.content_version = version + 1;
            tab.document.last_edit_at = None;
            self.workspace.active_tab = active;
            return Ok(());
        }
        Self::ai_snapshot(tab);
        let p = &mut tab.document.paragraphs_mut_slice()[paragraph - 1];
        let Some((start, end)) = range else {
            return Err("Inline style requires an exact text match".into());
        };
        let mut offset = 0;
        let mut runs = Vec::new();
        for r in &p.runs {
            let run_start = offset;
            let run_end = offset + r.text.len();
            offset = run_end;
            if run_end <= start || run_start >= end {
                runs.push(r.clone());
                continue;
            }
            let a = start.saturating_sub(run_start).min(r.text.len());
            let b = end.saturating_sub(run_start).min(r.text.len());
            if a > 0 {
                let mut before = r.clone();
                before.text = r.text[..a].into();
                runs.push(before);
            }
            let mut selected = r.clone();
            selected.text = r.text[a..b].into();
            match style {
                AiStyle::Emphasis => unreachable!(),
                AiStyle::Underline => selected.underline = !remove,
                AiStyle::Highlight => {
                    selected.highlight = !remove;
                    selected.highlight_color = if remove {
                        String::new()
                    } else {
                        highlight_color.clone()
                    };
                }
                _ => (),
            }
            runs.push(selected);
            if b < r.text.len() {
                let mut after = r.clone();
                after.text = r.text[b..].into();
                runs.push(after)
            }
        }
        p.runs = runs.into();
        Ok(())
    }
}

fn plain_len(p: &Paragraph) -> usize {
    p.runs.iter().map(|r| r.text.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(lines: &[&str]) -> AppState {
        AppState::ai_test_state(lines)
    }
    fn text(state: &AppState) -> String {
        state.workspace.tabs[0].document.content().to_string()
    }
    fn id(state: &AppState) -> TabId {
        state.workspace.tabs[0].id
    }

    #[test]
    fn insert_above_cursor_keeps_cursor_on_its_text() {
        let mut s = state(&["one", "two"]);
        let id = id(&s);
        s.workspace.tabs[0].cursor = 4;
        s.workspace.tabs[0].selection = Some((4, 7));
        s.ai_insert_paragraphs(id, 1, &["new".into()]).unwrap();
        let tab = &s.workspace.tabs[0];
        assert!(text(&s)[tab.cursor..].starts_with("two"));
        assert_eq!(tab.selection, Some((8, 11)));
        s.ai_insert_paragraphs(id, 3, &["end".into()]).unwrap();
        assert_eq!(s.workspace.tabs[0].cursor, 8);
    }

    fn blocks(lines: &[&str], headings: &[usize]) -> AppState {
        let mut s = state(lines);
        let id = id(&s);
        for &n in headings {
            s.ai_apply_style(id, n, AiStyle::Block, None).unwrap();
        }
        s
    }
    fn card(text: &str) -> Vec<Paragraph> {
        vec![Paragraph {
            runs: vec![Run {
                text: text.into(),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        }]
    }

    #[test]
    fn deliver_lands_at_section_end_and_survives_undo() {
        let mut s = blocks(&["Aff", "card", "Neg"], &[1, 3]);
        let id = id(&s);
        s.workspace.tabs[0].cursor = 8; // end of "card"
        s.insert_str(" typed");
        assert_eq!(s.ai_deliver(id, "Aff", card("new card")), Ok(3));
        assert_eq!(text(&s), "Aff\ncard typed\nnew card\nNeg");
        assert!(text(&s)[s.workspace.tabs[0].cursor..].starts_with("\nnew card"));
        s.undo();
        assert_eq!(text(&s), "Aff\ncard\nnew card\nNeg");
        s.redo();
        assert_eq!(text(&s), "Aff\ncard typed\nnew card\nNeg");
    }

    #[test]
    fn deliver_refuses_missing_and_duplicate_headings() {
        let mut s = blocks(&["Aff", "card", "Aff"], &[1, 3]);
        let id = id(&s);
        let undo = s.workspace.tabs[0].document.undo_stack.len();
        assert!(s
            .ai_deliver(id, "Neg", card("x"))
            .unwrap_err()
            .contains("No heading"));
        assert!(s
            .ai_deliver(id, "Aff", card("x"))
            .unwrap_err()
            .contains("2 headings"));
        // Body text is not a heading, even when it matches.
        assert!(s.ai_deliver(id, "card", card("x")).is_err());
        assert_eq!(text(&s), "Aff\ncard\nAff");
        assert_eq!(s.workspace.tabs[0].document.undo_stack.len(), undo);
    }

    #[test]
    fn deliver_skips_snapshots_without_the_heading() {
        let mut s = state(&["Aff", "card"]);
        let id = id(&s);
        s.ai_apply_style(id, 1, AiStyle::Block, None).unwrap();
        s.ai_deliver(id, "Aff", card("x")).unwrap();
        s.undo(); // back to before "Aff" was a heading
        assert_eq!(text(&s), "Aff\ncard");
        s.redo();
        assert_eq!(text(&s), "Aff\ncard\nx");
    }

    #[test]
    fn inserts_after_at_top_and_at_end() {
        let mut s = state(&["one", "two"]);
        let id = id(&s);
        s.ai_insert_paragraphs(id, 1, &["A".into(), "B".into()])
            .unwrap();
        assert_eq!(text(&s), "one\nA\nB\ntwo");
        s.ai_insert_paragraphs(id, 0, &["top".into()]).unwrap();
        assert_eq!(text(&s), "top\none\nA\nB\ntwo");
        s.ai_insert_paragraphs(id, 5, &["end".into()]).unwrap();
        assert_eq!(text(&s), "top\none\nA\nB\ntwo\nend");
    }

    #[test]
    fn inserted_newlines_split_into_paragraphs() {
        let mut s = state(&["one"]);
        let id = id(&s);
        s.ai_insert_paragraphs(id, 1, &["a\nb".into()]).unwrap();
        assert_eq!(s.ai_paragraphs(id).unwrap().len(), 3);
        assert_eq!(text(&s), "one\na\nb");
    }

    #[test]
    fn insert_rejects_bad_positions_empty_text_and_closed_tabs() {
        let mut s = state(&["one"]);
        let id = id(&s);
        assert!(s.ai_insert_paragraphs(id, 2, &["x".into()]).is_err());
        assert!(s.ai_insert_paragraphs(id, 0, &[]).is_err());
        assert!(s
            .ai_insert_paragraphs(TabId(9999), 0, &["x".into()])
            .is_err());
        assert_eq!(text(&s), "one");
    }

    #[test]
    fn replacement_handles_unicode_and_only_changes_the_requested_paragraph() {
        let mut s = state(&["café — naïve", "café — naïve"]);
        let id = id(&s);
        s.ai_replace_text(id, 2, "naïve", "sûr").unwrap();
        assert_eq!(text(&s), "café — naïve\ncafé — sûr");
        s.ai_replace_text(id, 1, "café — ", "").unwrap();
        assert_eq!(text(&s), "naïve\ncafé — sûr");
    }

    #[test]
    fn replacement_rejects_missing_ambiguous_empty_multiline_and_bad_paragraph() {
        let mut s = state(&["the cat and the dog"]);
        let id = id(&s);
        assert!(s
            .ai_replace_text(id, 1, "bird", "x")
            .unwrap_err()
            .contains("not found"));
        assert!(s
            .ai_replace_text(id, 1, "the", "x")
            .unwrap_err()
            .contains("more than once"));
        assert!(s.ai_replace_text(id, 1, "", "x").is_err());
        assert!(s.ai_replace_text(id, 1, "cat", "a\nb").is_err());
        assert!(s.ai_replace_text(id, 9, "cat", "x").is_err());
        assert_eq!(text(&s), "the cat and the dog");
    }

    #[test]
    fn deletes_ranges_and_keeps_one_empty_paragraph() {
        let mut s = state(&["a", "b", "c", "d"]);
        let id = id(&s);
        s.ai_delete_paragraphs(id, 2, 3).unwrap();
        assert_eq!(text(&s), "a\nd");
        s.ai_delete_paragraphs(id, 1, 2).unwrap();
        assert_eq!(text(&s), "");
        assert_eq!(s.ai_paragraphs(id).unwrap().len(), 1);
        assert_eq!(s.ai_paragraphs(id).unwrap()[0].runs.len(), 1);
    }

    #[test]
    fn delete_rejects_invalid_ranges_without_mutating_document() {
        let mut s = state(&["a", "b"]);
        let id = id(&s);
        for (a, b) in [(0, 1), (2, 1), (1, 3), (3, 3)] {
            assert!(s.ai_delete_paragraphs(id, a, b).is_err());
        }
        assert_eq!(text(&s), "a\nb");
    }

    #[test]
    fn card_styles_use_the_existing_formatter_and_mark_only_the_target() {
        let mut s = state(&["body", "Warming causes extinction", "body"]);
        let id = id(&s);
        s.ai_apply_style(id, 2, AiStyle::Tag, None).unwrap();
        let p = s.ai_paragraphs(id).unwrap();
        assert_eq!(p[1].heading, 4);
        assert!(p[1].runs.iter().all(|r| r.style == Some(CardStyle::Tag)));
        assert_eq!((p[0].heading, p[2].heading), (0, 0));
        assert_eq!(text(&s), "body\nWarming causes extinction\nbody");
    }

    #[test]
    fn inline_styles_apply_only_to_exact_unicode_matches_and_highlight_has_a_color() {
        let mut s = state(&["the évidence shows warming"]);
        let id = id(&s);
        s.ai_apply_style(id, 1, AiStyle::Underline, Some("évidence shows"))
            .unwrap();
        let underlined = s.ai_paragraphs(id).unwrap()[0]
            .runs
            .iter()
            .filter(|r| r.underline)
            .map(|r| r.text.as_str())
            .collect::<String>();
        assert_eq!(underlined, "évidence shows");
        s.preferences.highlight_color.clear();
        s.ai_apply_style(id, 1, AiStyle::Highlight, Some("warming"))
            .unwrap();
        let color = s.ai_paragraphs(id).unwrap()[0]
            .runs
            .iter()
            .find(|r| r.highlight)
            .unwrap()
            .highlight_color
            .clone();
        assert_eq!(color, "yellow");
    }

    #[test]
    fn cite_applies_to_the_paragraph_and_run_styles_require_a_unique_match() {
        let mut s = state(&["Smith 24", "body"]);
        let id = id(&s);
        s.ai_apply_style(id, 1, AiStyle::Cite, None).unwrap();
        assert!(s.ai_paragraphs(id).unwrap()[0]
            .runs
            .iter()
            .all(|r| r.style == Some(CardStyle::Cite)));
        assert!(s.ai_paragraphs(id).unwrap()[1]
            .runs
            .iter()
            .all(|r| r.style.is_none()));
        assert!(s.ai_apply_style(id, 2, AiStyle::Underline, None).is_err());
        assert!(s
            .ai_apply_style(id, 2, AiStyle::Highlight, Some("absent"))
            .is_err());
        assert!(s
            .ai_apply_style(id, 2, AiStyle::Underline, Some(""))
            .is_err());
    }

    #[test]
    fn each_edit_is_one_undo_step_and_restores_previous_content() {
        let mut s = state(&["Heading line", "body text here"]);
        let id = id(&s);
        let original = s.ai_paragraphs(id).unwrap().to_vec();
        s.ai_apply_style(id, 1, AiStyle::Pocket, None).unwrap();
        assert_eq!(s.workspace.tabs[0].document.undo_stack.len(), 1);
        s.undo();
        assert_eq!(s.ai_paragraphs(id).unwrap(), original.as_slice());
        s.ai_replace_text(id, 2, "text", "words").unwrap();
        s.ai_insert_paragraphs(id, 2, &["new".into()]).unwrap();
        assert_eq!(s.workspace.tabs[0].document.undo_stack.len(), 2);
        s.undo();
        assert_eq!(text(&s), "Heading line\nbody words here");
        s.undo();
        assert_eq!(text(&s), "Heading line\nbody text here");
    }

    #[test]
    fn edits_mark_modified_increment_version_and_preserve_the_active_tab() {
        let mut s = state(&["first tab text"]);
        let id = id(&s);
        let version = s.ai_content_version(id).unwrap();
        s.new_tab();
        let active = s.workspace.active_tab;
        s.ai_replace_text(id, 1, "first", "1st").unwrap();
        assert_eq!(s.workspace.active_tab, active);
        assert!(s.workspace.tabs[0].document.is_modified);
        assert!(s.ai_content_version(id).unwrap() > version);
        assert_eq!(s.workspace.tabs[0].document.content(), "1st tab text");
    }

    #[test]
    fn cursors_clamp_to_valid_utf8_boundaries_after_shrinking_edits() {
        let mut s = state(&["ééééé"]);
        let id = id(&s);
        s.workspace.tabs[0].cursor = 10;
        s.ai_replace_text(id, 1, "ééééé", "é").unwrap();
        let content = s.workspace.tabs[0].document.content();
        assert!(content.is_char_boundary(s.workspace.tabs[0].cursor));
        assert!(s.workspace.tabs[0].cursor <= content.len());
    }

    #[test]
    fn context_reports_selection_text_and_paragraph_numbers() {
        let mut s = state(&["one", "two", "three"]);
        assert_eq!(s.ai_active_context().unwrap().text, "");
        s.workspace.tabs[0].selection = Some((5, 10));
        let c = s.ai_active_context().unwrap();
        assert_eq!(c.text, "wo\nth");
        assert_eq!((c.first_paragraph, c.last_paragraph), (2, 3));
    }

    #[test]
    fn analytic_uses_the_existing_formatter_and_is_not_a_heading() {
        let mut s = state(&["body", "My own argument"]);
        let id = id(&s);
        s.ai_apply_style(id, 2, AiStyle::Analytic, None).unwrap();
        let p = s.ai_paragraphs(id).unwrap();
        assert_eq!(p[1].heading, 0);
        assert!(p[1]
            .runs
            .iter()
            .all(|r| r.style == Some(CardStyle::Analytic) && r.bold));
        assert!(p[0].runs.iter().all(|r| r.style.is_none()));
    }

    #[test]
    fn occurrence_picks_a_repeated_match_and_cite_can_cover_part_of_a_line() {
        let mut s = state(&["Smith 24 [John Smith, prof]", "the cat saw the dog"]);
        let id = id(&s);
        assert!(s
            .ai_apply_style(id, 2, AiStyle::Highlight, Some("the"))
            .is_err());
        s.ai_apply_style_at(id, 2, AiStyle::Highlight, Some("the"), Some(2), false)
            .unwrap();
        let lit: String = s.ai_paragraphs(id).unwrap()[1]
            .runs
            .iter()
            .map(|r| {
                if r.highlight {
                    r.text.to_uppercase()
                } else {
                    r.text.clone()
                }
            })
            .collect();
        assert_eq!(lit, "the cat saw THE dog");
        assert!(s
            .ai_apply_style_at(id, 2, AiStyle::Underline, Some("the"), Some(3), false)
            .is_err());
        s.ai_apply_style_at(id, 2, AiStyle::Highlight, Some("HE"), None, true)
            .unwrap_err();
        s.ai_apply_style_at(id, 2, AiStyle::Highlight, Some("he d"), None, true)
            .unwrap();
        let lit: String = s.ai_paragraphs(id).unwrap()[1]
            .runs
            .iter()
            .map(|r| {
                if r.highlight {
                    r.text.to_uppercase()
                } else {
                    r.text.clone()
                }
            })
            .collect();
        // Only the "T" of the second "the" is still lit.
        assert_eq!(lit, "the cat saw The dog");
        assert!(s
            .ai_apply_style_at(id, 2, AiStyle::Tag, None, None, true)
            .is_err());
        s.ai_apply_style(id, 1, AiStyle::Cite, Some("Smith 24"))
            .unwrap();
        let cited: String = s.ai_paragraphs(id).unwrap()[0]
            .runs
            .iter()
            .filter(|r| r.style == Some(CardStyle::Cite))
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(cited, "Smith 24");
    }

    #[test]
    fn removing_emphasis_reuses_the_doc_menu_and_keeps_underline() {
        let mut s = state(&["warming causes extinction"]);
        let id = id(&s);
        s.preferences.emphasis_bold = true;
        s.ai_apply_style(id, 1, AiStyle::Underline, Some("warming causes extinction"))
            .unwrap();
        s.ai_apply_style(id, 1, AiStyle::Emphasis, Some("causes extinction"))
            .unwrap();
        s.workspace.tabs[0].document.paragraphs_mut_slice()[0].runs[0].bold = true;
        s.ai_apply_style_at(id, 1, AiStyle::Emphasis, Some("causes"), None, true)
            .unwrap();
        let runs = &s.ai_paragraphs(id).unwrap()[0].runs;
        let at = |t: &str| runs.iter().find(|r| r.text.contains(t)).unwrap();
        assert!(!at("causes").emphasis && !at("causes").bold && at("causes").underline);
        assert!(at("extinction").emphasis && at("extinction").bold);
        assert!(at("warming").bold, "bold the user added stays");
        s.undo();
        assert!(s.ai_paragraphs(id).unwrap()[0]
            .runs
            .iter()
            .any(|r| r.text.contains("causes") && r.emphasis));
    }

    #[test]
    fn style_names_are_case_insensitive_and_unknown_names_fail() {
        assert_eq!(AiStyle::parse("Tag"), Some(AiStyle::Tag));
        assert_eq!(AiStyle::parse("HIGHLIGHT"), Some(AiStyle::Highlight));
        assert_eq!(AiStyle::parse("bold"), None);
    }

    #[test]
    fn styling_an_empty_paragraph_without_an_exact_match_is_rejected() {
        let mut s = state(&["some text", ""]);
        let id = id(&s);
        assert!(s.ai_apply_style(id, 2, AiStyle::Underline, None).is_err());
        assert!(s
            .ai_apply_style(id, 2, AiStyle::Highlight, Some("absent"))
            .is_err());
    }

    #[test]
    fn editing_a_background_tab_preserves_active_tab_cursor_and_selection() {
        let mut s = state(&["first tab text"]);
        let background = id(&s);
        s.new_tab();
        let active = s.workspace.active_tab;
        let cursor = s.workspace.tabs[active].cursor;
        let selection = s.workspace.tabs[active].selection;
        s.ai_replace_text(background, 1, "first", "1st").unwrap();
        assert_eq!(s.workspace.active_tab, active);
        assert_eq!(s.workspace.tabs[active].cursor, cursor);
        assert_eq!(s.workspace.tabs[active].selection, selection);
        assert_eq!(text(&s), "1st tab text");
    }
}
