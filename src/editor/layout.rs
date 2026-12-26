//! Pure editor row metrics. Kept independent of GPUI so layout invariants are testable.

use std::rc::Rc;

use crate::document_ops::paragraph_run_char_spans;
use crate::docx_parser::{Drawing, ListKind, Paragraph, Run, OBJECT_CHAR};
use crate::editor::style::{
    always_read, char_drawing, char_note, effective_char_advance_ratio, effective_char_size_px,
    line_font_px, note_mark_width_px, run_is_hidden,
};

const LINE_HEIGHT_RATIO: f32 = 20.0 / 14.0;
pub(crate) const ROW_SUBDIVISIONS: usize = 6;

pub(crate) fn line_height_px(normal_size_px: f32, spacing: f32) -> f32 {
    normal_size_px * LINE_HEIGHT_RATIO * spacing
}

pub(crate) fn text_line_box_px(font_px: f32) -> f32 {
    (font_px * LINE_HEIGHT_RATIO).floor().max(1.0)
}

pub(crate) fn row_slot_px(normal_size_px: f32, spacing: f32, zoom: f32) -> f32 {
    line_height_px(normal_size_px, spacing) * zoom / ROW_SUBDIVISIONS as f32
}

pub(crate) fn wrap_line_into_rows(
    chars: &[char],
    wrap_width_px: f32,
    width_of: &mut impl FnMut(usize, char) -> f32,
) -> Vec<(usize, usize)> {
    // Word-wraps a line by measured width; always returns at least one row.
    if chars.is_empty() {
        return vec![(0, 0)];
    }
    let mut rows = Vec::new();
    let mut row_start = 0;
    while row_start < chars.len() {
        let mut width = 0.0f32;
        let mut i = row_start;
        let mut last_space: Option<usize> = None;
        while i < chars.len() {
            let char_width = width_of(i, chars[i]);
            // `i > row_start`: at least one char per row, or a narrow viewport loops forever.
            if width + char_width > wrap_width_px && i > row_start {
                break;
            }
            width += char_width;
            if chars[i] == ' ' && i > row_start {
                last_space = Some(i);
            }
            i += 1;
        }
        if i >= chars.len() {
            rows.push((row_start, chars.len()));
            break;
        }
        let row_end = last_space.unwrap_or(i);
        rows.push((row_start, row_end));
        // Skip the space itself when we broke on one, so it doesn't reappear
        // as a leading character on the next row.
        row_start = if last_space.is_some() {
            row_end + 1
        } else {
            row_end
        };
    }
    rows
}

pub(crate) fn build_visual_rows<L: AsRef<str>>(
    lines: &[L],
    wrap_width_px: f32,
    width_at: &mut impl FnMut(usize, usize, char) -> f32,
) -> Vec<(usize, usize, usize)> {
    // Rows shared by painting and hit-testing so they can't disagree.
    let mut rows = Vec::new();
    for li in 0..lines.len() {
        wrap_line_rows(lines, li, wrap_width_px, width_at, &mut rows);
    }
    rows
}

/// Wraps logical line `li` and appends its rows to `rows`.
fn wrap_line_rows<L: AsRef<str>>(
    lines: &[L],
    li: usize,
    wrap_width_px: f32,
    width_at: &mut impl FnMut(usize, usize, char) -> f32,
    rows: &mut Vec<(usize, usize, usize)>,
) {
    let chars: Vec<char> = lines[li].as_ref().chars().collect();
    let mut width_of = |idx: usize, ch: char| width_at(li, idx, ch);
    for (start, end) in wrap_line_into_rows(&chars, wrap_width_px, &mut width_of) {
        rows.push((li, start, end));
    }
}

/// Wrap inputs; rows are reused only if all match.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WrapKey {
    pub(crate) wrap_width_px: f32,
    pub(crate) zoom: f32,
    pub(crate) normal_size_px: f32,
    /// Body font affects unstyled run widths.
    pub(crate) body_font: String,
}

/// How many paragraphs at the start, and then at the end, are the same as before.
fn unchanged_ends(new: &[Paragraph], old: &[Paragraph]) -> (usize, usize) {
    let head = new.iter().zip(old).take_while(|(n, o)| n == o).count();
    // The tail must not overlap the head.
    let tail = new[head..].iter().rev().zip(old[head..].iter().rev());
    (head, tail.take_while(|(n, o)| n == o).count())
}

