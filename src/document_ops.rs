pub(crate) use crate::document::normalize::merge_adjacent_same_format_runs;
use crate::document::{Alignment, CardStyle, DocumentBuffer, Paragraph, Run, VertAlign};
use crate::docx_parser::UNSUPPORTED_INLINE_TAGS;
use std::cmp::Ordering;
use std::collections::HashSet;

/// Removes note-reference runs (their `OBJECT_CHAR` included): a note id only
/// means something inside its source package, so paragraphs leaving their tab drop them.
pub fn strip_note_refs(paragraphs: &mut [Paragraph]) {
    for p in paragraphs {
        p.runs.retain(|r| r.footnote.is_none());
        if p.runs.is_empty() {
            p.runs.push(Run::default());
        }
    }
}

/// Resolves a byte offset into `content` (the flat string vim-mode and the
/// rest of the editor operate on) into a `(paragraph_index, run_index,
/// char_offset_within_run)` triple against the live `paragraphs` model —
/// the core primitive the rich-text formatting plan's Phase 1 (keeping
/// formatting in sync across edits) and Phase 2 (`apply_formatting`) both
/// build on.
///
/// Paragraph boundaries are exactly line boundaries: `docx_parser`'s
/// `paragraphs_to_plain_text` joins paragraphs with `'\n'` and never emits
/// one *within* a paragraph, so a byte offset landing exactly on that
/// separator is unambiguous.
///
/// A `byte_offset` landing exactly at a paragraph or run boundary resolves
/// to the *end of the earlier* paragraph/run (its last run, at
/// `text.len()`) rather than the start of the next one — matching how
/// typing at that position naturally continues the preceding run/paragraph's
/// formatting rather than adopting the next one's.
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
    // byte_offset beyond the whole document — shouldn't happen for a valid
    // cursor, but clamp to the very end of the last paragraph rather than
    // panicking.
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
    let mut inserted = false;
    buffer.edit_structure(|paragraphs| inserted = sync_insert_char(paragraphs, byte_offset, ch));
    inserted
}

pub fn buffer_insert_str(buffer: &mut DocumentBuffer, byte_offset: usize, text: &str) {
    buffer.edit_structure(|paragraphs| sync_insert_str(paragraphs, byte_offset, text));
}

pub fn buffer_insert_str_with_runs(
    buffer: &mut DocumentBuffer,
    byte_offset: usize,
    text: &str,
    runs: &[Run],
) {
    buffer.edit_structure(|paragraphs| {
        sync_insert_str_with_runs(paragraphs, byte_offset, text, runs)
    });
}

pub fn buffer_delete_range(buffer: &mut DocumentBuffer, start: usize, end: usize) {
    buffer.edit_structure(|paragraphs| sync_delete_range(paragraphs, start, end));
}

/// One past the last paragraph of `heading`'s section: everything up to the
/// next heading of equal *or higher* rank (Pocket 1 … Tag 4), or the end of
/// the document — the same "children run to the next equal-or-shallower
/// heading" rule the Nav tree nests by. `None` when `heading` isn't a
/// Pocket/Hat/Block/Tag line.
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
    /// Where the paragraph at `old` before the move is now — for remapping
    /// view state keyed by paragraph index (folds, Nav collapse), which would
    /// otherwise point at whatever paragraph slid into the old slot.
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

/// Whether `move_section(paragraphs, heading, before)` would change anything
/// — checked before an edit is recorded, so a pointless drop leaves no empty
/// undo step.
pub fn can_move_section(paragraphs: &[Paragraph], heading: usize, before: usize) -> bool {
    section_end(paragraphs, heading)
        .is_some_and(|end| before <= paragraphs.len() && !(heading..=end).contains(&before))
}

/// Nav drag: moves `heading`'s whole section (`section_end`) to sit directly
/// above paragraph `before` — or, with `before == paragraphs.len()`, at the
/// end of the document. Moves whole paragraphs, so formatting, lists,
/// pictures and preserved raw XML all travel untouched.
///
/// `None`, changing nothing, when `heading` isn't a heading, `before` is out
/// of range, or `before` is inside the section or the paragraph right after
/// it — dropping a section into itself, or where it already is (including
/// "to the end" for a section that already ends the document).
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

