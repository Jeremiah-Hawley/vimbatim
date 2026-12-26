pub(crate) use crate::document::normalize::merge_adjacent_same_format_runs;
use crate::document::{Alignment, CardStyle, DocumentBuffer, Paragraph, Run, VertAlign};
use crate::docx_parser::UNSUPPORTED_INLINE_TAGS;
use crate::rich_clipboard::ParagraphAttrs;
use std::cmp::Ordering;
use std::collections::HashSet;

/// Drops comment marks and turns table rows into plain lines, as `strip_note_refs` does for notes.
pub fn strip_source_refs(paragraphs: &mut [Paragraph]) {
    for p in paragraphs {
        p.table = None;
        for r in &mut p.runs {
            r.comments.clear();
        }
    }
}

/// For paragraphs leaving their tab: drops what only means something inside its source package.
/// That is note references, pictures read from its media folder, and raw XML holding relationship
/// ids (a linked cite keeps its text but not the link).
pub fn strip_note_refs(paragraphs: &mut [Paragraph]) {
    strip_source_refs(paragraphs);
    for p in paragraphs {
        let own_picture = |r: &Run| r.drawing.as_ref().is_none_or(|d| d.new_media.is_some());
        p.runs.retain(|r| r.footnote.is_none() && own_picture(r));
        if p.unsupported_xml
            .as_ref()
            .is_some_and(|x| x.contains(" r:"))
        {
            p.unsupported_xml = None;
        }
        if p.runs.is_empty() {
            p.runs.push(Run::default());
        }
    }
}

/// Byte offset in the flat text -> (paragraph, run, offset). A boundary resolves to the end of the
/// earlier run, so typing continues its formatting.
pub fn resolve_position(paragraphs: &[Paragraph], byte_offset: usize) -> (usize, usize, usize) {
    let mut cumulative = 0usize;
    for (para_idx, para) in paragraphs.iter().enumerate() {
        let para_len: usize = para.runs.iter().map(|r| r.text.len()).sum();
        let para_end = cumulative + para_len;
        if byte_offset <= para_end {
            let mut run_cum = cumulative;
            for (run_idx, run) in para.runs.iter().enumerate() {
                let run_end = run_cum + run.text.len();
                if byte_offset <= run_end {
                    return (para_idx, run_idx, byte_offset - run_cum);
                }
                run_cum = run_end;
            }
            return (para_idx, 0, 0); // defensive: paragraph has no runs
        }
        cumulative = para_end + 1; // +1 skips the separating '\n'
    }
    let last_idx = paragraphs.len().saturating_sub(1);
    match paragraphs
        .get(last_idx)
        .and_then(|p| p.runs.len().checked_sub(1))
    {
        Some(last_run_idx) => (
            last_idx,
            last_run_idx,
            paragraphs[last_idx].runs[last_run_idx].text.len(),
        ),
        None => (0, 0, 0),
    }
}

pub fn buffer_insert_char(buffer: &mut DocumentBuffer, byte_offset: usize, ch: char) -> bool {
    buffer.edit_range(byte_offset, byte_offset, |paragraphs, at, _| {
        sync_insert_char(paragraphs, at, ch)
    })
}

pub fn buffer_insert_str(buffer: &mut DocumentBuffer, byte_offset: usize, text: &str) {
    buffer.edit_range(byte_offset, byte_offset, |paragraphs, at, _| {
        sync_insert_str(paragraphs, at, text)
    });
}

pub fn buffer_insert_str_with_runs(
    buffer: &mut DocumentBuffer,
    byte_offset: usize,
    text: &str,
    runs: &[Run],
) {
    buffer.edit_range(byte_offset, byte_offset, |paragraphs, at, _| {
        sync_insert_str_with_runs(paragraphs, at, text, runs)
    });
}

pub fn buffer_delete_range(buffer: &mut DocumentBuffer, start: usize, end: usize) {
    buffer.edit_range(start, end, sync_delete_range);
}

/// One past `heading`'s section (up to the next equal-or-higher heading); `None` if not a heading.
pub fn section_end(paragraphs: &[Paragraph], heading: usize) -> Option<usize> {
    let level = paragraphs.get(heading)?.heading;
    if !(1..=4).contains(&level) {
        return None;
    }
    Some(
        (heading + 1..paragraphs.len())
            .find(|&i| (1..=level).contains(&paragraphs[i].heading))
            .unwrap_or(paragraphs.len()),
    )
}

/// Index of the nearest paragraph at or above `para` whose `heading` is in
/// `1..=4` (Pocket through Tag), or `None`.
pub fn heading_at_or_above(paragraphs: &[Paragraph], para: usize) -> Option<usize> {
    let last = paragraphs.len().checked_sub(1)?;
    (0..=para.min(last))
        .rev()
        .find(|&i| (1..=4).contains(&paragraphs[i].heading))
}

/// True if any run of any paragraph has text. Run on the parsed file, not
/// the buffer, so a buffer undone back to empty still counts saved text.
pub fn has_any_text(paragraphs: &[Paragraph]) -> bool {
    paragraphs
        .iter()
        .flat_map(|p| &p.runs)
        .any(|r| !r.text.is_empty())
}

/// What `move_section` did: the `len` paragraphs starting at `from` now
/// start at `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionMove {
    pub from: usize,
    pub len: usize,
    pub to: usize,
}

impl SectionMove {
    /// Post-move index of paragraph `old`, for remapping folds and Nav collapse.
    pub fn new_index(&self, old: usize) -> usize {
        let Self { from, len, to } = *self;
        if (from..from + len).contains(&old) {
            return to + (old - from);
        }
        // Its index with the section taken out, then shifted past the
        // section if it now sits after the insertion point.
        let without = if old >= from + len { old - len } else { old };
        if without >= to {
            without + len
        } else {
            without
        }
    }
}

/// Checked before recording an edit, so a no-op drop leaves no empty undo step.
pub fn can_move_section(paragraphs: &[Paragraph], heading: usize, before: usize) -> bool {
    section_end(paragraphs, heading)
        .is_some_and(|end| before <= paragraphs.len() && !(heading..=end).contains(&before))
}

/// Moves `heading`'s section above paragraph `before` (`len` = end). `None` if it wouldn't move.
pub fn move_section(
    paragraphs: &mut Vec<Paragraph>,
    heading: usize,
    before: usize,
) -> Option<SectionMove> {
    if !can_move_section(paragraphs, heading, before) {
        return None;
    }
    let end = section_end(paragraphs, heading)?;
    let len = end - heading;
    let section: Vec<Paragraph> = paragraphs.drain(heading..end).collect();
    let to = if before > heading {
        before - len
    } else {
        before
    };
    paragraphs.splice(to..to, section);
    Some(SectionMove {
        from: heading,
        len,
        to,
    })
}

/// Copies `heading`'s section above paragraph `before`; returns the copy's range.
pub fn copy_section(
    p: &mut Vec<Paragraph>,
    heading: usize,
    before: usize,
) -> Option<std::ops::Range<usize>> {
    let end = section_end(p, heading)?;
    if before > p.len() || (heading < before && before < end) {
        return None;
    }
    let copy: Vec<Paragraph> = p[heading..end].to_vec();
    let len = copy.len();
    p.splice(before..before, copy);
    Some(before..before + len)
}

pub fn sync_insert_char(paragraphs: &mut Vec<Paragraph>, byte_offset: usize, ch: char) -> bool {
    let (para_idx, run_idx, char_offset) = resolve_position(paragraphs, byte_offset);
    if ch == '\n' {
        if end_list_at(&mut paragraphs[para_idx]) {
            return false;
        }
        split_paragraph_at(paragraphs, para_idx, run_idx, char_offset);
    } else {
        paragraphs[para_idx].runs[run_idx]
            .text
            .insert(char_offset, ch);
        paragraphs[para_idx].unsupported_xml = None;
    }
    true
}

pub fn sync_insert_str(paragraphs: &mut Vec<Paragraph>, byte_offset: usize, text: &str) {
    sync_insert_str_impl(paragraphs, byte_offset, text, None);
}

/// Like `sync_insert_str` but each run keeps its own formatting. `runs` must concatenate to `text`;
/// empty falls back to plain.
pub fn sync_insert_str_with_runs(
    paragraphs: &mut Vec<Paragraph>,
    byte_offset: usize,
    text: &str,
    runs: &[Run],
) {
    if runs.is_empty() {
        sync_insert_str(paragraphs, byte_offset, text);
    } else {
        sync_insert_str_impl(paragraphs, byte_offset, text, Some(runs));
    }
}

fn sync_insert_str_impl(
    paragraphs: &mut Vec<Paragraph>,
    byte_offset: usize,
    text: &str,
    runs: Option<&[Run]>,
) {
    // Resolve once and carry the position forward: re-resolving per character made big pastes
    // quadratic.
    let mut pos = resolve_position(paragraphs, byte_offset);
    let plain = [Run {
        text: text.to_string(),
        ..Run::default()
    }];
    for run in runs.unwrap_or(&plain) {
        for (i, piece) in run.text.split('\n').enumerate() {
            if i > 0 {
                let (para_idx, run_idx, char_offset) = pos;
                split_paragraph_at(paragraphs, para_idx, run_idx, char_offset);
                pos = (para_idx + 1, 0, 0);
            }
            if piece.is_empty() {
                continue;
            }
            pos = if runs.is_some() {
                insert_styled_piece(paragraphs, pos, piece, run)
            } else {
                // Plain text joins the run it lands inside, like typing.
                let (para_idx, run_idx, char_offset) = pos;
                paragraphs[para_idx].runs[run_idx]
                    .text
                    .insert_str(char_offset, piece);
                paragraphs[para_idx].unsupported_xml = None;
                (para_idx, run_idx, char_offset + piece.len())
            };
        }
    }
    if runs.is_some() {
        // Fuses each pasted run into its same-formatting neighbours — the same
        // cleanup `apply_formatting` already runs after its own splits.
        for para in paragraphs.iter_mut() {
            merge_adjacent_same_format_runs(&mut para.runs);
        }
    }
}

fn insert_styled_piece(
    paragraphs: &mut [Paragraph],
    (para_idx, run_idx, char_offset): (usize, usize, usize),
    piece: &str,
    style: &Run,
) -> (usize, usize, usize) {
    let mut new_run = style.clone();
    new_run.text = piece.to_string();

    let run_len = paragraphs[para_idx].runs[run_idx].text.len();
    let insert_at = if char_offset == 0 {
        run_idx
    } else if char_offset >= run_len {
        run_idx + 1
    } else {
        split_run_at_position(&mut paragraphs[..], para_idx, run_idx, char_offset);
        run_idx + 1
    };
    paragraphs[para_idx].runs.insert(insert_at, new_run);
    paragraphs[para_idx].unsupported_xml = None;
    (para_idx, insert_at, piece.len())
}

/// Enter on an empty list item outdents it, or ends the list, instead of adding a line.
fn end_list_at(para: &mut Paragraph) -> bool {
    let Some(item) = para.list.as_mut() else {
        return false;
    };
    if para.runs.iter().any(|run| !run.text.is_empty()) {
        return false;
    }
    if item.level > 0 {
        item.level -= 1;
        item.marker = None;
    } else {
        para.list = None;
    }
    true
}

fn split_paragraph_at(
    paragraphs: &mut Vec<Paragraph>,
    para_idx: usize,
    run_idx: usize,
    char_offset: usize,
) {
    // Enter mid-way through a styled line keeps the style on both halves; at the end it starts
    // plain body.
    let para = &paragraphs[para_idx];
    let split_run = &para.runs[run_idx];
    let mut head_run = split_run.clone();
    head_run.text = split_run.text[..char_offset].to_string();

    let heading = para.heading;
    let alignment = para.alignment;
    let list = para.list;
    // Enter on a non-empty list item continues the list.
    let line_had_any_text = para.runs.iter().any(|r| !r.text.is_empty());
    let new_line_list = list.filter(|_| line_had_any_text);
    let was_heading = heading != 0;
    let tail_text = split_run.text[char_offset..].to_string();
    let reset_tail = was_heading
        && tail_text.is_empty()
        && run_idx + 1 == para.runs.len()
        && para.runs[run_idx + 1..]
            .iter()
            .all(|run| run.text.is_empty());
    let new_line_list = if reset_tail { None } else { new_line_list };
    let (tail_run, new_alignment) = if reset_tail {
        (
            Run {
                text: tail_text,
                ..Run::default()
            },
            Alignment::default(),
        )
    } else {
        let mut run = split_run.clone();
        run.text = tail_text;
        (run, alignment)
    };

    let mut para_a_runs: Vec<Run> = para.runs[..run_idx].to_vec();
    para_a_runs.push(head_run);

    let mut para_b_runs: Vec<Run> = vec![tail_run];
    para_b_runs.extend(para.runs[run_idx + 1..].to_vec());

    paragraphs.splice(
        para_idx..=para_idx,
        [
            Paragraph {
                list,
                runs: para_a_runs.into(),
                heading,
                alignment,
                ..Default::default()
            },
            Paragraph {
                list: new_line_list,
                runs: para_b_runs.into(),
                heading: if reset_tail { 0 } else { heading },
                alignment: new_alignment,
                ..Default::default()
            },
        ],
    );
}