/// What laying out a paragraph's rows needs to know about its runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ParaFacts {
    /// Slots each of its rows takes, pictures aside.
    slots: usize,
    picture: bool,
    pub(crate) note: bool,
}

/// `prev`: the paragraphs and facts as they were, if worked out at the same sizes.
pub(crate) fn para_facts(
    paragraphs: &[Paragraph],
    zoom: f32,
    normal_size_px: f32,
    line_spacing: f32,
    prev: Option<(&[Paragraph], &[ParaFacts])>,
) -> Vec<ParaFacts> {
    let fresh = |para: &Paragraph| ParaFacts {
        slots: slot_count_for_paragraph(Some(para), zoom, normal_size_px, line_spacing),
        picture: para.runs.iter().any(|r| r.drawing.is_some()),
        note: para.runs.iter().any(|r| r.footnote.is_some()),
    };
    let (old, old_facts) = prev.unwrap_or_default();
    let (head, tail) = unchanged_ends(paragraphs, old);
    let mut facts = old_facts[..head].to_vec();
    facts.extend(paragraphs[head..paragraphs.len() - tail].iter().map(fresh));
    facts.extend_from_slice(&old_facts[old.len() - tail..]);
    facts
}

/// `build_visual_rows`, re-wrapping only paragraphs changed since `prev`.
pub(crate) fn build_visual_rows_reusing<L: AsRef<str>>(
    lines: &[L],
    paragraphs: &[Paragraph],
    prev: Option<(&[Paragraph], &[(usize, usize, usize)])>,
    wrap_width_px: f32,
    width_at: &mut impl FnMut(usize, usize, char) -> f32,
) -> Vec<(usize, usize, usize)> {
    // Keep rows of the unchanged head and tail paragraphs.
    let Some((old_paras, old_rows)) = prev.filter(|_| lines.len() == paragraphs.len()) else {
        return build_visual_rows(lines, wrap_width_px, width_at);
    };
    let (new_len, old_len) = (paragraphs.len(), old_paras.len());
    let (head, tail) = unchanged_ends(paragraphs, old_paras);
    let old_tail_start = old_len - tail;
    let new_tail_start = new_len - tail;

    let mut rows = Vec::with_capacity(old_rows.len());
    let head_rows = old_rows.partition_point(|&(li, _, _)| li < head);
    rows.extend_from_slice(&old_rows[..head_rows]);
    for li in head..new_tail_start {
        wrap_line_rows(lines, li, wrap_width_px, width_at, &mut rows);
    }
    let tail_rows = old_rows.partition_point(|&(li, _, _)| li < old_tail_start);
    rows.extend(
        old_rows[tail_rows..]
            .iter()
            .map(|&(li, start, end)| (li - old_tail_start + new_tail_start, start, end)),
    );
    rows
}

pub(crate) fn visual_row_for_line_col(
    rows: &[(usize, usize, usize)],
    logical_line: usize,
    char_col: usize,
) -> usize {
    // Row holding the cursor. At a hard break, the row-end column belongs to the next row; at a
    // soft break (consumed space) it stays on this one.
    // Rows are in line order.
    let mut last_row_of_line = 0;
    let first = rows.partition_point(|row| row.0 < logical_line);
    for (idx, &(li, start, end)) in rows.iter().enumerate().skip(first) {
        if li != logical_line {
            break;
        }
        last_row_of_line = idx;
        if char_col >= start && char_col < end {
            return idx;
        }
        if char_col == end {
            let next_is_contiguous = rows
                .get(idx + 1)
                .map(|&(next_li, next_start, _)| next_li == li && next_start == end)
                .unwrap_or(false);
            if !next_is_contiguous {
                return idx;
            }
            // else: a hard break — fall through so the next iteration's
            // `char_col >= start && char_col < end` check picks it up.
        }
    }
    last_row_of_line
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_slot_is_one_subdivision_of_a_line() {
        assert_eq!(
            row_slot_px(14.0, 1.0, 1.0) * ROW_SUBDIVISIONS as f32,
            line_height_px(14.0, 1.0)
        );
        assert!(text_line_box_px(14.0) <= line_height_px(14.0, 1.0));
    }
}