/// Nav Ctrl-drag: copies `heading`'s section (`section_end`) so it sits
/// directly above paragraph `before`. Returns the copy's range. `None` when
/// `heading` isn't a heading, `before` is out of range, or `before` is strictly
/// inside the section. `before == heading` copies above the original.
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

/// Keeps `paragraphs` in sync with inserting `ch` at `byte_offset` into the
/// equivalent `content` string (rich-text formatting plan, Phase 1) — the
/// choke-point primitive `insert_char` and (via `sync_insert_str` below)
/// `insert_str`/`replace_vim_range` all build on.
///
/// A plain character inherits whatever run it lands inside — typing inside
/// a bold run produces more bold text, matching real rich-text editors.
/// `'\n'` is structural: it splits the paragraph at this position into two.
pub fn sync_insert_char(paragraphs: &mut Vec<Paragraph>, byte_offset: usize, ch: char) -> bool {
    let (para_idx, run_idx, char_offset) = resolve_position(paragraphs, byte_offset);
    if ch == '\n' {
        return split_paragraph_at(paragraphs, para_idx, run_idx, char_offset);
    } else {
        paragraphs[para_idx].runs[run_idx]
            .text
            .insert(char_offset, ch);
        paragraphs[para_idx].unsupported_xml = None;
    }
    true
}

/// Keeps `paragraphs` in sync with inserting `text` at `byte_offset`: each
/// line of `text` joins the run it lands inside (inheriting its formatting,
/// exactly as typing it would), and each `'\n'` splits the paragraph via the
/// same `split_paragraph_at` pressing Enter uses.
pub fn sync_insert_str(paragraphs: &mut Vec<Paragraph>, byte_offset: usize, text: &str) {
    sync_insert_str_impl(paragraphs, byte_offset, text, None);
}

/// Rich-paste sibling of `sync_insert_str`: instead of every inserted
/// character inheriting whatever run it lands inside, each `runs[i]` keeps
/// its own formatting as a run of its own. `runs`' concatenated text must
/// equal `text` (the contract `rich_clipboard::decode` already guarantees);
/// an empty `runs` falls back to `sync_insert_str`'s plain, inheriting
/// behavior rather than silently dropping `text`.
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
    /*
     * Resolves the insertion point once and then *carries* it forward as
     * text goes in, a line at a time. This used to insert one character at a
     * time and re-resolve every character's position with
     * `resolve_position`, which scans from the top of the document — so a
     * paste cost (pasted chars × document size): seconds for one card near
     * the end of a long file, minutes for a big one.
     *
     * The carried position is exactly what that per-character re-resolve
     * produced: text inserted into run `r` at `off` leaves the caret at
     * `(p, r, off + len)`, and a split leaves it at the start of the new
     * paragraph, `(p + 1, 0, 0)`. The one exception is a split that doesn't
     * happen (`split_paragraph_at` returning false — Enter on an empty list
     * item outdents instead); the position is re-resolved there, as before.
     *
     * Each `'\n'` still goes through `split_paragraph_at`, the primitive
     * Enter uses, so the "no run's text contains '\n'" invariant the rest of
     * this module relies on holds. With `runs`, each incoming run keeps its
     * own formatting as a run of its own; this branch fires on the app's own
     * clipboard data too, because `runs_in_range` emits a dedicated `"\n"`
     * run for every paragraph boundary a copied selection crosses.
     */
    let mut offset = byte_offset;
    let mut pos = resolve_position(paragraphs, offset);
    let plain = [Run {
        text: text.to_string(),
        ..Run::default()
    }];
    for run in runs.unwrap_or(&plain) {
        for (i, piece) in run.text.split('\n').enumerate() {
            if i > 0 {
                let (para_idx, run_idx, char_offset) = pos;
                offset += 1;
                pos = if split_paragraph_at(paragraphs, para_idx, run_idx, char_offset) {
                    (para_idx + 1, 0, 0)
                } else {
                    resolve_position(paragraphs, offset)
                };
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
            offset += piece.len();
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

/// Inserts `piece` (no `'\n'`) as its own run carrying `style`'s formatting —
/// not the formatting of the run it lands inside — at `pos`, splitting that
/// run first when `pos` falls in the middle of it. Returns the position just
/// after the inserted text.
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

fn split_paragraph_at(
    paragraphs: &mut Vec<Paragraph>,
    para_idx: usize,
    run_idx: usize,
    char_offset: usize,
) -> bool {
    /*
     * Splits paragraph `para_idx` into two at (run_idx, char_offset): the
     * run being split becomes a "head" run ending the first paragraph, and
     * a "tail" run starting the second, followed by whatever runs came
     * after it. Card styling follows text moved to the new paragraph when
     * Enter splits the middle of a styled line. Enter at the true end still
     * starts a plain body paragraph, matching normal editor behavior.
     */
    let para = &mut paragraphs[para_idx];
    let split_run = &para.runs[run_idx];
    if para.runs.iter().all(|run| run.text.is_empty()) {
        if let Some(item) = para.list.as_mut() {
            if item.level > 0 {
                item.level -= 1;
            } else {
                para.list = None;
            }
            return false;
        }
    }
    let mut head_run = split_run.clone();
    head_run.text = split_run.text[..char_offset].to_string();

    let heading = para.heading;
    let alignment = para.alignment;
    let list = para.list;
    // Word's own "press Enter inside a list item" convention: the new line
    // continues the list (same kind/level — its on-screen ordinal, if any,
    // falls out of `list_item_ordinal` recomputing from position, no extra
    // bookkeeping needed here) if and only if the line being split had any
    // character at all following its marker — an empty item's Enter starts
    // a plain line instead. The *original* (head) line's own list status is
    // untouched either way; only the newly-created line's is decided here.
    let line_had_any_text = para.runs.iter().any(|r| !r.text.is_empty());
    let new_line_list = list.filter(|_| line_had_any_text);
    // At the true end of a card-style line, the new paragraph is plain body
    // text. A mid-line split retains the paragraph marker and run formatting
    // on both resulting paragraphs.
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
                runs: para_a_runs,
                heading,
                alignment,
                unsupported_xml: None,
            },
            Paragraph {
                list: new_line_list,
                runs: para_b_runs,
                heading: if reset_tail { 0 } else { heading },
                alignment: new_alignment,
                unsupported_xml: None,
            },
        ],
    );
    true
}