/// Deletes `[start, end)`. A paragraph is never left with zero runs.
pub fn sync_delete_range(paragraphs: &mut Vec<Paragraph>, start: usize, end: usize) {
    if start >= end {
        return;
    }
    let (start_para, start_run, start_char) = resolve_position(paragraphs, start);
    let (end_para, end_run, end_char) = resolve_position(paragraphs, end);

    // Whole lines go without touching the line after them.
    if start_para < end_para && (start_run, start_char) == (0, 0) && (end_run, end_char) == (0, 0) {
        paragraphs.drain(start_para..end_para);
        return;
    }

    if start_para == end_para {
        delete_within_runs(
            &mut paragraphs[start_para].runs,
            start_run,
            start_char,
            end_run,
            end_char,
        );
        paragraphs[start_para].unsupported_xml = None;
        if paragraphs[start_para]
            .runs
            .iter()
            .all(|r| r.text.is_empty())
        {
            paragraphs[start_para].table = None;
        }
        clear_heading_if_now_empty(&mut paragraphs[start_para]);
        return;
    }

    let heading = paragraphs[start_para].heading;
    let alignment = paragraphs[start_para].alignment;
    let list = paragraphs[start_para].list;
    let mut merged_runs: Vec<Run> = paragraphs[start_para].runs[..start_run].to_vec();
    let mut head_run = paragraphs[start_para].runs[start_run].clone();
    head_run.text.truncate(start_char);
    merged_runs.push(head_run);

    let mut tail_run = paragraphs[end_para].runs[end_run].clone();
    tail_run.text = tail_run.text[end_char..].to_string();
    merged_runs.push(tail_run);
    merged_runs.extend(paragraphs[end_para].runs[end_run + 1..].to_vec());

    merged_runs.retain(|r| !r.text.is_empty());
    merge_adjacent_same_format_runs(&mut merged_runs);
    // A merge that leaves no text also resets heading/alignment/list, or an empty line keeps
    // looking styled.
    let now_empty = merged_runs.is_empty();
    if now_empty {
        merged_runs.push(Run::default());
    }
    let (heading, alignment, list) = if now_empty {
        (0, Alignment::default(), None)
    } else {
        (heading, alignment, list)
    };

    paragraphs.splice(
        start_para..=end_para,
        [Paragraph {
            runs: merged_runs.into(),
            heading,
            alignment,
            list,
            ..Default::default()
        }],
    );
}

/// An emptied paragraph must not keep a card style's look.
fn clear_heading_if_now_empty(para: &mut Paragraph) {
    if para.runs.iter().all(|r| r.text.is_empty()) {
        para.heading = 0;
        para.alignment = Alignment::default();
    }
}

fn delete_within_runs(
    runs: &mut Vec<Run>,
    start_run: usize,
    start_char: usize,
    end_run: usize,
    end_char: usize,
) {
    if start_run == end_run {
        runs[start_run].text.replace_range(start_char..end_char, "");
    } else {
        runs[start_run].text.truncate(start_char);
        let tail = runs[end_run].text[end_char..].to_string();
        runs[end_run].text = tail;
        runs.drain(start_run + 1..end_run);
    }
    runs.retain(|r| !r.text.is_empty());
    merge_adjacent_same_format_runs(runs);
    if runs.is_empty() {
        runs.push(Run::default());
    }
}

/// Runs as (char_start, char_end, run_index) in character columns, for the renderer.
pub fn paragraph_run_char_spans(para: &Paragraph) -> Vec<(usize, usize, usize)> {
    let mut spans = Vec::with_capacity(para.runs.len());
    let mut char_cum = 0usize;
    for (run_idx, run) in para.runs.iter().enumerate() {
        let run_char_len = run.text.chars().count();
        spans.push((char_cum, char_cum + run_char_len, run_idx));
        char_cum += run_char_len;
    }
    spans
}

/// A formatting operation applied to a byte range.
#[derive(Clone, Debug, PartialEq)]
pub enum FormatOp {
    VertAlign(VertAlign),
    Bold(bool),
    Italic(bool),
    Underline(bool),
    DoubleUnderline(bool),
    Strikethrough(bool),
    /// `None` removes the highlight; otherwise a Word highlight color name.
    Highlight(Option<String>),
    /// `0` removes any explicit size override (half-points, matching
    /// `Run.size`'s own unit).
    FontSize(u16),
    FontFamily(Option<String>),
    /// Docx hex color (`"RRGGBB"`), or `None` to remove the override.
    Color(Option<String>),
    Box(bool),
    /// The debate style marker (`Run.style`), or `None` to clear it.
    Style(Option<crate::document::CardStyle>),
    /// The Emphasis button's own marker (`Run.emphasis`), independent of
    /// whichever of Bold/Underline/`Box` it also applied.
    Emphasis(bool),
    /// The small inline emphasis box (`Run.emphasis_boxed`), distinct from
    /// `Box`'s paragraph-wide Pocket box.
    EmphasisBox(bool),
    /// Resets character formatting; size goes to `default_size` (half-points).
    ClearAll {
        default_size: u16,
    },
}

fn text_len(para: &Paragraph) -> usize {
    para.runs.iter().map(|r| r.text.len()).sum()
}

pub fn apply_formatting(paragraphs: &mut [Paragraph], start: usize, end: usize, op: FormatOp) {
    if start >= end {
        return;
    }
    let (start_para, start_run, start_char) = resolve_position(paragraphs, start);
    let (end_para, end_run, end_char) = resolve_position(paragraphs, end);

    // Split END first so START's indices don't shift.
    split_run_at_position(paragraphs, end_para, end_run, end_char);
    split_run_at_position(paragraphs, start_para, start_run, start_char);

    let mut cumulative = paragraphs[..start_para].iter().map(text_len).sum::<usize>() + start_para;
    for para in &mut paragraphs[start_para..=end_para] {
        let mut touched = false;
        for run in para.runs.iter_mut() {
            let run_start = cumulative;
            let run_end = cumulative + run.text.len();
            if run_start >= start && run_end <= end && para.table.is_none() {
                apply_format_op(run, &op);
                touched = true;
            }
            cumulative = run_end;
        }
        cumulative += 1; // the paragraph-separating '\n'
        merge_adjacent_same_format_runs(&mut para.runs);
        if touched {
            para.unsupported_xml = None;
        }
    }
}

/// Rewrites the text in `[start, end)` run by run, keeping each run's formatting. `f` never sees a
/// newline and must not add one.
pub fn map_text_in_range(
    paragraphs: &mut [Paragraph],
    start: usize,
    end: usize,
    f: impl Fn(&str) -> String,
) {
    let mut pos = 0;
    for para in paragraphs {
        let read_only = para.table.is_some();
        for run in &mut para.runs {
            let len = run.text.len();
            let (from, to) = (start.clamp(pos, pos + len), end.clamp(pos, pos + len));
            if from < to && !read_only {
                let range = from - pos..to - pos;
                let new = f(&run.text[range.clone()]);
                if new != run.text[range.clone()] {
                    run.text.replace_range(range, &new);
                    para.unsupported_xml = None;
                }
            }
            pos += len;
        }
        pos += 1; // the '\n'
        if pos > end {
            break;
        }
    }
}

/// Runs covering `[start, end)`. Crossed newlines are emitted as `"
/// "` runs: `rich_clipboard::decode` needs run lengths to sum to the text length.
pub fn runs_in_range(paragraphs: &[Paragraph], start: usize, end: usize) -> Vec<Run> {
    let mut out = Vec::new();
    let mut cumulative = 0usize;
    let last_para_idx = paragraphs.len().saturating_sub(1);
    for (para_idx, para) in paragraphs.iter().enumerate() {
        for run in &para.runs {
            let run_start = cumulative;
            let run_end = cumulative + run.text.len();
            let overlap_start = start.max(run_start);
            let overlap_end = end.min(run_end);
            if overlap_start < overlap_end {
                let local_start = overlap_start - run_start;
                let local_end = overlap_end - run_start;
                let mut sliced = run.clone();
                sliced.text = run.text[local_start..local_end].to_string();
                out.push(sliced);
            }
            cumulative = run_end;
        }
        if para_idx != last_para_idx {
            // cumulative is now this paragraph's end; the separating '\n'
            // occupies the single byte [cumulative, cumulative + 1).
            if start <= cumulative && cumulative < end {
                out.push(Run {
                    text: "\n".to_string(),
                    ..Run::default()
                });
            }
            cumulative += 1;
        }
    }
    out
}

/// One entry per copied paragraph. A range ending on a paragraph boundary does not include the
/// next one.
pub fn paragraph_attrs_in_range(
    paragraphs: &[Paragraph],
    start: usize,
    end: usize,
) -> Vec<ParagraphAttrs> {
    let mut attrs = Vec::new();
    let mut para_start = 0usize;
    for para in paragraphs {
        let para_end = para_start + para.runs.iter().map(|r| r.text.len()).sum::<usize>();
        if (start <= para_end && end > para_start) || (start == end && start == para_start) {
            attrs.push(para.into());
        }
        para_start = para_end + 1; // the '\n' between paragraphs
    }
    attrs
}

/// True when there is exactly one paragraph and it has no text.
pub fn is_blank_document(paragraphs: &[Paragraph]) -> bool {
    matches!(paragraphs, [p] if p.runs.iter().all(|r| r.text.is_empty()))
}

/// Paragraph a paste at `offset` targets: its own if at the paragraph start, else the one after.
pub fn insert_index_for_offset(paragraphs: &[Paragraph], offset: usize) -> usize {
    if paragraphs.is_empty() {
        return 0;
    }
    let (p, run, ch) = resolve_position(paragraphs, offset);
    let local: usize = paragraphs[p].runs[..run]
        .iter()
        .map(|r| r.text.len())
        .sum::<usize>()
        + ch;
    if local == 0 {
        p
    } else {
        p + 1
    }
}

/// A range inside one paragraph yields default style, so copying words of a tag doesn't copy the
/// tag style.
pub fn paragraphs_in_range(paragraphs: &[Paragraph], start: usize, end: usize) -> Vec<Paragraph> {
    let mut groups: Vec<Vec<Run>> = vec![vec![]];
    for run in runs_in_range(paragraphs, start, end) {
        if run.text == "\n" {
            groups.push(vec![]);
        } else {
            groups.last_mut().unwrap().push(run);
        }
    }
    let one = groups.len() == 1;
    let attrs = paragraph_attrs_in_range(paragraphs, start, end);
    groups
        .into_iter()
        .enumerate()
        .map(|(i, runs)| {
            let runs = if runs.is_empty() {
                vec![Run::default()]
            } else {
                runs
            };
            let attrs = match one {
                true => ParagraphAttrs::default(),
                false => attrs.get(i).copied().unwrap_or_default(),
            };
            Paragraph {
                runs: runs.into(),
                heading: attrs.heading,
                alignment: attrs.alignment,
                list: attrs.list.flatten(),
                ..Default::default()
            }
        })
        .collect()
}

/// The paragraph a paste lands in, read before the insert.
pub struct PasteTarget {
    attrs: ParagraphAttrs,
    text_before: bool,
    text_after: bool,
}

impl PasteTarget {
    pub fn at(paragraphs: &[Paragraph], offset: usize) -> Option<Self> {
        let (p, run, ch) = resolve_position(paragraphs, offset);
        let para = paragraphs.get(p)?;
        let len = |runs: &[Run]| runs.iter().map(|r| r.text.len()).sum::<usize>();
        let before = len(&para.runs[..run]) + ch;
        Some(PasteTarget {
            attrs: para.into(),
            text_before: before > 0,
            text_after: before < len(&para.runs),
        })
    }
}