/// Cache of the wrapped row table, keyed by `Tab.content_version`; `Rc` so hits and render closures
/// are cheap.
pub(crate) struct RowCache {
    pub(crate) tab_id: usize,
    pub(crate) content_version: u64,
    /// `to_bits()`: `f32` isn't `Eq`.
    pub(crate) viewport_width_bits: u32,
    pub(crate) zoom_bits: u32,
    /// Changes `display_to_wrap`.
    pub(crate) line_spacing_bits: u32,
    /// Both drop rows from `display_to_wrap`.
    pub(crate) invisibility: bool,
    pub(crate) fold_version: u64,
    pub(crate) text: crate::document::Text,
    /// Where each logical line starts in `text`.
    pub(crate) line_starts: Vec<usize>,
    pub(crate) rows: Rc<Vec<(usize, usize, usize)>>,
    pub(crate) paragraphs: Rc<Vec<Paragraph>>,
    pub(crate) display_to_wrap: Rc<Vec<Option<usize>>>,
    pub(crate) wrap_to_display: Rc<Vec<usize>>,
    /// What `rows` was measured under; the next wrap reuses unchanged
    /// paragraphs' rows only if its own key matches.
    pub(crate) wrap_key: WrapKey,
    /// Every visible picture's position (`picture_placements`), for the
    /// picture layer to draw.
    pub(crate) pictures: Rc<Vec<PicturePlacement>>,
    pub(crate) facts: Vec<ParaFacts>,
    /// Footnote ids in order of appearance: a note's number is its index + 1.
    pub(crate) note_ids: Rc<Vec<String>>,
}

impl RowCache {
    /// One logical line's text, without its newline.
    pub(crate) fn line(&self, li: usize) -> &str {
        let end = self.line_starts.get(li + 1).map(|next| next - 1);
        &self.text[self.line_starts[li]..end.unwrap_or(self.text.len())]
    }
}

/// `ignore_width` is set only while dragging the split divider: rewrapping every mouse move locks
/// up large files.
pub(crate) fn row_cache_is_valid_for(
    cache: &RowCache,
    tab_id: usize,
    content_version: u64,
    viewport_width: f32,
    zoom: f32,
    line_spacing: f32,
    ignore_width: bool,
    invisibility: bool,
    fold_version: u64,
) -> bool {
    cache.tab_id == tab_id
        && cache.content_version == content_version
        && (ignore_width || cache.viewport_width_bits == viewport_width.to_bits())
        && cache.zoom_bits == zoom.to_bits()
        && cache.line_spacing_bits == line_spacing.to_bits()
        && cache.invisibility == invisibility
        && cache.fold_version == fold_version
}

// Pure text/list presentation helpers extracted from the GPUI view.

/// Control chars become spaces for display only (1:1, so offsets hold). A raw `\r` makes GPUI drop
/// the whole fragment.
pub(crate) fn display_line(line: &str) -> std::borrow::Cow<'_, str> {
    if line.contains(char::is_control) {
        std::borrow::Cow::Owned(line.replace(char::is_control, " "))
    } else {
        std::borrow::Cow::Borrowed(line)
    }
}

/// 1 -> "a", 27 -> "aa".
pub(crate) fn to_letter(n: u32) -> String {
    let mut n = n;
    let mut out = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push((b'a' + rem as u8) as char);
        n = (n - 1) / 26;
    }
    out.iter().rev().collect()
}

/// 1-indexed lowercase Roman numeral.
pub(crate) fn to_roman(n: u32) -> String {
    const TABLE: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut n = n;
    let mut out = String::new();
    for (value, symbol) in TABLE {
        while n >= value {
            out.push_str(symbol);
            n -= value;
        }
    }
    out
}