/// Keeps `paragraphs` in sync with deleting `[start, end)` from the
/// equivalent `content` string (rich-text formatting plan, Phase 1) — the
/// choke-point primitive `delete_selection_raw`/`replace_vim_range` build
/// on. A no-op when `start >= end`.
///
/// Runs left empty by truncation are dropped (formatting shouldn't "leak"
/// via a zero-length run) — except a paragraph is never left with zero
/// runs, since every other function here assumes at least one always
/// exists.
pub fn sync_delete_range(paragraphs: &mut Vec<Paragraph>, start: usize, end: usize) {
    if start >= end {
        return;
    }
    let (start_para, start_run, start_char) = resolve_position(paragraphs, start);
    let (end_para, end_run, end_char) = resolve_position(paragraphs, end);

    if start_para == end_para {
        delete_within_runs(
            &mut paragraphs[start_para].runs,
            start_run,
            start_char,
            end_run,
            end_char,
        );
        paragraphs[start_para].unsupported_xml = None;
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
    // A card style's box/bold/size lives on its runs, but its heading/
    // center-alignment/list-ness are paragraph-level fields deletion never
    // otherwise touches. Merging across a paragraph boundary should carry
    // over the surviving (start) paragraph's own heading/alignment/list —
    // e.g. backspacing away just an empty trailing line should leave a
    // Pocket line exactly as it was, still centered, and a list item exactly
    // as it was, still a list item. But if this merge also emptied out all
    // the text, there's no run-level formatting left to justify keeping them
    // either: reset all three to plain, matching what Clear Formatting
    // already does explicitly (see `apply_formatting_to_line`'s `ClearAll`
    // arm) — otherwise `text_editor.rs`'s heading-driven bold/oversized
    // paragraph render (and the list marker gutter) keeps applying to an
    // empty line whose actual formatted text has been fully backspaced away.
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
            runs: merged_runs,
            heading,
            alignment,
            list,
            unsupported_xml: None,
        }],
    );
}

/// Once a paragraph's own within-paragraph deletion (not a cross-paragraph
/// merge — see `sync_delete_range`'s other branch) empties out all its
/// runs, `delete_within_runs` already resets the surviving run to
/// `Run::default()` — but the paragraph-level `heading`/`alignment` fields
/// it never touches would otherwise keep a card style's phantom bold/
/// oversized/centered look alive on what's now just an empty line.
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