/// Re-applies copied paragraph attributes, which `split_paragraph_at` resets. `attrs` may be a
/// prefix (trailing newline copied); the leftover tail gets the target's. A pasted line that joins
/// existing text keeps that text's list, and so does a paste within one line.
pub fn apply_pasted_paragraph_attrs(
    paragraphs: &mut [Paragraph],
    first_para: usize,
    spanned: usize,
    attrs: &[ParagraphAttrs],
    target: Option<PasteTarget>,
) {
    let last = spanned - 1;
    for (i, copied) in attrs.iter().take(spanned).enumerate() {
        let Some(para) = paragraphs.get_mut(first_para + i) else {
            break;
        };
        para.heading = copied.heading;
        para.alignment = copied.alignment;
        let joins = target
            .as_ref()
            .filter(|t| last == 0 || (i == 0 && t.text_before) || (i == last && t.text_after));
        if let Some(list) = copied.list {
            para.list = joins.map_or(list, |t| t.attrs.list.flatten());
        }
    }
    if attrs.len() < spanned {
        if let (Some(target), Some(para)) = (target, paragraphs.get_mut(first_para + last)) {
            para.heading = target.attrs.heading;
            para.alignment = target.attrs.alignment;
            // Plain text says nothing about lists: its lines continue the one they're in.
            if !attrs.is_empty() {
                para.list = target.attrs.list.flatten();
            }
        }
    }
}

/// Built by blanking the text, so new `Run` fields are compared automatically.
fn format_key(run: &Run) -> Run {
    Run {
        text: String::new(),
        whitespace_preserve: false,
        ..run.clone()
    }
}

/// Ranges of runs formatted like `target`, touching ones merged; newlines are never included.
pub fn ranges_matching_format(paragraphs: &[Paragraph], target: &Run) -> Vec<(usize, usize)> {
    let key = format_key(target);
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut cumulative = 0usize;
    let last_para_idx = paragraphs.len().saturating_sub(1);
    for (para_idx, para) in paragraphs.iter().enumerate() {
        for run in &para.runs {
            let (run_start, run_end) = (cumulative, cumulative + run.text.len());
            if run_start < run_end && format_key(run) == key {
                match out.last_mut() {
                    Some(prev) if prev.1 == run_start => prev.1 = run_end,
                    _ => out.push((run_start, run_end)),
                }
            }
            cumulative = run_end;
        }
        if para_idx != last_para_idx {
            cumulative += 1; // the separating '\n'
        }
    }
    out
}

pub(crate) fn split_run_at_position(
    paragraphs: &mut [Paragraph],
    para_idx: usize,
    run_idx: usize,
    byte_offset: usize,
) {
    let run = &paragraphs[para_idx].runs[run_idx];
    if byte_offset == 0 || byte_offset >= run.text.len() {
        return;
    }
    let mut head = run.clone();
    head.text.truncate(byte_offset);
    let mut tail = run.clone();
    tail.text = run.text[byte_offset..].to_string();
    paragraphs[para_idx]
        .runs
        .splice(run_idx..=run_idx, [head, tail]);
}

/// Whether every run in `[start, end)` already has `op` on, so buttons can toggle it off.
pub fn apply_paragraph_alignment(
    paragraphs: &mut [Paragraph],
    start: usize,
    end: usize,
    alignment: Alignment,
) {
    if start > end {
        return;
    }
    let (start_para, _, _) = resolve_position(paragraphs, start);
    let (end_para, _, _) = if start == end {
        (start_para, 0, 0) // When no selection, only affect the paragraph at start
    } else {
        resolve_position(paragraphs, end)
    };

    for idx in start_para..=end_para.min(paragraphs.len() - 1) {
        if let Some(para) = paragraphs.get_mut(idx) {
            para.alignment = alignment;
        }
    }
}

/// `ClearAll` must also reset paragraph-level heading/alignment; all callers share this.
pub fn reset_card_style_in_range(paragraphs: &mut [Paragraph], start: usize, end: usize) {
    if start > end {
        return;
    }
    let (start_para, _, _) = resolve_position(paragraphs, start);
    let (end_para, _, _) = if start == end {
        (start_para, 0, 0)
    } else {
        resolve_position(paragraphs, end)
    };

    for idx in start_para..=end_para.min(paragraphs.len() - 1) {
        if let Some(para) = paragraphs.get_mut(idx) {
            para.heading = 0;
            para.alignment = Alignment::Left;
        }
    }
}

pub fn is_uniformly_active(
    paragraphs: &[Paragraph],
    start: usize,
    end: usize,
    op: &FormatOp,
) -> bool {
    if start >= end {
        return false;
    }
    let mut cumulative = 0usize;
    let mut touched_any = false;
    for para in paragraphs {
        for run in &para.runs {
            let run_start = cumulative;
            let run_end = cumulative + run.text.len();
            cumulative = run_end;
            let overlap_start = run_start.max(start);
            let overlap_end = run_end.min(end);
            if overlap_start >= overlap_end || para.table.is_some() {
                continue;
            }
            touched_any = true;
            let active = match op {
                FormatOp::Bold(true) => run.bold,
                FormatOp::Italic(true) => run.italic,
                FormatOp::Underline(true) => run.underline,
                FormatOp::DoubleUnderline(true) => run.double_underline,
                FormatOp::Strikethrough(true) => run.strikethrough,
                FormatOp::Highlight(Some(color)) => run.highlight && run.highlight_color == *color,
                FormatOp::Box(true) => run.box_format,
                FormatOp::VertAlign(v) if *v != VertAlign::Baseline => run.vert_align == *v,
                _ => false,
            };
            if !active {
                return false;
            }
        }
        cumulative += 1; // the paragraph-separating '\n'
    }
    touched_any
}

impl crate::document::DocumentBuffer {
    /// `is_uniformly_active`, looking only at the paragraphs in the range.
    pub fn is_uniformly_active(&self, start: usize, end: usize, op: &FormatOp) -> bool {
        let (paragraphs, from) = self.paragraphs_in(start, end);
        start >= from && is_uniformly_active(paragraphs, start - from, end.max(from) - from, op)
    }
}

/// Inverse of a togglable op.
pub fn toggled_off(op: &FormatOp) -> FormatOp {
    match op {
        FormatOp::Bold(_) => FormatOp::Bold(false),
        FormatOp::Italic(_) => FormatOp::Italic(false),
        FormatOp::Underline(_) => FormatOp::Underline(false),
        FormatOp::DoubleUnderline(_) => FormatOp::DoubleUnderline(false),
        FormatOp::Highlight(_) => FormatOp::Highlight(None),
        FormatOp::Box(_) => FormatOp::Box(false),
        FormatOp::VertAlign(_) => FormatOp::VertAlign(VertAlign::Baseline),
        other => other.clone(),
    }
}

pub(crate) fn apply_format_op(run: &mut Run, op: &FormatOp) {
    match op {
        FormatOp::VertAlign(v) => run.vert_align = *v,
        FormatOp::Bold(b) => run.bold = *b,
        FormatOp::Italic(b) => run.italic = *b,
        FormatOp::Underline(b) => run.underline = *b,
        FormatOp::DoubleUnderline(b) => run.double_underline = *b,
        FormatOp::Strikethrough(b) => run.strikethrough = *b,
        FormatOp::Highlight(color) => {
            run.highlight = color.is_some();
            run.highlight_color = color.clone().unwrap_or_default();
        }
        FormatOp::FontSize(size) => run.size = *size,
        FormatOp::FontFamily(font) => run.font = font.clone(),
        FormatOp::Color(color) => run.color = color.clone(),
        FormatOp::Box(b) => run.box_format = *b,
        FormatOp::Style(style) => run.style = *style,
        FormatOp::Emphasis(b) => run.emphasis = *b,
        FormatOp::EmphasisBox(b) => run.emphasis_boxed = *b,
        FormatOp::ClearAll { default_size } => {
            run.bold = false;
            run.italic = false;
            run.underline = false;
            run.double_underline = false;
            run.strikethrough = false;
            run.highlight = false;
            run.highlight_color = String::new();
            run.size = *default_size;
            run.font = None;
            run.color = None;
            // Also drop the semantic style, or a cleared line still counts as a Cite.
            run.style = None;
            run.box_format = false;
            run.emphasis = false;
            run.emphasis_boxed = false;
        }
    }
}

/// A paragraph is structural (a card boundary) when it is a heading 1..=4, or
/// is entirely Analytic-styled text.
pub fn is_structural(p: &Paragraph) -> bool {
    (1..=4).contains(&p.heading)
        || (!p.runs.is_empty() && p.runs.iter().all(|r| r.style == Some(CardStyle::Analytic)))
}

/// A blank body paragraph: heading 0, default alignment, no list, one empty run.
pub fn plain_blank_paragraph() -> Paragraph {
    Paragraph {
        runs: vec![Run::default()].into(),
        ..Default::default()
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum BoundaryAction {
    Proceed,
    Nothing,
    RemoveAbove,
    /// Delete on an empty body line before a structural one: drop the empty line.
    RemoveCurrent,
}

/// Backspace at the start of paragraph `para`.
pub fn backspace_boundary(paragraphs: &[Paragraph], para: usize) -> BoundaryAction {
    let empty = paragraphs[para].runs.iter().all(|r| r.text.is_empty());
    if para == 0 || empty || !is_structural(&paragraphs[para]) {
        BoundaryAction::Proceed
    } else if paragraphs[para - 1].runs.iter().all(|r| r.text.is_empty()) {
        BoundaryAction::RemoveAbove
    } else {
        BoundaryAction::Nothing
    }
}

/// Delete at paragraph end merges only same-kind lines; an empty body line is removed instead.
pub fn delete_boundary(paragraphs: &[Paragraph], para: usize) -> BoundaryAction {
    let empty_body = |q: &Paragraph| {
        q.heading == 0 && !is_structural(q) && q.runs.iter().all(|r| r.text.is_empty())
    };
    match paragraphs.get(para + 1) {
        // Merging keeps the current line's style: right for an empty line below.
        Some(next) if empty_body(next) => BoundaryAction::Proceed,
        Some(next) if empty_body(&paragraphs[para]) && is_structural(next) => {
            BoundaryAction::RemoveCurrent
        }
        Some(next)
            if (is_structural(&paragraphs[para]) || is_structural(next))
                && (next.heading != paragraphs[para].heading
                    || is_structural(next) != is_structural(&paragraphs[para])) =>
        {
            BoundaryAction::Nothing
        }
        _ => BoundaryAction::Proceed,
    }
}

/// Re-indexes a set of folded paragraph indices after an insert or removal at `at`.
pub fn remap_folds(folded: &HashSet<usize>, at: usize, inserted: bool) -> HashSet<usize> {
    folded
        .iter()
        .filter_map(|&i| match (inserted, i >= at) {
            (true, true) => Some(i + 1),
            (false, true) if i == at => None,
            (false, true) => Some(i - 1),
            _ => Some(i),
        })
        .collect()
}

/// Next or previous heading from `from`, excluding `from`. `level: None`
/// matches any heading 1-4; `Some(n)` matches exactly `n`.
pub fn next_heading(
    p: &[Paragraph],
    from: usize,
    level: Option<u8>,
    forward: bool,
) -> Option<usize> {
    let hit = |i: usize| match level {
        None => (1..=4).contains(&p[i].heading),
        Some(n) => p[i].heading == n,
    };
    if forward {
        (from + 1..p.len()).find(|&i| hit(i))
    } else {
        (0..from.min(p.len())).rev().find(|&i| hit(i))
    }
}

/// Concatenated text of a paragraph's runs.
fn plain(para: &Paragraph) -> String {
    para.runs.iter().map(|r| r.text.as_str()).collect()
}

/// Numbers each tag `"{n}. "`, restarting under each pocket, hat or block.
/// De-numbers first, so running it twice doesn't double-number.
pub fn number_tags(p: &mut [Paragraph]) {
    denumber_tags(p);
    let mut n = 0;
    for para in p.iter_mut() {
        match para.heading {
            1..=3 => n = 0,
            4 if !plain(para).is_empty() => {
                n += 1;
                para.runs[0].text.insert_str(0, &format!("{n}. "));
                para.unsupported_xml = None;
            }
            _ => {}
        }
    }
}

/// Strips `1.`, `(2)`, `3:`, `4-` numbering; the required space keeps `2008-2009` and `12.5%`.
/// Deliberately unlike Verbatim's DeNumberTags.
pub fn denumber_tags(p: &mut [Paragraph]) {
    for para in p.iter_mut().filter(|q| q.heading == 4) {
        let text = plain(para);
        let body = text.strip_prefix('(').unwrap_or(&text);
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        let Some(tail) = body[digits..].strip_prefix(['.', ')', ':', '-']) else {
            continue;
        };
        if !(1..=3).contains(&digits) || !tail.starts_with(char::is_whitespace) {
            continue;
        }
        // The number may be split across runs.
        let mut strip = text.len() - tail.trim_start().len();
        for run in &mut para.runs {
            let n = strip.min(run.text.len());
            run.text.drain(..n);
            strip -= n;
        }
        para.unsupported_xml = None;
    }
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut s = String::new();
    while let Some(c) = it.next_if(char::is_ascii_digit) {
        s.push(c);
    }
    s
}

/// Case-insensitive; runs of ASCII digits compare by value, then by length.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let o = match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let (dx, dy) = (take_digits(&mut x), take_digits(&mut y));
                let (tx, ty) = (dx.trim_start_matches('0'), dy.trim_start_matches('0'));
                tx.len()
                    .cmp(&ty.len())
                    .then_with(|| tx.cmp(ty))
                    .then(dx.len().cmp(&dy.len()))
            }
            (Some(p), Some(q)) => {
                x.next();
                y.next();
                p.cmp(&q)
            }
        };
        if o != Ordering::Equal {
            return o;
        }
    }
}