/// Gutter text. Uses substitute glyphs: the bundled font lacks Word's Wingdings/Symbol codepoints.
pub(crate) fn list_marker_text(kind: ListKind, ordinal: u32) -> String {
    match kind {
        ListKind::BulletSolid => "\u{2022}".to_string(),
        ListKind::BulletHollow => "o".to_string(),
        ListKind::BulletSolidBox => "\u{25aa}".to_string(),
        ListKind::BulletDiamond => "\u{25c6}".to_string(),
        ListKind::BulletArrow => "\u{2192}".to_string(),
        ListKind::BulletCheckmark => "\u{2713}".to_string(),
        ListKind::NumberDecimalDot => format!("{ordinal}."),
        ListKind::NumberDecimalParen => format!("{ordinal})"),
        ListKind::NumberUpperRoman => format!("{}.", to_roman(ordinal).to_uppercase()),
        ListKind::NumberUpperLetter => format!("{}.", to_letter(ordinal).to_uppercase()),
        ListKind::NumberLowerLetterParen => format!("{})", to_letter(ordinal)),
        ListKind::NumberLowerLetterDot => format!("{}.", to_letter(ordinal)),
        ListKind::NumberLowerRoman => format!("{}.", to_roman(ordinal)),
    }
}

/// Ordinal within a contiguous same-`ListKind` run; must match `assign_list_num_ids`.
pub(crate) fn list_item_ordinal(paragraphs: &[Paragraph], index: usize) -> u32 {
    let Some(item) = paragraphs[index].list else {
        return 1;
    };
    let mut ordinal = 1u32;
    let mut i = index;
    while i > 0 {
        let Some(previous) = paragraphs[i - 1].list else {
            break;
        };
        if previous.kind != item.kind {
            break;
        }
        if previous.level == item.level {
            ordinal += 1;
        }
        i -= 1;
    }
    ordinal
}

/// An empty document is one empty line.
pub(crate) fn document_lines(content: &str) -> Vec<&str> {
    content.split('\n').collect()
}

pub(crate) fn line_for_y(y: f32, line_height: f32, num_rows: usize) -> usize {
    // Clamped to the last row.
    if line_height <= 0.0 || num_rows == 0 {
        return 0;
    }
    if y <= 0.0 {
        return 0;
    }
    ((y / line_height) as usize).min(num_rows - 1)
}

// GPUI-free row visibility and sizing policy.
/// Rows are uniform height, so each body line is split into `ROW_SUBDIVISIONS` slots to size tall
/// lines finely. Higher = smoother but more display rows; must be >= 1.
pub(crate) const CARD_BOX_EXTRA_PX: f32 = 20.0;

/// Gap so emphasis box-shadows on adjacent lines don't touch; not zoom-scaled.
pub(crate) const EMPHASIS_BOX_EXTRA_PX: f32 = 2.0;
/// Runs that paint a box can't use `render_line`'s fast path, which would stretch it to the full
/// row.
pub(crate) fn paints_run_box(run: Option<&Run>) -> bool {
    run.is_some_and(|r| r.box_format || r.highlight || r.emphasis_boxed)
}

pub(crate) fn slot_count_for_paragraph(
    para: Option<&Paragraph>,
    zoom: f32,
    normal_size_px: f32,
    line_spacing: f32,
) -> usize {
    // Both early returns mean "exactly one ordinary line", which is
    // `ROW_SUBDIVISIONS` slots now rather than a single one.
    let Some(para) = para else {
        return ROW_SUBDIVISIONS;
    };
    if para.heading == 4 {
        return ROW_SUBDIVISIONS;
    }
    let font_px = line_font_px(Some(para), zoom, normal_size_px);
    let has_box = para.runs.iter().any(|r| r.box_format);
    let has_emphasis_box = para.runs.iter().any(|r| r.emphasis_boxed);
    let slot_px = row_slot_px(normal_size_px, line_spacing, zoom);
    if slot_px <= 0.0 {
        return ROW_SUBDIVISIONS;
    }
    let needed_px = font_px * LINE_HEIGHT_RATIO
        + if has_box { CARD_BOX_EXTRA_PX } else { 0.0 }
        + if has_emphasis_box {
            EMPHASIS_BOX_EXTRA_PX
        } else {
            0.0
        };
    // Epsilon so float error doesn't ceil an exact fit up a slot.
    (((needed_px / slot_px) - 1e-3).ceil() as usize).max(ROW_SUBDIVISIONS)
}