/// Maps a paragraph's runs onto `(char_start, char_end, run_index)` spans
/// in *character*-column space (not bytes) — the coordinate system
/// `text_editor.rs`'s existing cursor/selection-overlay code
/// (`line_segments`) already uses, since a paragraph is exactly one
/// rendered line (rich-text formatting plan, Phase 1's rendering task).
/// Lets the renderer merge formatting-run boundaries into that same
/// breakpoint-and-classify algorithm instead of needing a second,
/// competing way to split a line into spans.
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

/// A formatting operation applied to a byte range (rich-text formatting
/// plan, Phase 2). Mirrors spec 7.2's `FormatOp`, extended with
/// `Italic`/`FontFamily`/`Color` per this feature's scope decision.
#[derive(Clone, Debug, PartialEq)]
pub enum FormatOp {
    VertAlign(VertAlign),
    Bold(bool),
    Italic(bool),
    Underline(bool),
    DoubleUnderline(bool),
    Strikethrough(bool),
    /// `None` removes the highlight; `Some(name)` sets it to one of spec
    /// 6.2's Word highlight-color names.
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
    /// Clears every character-formatting field (bold/italic/underline/
    /// highlight/font/color) back to the unformatted default, and size to
    /// `default_size` (half-points — spec: "Clear" resets to settings.conf's
    /// `normal_text_size`, not to "no override").
    ClearAll {
        default_size: u16,
    },
}