/// Sorts sibling sections (with children) by heading text.
pub fn alphabetize_sections(p: &mut Vec<Paragraph>, first: usize, last: usize) -> bool {
    let end = (last + 1).min(p.len());
    let Some((start, level)) = (first.min(end)..end)
        .map(|i| (i, p[i].heading))
        .find(|&(_, h)| (1..=4).contains(&h))
    else {
        return false;
    };
    let mut secs = Vec::new();
    let mut i = start;
    while i < end && p[i].heading == level {
        let Some(e) = section_end(p, i) else { break };
        secs.push((i, e));
        i = e;
    }
    if secs.len() < 2 {
        return false;
    }
    let region_end = secs[secs.len() - 1].1;
    let keys: Vec<String> = secs.iter().map(|&(s, _)| plain(&p[s])).collect();
    let mut order: Vec<usize> = (0..secs.len()).collect();
    order.sort_by(|&a, &b| natural_cmp(&keys[a], &keys[b]));
    if order.iter().enumerate().all(|(i, &k)| i == k) {
        return false;
    }
    let sorted: Vec<Paragraph> = order
        .iter()
        .flat_map(|&k| p[secs[k].0..secs[k].1].iter().cloned())
        .collect();
    p.splice(start..region_end, sorted);
    true
}

/// Card numbers: every heading 4 counts 1, 2, 3, restarting after heading 1-3.
pub fn card_numbers(p: &[Paragraph]) -> Vec<Option<u32>> {
    let mut n = 0;
    p.iter()
        .map(|para| match para.heading {
            1..=3 => {
                n = 0;
                None
            }
            4 => {
                n += 1;
                Some(n)
            }
            _ => None,
        })
        .collect()
}