/// Display rows with blank slots before oversized paragraphs (content is bottom-aligned, so
/// overflow goes up). `display_to_wrap` is `None` for spacers; hidden (folded or invisible) rows
/// get no slot.
pub(crate) fn hidden_wrap_rows(
    rows: &[(usize, usize, usize)],
    paragraphs: &[Paragraph],
    invisibility: bool,
    cite_size_half_points: u16,
    folded_paras: &[bool],
) -> Vec<bool> {
    if !invisibility && folded_paras.iter().all(|f| !f) {
        return vec![false; rows.len()];
    }
    rows.iter()
        .map(|&(li, row_start, row_end)| {
            let Some(para) = paragraphs.get(li) else {
                return true;
            };
            if folded_paras.get(li).copied().unwrap_or(false) {
                return true;
            }
            if !invisibility {
                return false;
            }
            if para.heading != 0 {
                return false; // a card-style line stays whole
            }
            !paragraph_run_char_spans(para)
                .into_iter()
                .any(|(s, e, run_idx)| {
                    // Only runs actually on this row decide it.
                    if s.max(row_start) >= e.min(row_end) {
                        return false;
                    }
                    let run = para.runs.get(run_idx);
                    !run_is_hidden(
                        true,
                        para.heading,
                        run.is_some_and(always_read),
                        run.is_some_and(|r| r.bold),
                        run.map(|r| r.size).unwrap_or(0),
                        cite_size_half_points,
                    )
                })
        })
        .collect()
}

/// EMUs per pixel at 96 DPI — how Word sizes a picture on screen at 100%.
const EMU_PER_PX: f32 = 9525.0;

/// A picture's on-screen size at `zoom`: its own size from the document,
/// scaled down (keeping its proportions) to fit `max_width_px`.
pub(crate) fn drawing_size_px(drawing: &Drawing, zoom: f32, max_width_px: f32) -> (f32, f32) {
    let width = drawing.cx as f32 / EMU_PER_PX * zoom;
    let height = drawing.cy as f32 / EMU_PER_PX * zoom;
    if width > max_width_px && width > 0.0 {
        (max_width_px, height * max_width_px / width)
    } else {
        (width, height)
    }
}

/// The key a picture's decoded image is cached under: its relationship id,
/// or for one inserted this session (no id until saved) its bytes' address.
// ponytail: an address can be reused after the picture is dropped; key by a content hash if a stale image ever shows
pub(crate) fn picture_key(drawing: &Drawing) -> Option<String> {
    match (&drawing.embed, &drawing.new_media) {
        (Some(id), _) => Some(id.clone()),
        (None, Some(m)) => Some(format!("new:{:p}", std::sync::Arc::as_ptr(m))),
        (None, None) => None,
    }
}

/// The tallest picture on row `[row_start, row_end)` of `para`, if any.
fn row_picture_height_px(
    para: Option<&Paragraph>,
    row_start: usize,
    row_end: usize,
    zoom: f32,
    max_width_px: f32,
) -> Option<f32> {
    let para = para?;
    let mut char_idx = 0;
    let mut tallest: Option<f32> = None;
    for run in &para.runs {
        for ch in run.text.chars() {
            if ch == OBJECT_CHAR && (row_start..row_end).contains(&char_idx) {
                if let Some(drawing) = &run.drawing {
                    let height = drawing_size_px(drawing, zoom, max_width_px).1;
                    tallest = Some(tallest.map_or(height, |t| t.max(height)));
                }
            }
            char_idx += 1;
        }
    }
    tallest
}

/// Where a picture sits, computed once per layout rebuild.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PicturePlacement {
    pub(crate) content_slot: usize,
    pub(crate) wrap_row: usize,
    pub(crate) col_in_row: usize,
    pub(crate) drawing: Drawing,
}