/// Applies `op` to every run (byte-)range `[start, end)` spans (spec 7.2),
/// splitting runs at the boundaries first so a run that only partially
/// overlaps the range doesn't get formatted in its entirety. A no-op when
/// `start >= end`.
pub fn apply_formatting(paragraphs: &mut [Paragraph], start: usize, end: usize, op: FormatOp) {
    if start >= end {
        return;
    }
    let (start_para, start_run, start_char) = resolve_position(paragraphs, start);
    let (end_para, end_run, end_char) = resolve_position(paragraphs, end);

    // Split at the END position first so START's already-resolved
    // (para_idx, run_idx) pair isn't shifted by a run being inserted
    // ahead of it.
    split_run_at_position(paragraphs, end_para, end_run, end_char);
    split_run_at_position(paragraphs, start_para, start_run, start_char);

    // After splitting, no run straddles `start` or `end` anymore — every
    // run now falls either fully inside [start, end) or fully outside it.
    // Re-walking every run's absolute byte range (the same cumulative-sum
    // approach `resolve_position` itself uses) and formatting the ones
    // inside is simpler and more robust than trying to track exactly which
    // indices the two splits above shifted.
    let mut cumulative = 0usize;
    for para in paragraphs.iter_mut() {
        let mut touched = false;
        for run in para.runs.iter_mut() {
            let run_start = cumulative;
            let run_end = cumulative + run.text.len();
            if run_start >= start && run_end <= end {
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

/// Extracts the runs (with their own text sliced to the overlap) covering
/// byte range `[start, end)` across `paragraphs`, in document order. A
/// paragraph-separating `'\n'` crossed by the range is itself emitted as its
/// own unformatted `Run` (text `"\n"`) — the plain text this is meant to
/// pair with (e.g. `AppState::copy_selection`'s `tab.document.content()[start..end]`)
/// contains that literal byte for any multi-paragraph selection, and
/// `rich_clipboard::decode` requires the returned runs' lengths to sum to
/// exactly that text's length, so omitting it silently broke every
/// multi-paragraph copy (see git history for the regression this fixes).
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

/// The `(heading, alignment)` of every paragraph byte range `[start, end)`
/// overlaps, in document order — the paragraph-level half of a copy, paired
/// with `runs_in_range`'s run-level half. Runs alone cannot express a card
/// style: Pocket/Hat/Block/Tag are run-level bold/size/box *plus* these two
/// paragraph fields (`AppState::apply_card_style`).
///
/// A range ending exactly on a paragraph boundary — any selection that
/// swallowed a trailing `'\n'`, and every vim linewise range — deliberately
/// does *not* pull in the paragraph after it: none of that paragraph was
/// copied. So the result is one entry per copied paragraph, which is one
/// *fewer* than the pasted text spans in exactly that case. See
/// `apply_pasted_paragraph_attrs`, which treats it as a prefix for this
/// reason.
pub fn paragraph_attrs_in_range(
    paragraphs: &[Paragraph],
    start: usize,
    end: usize,
) -> Vec<(u8, Alignment)> {
    let mut attrs = Vec::new();
    let mut para_start = 0usize;
    for para in paragraphs {
        let para_end = para_start + para.runs.iter().map(|r| r.text.len()).sum::<usize>();
        if (start <= para_end && end > para_start) || (start == end && start == para_start) {
            attrs.push((para.heading, para.alignment));
        }
        para_start = para_end + 1; // the '\n' between paragraphs
    }
    attrs
}

/// True when there is exactly one paragraph and it has no text.
pub fn is_blank_document(paragraphs: &[Paragraph]) -> bool {
    matches!(paragraphs, [p] if p.runs.iter().all(|r| r.text.is_empty()))
}

/// Paragraph index a paste or insert at byte `offset` should target: the
/// offset's own paragraph when it sits at that paragraph's start, otherwise
/// the one after it. Empty slice gives 0.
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

/// The paragraphs that byte range `[start, end)` covers, formatting kept.
/// A range inside one paragraph yields one default-styled paragraph, so
/// selecting words of a tag does not copy the tag's style.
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
            let (heading, alignment) = match one {
                true => (0, Alignment::default()),
                false => attrs.get(i).copied().unwrap_or_default(),
            };
            Paragraph {
                runs,
                heading,
                alignment,
                ..Default::default()
            }
        })
        .collect()
}

/// Restores paragraph-level formatting over the `spanned` paragraphs a paste
/// just wrote, starting at `first_para`.
///
/// Needed because the insertion itself goes through `split_paragraph_at`,
/// which is written for pressing Enter: it deliberately gives the new
/// paragraph `heading: 0` and default alignment, matching how Word reverts to
/// body style after Enter inside a heading. Correct for typing, wrong for
/// paste — it flattens every card style the paste crosses. Rather than teach
/// that primitive about paste (it is shared with the typing path), the copied
/// attributes are re-applied over the affected paragraphs afterwards.
///
/// `attrs` describes a *prefix* of those paragraphs, not necessarily all of
/// them (see `paragraph_attrs_in_range`). Requiring an exact match instead is
/// what silently dropped heading and alignment for the commonest copy there
/// is: any selection — a drag, Shift+Down, or a vim linewise yank — that
/// swallowed the trailing newline carries one fewer entry than the text
/// spans, so the guard never fired and every card style pasted back as body
/// text.
///
/// The paragraph left over past that prefix is the destination line's own
/// tail, carved off by that same `split_paragraph_at`; `dest_attrs` (read
/// *before* the insert) gives it back what the line had, so pasting above an
/// existing card no longer strips it. `None` when the paste appended a line
/// rather than splitting one — a fresh blank line must not inherit the
/// previous line's card style.
pub fn apply_pasted_paragraph_attrs(
    paragraphs: &mut [Paragraph],
    first_para: usize,
    spanned: usize,
    attrs: &[(u8, Alignment)],
    dest_attrs: Option<(u8, Alignment)>,
) {
    for (i, &(heading, alignment)) in attrs.iter().take(spanned).enumerate() {
        if let Some(para) = paragraphs.get_mut(first_para + i) {
            para.heading = heading;
            para.alignment = alignment;
        }
    }
    if attrs.len() < spanned {
        if let (Some((heading, alignment)), Some(para)) =
            (dest_attrs, paragraphs.get_mut(first_para + spanned - 1))
        {
            para.heading = heading;
            para.alignment = alignment;
        }
    }
}

/// Everything a `Run` carries *except* its text — the thing "same formatting"
/// compares. Built by blanking the text on a clone rather than by listing the
/// fields, so a new `Run` field is automatically part of the comparison
/// instead of being silently ignored until someone notices.
///
/// `whitespace_preserve` is blanked too: it's an XML serialisation detail
/// derived from the text itself (`xml:space="preserve"`), not formatting the
/// user ever chose, and leaving it in would split otherwise-identical runs
/// apart purely over leading/trailing spaces.
fn format_key(run: &Run) -> Run {
    Run {
        text: String::new(),
        whitespace_preserve: false,
        ..run.clone()
    }
}

/// Byte ranges, in document order, of every run whose formatting matches
/// `target`'s — the document-wide search behind "Select similar formatting".
///
/// Ranges that touch are merged, so a paragraph split into three adjacent
/// same-format runs (which happens constantly after editing) comes back as
/// one range rather than three. Paragraph-separating `'\n'` bytes are never
/// included: they belong to no run, so a match either side of one stays two
/// ranges and the newline itself is left unselected.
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
    /*
     * Splits `paragraphs[para_idx].runs[run_idx]` into two runs (same
     * formatting, just the text divided) at `byte_offset` — unless
     * `byte_offset` already sits at a natural run boundary (0 or the run's
     * full length), in which case there's nothing to split.
     */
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

/// True if every run overlapping `[start, end)` is already in the "on"
/// state `op` would set (bug fix: toolbar buttons should toggle off when
/// re-clicked on already-formatted text, matching Word's own toolbar
/// behavior, rather than always re-applying). An empty range, or an
/// untogglable op (`FontSize`/`FontFamily`/`Color`/`ClearAll`), is never
/// considered active. Runs entirely outside `[start, end)` are ignored, so
/// this reads the range's current state without mutating or splitting
/// anything (unlike `apply_formatting`).
/// Applies paragraph-level alignment to all paragraphs that overlap `[start, end)`,
/// or to the single paragraph containing the cursor when start == end.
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

/// Resets the paragraph-level `heading`/`alignment` fields (set by
/// `apply_card_style` for Pocket/Hat/Block/Tag) on every paragraph that
/// overlaps `[start, end)`, or just the paragraph at `start` when
/// `start == end`. `apply_formatting`/`apply_format_op` only ever mutate
/// run-level fields (bold/size/box/etc.), so `FormatOp::ClearAll` needs this
/// on top of that call at every call site — shared here (same span-walking
/// shape as `apply_paragraph_alignment` above) so `apply_formatting_to_line`
/// and `apply_formatting_to_selection` both call one choke point instead of
/// each re-deriving it.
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
            if overlap_start >= overlap_end {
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

/// The "turn it back off" counterpart to an "on" `FormatOp`, used once
/// `is_uniformly_active` confirms the whole selection is already in that
/// state. Only meaningful for the four togglable ops above.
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
            // Clearing formatting clears what the run *was*, not just how it
            // looked — otherwise a cleared line still answers to "is this a
            // Cite?" while looking like body text.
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
        runs: vec![Run::default()],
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

/// Delete at the end of paragraph `para`: merges only with a next line of the
/// same structural kind (same heading level, or both analytic/both body); an
/// empty body line on either side is removed instead.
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

/// Strips a leading `1.`, `(2)`, `3:` or `4-` (and the spaces after it) from
/// each tag: 1-3 digits, one of `.):-`, then whitespace. The space requirement
/// keeps `2008-2009 recession` and `12.5% rise` intact. This deliberately
/// differs from Verbatim's DeNumberTags, which would strip them.
// ponytail: reads the first run only; a number split across runs is missed. Match across runs if that shows up.
pub fn denumber_tags(p: &mut [Paragraph]) {
    for para in p.iter_mut().filter(|q| q.heading == 4) {
        let Some(run) = para.runs.first_mut() else {
            continue;
        };
        let body = run.text.strip_prefix('(').unwrap_or(&run.text);
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        let Some(tail) = body[digits..].strip_prefix(['.', ')', ':', '-']) else {
            continue;
        };
        if !(1..=3).contains(&digits) || !tail.starts_with(char::is_whitespace) {
            continue;
        }
        let keep = tail.trim_start().len();
        run.text.drain(..run.text.len() - keep);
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

/// Sorts the sections at the level of the first heading in `first..=last`
/// by heading text, carrying their children. Sections outside that level
/// stay put. Returns whether the order changed.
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

/// Section ranges for the given heading indices (non-headings skipped),
/// sorted, with overlapping ranges merged (touching siblings stay separate,
/// so adjacent sections can still swap slots).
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

/// Sorts the sections of `merged_section_ranges(p, headings)` by heading text
/// (stable) into the same slots. Returns false if there are fewer than 2
/// sections, their levels differ, or the order is unchanged.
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
            }],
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
            runs,
            heading: 0,
            alignment: Alignment::default(),
            unsupported_xml: None,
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
        });
        let mut paragraphs = vec![item];
        sync_insert_char(&mut paragraphs, 2, '\n'); // splits "he" | "llo"
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(
            paragraphs[0].list,
            Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0
            })
        );
        assert_eq!(
            paragraphs[1].list,
            Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0
            })
        );
    }

    #[test]
    fn test_insert_newline_on_nonempty_numbered_item_continues_numbering_on_new_line() {
        let mut item = para(vec![run("hello")]);
        item.list = Some(ListItem {
            kind: ListKind::NumberDecimalDot,
            level: 0,
        });
        let mut paragraphs = vec![item];
        sync_insert_char(&mut paragraphs, 5, '\n'); // cursor at end of "hello"
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(
            paragraphs[1].list,
            Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0
            })
        );
    }

    #[test]
    fn test_insert_newline_on_empty_level_zero_list_item_exits_in_place() {
        let mut item = para(vec![run("")]);
        item.list = Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
        });
        let mut paragraphs = vec![item];
        sync_insert_char(&mut paragraphs, 0, '\n');
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(paragraphs[0].list, None);
    }

    #[test]
    fn test_insert_newline_at_start_of_nonempty_list_item_still_continues_the_list() {
        // Cursor right after the marker but text exists later in the line
        // ("|hello", not "hello|" or empty) — still counts as "a character
        // follows the marker" on the pre-split line as a whole.
        let mut item = para(vec![run("hello")]);
        item.list = Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
        });
        let mut paragraphs = vec![item];
        sync_insert_char(&mut paragraphs, 0, '\n');
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(
            paragraphs[1].list,
            Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0
            })
        );
        assert_eq!(paragraphs[1].runs[0].text, "hello");
    }

    #[test]
    fn test_insert_newline_at_end_of_heading_line_resets_new_paragraph_to_plain() {
        // A Pocket-styled line (heading 1, bold, sized, boxed, centered) —
        // pressing Enter at its end should start a plain body-text line,
        // not continue looking like a Pocket.
        let heading_line = Paragraph {
            list: None,
            runs: vec![Run {
                text: "hello".into(),
                bold: true,
                size: 52,
                box_format: true,
                ..Run::default()
            }],
            heading: 1,
            alignment: Alignment::Center,
            unsupported_xml: None,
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
            }],
            heading: 2,
            alignment: Alignment::Center,
            unsupported_xml: None,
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
        // delete from middle of "foo" (offset 2) through middle of "baz" (offset 7)
        // "foobarbaz": f-o-o-b-a-r-b-a-z indices 0..9; delete [2,7) = "obarb".
        // The remaining "fo" and "az" pieces share identical (default,
        // unformatted) styling, so they merge into one run.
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
        });
        let mut paragraphs = vec![start, para(vec![run("")])];
        // content = "item\n"; delete the newline (byte offset 4..5) to merge.
        sync_delete_range(&mut paragraphs, 4, 5);
        assert_eq!(paragraphs.len(), 1);
        assert_eq!(
            paragraphs[0].list,
            Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0
            })
        );
    }

    #[test]
    fn test_delete_across_paragraph_boundary_clears_list_when_result_is_empty() {
        let mut start = para(vec![run("x")]);
        start.list = Some(ListItem {
            kind: ListKind::NumberDecimalDot,
            level: 0,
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
        // content = "one\ntwo\nthree"; delete [3, 8) = "\ntwo\n" exactly —
        // both separating newlines are consumed, so "one" and "three" end
        // up on the very same (now single) paragraph, not just adjacent ones.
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
        // Same range is highlighted, but a *different* color — clicking the
        // green button on yellow-highlighted text should apply green, not
        // toggle it off.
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
        // "hello \nworld" — select "lo \nwo" (indices 3..9), which crosses
        // the paragraph-separating '\n' at index 6 — it must come back as
        // its own unformatted run so the returned runs' lengths sum to 6
        // (the full "lo \nwo"), matching what copy_selection's plain text
        // actually contains.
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
        // end is exclusive and lands exactly on the paragraph boundary (not
        // past it) — the '\n' byte itself is [end, end+1) here, so it must
        // NOT be included.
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

    /// Adjacent same-format runs (which editing produces constantly) come back
    /// as one range, but a paragraph break in between keeps them separate —
    /// the separating '\n' belongs to no run and must stay unselected.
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
        // No runs supplied (e.g. decode() produced an empty Vec) should
        // behave exactly like the plain sync_insert_str, inheriting the
        // surrounding run's formatting rather than inserting nothing.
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
                }],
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

    /// A section is the heading plus everything up to the next heading of
    /// equal *or higher* rank — so Tag 2's ends at Block B, and Block A's
    /// carries its Tags with it.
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