/// Sorted section ranges; overlaps merged, touching siblings kept separate.
pub fn merged_section_ranges(p: &[Paragraph], headings: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut ranges: Vec<std::ops::Range<usize>> = headings
        .iter()
        .filter_map(|&h| Some(h..section_end(p, h)?))
        .collect();
    ranges.sort_by_key(|r| r.start);
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start < last.end => last.end = last.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

/// Stable sort into the same slots; false if <2 sections, mixed levels or unchanged.
pub fn alphabetize_selected(p: &mut Vec<Paragraph>, headings: &[usize]) -> bool {
    let ranges = merged_section_ranges(p, headings);
    if ranges.len() < 2 {
        return false;
    }
    let level = p[ranges[0].start].heading;
    if ranges.iter().any(|r| p[r.start].heading != level) {
        return false;
    }
    let mut order: Vec<usize> = (0..ranges.len()).collect();
    order.sort_by(|&a, &b| natural_cmp(&plain(&p[ranges[a].start]), &plain(&p[ranges[b].start])));
    if order.iter().enumerate().all(|(i, &k)| i == k) {
        return false;
    }
    let secs: Vec<Vec<Paragraph>> = ranges.iter().map(|r| p[r.clone()].to_vec()).collect();
    // Back to front, so earlier slot indices stay valid after each splice.
    for (i, r) in ranges.iter().enumerate().rev() {
        p.splice(r.clone(), secs[order[i]].iter().cloned());
    }
    true
}

fn text_of(p: &Paragraph) -> String {
    p.runs.iter().map(|r| r.text.as_str()).collect()
}

/// Dropzone label: the first heading 1-4, else the first non-empty paragraph (40 chars), else "(empty)".
pub fn shelf_label(p: &[Paragraph]) -> String {
    if let Some(h) = p.iter().find(|x| (1..=4).contains(&x.heading)) {
        return text_of(h);
    }
    match p.iter().map(text_of).find(|t| !t.is_empty()) {
        Some(t) => t.chars().take(40).collect(),
        None => "(empty)".into(),
    }
}

/// Dropzone detail: all paragraph text joined by spaces, truncated to 80 chars.
pub fn shelf_detail(p: &[Paragraph]) -> String {
    p.iter()
        .map(text_of)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .collect()
}

/// Drops the raw XML of each paragraph whose only unsupported element is a
/// hyperlink; its text is already in `runs`. Returns how many paragraphs changed.
pub fn remove_hyperlinks(p: &mut [Paragraph]) -> usize {
    let mut changed = 0;
    for para in p.iter_mut() {
        let only_links = para.unsupported_xml.as_deref().is_some_and(|xml| {
            xml.contains("<w:hyperlink")
                && UNSUPPORTED_INLINE_TAGS.iter().all(|t| {
                    *t == b"w:hyperlink"
                        || !xml.contains(&format!("<{}", String::from_utf8_lossy(t)))
                })
        });
        if only_links {
            para.unsupported_xml = None;
            changed += 1;
        }
    }
    changed
}

/// A plain-text summary of a run's formatting, e.g. `Tag · bold · 13pt`. The
/// size falls back to `normal_size` when the run has none.
pub fn describe_run(r: &Run, normal_size: u16) -> String {
    let size = if r.size == 0 { normal_size } else { r.size };
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = r.style {
        parts.push(format!("{s:?}"));
    }
    if r.emphasis {
        parts.push("emphasis".into());
    }
    if r.bold {
        parts.push("bold".into());
    }
    if r.italic {
        parts.push("italic".into());
    }
    if r.double_underline {
        parts.push("double underline".into());
    } else if r.underline {
        parts.push("underline".into());
    }
    if r.strikethrough {
        parts.push("strikethrough".into());
    }
    if r.highlight {
        parts.push(format!("highlight {}", r.highlight_color));
    }
    if r.emphasis_boxed {
        parts.push("boxed".into());
    }
    match r.vert_align {
        VertAlign::Super => parts.push("super".into()),
        VertAlign::Sub => parts.push("sub".into()),
        VertAlign::Baseline => {}
    }
    parts.push(format!("{}pt", size as f32 / 2.0));
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_any_text_checks_every_run() {
        let p = |t: &str| Paragraph {
            runs: vec![Run {
                text: t.into(),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        };
        assert!(!has_any_text(&[p(""), p("")]));
        assert!(has_any_text(&[p(""), p("x")]));
    }

    #[test]
    fn is_blank_document_means_one_empty_paragraph() {
        assert!(is_blank_document(&[para(vec![run("")])]));
        assert!(!is_blank_document(&[para(vec![run("a")])]));
        assert!(!is_blank_document(&[
            para(vec![run("")]),
            para(vec![run("")])
        ]));
    }

    #[test]
    fn insert_index_is_before_when_at_paragraph_start_else_after() {
        let paras = vec![para(vec![run("one")]), para(vec![run("two")])];
        assert_eq!(insert_index_for_offset(&paras, 0), 0);
        assert_eq!(insert_index_for_offset(&paras, 2), 1); // middle of "one"
        assert_eq!(insert_index_for_offset(&paras, 4), 1); // start of "two"
        assert_eq!(insert_index_for_offset(&paras, 6), 2); // middle of "two"
    }

    #[test]
    fn paragraphs_in_range_keeps_run_formatting_in_one_paragraph() {
        let mut b = run("bold");
        b.bold = true;
        let paras = vec![para(vec![run("ab"), b, run("cd")])];
        let out = paragraphs_in_range(&paras, 1, 7); // "b" + "bold" + "c"
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].heading, 0);
        let texts: Vec<_> = out[0]
            .runs
            .iter()
            .map(|r| (r.text.as_str(), r.bold))
            .collect();
        assert_eq!(texts, [("b", false), ("bold", true), ("c", false)]);
    }

    #[test]
    fn paragraphs_in_range_across_paragraphs_keeps_headings() {
        let mut tag = para(vec![run("T1")]);
        tag.heading = 4;
        let paras = vec![tag, para(vec![run("b1")])];
        let out = paragraphs_in_range(&paras, 0, 5); // "T1\nb1"
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].heading, out[1].heading), (4, 0));
        assert_eq!(out[1].runs[0].text, "b1");
    }

    #[test]
    fn heading_at_or_above_finds_the_nearest_heading() {
        let mut tag = para(vec![run("T")]);
        tag.heading = 4;
        let paras = vec![para(vec![run("intro")]), tag, para(vec![run("body")])];
        assert_eq!(heading_at_or_above(&paras, 0), None);
        assert_eq!(heading_at_or_above(&paras, 1), Some(1));
        assert_eq!(heading_at_or_above(&paras, 2), Some(1));
        assert_eq!(heading_at_or_above(&paras, 99), Some(1)); // clamped
        assert_eq!(heading_at_or_above(&[], 0), None);
    }

    use super::*;
    use crate::docx_parser::{CardStyle, ListItem, ListKind, Run};

    fn run(text: &str) -> Run {
        Run {
            text: text.to_string(),
            ..Run::default()
        }
    }

    fn para(runs: Vec<Run>) -> Paragraph {
        Paragraph {
            list: None,
            runs: runs.into(),
            heading: 0,
            alignment: Alignment::default(),
            ..Default::default()
        }
    }

    #[test]
    fn shelf_label_prefers_the_first_heading_then_text() {
        let mut tag = para(vec![run("Econ tag")]);
        tag.heading = 4;
        assert_eq!(shelf_label(&[para(vec![run("body")]), tag]), "Econ tag");
        assert_eq!(shelf_label(&[para(vec![run("just body")])]), "just body");
        assert_eq!(shelf_label(&[para(vec![run("")])]), "(empty)");
        let long = "x".repeat(60);
        assert_eq!(shelf_label(&[para(vec![run(&long)])]).chars().count(), 40);
    }

    #[test]
    fn shelf_detail_joins_and_truncates() {
        let p = [para(vec![run("a")]), para(vec![run("b")])];
        assert_eq!(shelf_detail(&p), "a b");
        assert_eq!(
            shelf_detail(&[para(vec![run(&"y".repeat(200))])])
                .chars()
                .count(),
            80
        );
    }

    #[test]
    fn test_resolves_start_of_first_run() {
        let paragraphs = vec![para(vec![run("hello")])];
        assert_eq!(resolve_position(&paragraphs, 0), (0, 0, 0));
    }

    #[test]
    fn test_resolves_middle_of_single_run() {
        let paragraphs = vec![para(vec![run("hello")])];
        assert_eq!(resolve_position(&paragraphs, 3), (0, 0, 3));
    }

    #[test]
    fn test_resolves_across_multiple_runs_in_one_paragraph() {
        // "foo" (0..3) + "bar" (3..6)
        let paragraphs = vec![para(vec![run("foo"), run("bar")])];
        assert_eq!(resolve_position(&paragraphs, 4), (0, 1, 1)); // 'a' in "bar"
    }

    #[test]
    fn test_boundary_between_two_runs_resolves_to_end_of_earlier_run() {
        let paragraphs = vec![para(vec![run("foo"), run("bar")])];
        assert_eq!(resolve_position(&paragraphs, 3), (0, 0, 3));
    }

    #[test]
    fn test_boundary_between_two_paragraphs_resolves_to_end_of_earlier_paragraph() {
        // content = "one\ntwo" -> "one" is bytes 0..3, '\n' at 3, "two" at 4..7
        let paragraphs = vec![para(vec![run("one")]), para(vec![run("two")])];
        assert_eq!(resolve_position(&paragraphs, 3), (0, 0, 3));
    }

    #[test]
    fn test_start_of_second_paragraph() {
        let paragraphs = vec![para(vec![run("one")]), para(vec![run("two")])];
        assert_eq!(resolve_position(&paragraphs, 4), (1, 0, 0));
    }

    #[test]
    fn test_middle_of_second_paragraph() {
        let paragraphs = vec![para(vec![run("one")]), para(vec![run("two")])];
        assert_eq!(resolve_position(&paragraphs, 6), (1, 0, 2));
    }

    #[test]
    fn test_end_of_last_paragraph() {
        let paragraphs = vec![para(vec![run("one")]), para(vec![run("two")])];
        assert_eq!(resolve_position(&paragraphs, 7), (1, 0, 3));
    }

    #[test]
    fn test_offset_past_end_of_document_clamps_to_last_position() {
        let paragraphs = vec![para(vec![run("one")]), para(vec![run("two")])];
        assert_eq!(resolve_position(&paragraphs, 999), (1, 0, 3));
    }

    #[test]
    fn test_empty_paragraph_between_two_others() {
        // "one\n\ntwo": "one" 0..3, '\n' at 3, empty para at 4..4, '\n' at 4, "two" 5..8
        let paragraphs = vec![para(vec![run("one")]), para(vec![]), para(vec![run("two")])];
        assert_eq!(resolve_position(&paragraphs, 4), (1, 0, 0));
        assert_eq!(resolve_position(&paragraphs, 5), (2, 0, 0));
    }

    // ── sync_insert_char / sync_insert_str ───────────────────────────────────

    #[test]
    fn test_insert_char_inherits_surrounding_runs_format() {
        let mut paragraphs = vec![para(vec![Run {
            text: "abc".into(),
            bold: true,
            ..Run::default()
        }])];
        sync_insert_char(&mut paragraphs, 1, 'X');
        assert_eq!(paragraphs[0].runs.len(), 1);
        assert_eq!(paragraphs[0].runs[0].text, "aXbc");
        assert!(paragraphs[0].runs[0].bold);
    }

    #[test]
    fn test_insert_str_multiple_chars_into_one_run() {
        let mut paragraphs = vec![para(vec![run("ac")])];
        sync_insert_str(&mut paragraphs, 1, "XYZ");
        assert_eq!(paragraphs[0].runs[0].text, "aXYZc");
    }

    #[test]
    fn test_insert_newline_splits_paragraph_into_two() {
        let mut paragraphs = vec![para(vec![run("hello")])];
        sync_insert_char(&mut paragraphs, 2, '\n');
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(paragraphs[0].runs[0].text, "he");
        assert_eq!(paragraphs[1].runs[0].text, "llo");
    }

    #[test]
    fn test_insert_newline_mid_run_preserves_format_on_both_sides() {
        let mut paragraphs = vec![para(vec![Run {
            text: "hello".into(),
            bold: true,
            ..Run::default()
        }])];
        sync_insert_char(&mut paragraphs, 2, '\n');
        assert!(paragraphs[0].runs[0].bold);
        assert!(paragraphs[1].runs[0].bold);
    }

    #[test]
    fn test_insert_newline_splits_paragraph_across_multiple_runs() {
        let mut paragraphs = vec![para(vec![run("foo"), run("bar")])];
        sync_insert_char(&mut paragraphs, 4, '\n'); // splits inside "bar", after 'b'
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(paragraphs[0].runs.len(), 2);
        assert_eq!(paragraphs[0].runs[0].text, "foo");
        assert_eq!(paragraphs[0].runs[1].text, "b");
        assert_eq!(paragraphs[1].runs[0].text, "ar");
    }

    #[test]
    fn test_insert_newline_on_nonempty_list_item_continues_the_list_on_both_halves() {
        let mut item = para(vec![run("hello")]);
        item.list = Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
            marker: None,
        });
        let mut paragraphs = vec![item];
        sync_insert_char(&mut paragraphs, 2, '\n'); // splits "he" | "llo"
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(
            paragraphs[0].list,
            Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
                marker: None
            })
        );
        assert_eq!(
            paragraphs[1].list,
            Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
                marker: None
            })
        );
    }

    #[test]
    fn test_insert_newline_on_nonempty_numbered_item_continues_numbering_on_new_line() {
        let mut item = para(vec![run("hello")]);
        item.list = Some(ListItem {
            kind: ListKind::NumberDecimalDot,
            level: 0,
            marker: None,
        });
        let mut paragraphs = vec![item];
        sync_insert_char(&mut paragraphs, 5, '\n'); // cursor at end of "hello"
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(
            paragraphs[1].list,
            Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0,
                marker: None
            })
        );
    }

    #[test]
    fn test_insert_newline_on_empty_level_zero_list_item_exits_in_place() {
        let mut item = para(vec![run("")]);
        item.list = Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
            marker: None,
        });
        let mut paragraphs = vec![item];
        sync_insert_char(&mut paragraphs, 0, '\n');
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(paragraphs[0].list, None);
    }

    #[test]
    fn test_insert_newline_at_start_of_nonempty_list_item_still_continues_the_list() {
        let mut item = para(vec![run("hello")]);
        item.list = Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
            marker: None,
        });
        let mut paragraphs = vec![item];
        sync_insert_char(&mut paragraphs, 0, '\n');
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(
            paragraphs[1].list,
            Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
                marker: None
            })
        );
        assert_eq!(paragraphs[1].runs[0].text, "hello");
    }

    #[test]
    fn test_insert_newline_at_end_of_heading_line_resets_new_paragraph_to_plain() {
        let heading_line = Paragraph {
            list: None,
            runs: vec![Run {
                text: "hello".into(),
                bold: true,
                size: 52,
                box_format: true,
                ..Run::default()
            }]
            .into(),
            heading: 1,
            alignment: Alignment::Center,
            ..Default::default()
        };
        let mut paragraphs = vec![heading_line];
        sync_insert_char(&mut paragraphs, 5, '\n'); // cursor at end of "hello"

        assert_eq!(paragraphs.len(), 2);
        // Original line keeps its heading formatting untouched.
        assert_eq!(paragraphs[0].heading, 1);
        assert!(paragraphs[0].runs[0].bold);
        // New line is plain: no heading, no inherited run formatting, left-aligned.
        assert_eq!(paragraphs[1].heading, 0);
        assert_eq!(paragraphs[1].alignment, Alignment::Left);
        assert!(!paragraphs[1].runs[0].bold);
        assert_eq!(paragraphs[1].runs[0].size, 0);
        assert!(!paragraphs[1].runs[0].box_format);
    }

    #[test]
    fn test_insert_newline_mid_heading_line_keeps_style_with_trailing_text() {
        // Splitting in the middle of a Hat-styled line keeps the style on both
        // pieces of the styled text; only an end-of-line Enter starts plain.
        let heading_line = Paragraph {
            list: None,
            runs: vec![Run {
                text: "hello world".into(),
                bold: true,
                size: 44,
                double_underline: true,
                ..Run::default()
            }]
            .into(),
            heading: 2,
            alignment: Alignment::Center,
            ..Default::default()
        };
        let mut paragraphs = vec![heading_line];
        sync_insert_char(&mut paragraphs, 5, '\n'); // split after "hello"

        assert_eq!(paragraphs.len(), 2);
        assert_eq!(paragraphs[0].runs[0].text, "hello");
        assert!(paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs[0].heading, 2);

        assert_eq!(paragraphs[1].runs[0].text, " world");
        assert_eq!(paragraphs[1].heading, 2);
        assert_eq!(paragraphs[1].alignment, Alignment::Center);
        assert!(paragraphs[1].runs[0].bold);
        assert!(paragraphs[1].runs[0].double_underline);
        assert_eq!(paragraphs[1].runs[0].size, 44);
    }

    #[test]
    fn test_insert_str_with_embedded_newline_splits_paragraphs() {
        let mut paragraphs = vec![para(vec![run("ac")])];
        sync_insert_str(&mut paragraphs, 1, "X\nY");
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(paragraphs[0].runs[0].text, "aX");
        assert_eq!(paragraphs[1].runs[0].text, "Yc");
    }

    // ── sync_delete_range ────────────────────────────────────────────────────

    #[test]
    fn test_delete_within_single_run() {
        let mut paragraphs = vec![para(vec![run("hello world")])];
        sync_delete_range(&mut paragraphs, 5, 11);
        assert_eq!(paragraphs[0].runs[0].text, "hello");
    }

    #[test]
    fn test_delete_preserves_formatting_outside_deleted_range() {
        let mut paragraphs = vec![para(vec![
            Run {
                text: "bold".into(),
                bold: true,
                ..Run::default()
            },
            run(" plain"),
        ])];
        // delete " plai" (indices 4..9), leaving "bold" + "n"
        sync_delete_range(&mut paragraphs, 4, 9);
        assert_eq!(paragraphs[0].runs[0].text, "bold");
        assert!(paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs[0].runs[1].text, "n");
        assert!(!paragraphs[0].runs[1].bold);
    }

    #[test]
    fn test_delete_spanning_multiple_runs_in_one_paragraph_removes_middle_run() {
        let mut paragraphs = vec![para(vec![run("foo"), run("bar"), run("baz")])];
        sync_delete_range(&mut paragraphs, 2, 7);
        assert_eq!(paragraphs[0].runs.len(), 1);
        assert_eq!(paragraphs[0].runs[0].text, "foaz");
    }

    #[test]
    fn test_delete_across_paragraph_boundary_merges_paragraphs() {
        let mut paragraphs = vec![para(vec![run("one")]), para(vec![run("two")])];
        // delete the trailing "e" of "one", the '\n', and leading "t" of "two":
        // content = "one\ntwo", delete [2, 5) -> merges into "on" + "wo" = "onwo"
        sync_delete_range(&mut paragraphs, 2, 5);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(paragraphs[0].runs[0].text, "onwo");
    }

    #[test]
    fn test_delete_across_paragraph_boundary_carries_over_start_paragraphs_list() {
        let mut start = para(vec![run("item")]);
        start.list = Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
            marker: None,
        });
        let mut paragraphs = vec![start, para(vec![run("")])];
        // content = "item\n"; delete the newline (byte offset 4..5) to merge.
        sync_delete_range(&mut paragraphs, 4, 5);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(
            paragraphs[0].list,
            Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
                marker: None
            })
        );
    }

    #[test]
    fn test_delete_across_paragraph_boundary_clears_list_when_result_is_empty() {
        let mut start = para(vec![run("x")]);
        start.list = Some(ListItem {
            kind: ListKind::NumberDecimalDot,
            level: 0,
            marker: None,
        });
        let mut paragraphs = vec![start, para(vec![run("")])];
        // content = "x\n"; delete everything (both chars) so the merge result is empty.
        sync_delete_range(&mut paragraphs, 0, 2);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(paragraphs[0].list, None);
    }

    #[test]
    fn test_delete_whole_line_including_newline_merges_with_next() {
        let mut paragraphs = vec![para(vec![run("one")]), para(vec![run("two")])];
        // dd-style: delete [0, 4) = "one\n" entirely
        sync_delete_range(&mut paragraphs, 0, 4);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(paragraphs[0].runs[0].text, "two");
    }

    #[test]
    fn test_delete_middle_paragraph_entirely_removes_it() {
        let mut paragraphs = vec![
            para(vec![run("one")]),
            para(vec![run("two")]),
            para(vec![run("three")]),
        ];
        sync_delete_range(&mut paragraphs, 3, 8);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(paragraphs[0].runs[0].text, "onethree");
    }

    #[test]
    fn test_delete_never_leaves_zero_runs() {
        let mut paragraphs = vec![para(vec![run("hello")])];
        sync_delete_range(&mut paragraphs, 0, 5);
        assert_eq!(paragraphs[0].runs.len(), 1);
        assert_eq!(paragraphs[0].runs[0].text, "");
    }

    #[test]
    fn test_delete_noop_when_start_equals_end() {
        let mut paragraphs = vec![para(vec![run("hello")])];
        sync_delete_range(&mut paragraphs, 2, 2);
        assert_eq!(paragraphs[0].runs[0].text, "hello");
    }

    // ── paragraph_run_char_spans ─────────────────────────────────────────────

    #[test]
    fn test_char_spans_single_run() {
        let p = para(vec![run("hello")]);
        assert_eq!(paragraph_run_char_spans(&p), vec![(0, 5, 0)]);
    }

    #[test]
    fn test_char_spans_multiple_runs() {
        let p = para(vec![run("foo"), run("bar")]);
        assert_eq!(paragraph_run_char_spans(&p), vec![(0, 3, 0), (3, 6, 1)]);
    }

    #[test]
    fn test_char_spans_empty_paragraph() {
        let p = para(vec![]);
        assert_eq!(paragraph_run_char_spans(&p), vec![]);
    }

    #[test]
    fn test_char_spans_use_char_count_not_byte_len_for_multibyte_text() {
        // "café" is 4 chars but 5 bytes (é is 2 bytes in UTF-8).
        let p = para(vec![
            Run {
                text: "café".into(),
                ..Run::default()
            },
            run("bar"),
        ]);
        assert_eq!(paragraph_run_char_spans(&p), vec![(0, 4, 0), (4, 7, 1)]);
    }

    // ── apply_formatting ─────────────────────────────────────────────────────

    #[test]
    fn test_apply_bold_to_whole_single_run() {
        let mut paragraphs = vec![para(vec![run("hello")])];
        apply_formatting(&mut paragraphs, 0, 5, FormatOp::Bold(true));
        assert!(paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs[0].runs[0].text, "hello");
    }

    #[test]
    fn test_apply_bold_to_trailing_word_splits_run_in_two() {
        let mut paragraphs = vec![para(vec![run("hello world")])];
        apply_formatting(&mut paragraphs, 6, 11, FormatOp::Bold(true)); // "world"
        assert_eq!(paragraphs[0].runs.len(), 2);
        assert_eq!(paragraphs[0].runs[0].text, "hello ");
        assert!(!paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs[0].runs[1].text, "world");
        assert!(paragraphs[0].runs[1].bold);
    }

    #[test]
    fn test_apply_bold_to_interior_range_splits_into_three_runs() {
        let mut paragraphs = vec![para(vec![run("one two three")])];
        apply_formatting(&mut paragraphs, 4, 7, FormatOp::Bold(true)); // "two"
        assert_eq!(paragraphs[0].runs.len(), 3);
        assert_eq!(paragraphs[0].runs[0].text, "one ");
        assert!(!paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs[0].runs[1].text, "two");
        assert!(paragraphs[0].runs[1].bold);
        assert_eq!(paragraphs[0].runs[2].text, " three");
        assert!(!paragraphs[0].runs[2].bold);
    }

    #[test]
    fn test_apply_formatting_across_multiple_runs_in_one_paragraph() {
        let mut paragraphs = vec![para(vec![run("foo"), run("bar")])];
        apply_formatting(&mut paragraphs, 1, 5, FormatOp::Italic(true)); // "oob" + "a" of "bar" -> spans both runs partially
                                                                         // "foobar": f-o-o-b-a-r, italic [1,5) = "ooba"
        assert_eq!(paragraphs[0].runs.len(), 3);
        assert_eq!(paragraphs[0].runs[0].text, "f");
        assert!(!paragraphs[0].runs[0].italic);
        assert_eq!(paragraphs[0].runs[1].text, "ooba");
        assert!(paragraphs[0].runs[1].italic);
        assert_eq!(paragraphs[0].runs[2].text, "r");
        assert!(!paragraphs[0].runs[2].italic);
    }

    #[test]
    fn test_apply_formatting_spanning_multiple_paragraphs() {
        let mut paragraphs = vec![para(vec![run("one")]), para(vec![run("two")])];
        // content = "one\ntwo"; bold [1, 6) = "ne" + '\n' skipped + "tw"
        apply_formatting(&mut paragraphs, 1, 6, FormatOp::Bold(true));
        assert_eq!(paragraphs[0].runs.len(), 2);
        assert_eq!(paragraphs[0].runs[0].text, "o");
        assert!(!paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs[0].runs[1].text, "ne");
        assert!(paragraphs[0].runs[1].bold);
        assert_eq!(paragraphs[1].runs.len(), 2);
        assert_eq!(paragraphs[1].runs[0].text, "tw");
        assert!(paragraphs[1].runs[0].bold);
        assert_eq!(paragraphs[1].runs[1].text, "o");
        assert!(!paragraphs[1].runs[1].bold);
    }

    #[test]
    fn test_apply_formatting_merges_adjacent_same_format_runs() {
        // Two already-bold runs with a plain run between them; bolding the
        // plain run's exact range should merge all three into one.
        let mut paragraphs = vec![para(vec![
            Run {
                text: "one".into(),
                bold: true,
                ..Run::default()
            },
            run("two"),
            Run {
                text: "three".into(),
                bold: true,
                ..Run::default()
            },
        ])];
        apply_formatting(&mut paragraphs, 3, 6, FormatOp::Bold(true));
        assert_eq!(paragraphs[0].runs.len(), 1);
        assert_eq!(paragraphs[0].runs[0].text, "onetwothree");
        assert!(paragraphs[0].runs[0].bold);
    }

    #[test]
    fn test_merge_adjacent_runs_does_not_merge_differing_emphasis_boxed() {
        // Same text formatting, but one run carries the Emphasis box and the
        // other doesn't — merging would silently drop or spread the box.
        let mut runs = vec![
            Run {
                text: "one".into(),
                emphasis: true,
                emphasis_boxed: true,
                ..Run::default()
            },
            Run {
                text: "two".into(),
                emphasis: true,
                emphasis_boxed: false,
                ..Run::default()
            },
        ];
        merge_adjacent_same_format_runs(&mut runs);
        assert_eq!(
            runs.len(),
            2,
            "runs differing only in emphasis_boxed must not merge"
        );
        assert!(runs[0].emphasis_boxed);
        assert!(!runs[1].emphasis_boxed);
    }

    #[test]
    fn test_apply_highlight_sets_color_name() {
        let mut paragraphs = vec![para(vec![run("hello")])];
        apply_formatting(
            &mut paragraphs,
            0,
            5,
            FormatOp::Highlight(Some("yellow".to_string())),
        );
        assert!(paragraphs[0].runs[0].highlight);
        assert_eq!(paragraphs[0].runs[0].highlight_color, "yellow");
    }

    #[test]
    fn test_apply_highlight_none_removes_it() {
        let mut paragraphs = vec![para(vec![Run {
            text: "hello".into(),
            highlight: true,
            highlight_color: "yellow".into(),
            ..Run::default()
        }])];
        apply_formatting(&mut paragraphs, 0, 5, FormatOp::Highlight(None));
        assert!(!paragraphs[0].runs[0].highlight);
    }

    #[test]
    fn test_apply_clear_all_resets_every_field() {
        let mut paragraphs = vec![para(vec![Run {
            text: "hello".into(),
            bold: true,
            italic: true,
            underline: true,
            highlight: true,
            highlight_color: "green".into(),
            size: 24,
            font: Some("Georgia".into()),
            color: Some("FF0000".into()),
            emphasis: true,
            emphasis_boxed: true,
            ..Run::default()
        }])];
        apply_formatting(
            &mut paragraphs,
            0,
            5,
            FormatOp::ClearAll { default_size: 22 },
        );
        let r = &paragraphs[0].runs[0];
        assert!(!r.bold && !r.italic && !r.underline && !r.highlight);
        assert_eq!(r.size, 22);
        assert_eq!(r.font, None);
        assert_eq!(r.color, None);
        assert!(!r.emphasis && !r.emphasis_boxed);
    }

    #[test]
    fn test_apply_emphasis_and_emphasis_box_ops() {
        let mut paragraphs = vec![para(vec![run("hello")])];
        apply_formatting(&mut paragraphs, 0, 5, FormatOp::Emphasis(true));
        apply_formatting(&mut paragraphs, 0, 5, FormatOp::EmphasisBox(true));
        let r = &paragraphs[0].runs[0];
        assert!(r.emphasis && r.emphasis_boxed);

        apply_formatting(&mut paragraphs, 0, 5, FormatOp::EmphasisBox(false));
        assert!(paragraphs[0].runs[0].emphasis && !paragraphs[0].runs[0].emphasis_boxed);
    }

    #[test]
    fn test_apply_formatting_noop_when_start_equals_end() {
        let mut paragraphs = vec![para(vec![run("hello")])];
        apply_formatting(&mut paragraphs, 2, 2, FormatOp::Bold(true));
        assert!(!paragraphs[0].runs[0].bold);
        assert_eq!(paragraphs[0].runs.len(), 1);
    }

    #[test]
    fn test_apply_font_family_and_color() {
        let mut paragraphs = vec![para(vec![run("hello")])];
        apply_formatting(
            &mut paragraphs,
            0,
            5,
            FormatOp::FontFamily(Some("Georgia".to_string())),
        );
        apply_formatting(
            &mut paragraphs,
            0,
            5,
            FormatOp::Color(Some("00FF00".to_string())),
        );
        assert_eq!(paragraphs[0].runs[0].font, Some("Georgia".to_string()));
        assert_eq!(paragraphs[0].runs[0].color, Some("00FF00".to_string()));
    }

    // ── is_uniformly_active / toggled_off ───────────────────────────────────

    #[test]
    fn test_is_uniformly_active_true_when_whole_range_already_bold() {
        let paragraphs = vec![para(vec![Run {
            text: "hello".into(),
            bold: true,
            ..Run::default()
        }])];
        assert!(is_uniformly_active(
            &paragraphs,
            0,
            5,
            &FormatOp::Bold(true)
        ));
    }

    #[test]
    fn test_is_uniformly_active_false_when_only_part_is_bold() {
        let paragraphs = vec![para(vec![
            Run {
                text: "hel".into(),
                bold: true,
                ..Run::default()
            },
            run("lo"),
        ])];
        assert!(!is_uniformly_active(
            &paragraphs,
            0,
            5,
            &FormatOp::Bold(true)
        ));
    }

    #[test]
    fn test_is_uniformly_active_false_when_nothing_is_bold() {
        let paragraphs = vec![para(vec![run("hello")])];
        assert!(!is_uniformly_active(
            &paragraphs,
            0,
            5,
            &FormatOp::Bold(true)
        ));
    }

    #[test]
    fn test_is_uniformly_active_checks_highlight_color_match() {
        let paragraphs = vec![para(vec![Run {
            text: "hello".into(),
            highlight: true,
            highlight_color: "yellow".into(),
            ..Run::default()
        }])];
        assert!(is_uniformly_active(
            &paragraphs,
            0,
            5,
            &FormatOp::Highlight(Some("yellow".into()))
        ));
        assert!(!is_uniformly_active(
            &paragraphs,
            0,
            5,
            &FormatOp::Highlight(Some("green".into()))
        ));
    }

    #[test]
    fn test_is_uniformly_active_spans_multiple_paragraphs() {
        let paragraphs = vec![
            para(vec![Run {
                text: "one".into(),
                italic: true,
                ..Run::default()
            }]),
            para(vec![Run {
                text: "two".into(),
                italic: true,
                ..Run::default()
            }]),
        ];
        // "one\ntwo", italic [0, 7)
        assert!(is_uniformly_active(
            &paragraphs,
            0,
            7,
            &FormatOp::Italic(true)
        ));
    }

    #[test]
    fn test_is_uniformly_active_false_for_non_togglable_ops() {
        let paragraphs = vec![para(vec![run("hello")])];
        assert!(!is_uniformly_active(
            &paragraphs,
            0,
            5,
            &FormatOp::FontSize(24)
        ));
        assert!(!is_uniformly_active(
            &paragraphs,
            0,
            5,
            &FormatOp::ClearAll { default_size: 22 }
        ));
    }

    #[test]
    fn test_toggled_off_maps_each_togglable_op() {
        assert_eq!(toggled_off(&FormatOp::Bold(true)), FormatOp::Bold(false));
        assert_eq!(
            toggled_off(&FormatOp::Italic(true)),
            FormatOp::Italic(false)
        );
        assert_eq!(
            toggled_off(&FormatOp::Underline(true)),
            FormatOp::Underline(false)
        );
        assert_eq!(
            toggled_off(&FormatOp::Highlight(Some("yellow".into()))),
            FormatOp::Highlight(None)
        );
    }

    // ── unsupported_xml invalidation on edit ────────────────────────────────

    #[test]
    fn test_sync_insert_char_clears_unsupported_xml_on_touched_paragraph() {
        let mut paragraphs = vec![para(vec![Run {
            text: "hi".into(),
            ..Run::default()
        }])];
        paragraphs[0].unsupported_xml = Some("<w:hyperlink/>".to_string());

        sync_insert_char(&mut paragraphs, 1, 'X');

        assert_eq!(paragraphs[0].unsupported_xml, None);
    }

    #[test]
    fn test_sync_delete_range_clears_unsupported_xml_on_touched_paragraph() {
        let mut paragraphs = vec![para(vec![Run {
            text: "hello".into(),
            ..Run::default()
        }])];
        paragraphs[0].unsupported_xml = Some("<w:hyperlink/>".to_string());

        sync_delete_range(&mut paragraphs, 1, 3);

        assert_eq!(paragraphs[0].unsupported_xml, None);
    }

    #[test]
    fn test_apply_formatting_clears_unsupported_xml_only_on_touched_paragraphs() {
        let mut paragraphs = vec![
            para(vec![Run {
                text: "one".into(),
                ..Run::default()
            }]),
            para(vec![Run {
                text: "two".into(),
                ..Run::default()
            }]),
        ];
        paragraphs[0].unsupported_xml = Some("<w:hyperlink/>".to_string());
        paragraphs[1].unsupported_xml = Some("<w:hyperlink/>".to_string());

        // "one\ntwo" - byte 0..3 is entirely within paragraph 0 only.
        apply_formatting(&mut paragraphs, 0, 3, FormatOp::Bold(true));

        assert_eq!(paragraphs[0].unsupported_xml, None);
        assert_eq!(
            paragraphs[1].unsupported_xml,
            Some("<w:hyperlink/>".to_string())
        );
    }

    #[test]
    fn test_runs_in_range_extracts_overlapping_runs_across_a_paragraph_boundary() {
        let paragraphs = vec![
            para(vec![Run {
                text: "hello ".into(),
                bold: true,
                ..Run::default()
            }]),
            para(vec![Run {
                text: "world".into(),
                italic: true,
                ..Run::default()
            }]),
        ];
        let result = runs_in_range(&paragraphs, 3, 9);
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].text, "lo ");
        assert!(result[0].bold);
        assert_eq!(
            result[1],
            Run {
                text: "\n".into(),
                ..Run::default()
            }
        );
        assert_eq!(result[2].text, "wo");
        assert!(result[2].italic);
    }

    #[test]
    fn test_runs_in_range_single_paragraph_selection_has_no_newline_run() {
        // A selection that never crosses a paragraph boundary shouldn't gain
        // a spurious '\n' run.
        let paragraphs = vec![para(vec![Run {
            text: "hello world".into(),
            bold: true,
            ..Run::default()
        }])];
        let result = runs_in_range(&paragraphs, 0, 5);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "hello");
    }

    #[test]
    fn test_runs_in_range_selection_stopping_exactly_at_paragraph_end_excludes_newline() {
        let paragraphs = vec![para(vec![run("hello")]), para(vec![run("world")])];
        let result = runs_in_range(&paragraphs, 0, 5); // "hello", stops before '\n'
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "hello");
    }

    #[test]
    fn test_runs_in_range_spanning_three_paragraphs_emits_two_newline_runs() {
        let paragraphs = vec![
            para(vec![Run {
                text: "one".into(),
                bold: true,
                ..Run::default()
            }]),
            para(vec![run("two")]),
            para(vec![Run {
                text: "three".into(),
                highlight: true,
                ..Run::default()
            }]),
        ];
        // "one\ntwo\nthree" (13 bytes) — whole document.
        let result = runs_in_range(&paragraphs, 0, 13);
        assert_eq!(result.iter().map(|r| r.text.len()).sum::<usize>(), 13);
        assert_eq!(
            result.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            vec!["one", "\n", "two", "\n", "three"]
        );
    }

    #[test]
    fn test_sync_insert_str_with_runs_appends_distinct_runs_at_end() {
        let mut paragraphs = vec![para(vec![run("foo")])];
        let runs = vec![
            Run {
                text: "bar".into(),
                bold: true,
                ..Run::default()
            },
            Run {
                text: "baz".into(),
                italic: true,
                ..Run::default()
            },
        ];
        sync_insert_str_with_runs(&mut paragraphs, 3, "barbaz", &runs);

        assert_eq!(paragraphs[0].runs.len(), 3);
        assert_eq!(paragraphs[0].runs[0].text, "foo");
        assert_eq!(paragraphs[0].runs[1], runs[0]);
        assert_eq!(paragraphs[0].runs[2], runs[1]);
    }

    #[test]
    fn test_sync_insert_str_with_runs_splits_the_run_it_lands_inside() {
        let mut paragraphs = vec![para(vec![run("hello world")])];
        let runs = vec![Run {
            text: " brave".into(),
            bold: true,
            ..Run::default()
        }];
        // "hello world" -> insert " brave" at byte 5 (between "hello" and " world")
        sync_insert_str_with_runs(&mut paragraphs, 5, " brave", &runs);

        assert_eq!(paragraphs[0].runs.len(), 3);
        assert_eq!(paragraphs[0].runs[0].text, "hello");
        assert_eq!(paragraphs[0].runs[1], runs[0]);
        assert_eq!(paragraphs[0].runs[2].text, " world");
    }

    /// The document-wide search behind "Select similar formatting": every
    /// bold run matches and nothing else does, across paragraph boundaries.
    #[test]
    fn test_ranges_matching_format_finds_every_matching_run() {
        let bold = |t: &str| Run {
            text: t.into(),
            bold: true,
            ..Run::default()
        };
        let paragraphs = vec![
            // "tag" (0..3) | " plain" (3..9)      -> paragraph is 0..9, '\n' at 9
            para(vec![bold("tag"), run(" plain")]),
            // "body " (10..15) | "tag2" (15..19)
            para(vec![run("body "), bold("tag2")]),
        ];

        let ranges = ranges_matching_format(&paragraphs, &bold("anything"));

        // Text is irrelevant to the match — only formatting is compared.
        assert_eq!(ranges, vec![(0, 3), (15, 19)]);
    }

    #[test]
    fn test_ranges_matching_format_merges_neighbours_but_not_across_paragraphs() {
        let paragraphs = vec![para(vec![run("ab"), run("cd")]), para(vec![run("ef")])];

        assert_eq!(
            ranges_matching_format(&paragraphs, &run("")),
            vec![(0, 4), (5, 7)],
        );
    }

    /// Formatting is compared on every `Run` field except the text itself, so
    /// a run differing in any one of them is not "similar".
    #[test]
    fn test_ranges_matching_format_excludes_a_run_differing_in_one_field() {
        let paragraphs = vec![para(vec![
            run("plain"),
            Run {
                text: "big".into(),
                size: 48,
                ..Run::default()
            },
            Run {
                text: "cited".into(),
                style: Some(CardStyle::Cite),
                ..Run::default()
            },
        ])];

        assert_eq!(ranges_matching_format(&paragraphs, &run("")), vec![(0, 5)]);
    }

    #[test]
    fn test_sync_insert_str_with_runs_matches_plain_insert_when_runs_is_empty() {
        let mut plain = vec![para(vec![Run {
            text: "hi".into(),
            bold: true,
            ..Run::default()
        }])];
        let mut with_empty_runs = plain.clone();

        sync_insert_str(&mut plain, 2, "!");
        sync_insert_str_with_runs(&mut with_empty_runs, 2, "!", &[]);

        assert_eq!(plain, with_empty_runs);
    }

    // ── moving a heading's section (Nav drag) ────────────────────────────

    /// `(heading, text)` per paragraph: Pocket 1, Hat 2, Block 3, Tag 4.
    fn outline(lines: &[(u8, &str)]) -> Vec<Paragraph> {
        lines
            .iter()
            .map(|&(heading, text)| Paragraph {
                heading,
                runs: vec![Run {
                    text: text.to_string(),
                    ..Run::default()
                }]
                .into(),
                ..Paragraph::default()
            })
            .collect()
    }

    fn texts(paragraphs: &[Paragraph]) -> Vec<&str> {
        paragraphs.iter().map(|p| p.runs[0].text.as_str()).collect()
    }

    fn sample() -> Vec<Paragraph> {
        outline(&[
            (3, "Block A"),
            (4, "Tag 1"),
            (0, "card 1"),
            (4, "Tag 2"),
            (0, "card 2"),
            (3, "Block B"),
            (4, "Tag 3"),
            (0, "card 3"),
        ])
    }

    #[test]
    fn move_section_up_lands_directly_above_the_target() {
        let mut p = sample();
        let moved = move_section(&mut p, 3, 1).unwrap(); // Tag 2 above Tag 1
        assert_eq!(
            texts(&p),
            ["Block A", "Tag 2", "card 2", "Tag 1", "card 1", "Block B", "Tag 3", "card 3"]
        );
        assert_eq!(moved.to, 1);
    }

    #[test]
    fn move_section_down_lands_directly_above_the_target() {
        let mut p = sample();
        let moved = move_section(&mut p, 1, 6).unwrap(); // Tag 1 above Tag 3
        assert_eq!(
            texts(&p),
            ["Block A", "Tag 2", "card 2", "Block B", "Tag 1", "card 1", "Tag 3", "card 3"]
        );
        assert_eq!(moved.to, 4);
    }

    #[test]
    fn move_section_carries_nested_headings_and_stops_at_a_higher_one() {
        let mut p = sample();
        assert!(move_section(&mut p, 0, 9).is_none(), "out of range");
        move_section(&mut p, 5, 0).unwrap(); // Block B above Block A
        assert_eq!(
            texts(&p),
            ["Block B", "Tag 3", "card 3", "Block A", "Tag 1", "card 1", "Tag 2", "card 2"]
        );
        let mut p = sample();
        move_section(&mut p, 3, 0).unwrap(); // Tag 2 stops at Block B
        assert_eq!(
            texts(&p),
            ["Tag 2", "card 2", "Block A", "Tag 1", "card 1", "Block B", "Tag 3", "card 3"]
        );
    }

    /// Dropping a section onto itself, onto a heading inside it, or directly
    /// above the heading that already follows it changes nothing.
    #[test]
    fn move_section_into_itself_or_its_own_place_is_a_no_op() {
        let mut p = sample();
        assert!(move_section(&mut p, 0, 0).is_none(), "itself");
        assert!(move_section(&mut p, 0, 3).is_none(), "its own Tag 2");
        assert!(move_section(&mut p, 1, 3).is_none(), "already above Tag 2");
        assert!(
            move_section(&mut p, 2, 0).is_none(),
            "card text isn't a heading"
        );
        assert_eq!(texts(&p), texts(&sample()));
    }

    /// `before == len` is the end of the document: the section moves to the
    /// bottom. A section that already ends the document stays put.
    #[test]
    fn move_section_to_the_end_of_the_document() {
        let mut p = sample();
        let moved = move_section(&mut p, 1, 8).unwrap(); // Tag 1 to the bottom
        assert_eq!(
            texts(&p),
            ["Block A", "Tag 2", "card 2", "Block B", "Tag 3", "card 3", "Tag 1", "card 1"]
        );
        assert_eq!(moved.to, 6);
        let original = sample();
        for (old, para) in original.iter().enumerate() {
            assert_eq!(p[moved.new_index(old)], *para, "paragraph {old}");
        }
        let mut p = sample();
        assert!(
            move_section(&mut p, 5, 8).is_none(),
            "Block B is already last"
        );
        assert!(move_section(&mut p, 6, 8).is_none(), "so is Tag 3");
    }

    /// Per-paragraph view state (folds, Nav collapse) is keyed by index;
    /// `new_index` says where each paragraph went.
    #[test]
    fn section_move_maps_every_old_index_to_its_new_one() {
        let original = sample();
        let mut p = original.clone();
        let moved = move_section(&mut p, 1, 6).unwrap();
        for (old, para) in original.iter().enumerate() {
            assert_eq!(p[moved.new_index(old)], *para, "paragraph {old}");
        }
        let mut p = original.clone();
        let moved = move_section(&mut p, 3, 1).unwrap();
        for (old, para) in original.iter().enumerate() {
            assert_eq!(p[moved.new_index(old)], *para, "paragraph {old}");
        }
    }

    #[test]
    fn structural_means_heading_or_all_analytic() {
        let mut tag = para(vec![run("T")]);
        tag.heading = 4;
        let mut a = run("A");
        a.style = Some(CardStyle::Analytic);
        assert!(is_structural(&tag));
        assert!(is_structural(&para(vec![a.clone()])));
        assert!(!is_structural(&para(vec![a, run("plain")])));
        assert!(!is_structural(&para(vec![run("body")])));
    }

    #[test]
    fn backspace_boundary_removes_an_empty_line_above_or_does_nothing() {
        let mut tag = para(vec![run("Tag")]);
        tag.heading = 4;
        let body = para(vec![run("body")]);
        let empty = para(vec![run("")]);
        assert_eq!(
            backspace_boundary(&[body.clone(), empty, tag.clone()], 2),
            BoundaryAction::RemoveAbove
        );
        assert_eq!(
            backspace_boundary(&[body.clone(), tag.clone()], 1),
            BoundaryAction::Nothing
        );
        assert_eq!(
            backspace_boundary(&[body.clone(), body.clone()], 1),
            BoundaryAction::Proceed
        );
        assert_eq!(backspace_boundary(&[tag], 0), BoundaryAction::Proceed);
    }

    #[test]
    fn delete_boundary_merges_only_same_style() {
        let mut tag = para(vec![run("T")]);
        tag.heading = 4;
        let mut hat = para(vec![run("H")]);
        hat.heading = 2;
        let body = para(vec![run("b")]);
        assert_eq!(
            delete_boundary(&[tag.clone(), tag.clone()], 0),
            BoundaryAction::Proceed
        );
        assert_eq!(
            delete_boundary(&[tag.clone(), body.clone()], 0),
            BoundaryAction::Nothing
        );
        assert_eq!(delete_boundary(&[tag, hat], 0), BoundaryAction::Nothing);
        assert_eq!(
            delete_boundary(&[body.clone(), body], 0),
            BoundaryAction::Proceed
        );
    }

    #[test]
    fn remap_folds_follows_an_insert_and_a_removal() {
        let folded: HashSet<usize> = [0, 3].into_iter().collect();
        assert_eq!(remap_folds(&folded, 0, true), [1, 4].into_iter().collect());
        assert_eq!(remap_folds(&folded, 1, false), [0, 2].into_iter().collect());
        assert!(
            remap_folds(&folded, 3, false).contains(&0)
                && !remap_folds(&folded, 3, false).contains(&3)
        );
    }

    #[test]
    fn card_numbers_restart_at_every_pocket_hat_or_block() {
        // B, T, T, H, T, B, T
        let p = vec![
            hp("B", 3),
            hp("t", 4),
            hp("t", 4),
            hp("H", 2),
            hp("t", 4),
            hp("B", 3),
            hp("t", 4),
        ];
        assert_eq!(
            card_numbers(&p),
            [None, Some(1), Some(2), None, Some(1), None, Some(1)]
        );
    }

    #[test]
    fn card_numbers_are_recomputed_from_the_paragraphs_every_time() {
        let mut p = vec![hp("t", 4), hp("t", 4)];
        assert_eq!(card_numbers(&p), [Some(1), Some(2)]);
        p.remove(0);
        assert_eq!(card_numbers(&p), [Some(1)]);
    }

    fn hp(text: &str, heading: u8) -> Paragraph {
        let mut p = para(vec![run(text)]);
        p.heading = heading;
        p
    }

    #[test]
    fn next_heading_skips_the_current_line_and_respects_level() {
        // B(3), T(4), body, T(4), B(3)
        let p = vec![
            hp("B", 3),
            hp("T", 4),
            hp("body", 0),
            hp("T", 4),
            hp("B", 3),
        ];
        assert_eq!(next_heading(&p, 1, Some(4), true), Some(3));
        assert_eq!(next_heading(&p, 1, Some(3), true), Some(4));
        assert_eq!(next_heading(&p, 3, None, false), Some(1));
        assert_eq!(next_heading(&p, 4, Some(4), true), None);
        assert_eq!(next_heading(&p, 0, Some(4), false), None);
        assert_eq!(next_heading(&[], 0, None, true), None);
    }

    #[test]
    fn number_tags_restarts_after_each_block() {
        let mut p = vec![
            hp("B", 3),
            hp("a", 4),
            hp("b", 4),
            hp("B", 3),
            hp("c", 4),
            hp("", 4),
        ];
        number_tags(&mut p);
        assert_eq!(texts(&p), ["B", "1. a", "2. b", "B", "1. c", ""]);
    }

    #[test]
    fn number_tags_is_idempotent() {
        let mut p = vec![hp("a", 4), hp("b", 4)];
        number_tags(&mut p);
        let once: Vec<String> = texts(&p).iter().map(|s| s.to_string()).collect();
        number_tags(&mut p);
        assert_eq!(texts(&p), once);
    }

    #[test]
    fn number_tags_keeps_run_formatting() {
        let mut bold = run("a");
        bold.bold = true;
        let mut t = para(vec![bold]);
        t.heading = 4;
        let mut p = vec![t];
        number_tags(&mut p);
        assert!(p[0].runs[0].bold);
    }

    #[test]
    fn denumber_strips_common_prefixes_only() {
        let cases = [
            ("1. a", "a"),
            ("(2) b", "b"),
            ("3: c", "c"),
            ("4- d", "d"),
            ("2008-2009 recession", "2008-2009 recession"),
            ("2020: warming", "2020: warming"),
            ("3-4 degrees", "3-4 degrees"),
            ("12) Tag", "Tag"),
            ("2024 data", "2024 data"),
            ("12.5% rise", "12.5% rise"),
            ("3.5 million jobs", "3.5 million jobs"),
            ("plain", "plain"),
        ];
        for (input, want) in cases {
            let mut p = vec![hp(input, 4)];
            denumber_tags(&mut p);
            assert_eq!(texts(&p)[0], want, "input {input:?}");
        }
    }

    #[test]
    fn denumber_strips_a_number_split_across_runs() {
        let mut t = para(vec![run("1"), run("2. "), run("Tag")]);
        t.heading = 4;
        let mut p = vec![t];
        denumber_tags(&mut p);
        assert_eq!(plain(&p[0]), "Tag");
    }

    #[test]
    fn denumber_ignores_non_tags() {
        let mut p = vec![hp("1. body", 0), hp("1. block", 3)];
        denumber_tags(&mut p);
        assert_eq!(texts(&p), ["1. body", "1. block"]);
    }

    #[test]
    fn natural_cmp_orders_numbers_and_ignores_case() {
        use std::cmp::Ordering::*;
        assert_eq!(natural_cmp("Card 2", "Card 10"), Less);
        assert_eq!(natural_cmp("apple", "Apple"), Equal);
        assert_eq!(natural_cmp("b", "a"), Greater);
    }

    #[test]
    fn alphabetize_keeps_children_and_slots() {
        let mut p = vec![hp("Z", 3), hp("z1", 4), hp("A", 3), hp("a1", 4)];
        assert!(alphabetize_sections(&mut p, 0, 3));
        assert_eq!(texts(&p), ["A", "a1", "Z", "z1"]);
    }

    #[test]
    fn alphabetize_sorts_only_the_first_headings_level() {
        // Selection starts on a block, so the tags inside each block stay put.
        let mut p = vec![hp("Z", 3), hp("b", 4), hp("a", 4), hp("A", 3), hp("c", 4)];
        assert!(alphabetize_sections(&mut p, 0, 4));
        assert_eq!(texts(&p), ["A", "c", "Z", "b", "a"]);
    }

    #[test]
    fn alphabetize_single_section_or_sorted_order_is_a_noop() {
        let mut one = vec![hp("A", 3), hp("a1", 4)];
        assert!(!alphabetize_sections(&mut one, 0, 1));
        let mut sorted = vec![hp("A", 3), hp("B", 3)];
        assert!(!alphabetize_sections(&mut sorted, 0, 1));
    }

    #[test]
    fn copy_section_duplicates_and_leaves_source() {
        let mut p = vec![hp("a", 4), hp("body", 0), hp("b", 4)];
        let r = copy_section(&mut p, 0, 2).unwrap();
        assert_eq!(texts(&p), ["a", "body", "a", "body", "b"]);
        assert_eq!(r, 2..4);
    }

    #[test]
    fn copy_section_onto_itself_duplicates_in_place() {
        let mut p = vec![hp("a", 4), hp("body", 0)];
        assert_eq!(copy_section(&mut p, 0, 0), Some(0..2));
        assert_eq!(texts(&p), ["a", "body", "a", "body"]);
    }

    #[test]
    fn copy_section_to_the_end_and_bad_targets() {
        let mut p = vec![hp("a", 4), hp("body", 0)];
        assert_eq!(copy_section(&mut p, 0, 2), Some(2..4));
        assert_eq!(copy_section(&mut p, 1, 0), None); // not a heading
        assert_eq!(copy_section(&mut p, 0, 99), None);
        let mut inner = vec![hp("B", 3), hp("t", 4), hp("x", 0)];
        assert_eq!(copy_section(&mut inner, 0, 1), None); // inside itself
    }

    #[test]
    fn vert_align_op_applies_toggles_and_keeps_runs_apart() {
        let mut p = vec![para(vec![run("abcd")])];
        apply_formatting(&mut p, 1, 3, FormatOp::VertAlign(VertAlign::Super));
        let r: Vec<_> = p[0]
            .runs
            .iter()
            .map(|r| (r.text.as_str(), r.vert_align))
            .collect();
        assert_eq!(
            r,
            [
                ("a", VertAlign::Baseline),
                ("bc", VertAlign::Super),
                ("d", VertAlign::Baseline)
            ]
        );
        let op = FormatOp::VertAlign(VertAlign::Super);
        assert!(is_uniformly_active(&p, 1, 3, &op));
        assert_eq!(toggled_off(&op), FormatOp::VertAlign(VertAlign::Baseline));
        apply_formatting(&mut p, 1, 3, toggled_off(&op));
        assert_eq!(p[0].runs.len(), 1); // runs fuse again once the formats match
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // a one-range Vec is the expected result
    fn merged_ranges_fold_a_block_and_its_own_tag_into_one() {
        let p = vec![hp("B", 3), hp("t", 4), hp("body", 0), hp("B2", 3)];
        assert_eq!(merged_section_ranges(&p, &[1, 0]), [0..3]);
        assert_eq!(merged_section_ranges(&p, &[3, 2]), [3..4]); // a body line is skipped
    }

    #[test]
    fn alphabetize_selected_sorts_only_the_chosen_slots() {
        let p0 = vec![
            hp("Z", 4),
            hp("x", 0),
            hp("keep", 4),
            hp("A", 4),
            hp("y", 0),
        ];
        let mut p = p0.clone();
        assert!(alphabetize_selected(&mut p, &[0, 3]));
        assert_eq!(texts(&p), ["A", "y", "keep", "Z", "x"]);
        let mut same_order = p0;
        assert!(!alphabetize_selected(&mut same_order, &[0]));
    }

    fn raw(text: &str, xml: &str) -> Paragraph {
        let mut p = para(vec![run(text)]);
        p.unsupported_xml = Some(xml.to_string());
        p
    }

    #[test]
    fn remove_hyperlinks_clears_link_only_paragraphs_and_keeps_the_runs() {
        let mut p = vec![raw("see link", "<w:r><w:t>see </w:t></w:r><w:hyperlink r:id=\"rId9\"><w:r><w:t>link</w:t></w:r></w:hyperlink>")];
        assert_eq!(remove_hyperlinks(&mut p), 1);
        assert!(p[0].unsupported_xml.is_none());
        assert_eq!(p[0].runs[0].text, "see link");
    }

    #[test]
    fn remove_hyperlinks_leaves_paragraphs_with_other_raw_content_alone() {
        let mut p = vec![
            raw(
                "pic",
                "<w:hyperlink r:id=\"x\"/><w:drawing><wp:inline/></w:drawing>",
            ),
            raw("field", "<w:fldSimple w:instr=\"HYPERLINK\"/>"),
            para(vec![run("plain")]),
        ];
        assert_eq!(remove_hyperlinks(&mut p), 0);
        assert!(p[0].unsupported_xml.is_some() && p[1].unsupported_xml.is_some());
    }

    #[test]
    fn describe_run_lists_style_marks_and_size() {
        let cite = Run {
            style: Some(CardStyle::Cite),
            bold: true,
            size: 26,
            ..Run::default()
        };
        assert_eq!(describe_run(&cite, 22), "Cite · bold · 13pt");
        let hl = Run {
            underline: true,
            highlight: true,
            highlight_color: "yellow".into(),
            size: 16,
            ..Run::default()
        };
        assert_eq!(describe_run(&hl, 22), "underline · highlight yellow · 8pt");
        assert_eq!(describe_run(&Run::default(), 22), "11pt");
        let emph = Run {
            emphasis: true,
            bold: true,
            underline: true,
            size: 22,
            ..Run::default()
        };
        assert_eq!(
            describe_run(&emph, 22),
            "emphasis · bold · underline · 11pt"
        );
    }
}