/// Every picture on a row that isn't hidden (`hidden` from `hidden_wrap_rows`),
/// in document order.
pub(crate) fn picture_placements(
    rows: &[(usize, usize, usize)],
    paragraphs: &[Paragraph],
    wrap_to_display: &[usize],
    hidden: &[bool],
    facts: &[ParaFacts],
) -> Vec<PicturePlacement> {
    if !facts.iter().any(|f| f.picture) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (wrap_row, &(li, row_start, row_end)) in rows.iter().enumerate() {
        if hidden.get(wrap_row).copied().unwrap_or(false) {
            continue;
        }
        let Some(para) = paragraphs.get(li).filter(|_| facts[li].picture) else {
            continue;
        };
        let mut char_idx = 0;
        for run in &para.runs {
            for ch in run.text.chars() {
                if let (OBJECT_CHAR, Some(drawing)) = (ch, &run.drawing) {
                    if (row_start..row_end).contains(&char_idx) {
                        out.push(PicturePlacement {
                            content_slot: wrap_to_display[wrap_row],
                            wrap_row,
                            col_in_row: char_idx - row_start,
                            drawing: drawing.clone(),
                        });
                    }
                }
                char_idx += 1;
            }
        }
    }
    out
}

/// Cuts each picture's object character into its own span.
pub(crate) fn split_object_spans(
    run_spans: &[(usize, usize, usize)],
    chars: &[char],
    para: Option<&Paragraph>,
) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::with_capacity(run_spans.len());
    for &(start, end, run_idx) in run_spans {
        let is_picture_run = para
            .and_then(|p| p.runs.get(run_idx))
            .is_some_and(|r| r.drawing.is_some() || r.footnote.is_some());
        if !is_picture_run {
            out.push((start, end, run_idx));
            continue;
        }
        let mut piece_start = start;
        for i in start..end {
            if chars.get(i) == Some(&OBJECT_CHAR) {
                if piece_start < i {
                    out.push((piece_start, i, run_idx));
                }
                out.push((i, i + 1, run_idx));
                piece_start = i + 1;
            }
        }
        if piece_start < end {
            out.push((piece_start, end, run_idx));
        }
    }
    out
}

pub(crate) fn expand_rows_for_display(
    rows: &[(usize, usize, usize)],
    paragraphs: &[Paragraph],
    zoom: f32,
    hidden: &[bool],
    normal_size_px: f32,
    line_spacing: f32,
    // Pictures wider than this are shown scaled down to it
    // (`drawing_size_px`), so their reserved height shrinks with them.
    max_image_width_px: f32,
    facts: &[ParaFacts],
) -> (Vec<Option<usize>>, Vec<usize>) {
    let mut display_to_wrap = Vec::with_capacity(rows.len());
    let mut wrap_to_display = Vec::with_capacity(rows.len());
    let slot_px = row_slot_px(normal_size_px, line_spacing, zoom);
    for (wrap_idx, &(li, row_start, row_end)) in rows.iter().enumerate() {
        // Hidden rows get no slot but still map to the next visible one, for cursor scrolling.
        if hidden.get(wrap_idx).copied().unwrap_or(false) {
            wrap_to_display.push(display_to_wrap.len());
            continue;
        }
        let fact = facts.get(li);
        let mut slots = fact.map_or(ROW_SUBDIVISIONS, |f| f.slots);
        if fact.is_some_and(|f| f.picture) {
            let para = paragraphs.get(li);
            let height = row_picture_height_px(para, row_start, row_end, zoom, max_image_width_px);
            slots = slots.max(height.map_or(0, |h| (h / slot_px).ceil() as usize));
        }
        for _ in 1..slots {
            display_to_wrap.push(None);
        }
        wrap_to_display.push(display_to_wrap.len());
        display_to_wrap.push(Some(wrap_idx));
    }
    (display_to_wrap, wrap_to_display)
}

// Pure display-row and cursor-edge resolution.
/// See `TextEditor::move_cursor_to_row_edge`'s doc comment.
#[derive(Clone, Copy)]
pub(crate) enum RowEdge {
    Start,
    End,
    FirstNonBlank,
}

/// Nearest real content row for a display row (spacers have none).
pub(crate) fn nearest_wrap_row_for_display_row(
    display_to_wrap: &[Option<usize>],
    display_row: usize,
) -> usize {
    // Spacer slots belong to the following row, so scan forwards; backwards only past the last row.
    display_to_wrap
        .iter()
        .skip(display_row)
        .find_map(|w| *w)
        .or_else(|| (0..=display_row).rev().find_map(|i| display_to_wrap[i]))
        .unwrap_or(0)
}

pub(crate) fn row_edge_target_col(
    edge: RowEdge,
    line_chars: &[char],
    row_start: usize,
    row_end: usize,
) -> usize {
    match edge {
        RowEdge::Start => row_start,
        RowEdge::End => row_end,
        RowEdge::FirstNonBlank => line_chars
            .get(row_start..row_end.min(line_chars.len()))
            .unwrap_or(&[])
            .iter()
            .position(|c| !c.is_whitespace())
            .map(|i| row_start + i)
            .unwrap_or(row_end), // an all-whitespace row: land at its end, matching real vim's `^` on a blank line
    }
}

/// Pictures use their shown width; text uses size times the font's advance ratio.
fn char_advance_px(
    para: Option<&Paragraph>,
    spans: &[(usize, usize, usize)],
    char_idx: usize,
    normal_size_px: f32,
    zoom: f32,
    body_font: &str,
) -> f32 {
    if let Some(drawing) = char_drawing(para, spans, char_idx) {
        return drawing_size_px(drawing, zoom, f32::INFINITY).0;
    }
    let size = effective_char_size_px(para, spans, char_idx, normal_size_px, zoom);
    if char_note(para, spans, char_idx).is_some() {
        return note_mark_width_px(size);
    }
    size * effective_char_advance_ratio(para, spans, char_idx, body_font)
}

// Pure horizontal and text-span coordinate transforms.
/// Pixel x to char column, walking per character since a row can mix sizes.
pub(crate) fn column_for_x_in_row(
    x: f32,
    para: Option<&Paragraph>,
    spans: &[(usize, usize, usize)],
    row_start: usize,
    row_end: usize,
    normal_size_px: f32,
    zoom: f32,
    body_font: &str,
) -> usize {
    if x <= 0.0 || row_end <= row_start {
        return 0;
    }
    let mut left = 0.0f32;
    for char_idx in row_start..row_end {
        let width = char_advance_px(para, spans, char_idx, normal_size_px, zoom, body_font);
        if x < left + width {
            // Past this character's midpoint means the nearer boundary is the
            // one after it — same round-to-nearest feel as clicking in Word.
            let col = char_idx - row_start;
            return if x - left > width / 2.0 { col + 1 } else { col };
        }
        left += width;
    }
    row_end - row_start
}

/// Inverse of `column_for_x_in_row`, so up/down preserve the pixel position across font sizes.
pub(crate) fn x_for_col_in_row(
    col_in_row: usize,
    para: Option<&Paragraph>,
    spans: &[(usize, usize, usize)],
    row_start: usize,
    row_end: usize,
    normal_size_px: f32,
    zoom: f32,
    body_font: &str,
) -> f32 {
    let end = row_start + col_in_row.min(row_end - row_start);
    let mut x = 0.0f32;
    for char_idx in row_start..end {
        x += char_advance_px(para, spans, char_idx, normal_size_px, zoom, body_font);
    }
    x
}

pub(crate) fn selection_span_for_line(
    line: &str,
    line_byte_start: usize,
    sel_start: usize,
    sel_end: usize,
) -> Option<(usize, usize)> {
    // Selection clipped to one line's char columns; `None` if it only touches the newline.
    if sel_start == sel_end {
        return None;
    } // nothing selected
    let line_byte_end = line_byte_start + line.len();
    if sel_end <= line_byte_start || sel_start >= line_byte_end {
        return None;
    }

    // Clamp each selection edge into this line's byte range, then convert
    // that relative byte offset into a char column (not byte column).
    let to_col = |byte: usize| -> usize {
        let rel = byte.saturating_sub(line_byte_start).min(line.len());
        line[..rel].chars().count()
    };
    let start_col = to_col(sel_start.max(line_byte_start));
    let end_col = to_col(sel_end.min(line_byte_end));
    if start_col == end_col {
        return None;
    } // e.g. an empty line fully inside the selection
    Some((start_col, end_col))
}

/// Cursor column within a run. A boundary belongs to the later run, except at the row's end.
pub(crate) fn sub_cursor_for_run(
    cursor_col: Option<usize>,
    run_start: usize,
    run_end: usize,
    row_len: usize,
) -> Option<usize> {
    cursor_col
        .filter(|&c| c >= run_start && (c < run_end || (run_end == row_len && c == row_len)))
        .map(|c| c - run_start)
}
