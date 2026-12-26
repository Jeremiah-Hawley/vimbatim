// Not `super::*`: gpui's `test` macro would shadow std's `#[test]`.
use super::{
    build_visual_rows_reusing, column_for_x_in_row, display_line, document_lines,
    effective_char_font, effective_char_size_px, expand_rows_for_display, heading_font_size_px,
    hidden_wrap_rows, line_col_from_mouse_position, line_font_px, line_for_y, line_height_px,
    line_segments, list_item_ordinal, list_marker_text, nearest_wrap_row_for_display_row,
    paints_run_box, picture_format, real_row_height_px, row_cache_is_valid_for,
    row_edge_target_col, row_slot_px, run_is_hidden, scrollbar_fade_ms, scrollbar_fade_opacity,
    selection_span_for_line, slot_count_for_paragraph, spell_ranges_cached, sub_cursor_for_run,
    text_column, text_line_box_px, to_letter, to_roman, usable_wrap_width, visual_row_for_line_col,
    visual_row_step, x_for_col_in_row, RowCache, RowEdge, SegmentStyle, SpellCache,
    CARD_BOX_EXTRA_PX, CHAR_ADVANCE_RATIO, CURATED_SERIF_FONT, EMPHASIS_BOX_EXTRA_PX, FONT_FAMILY,
    LINE_HEIGHT_PX, LINE_HEIGHT_RATIO, LIST_GUTTER_PX, ROW_SUBDIVISIONS, SCROLLBAR_GUTTER_PX,
    SCROLLBAR_IDLE_OPACITY, SCROLLBAR_MIN_THUMB_PX, SERIF_CHAR_ADVANCE_RATIO,
};
use crate::docx_parser::{Alignment, ListItem, ListKind, Paragraph, Run};
use crate::editor::geometry::{caret_anchor_if_visible, caret_anchored_offset, page_starts};
use crate::editor::layout::build_visual_rows;
use crate::editor::layout::para_facts;
use crate::editor::layout::wrap_line_into_rows;
use crate::editor::style::effective_char_advance_ratio;
use crate::state::AppState;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Instant;

#[test]
fn rendered_lines_keep_their_height_without_a_cursor() {
    use gpui::{IntoElement, ParentElement, Styled};

    let palette = crate::theme::palette(
        crate::theme::ThemeKind::all()[0],
        crate::theme::ThemeMode::all()[0],
    );
    let plain = plain_paragraph();
    let pocket = pocket_paragraph();
    let mut highlighted = plain_paragraph();
    highlighted.runs[0].highlight = true;
    for para in [None, Some(&plain), Some(&pocket), Some(&highlighted)] {
        for cursor in [None, Some(1)] {
            for marker in [false, true] {
                let spans = if para.is_some() {
                    vec![(0, 3, 0)]
                } else {
                    vec![]
                };
                let mut line = super::render_line(
                    "a\rb",
                    cursor,
                    &[],
                    &spans,
                    para,
                    false,
                    1.0,
                    palette,
                    super::CursorStyle::Block,
                    &[],
                    0xff0000,
                    false,
                    16,
                    None,
                    marker.then(|| gpui::div().child("•").into_any_element()),
                    f32::INFINITY,
                    11.0,
                    &|_| Default::default(),
                    &|_| String::new(),
                    None,
                );
                assert_eq!(
                    line.style().flex_shrink,
                    Some(0.0),
                    "line content must not collapse into a fractional display slot"
                );
            }
        }
    }
}

/// Properties that paint a box must be excluded from the fast path.
#[test]
fn test_paints_run_box_covers_exactly_box_format_highlight_and_emphasis_boxed() {
    assert!(!paints_run_box(None));
    assert!(!paints_run_box(Some(&Run::default())));
    assert!(paints_run_box(Some(&Run {
        box_format: true,
        ..Run::default()
    })));
    assert!(paints_run_box(Some(&Run {
        highlight: true,
        ..Run::default()
    })));
    assert!(paints_run_box(Some(&Run {
        emphasis_boxed: true,
        ..Run::default()
    })));
    // A plain style property (no box shape) must not trip the exclusion.
    assert!(!paints_run_box(Some(&Run {
        bold: true,
        underline: true,
        ..Run::default()
    })));
}

#[test]
fn test_wrap_breaks_sooner_when_characters_are_larger() {
    let chars: Vec<char> = "aaaa aaaa aaaa aaaa".chars().collect();

    // 6.6px characters (11pt body) — plenty fits in 100px.
    let mut small = |_: usize, _: char| 6.6f32;
    let small_rows = wrap_line_into_rows(&chars, 100.0, &mut small);

    // 14.4px characters (24pt) — the same text needs more rows.
    let mut large = |_: usize, _: char| 14.4f32;
    let large_rows = wrap_line_into_rows(&chars, 100.0, &mut large);

    assert!(
        large_rows.len() > small_rows.len(),
        "larger text must wrap into more rows: {} vs {}",
        large_rows.len(),
        small_rows.len(),
    );
    // And no row may exceed the budget at the larger size.
    for (start, end) in &large_rows {
        let width = (end - start) as f32 * 14.4;
        assert!(
            width <= 100.0,
            "row {start}..{end} is {width}px, over budget"
        );
    }
}

#[test]
fn test_display_line_swaps_tab_for_space_one_for_one() {
    assert_eq!(display_line("a\tb"), "a b");
    assert_eq!(
        "a\tb".chars().count(),
        display_line("a\tb").chars().count(),
        "substitution must not change the char count offsets are computed against"
    );
    // No tab present: no allocation-worthy change, and (implementation
    // detail worth locking in) no unnecessary copy.
    assert!(matches!(
        display_line("plain text"),
        std::borrow::Cow::Borrowed(_)
    ));
}

#[test]
fn test_display_line_swaps_carriage_return_for_space_one_for_one() {
    assert_eq!(display_line("a\rb"), "a b");
    assert_eq!(
        "a\rb".chars().count(),
        display_line("a\rb").chars().count(),
        "substitution must not change the char count offsets are computed against"
    );
}

/// A size change partway along a row has to be respected mid-row, which is
/// why the width callback receives the character's index.
#[test]
fn test_wrap_respects_a_size_change_partway_through_a_row() {
    let chars: Vec<char> = "aaaaaaaaaaaaaaaaaaaa".chars().collect(); // 20
                                                                     // First 10 characters small, the rest large.
    let mut width_of = |i: usize, _: char| if i < 10 { 5.0f32 } else { 20.0 };
    let rows = wrap_line_into_rows(&chars, 100.0, &mut width_of);

    // 10 small chars fill exactly 50px, then two large ones reach 90px and
    // a third would overflow — so the first row must stop before char 13.
    assert!(
        rows[0].1 <= 13,
        "first row ran to {} despite the larger tail",
        rows[0].1
    );
    assert!(
        rows.len() > 1,
        "the larger tail must be pushed onto another row"
    );
}

#[test]
fn test_column_in_row_uses_the_rendered_body_size() {
    let char_width = 11.0 * CHAR_ADVANCE_RATIO;
    assert!((char_width - 6.6).abs() < 0.01, "got {char_width}");
    for col in [0usize, 1, 5, 20, 60] {
        let x = col as f32 * char_width;
        assert_eq!(
            column_for_x_in_row(x, None, &[], 0, 80, 11.0, 1.0, FONT_FAMILY,),
            col,
            "click at column {col}",
        );
    }
}

#[test]
fn test_column_in_row_rounds_to_the_nearest_boundary() {
    let w = 11.0 * CHAR_ADVANCE_RATIO; // 6.6
    assert_eq!(
        column_for_x_in_row(w * 0.4, None, &[], 0, 10, 11.0, 1.0, FONT_FAMILY,),
        0
    );
    assert_eq!(
        column_for_x_in_row(w * 0.6, None, &[], 0, 10, 11.0, 1.0, FONT_FAMILY,),
        1
    );
}

#[test]
fn test_column_in_row_clamps_negative_and_past_the_end() {
    assert_eq!(
        column_for_x_in_row(-30.0, None, &[], 0, 10, 11.0, 1.0, FONT_FAMILY,),
        0
    );
    assert_eq!(
        column_for_x_in_row(9999.0, None, &[], 0, 10, 11.0, 1.0, FONT_FAMILY,),
        10
    );
    // An empty row has no column but 0.
    assert_eq!(
        column_for_x_in_row(50.0, None, &[], 4, 4, 11.0, 1.0, FONT_FAMILY,),
        0
    );
}

#[test]
fn line_col_from_mouse_position_accounts_for_center_alignment() {
    use gpui::{point, px, size, Bounds};
    let para = Paragraph {
        alignment: Alignment::Center,
        ..Paragraph::default()
    };
    let paragraphs = vec![para];
    let rows = vec![(0usize, 0usize, 10usize)]; // one row, 10 chars
    let display_to_wrap = vec![Some(0usize)];
    let width = 232.0 + SCROLLBAR_GUTTER_PX;
    let content_bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(100.0)));
    // avail_width = 200; text_width = 10 * (11*CHAR_ADVANCE_RATIO) = 66;
    // indent = (200 - 66) / 2 = 67.
    let indent = 67.0;
    let position = point(px(16.0 + indent), px(0.0));
    let (line, col) = line_col_from_mouse_position(
        position,
        content_bounds,
        0.0,
        &rows,
        &display_to_wrap,
        1.0,
        11.0,
        &paragraphs,
        line_height_px(11.0, 1.0),
        FONT_FAMILY,
    );
    assert_eq!((line, col), (0, 0));
}

/// The measured row height must win over the computed one.
#[test]
fn real_row_height_px_prefers_gpuis_measured_height_over_the_computed_one() {
    let handle = gpui::UniformListScrollHandle::new();
    let item_count = 100usize;
    assert_eq!(
        real_row_height_px(&handle, item_count, 11.0, 1.0, 1.0),
        row_slot_px(11.0, 1.0, 1.0)
    );

    // `ItemSize.item` is the viewport; the row height is `contents.height / item_count`.
    handle.0.borrow_mut().last_item_size = Some(gpui::ItemSize {
        item: gpui::size(gpui::px(999.0), gpui::px(524.5)), // a viewport-sized box
        contents: gpui::size(gpui::px(999.0), gpui::px(15.5 * item_count as f32)),
    });
    assert_eq!(
        real_row_height_px(&handle, item_count, 11.0, 1.0, 1.0),
        15.5
    );
}

#[test]
fn test_column_in_row_tracks_zoom() {
    for zoom in [0.5f32, 1.0, 1.5, 2.0] {
        let w = 11.0 * CHAR_ADVANCE_RATIO * zoom;
        assert_eq!(
            column_for_x_in_row(12.0 * w, None, &[], 0, 40, 11.0, zoom, FONT_FAMILY,),
            12,
            "zoom {zoom}"
        );
    }
}

#[test]
fn test_column_in_row_follows_a_run_level_font_size() {
    let para = Paragraph {
        runs: vec![Run {
            text: "0123456789abcdef".into(),
            size: 32,
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let spans = crate::document_ops::paragraph_run_char_spans(&para);
    let block_char = 16.0 * CHAR_ADVANCE_RATIO; // 9.6px
    for col in [1usize, 5, 10] {
        assert_eq!(
            column_for_x_in_row(
                col as f32 * block_char,
                Some(&para),
                &spans,
                0,
                16,
                11.0,
                1.0,
                FONT_FAMILY,
            ),
            col,
            "block-sized column {col}",
        );
    }
    // Read through the body-size estimate the same pixel lands far right.
    let body_char = 11.0 * CHAR_ADVANCE_RATIO;
    assert!((10.0 * block_char / body_char).round() as usize > 10);
}

#[test]
fn test_x_for_col_in_row_round_trips_with_column_for_x_in_row() {
    for col in [0usize, 1, 5, 10] {
        let x = x_for_col_in_row(col, None, &[], 0, 10, 11.0, 1.0, FONT_FAMILY);
        assert_eq!(
            column_for_x_in_row(x, None, &[], 0, 10, 11.0, 1.0, FONT_FAMILY,),
            col
        );
    }

    let para = Paragraph {
        runs: vec![Run {
            text: "0123456789abcdef".into(),
            size: 32,
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let spans = crate::document_ops::paragraph_run_char_spans(&para);
    for col in [1usize, 5, 10] {
        let x = x_for_col_in_row(col, Some(&para), &spans, 0, 16, 11.0, 1.0, FONT_FAMILY);
        assert_eq!(
            column_for_x_in_row(x, Some(&para), &spans, 0, 16, 11.0, 1.0, FONT_FAMILY,),
            col
        );
    }
}

#[test]
fn test_x_for_col_in_row_clamps_past_the_end() {
    assert_eq!(
        x_for_col_in_row(50, None, &[], 0, 10, 11.0, 1.0, FONT_FAMILY,),
        x_for_col_in_row(10, None, &[], 0, 10, 11.0, 1.0, FONT_FAMILY,)
    );
}

#[test]
fn test_row_edge_target_col_start_and_end_use_the_row_not_the_line() {
    // "hello world" wrapped into rows [0,6) ("hello ") and [6,11)
    // ("world") — row 2 is the one under test.
    let chars: Vec<char> = "hello world".chars().collect();
    assert_eq!(
        row_edge_target_col(RowEdge::Start, &chars, 6, 11),
        6,
        "row start, not line start (0)"
    );
    assert_eq!(
        row_edge_target_col(RowEdge::End, &chars, 6, 11),
        11,
        "row end, not line end"
    );
    assert_eq!(
        row_edge_target_col(RowEdge::End, &chars, 0, 6),
        6,
        "the *first* row's own end, not the whole line's"
    );
}

#[test]
fn test_row_edge_target_col_first_non_blank_skips_leading_whitespace_within_the_row() {
    let chars: Vec<char> = "one   two".chars().collect();
    // Row [3, 9) is "   two" — first non-blank is 't' at index 6.
    assert_eq!(row_edge_target_col(RowEdge::FirstNonBlank, &chars, 3, 9), 6);
}

#[test]
fn test_row_edge_target_col_first_non_blank_all_whitespace_row_lands_at_its_end() {
    let chars: Vec<char> = "one    ".chars().collect();
    // Row [3, 7) is all spaces — matches real vim's `^` on a blank line.
    assert_eq!(row_edge_target_col(RowEdge::FirstNonBlank, &chars, 3, 7), 7);
}

#[test]
fn test_nearest_wrap_row_for_display_row_walks_forward_over_spacer_slots() {
    // Spacers belong to the row after them.
    let display_to_wrap = vec![Some(0), None, None, Some(1)];
    assert_eq!(nearest_wrap_row_for_display_row(&display_to_wrap, 0), 0);
    assert_eq!(
        nearest_wrap_row_for_display_row(&display_to_wrap, 1),
        1,
        "spacer slot belongs to the row after it"
    );
    assert_eq!(nearest_wrap_row_for_display_row(&display_to_wrap, 2), 1);
    assert_eq!(nearest_wrap_row_for_display_row(&display_to_wrap, 3), 1);
}

/// A trailing spacer has no content row after it to belong to, so the
/// backward fallback still has to resolve it rather than panicking.
#[test]
fn test_nearest_wrap_row_for_display_row_falls_back_for_a_trailing_spacer() {
    let display_to_wrap = vec![Some(0), None];
    assert_eq!(nearest_wrap_row_for_display_row(&display_to_wrap, 1), 0);
}

#[test]
fn test_column_in_row_handles_mixed_sizes_within_one_row() {
    let para = Paragraph {
        runs: vec![
            Run {
                text: "aaaaa".into(),
                ..Run::default()
            }, // body 11px
            Run {
                text: "bbbbb".into(),
                size: 26,
                ..Run::default()
            }, // 13pt
        ]
        .into(),
        ..Paragraph::default()
    };
    let spans = crate::document_ops::paragraph_run_char_spans(&para);
    let body = 11.0 * CHAR_ADVANCE_RATIO;
    let cite = 13.0 * CHAR_ADVANCE_RATIO;

    // Boundary between the two runs.
    assert_eq!(
        column_for_x_in_row(
            5.0 * body,
            Some(&para),
            &spans,
            0,
            10,
            11.0,
            1.0,
            FONT_FAMILY,
        ),
        5
    );
    // Three characters into the larger run.
    let x = 5.0 * body + 3.0 * cite;
    assert_eq!(
        column_for_x_in_row(x, Some(&para), &spans, 0, 10, 11.0, 1.0, FONT_FAMILY,),
        8
    );
}

#[test]
fn test_effective_char_size_prefers_run_then_heading_then_body() {
    let body = Paragraph {
        runs: vec![Run {
            text: "ab".into(),
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let spans = crate::document_ops::paragraph_run_char_spans(&body);
    assert_eq!(
        effective_char_size_px(Some(&body), &spans, 0, 11.0, 1.0),
        11.0
    );

    let heading = Paragraph {
        runs: vec![Run {
            text: "ab".into(),
            ..Run::default()
        }]
        .into(),
        heading: 1,
        ..Paragraph::default()
    };
    let hspans = crate::document_ops::paragraph_run_char_spans(&heading);
    assert_eq!(
        effective_char_size_px(Some(&heading), &hspans, 0, 11.0, 1.0),
        24.0
    );

    // A run-level size wins over the heading level.
    let both = Paragraph {
        runs: vec![Run {
            text: "ab".into(),
            size: 32,
            ..Run::default()
        }]
        .into(),
        heading: 1,
        ..Paragraph::default()
    };
    let bspans = crate::document_ops::paragraph_run_char_spans(&both);
    assert_eq!(
        effective_char_size_px(Some(&both), &bspans, 0, 11.0, 1.0),
        16.0
    );

    // No paragraph data at all falls back to the body size.
    assert_eq!(effective_char_size_px(None, &[], 0, 11.0, 2.0), 22.0);
}

#[test]
fn test_effective_char_font_follows_run_font_only_when_curated() {
    let none = Paragraph {
        runs: vec![Run {
            text: "ab".into(),
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let none_spans = crate::document_ops::paragraph_run_char_spans(&none);
    assert_eq!(
        effective_char_font(Some(&none), &none_spans, 0, FONT_FAMILY,),
        FONT_FAMILY
    );

    let serif = Paragraph {
        runs: vec![Run {
            text: "ab".into(),
            font: Some(CURATED_SERIF_FONT.to_string()),
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let serif_spans = crate::document_ops::paragraph_run_char_spans(&serif);
    assert_eq!(
        effective_char_font(Some(&serif), &serif_spans, 0, FONT_FAMILY,),
        CURATED_SERIF_FONT
    );

    let uncurated = Paragraph {
        runs: vec![Run {
            text: "ab".into(),
            font: Some("Times New Roman".to_string()),
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let uncurated_spans = crate::document_ops::paragraph_run_char_spans(&uncurated);
    assert_eq!(
        effective_char_font(Some(&uncurated), &uncurated_spans, 0, FONT_FAMILY,),
        FONT_FAMILY
    );

    // No paragraph data at all falls back to FONT_FAMILY too.
    assert_eq!(effective_char_font(None, &[], 0, FONT_FAMILY,), FONT_FAMILY);
}

#[test]
fn test_effective_char_advance_ratio_matches_effective_char_font() {
    let serif = Paragraph {
        runs: vec![Run {
            text: "ab".into(),
            font: Some(CURATED_SERIF_FONT.to_string()),
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let spans = crate::document_ops::paragraph_run_char_spans(&serif);
    assert_eq!(
        effective_char_advance_ratio(Some(&serif), &spans, 0, FONT_FAMILY,),
        SERIF_CHAR_ADVANCE_RATIO
    );
    assert_eq!(
        effective_char_advance_ratio(None, &[], 0, FONT_FAMILY,),
        CHAR_ADVANCE_RATIO
    );
}

#[test]
fn test_column_in_row_uses_serif_ratio_for_a_serif_run() {
    let para = Paragraph {
        runs: vec![Run {
            text: "0123456789".into(),
            font: Some(CURATED_SERIF_FONT.to_string()),
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let spans = crate::document_ops::paragraph_run_char_spans(&para);
    let serif_char = 11.0 * SERIF_CHAR_ADVANCE_RATIO;
    for col in [1usize, 5, 9] {
        assert_eq!(
            column_for_x_in_row(
                col as f32 * serif_char,
                Some(&para),
                &spans,
                0,
                10,
                11.0,
                1.0,
                FONT_FAMILY,
            ),
            col,
        );
    }
}

#[test]
fn test_line_for_y_top_is_first_line() {
    assert_eq!(line_for_y(0.0, 20.0, 3), 0);
    assert_eq!(line_for_y(19.9, 20.0, 3), 0);
}

#[test]
fn test_line_for_y_advances_per_line_height() {
    assert_eq!(line_for_y(20.0, 20.0, 3), 1);
    assert_eq!(line_for_y(45.0, 20.0, 3), 2);
}

#[test]
fn test_line_for_y_clamps_past_last_line() {
    assert_eq!(line_for_y(1000.0, 20.0, 3), 2);
}

#[test]
fn test_line_for_y_clamps_negative_to_zero() {
    assert_eq!(line_for_y(-5.0, 20.0, 3), 0);
}

#[test]
fn test_line_for_y_no_lines_is_zero() {
    assert_eq!(line_for_y(50.0, 20.0, 0), 0);
}

// ── selection_span_for_line ─────────────────────────────────────────────

#[test]
fn test_selection_span_before_line_is_none() {
    // Line "world" starts at byte 6; selection (0, 4) ends before it.
    assert_eq!(selection_span_for_line("world", 6, 0, 4), None);
}

#[test]
fn test_selection_span_after_line_is_none() {
    // Line "hello" spans bytes [0, 5); selection (6, 10) starts after it.
    assert_eq!(selection_span_for_line("hello", 0, 6, 10), None);
}

#[test]
fn test_selection_span_touching_line_start_boundary_is_none() {
    // Selection (0, 6) covers "hello" plus its newline, but not "world" itself.
    assert_eq!(selection_span_for_line("world", 6, 0, 6), None);
}

#[test]
fn test_selection_span_touching_line_end_boundary_is_none() {
    assert_eq!(selection_span_for_line("hello", 0, 5, 9), None);
}

#[test]
fn test_selection_span_within_single_line() {
    assert_eq!(
        selection_span_for_line("hello world", 0, 0, 5),
        Some((0, 5))
    );
}

#[test]
fn test_selection_span_first_line_of_multiline_selection() {
    // Selection continues past this line's end; highlight runs to end of line.
    assert_eq!(selection_span_for_line("hello", 0, 2, 20), Some((2, 5)));
}

#[test]
fn test_selection_span_last_line_of_multiline_selection() {
    // Selection started before this line; highlight runs from its start.
    assert_eq!(selection_span_for_line("world", 6, 0, 9), Some((0, 3)));
}

#[test]
fn test_selection_span_middle_line_fully_covered() {
    assert_eq!(selection_span_for_line("middle", 10, 0, 30), Some((0, 6)));
}

#[test]
fn test_selection_span_zero_width_is_none() {
    assert_eq!(selection_span_for_line("hello", 0, 2, 2), None);
}

#[test]
fn test_selection_span_counts_chars_not_bytes() {
    // "café" is 5 bytes but 4 characters ('é' is 2 bytes).
    assert_eq!(selection_span_for_line("café", 0, 0, 5), Some((0, 4)));
}

// ── line_segments ────────────────────────────────────────────────────────

#[test]
fn test_line_segments_no_cursor_no_selection() {
    assert_eq!(
        line_segments(5, None, &[], &[]),
        vec![(0, 5, SegmentStyle::Plain, false)]
    );
}

#[test]
fn test_line_segments_cursor_mid_line() {
    assert_eq!(
        line_segments(5, Some(2), &[], &[]),
        vec![
            (0, 2, SegmentStyle::Plain, false),
            (2, 3, SegmentStyle::Cursor, false),
            (3, 5, SegmentStyle::Plain, false),
        ]
    );
}

#[test]
fn test_line_segments_cursor_at_line_start() {
    assert_eq!(
        line_segments(5, Some(0), &[], &[]),
        vec![
            (0, 1, SegmentStyle::Cursor, false),
            (1, 5, SegmentStyle::Plain, false)
        ]
    );
}

#[test]
fn test_line_segments_cursor_past_end_of_line() {
    assert_eq!(
        line_segments(5, Some(5), &[], &[]),
        vec![
            (0, 5, SegmentStyle::Plain, false),
            (5, 5, SegmentStyle::Cursor, false)
        ]
    );
}

#[test]
fn test_line_segments_selection_only() {
    assert_eq!(
        line_segments(6, None, &[(1, 4)], &[]),
        vec![
            (0, 1, SegmentStyle::Plain, false),
            (1, 4, SegmentStyle::Selection, false),
            (4, 6, SegmentStyle::Plain, false),
        ]
    );
}

#[test]
fn test_line_segments_selection_covers_full_line() {
    assert_eq!(
        line_segments(6, None, &[(0, 6)], &[]),
        vec![(0, 6, SegmentStyle::Selection, false)]
    );
}

#[test]
fn test_line_segments_cursor_inside_selection_wins_its_own_cell() {
    assert_eq!(
        line_segments(6, Some(2), &[(2, 5)], &[]),
        vec![
            (0, 2, SegmentStyle::Plain, false),
            (2, 3, SegmentStyle::Cursor, false),
            (3, 5, SegmentStyle::Selection, false),
            (5, 6, SegmentStyle::Plain, false),
        ]
    );
}

#[test]
fn test_line_segments_empty_line_with_cursor() {
    assert_eq!(
        line_segments(0, Some(0), &[], &[]),
        vec![(0, 0, SegmentStyle::Cursor, false)]
    );
}

#[test]
fn test_line_segments_misspelled_range_splits_and_flags() {
    assert_eq!(
        line_segments(9, None, &[], &[(4, 9)]),
        vec![
            (0, 4, SegmentStyle::Plain, false),
            (4, 9, SegmentStyle::Plain, true)
        ]
    );
}

#[test]
fn test_line_segments_misspelled_word_keeps_selection_and_cursor_styles() {
    // A selected, cursor-bearing, misspelled word must keep all three:
    // the squiggle is an overlay, not a competing SegmentStyle.
    assert_eq!(
        line_segments(6, Some(1), &[(0, 4)], &[(0, 4)]),
        vec![
            (0, 1, SegmentStyle::Selection, true),
            (1, 2, SegmentStyle::Cursor, true),
            (2, 4, SegmentStyle::Selection, true),
            (4, 6, SegmentStyle::Plain, false),
        ]
    );
}

// ── sub_cursor_for_run / render_line's per-run cursor split ────────────────

#[test]
fn test_cursor_on_run_boundary_claimed_by_exactly_one_run() {
    // Row "foobar" (len 6) split into two runs: "foo" [0,3) and "bar" [3,6),
    // cursor sitting exactly on their shared boundary (col 3).
    let row_len = 6;
    let runs = [(0usize, 3usize), (3usize, 6usize)];
    let cursor_col = Some(3);

    let mut cursor_segments = 0;
    for &(run_start, run_end) in &runs {
        let sub_cursor = sub_cursor_for_run(cursor_col, run_start, run_end, row_len);
        let sub_len = run_end - run_start;
        for (_, _, style, _) in line_segments(sub_len, sub_cursor, &[], &[]) {
            if style == SegmentStyle::Cursor {
                cursor_segments += 1;
            }
        }
    }
    assert_eq!(
        cursor_segments, 1,
        "exactly one run must claim a boundary cursor, not both"
    );
}

#[test]
fn test_cursor_at_end_of_row_still_claimed_by_last_run() {
    // Cursor past end of line lands on the last run.
    let row_len = 6;
    let runs = [(0usize, 3usize), (3usize, 6usize)];
    let cursor_col = Some(6);

    let mut cursor_segments = 0;
    for &(run_start, run_end) in &runs {
        let sub_cursor = sub_cursor_for_run(cursor_col, run_start, run_end, row_len);
        let sub_len = run_end - run_start;
        for (_, _, style, _) in line_segments(sub_len, sub_cursor, &[], &[]) {
            if style == SegmentStyle::Cursor {
                cursor_segments += 1;
            }
        }
    }
    assert_eq!(
        cursor_segments, 1,
        "end-of-row cursor must still be claimed exactly once"
    );
}

// ── usable_wrap_width ────────────────────────────────────────────────────

#[test]
fn test_usable_wrap_width_basic() {
    // 100 - 2*16 padding - the scrollbar gutter.
    assert_eq!(usable_wrap_width(100.0), 68.0 - SCROLLBAR_GUTTER_PX);
}

#[test]
fn test_usable_wrap_width_unlaid_out_viewport_is_unbounded() {
    // width <= 0 happens before the scroll handle's first layout pass.
    assert_eq!(usable_wrap_width(0.0), f32::MAX);
    assert_eq!(usable_wrap_width(-5.0), f32::MAX);
}

// ── wrap_line_into_rows ──

#[test]
fn test_wrap_line_into_rows_empty_line_is_one_row() {
    assert_eq!(
        wrap_line_into_rows(&[], 80.0, &mut |_, _| 8.0),
        vec![(0, 0)]
    );
}

#[test]
fn test_wrap_line_into_rows_fits_in_one_row() {
    let chars: Vec<char> = "hello".chars().collect();
    assert_eq!(
        wrap_line_into_rows(&chars, 80.0, &mut |_, _| 8.0),
        vec![(0, 5)]
    );
}

#[test]
fn test_wrap_line_into_rows_breaks_on_word_boundary() {
    // Breaks at the last space in budget and consumes it.
    let chars: Vec<char> = "hello world".chars().collect();
    assert_eq!(
        wrap_line_into_rows(&chars, 64.0, &mut |_, _| 8.0),
        vec![(0, 5), (6, 11)]
    );
}

#[test]
fn test_wrap_line_into_rows_hard_breaks_long_word() {
    // No spaces at all within budget -> hard break exactly at the pixel
    // budget (32px / 8px-per-char = 4 chars per row).
    let chars: Vec<char> = "abcdefghij".chars().collect();
    assert_eq!(
        wrap_line_into_rows(&chars, 32.0, &mut |_, _| 8.0),
        vec![(0, 4), (4, 8), (8, 10)]
    );
}

#[test]
fn test_wrap_line_into_rows_exact_multiple_of_width() {
    let chars: Vec<char> = "abcdefgh".chars().collect();
    assert_eq!(
        wrap_line_into_rows(&chars, 32.0, &mut |_, _| 8.0),
        vec![(0, 4), (4, 8)]
    );
}

#[test]
fn test_wrap_line_into_rows_trailing_space_at_break_not_repeated() {
    // Two words separated by exactly one space at the wrap point: the
    // space must not reappear as a leading character on the next row.
    let chars: Vec<char> = "aaaa bbbb".chars().collect();
    let rows = wrap_line_into_rows(&chars, 40.0, &mut |_, _| 8.0);
    for (start, end) in &rows {
        let text: String = chars[*start..*end].iter().collect();
        assert!(!text.starts_with(' '), "row {:?} starts with a space", text);
    }
}

#[test]
fn test_wrap_line_into_rows_forces_progress_when_single_char_exceeds_budget() {
    let chars: Vec<char> = "ab".chars().collect();
    let rows = wrap_line_into_rows(&chars, 10.0, &mut |_, _| 100.0);
    assert_eq!(rows, vec![(0, 1), (1, 2)]);
}

#[test]
fn test_wrap_line_into_rows_narrow_chars_pack_more_per_row_than_a_uniform_estimate_would() {
    let chars: Vec<char> = vec!['.'; 20];
    let mut width_of = |_: usize, c: char| if c == '.' { 2.0 } else { 8.0 };
    let rows = wrap_line_into_rows(&chars, 20.0, &mut width_of);
    assert_eq!(rows[0], (0, 10));
}

#[test]
fn test_wrap_line_into_rows_stateful_width_fn_handles_repeated_non_ascii() {
    let chars: Vec<char> = "caf\u{e9} caf\u{e9} \u{201c}word\u{201d}".chars().collect();
    let mut cache: std::collections::HashMap<char, f32> = std::collections::HashMap::new();
    let mut width_of = |_: usize, c: char| *cache.entry(c).or_insert(8.0);
    let rows = wrap_line_into_rows(&chars, 200.0, &mut width_of);
    assert_eq!(rows, vec![(0, chars.len())]);
}

// ── build_visual_rows / document_lines ──────────────────────────────────

#[test]
fn test_document_lines_empty_content_is_one_empty_line() {
    assert_eq!(document_lines(""), vec![String::new()]);
}

#[test]
fn test_document_lines_splits_on_newline() {
    assert_eq!(document_lines("a\nb\nc"), vec!["a", "b", "c"]);
}

#[test]
fn test_build_visual_rows_one_row_per_short_line() {
    let lines = document_lines("hi\nthere");
    let rows = build_visual_rows(&lines, 800.0, &mut |_, _, _| 8.0);
    assert_eq!(rows, vec![(0, 0, 2), (1, 0, 5)]);
}

#[test]
fn test_build_visual_rows_wraps_long_line_into_multiple_rows() {
    let lines = document_lines("hello world");
    let rows = build_visual_rows(&lines, 64.0, &mut |_, _, _| 8.0);
    assert_eq!(rows, vec![(0, 0, 5), (0, 6, 11)]);
}

// ── visual_row_for_line_col ──────────────────────────────────────────────

#[test]
fn test_visual_row_for_line_col_within_first_row() {
    // Line 0 wraps into rows [(0,5), (6,11)]; col 2 is inside the first.
    let rows = vec![(0, 0, 5), (0, 6, 11)];
    assert_eq!(visual_row_for_line_col(&rows, 0, 2), 0);
}

#[test]
fn test_visual_row_for_line_col_hard_break_boundary_lands_on_next_row_start() {
    // Hard break: col 4 belongs to the next row.
    let rows = vec![(0, 0, 4), (0, 4, 8)];
    assert_eq!(visual_row_for_line_col(&rows, 0, 4), 1);
}

#[test]
fn test_visual_row_for_line_col_soft_break_boundary_stays_on_current_row() {
    // Soft break: col 5 is the consumed space and stays on row 0.
    let rows = vec![(0, 0, 5), (0, 6, 11)];
    assert_eq!(visual_row_for_line_col(&rows, 0, 5), 0);
}

#[test]
fn test_visual_row_for_line_col_true_end_of_line_stays_on_last_row() {
    // col 11 is the true end of the (single) logical line — no next row
    // exists, so it must resolve to the line's last row.
    let rows = vec![(0, 0, 5), (0, 6, 11)];
    assert_eq!(visual_row_for_line_col(&rows, 0, 11), 1);
}

#[test]
fn test_visual_row_for_line_col_second_logical_line() {
    let rows = vec![(0, 0, 5), (1, 0, 3)];
    assert_eq!(visual_row_for_line_col(&rows, 1, 1), 1);
}

// ── visual_row_step ──────────────────────────────────────────────────────

#[test]
fn test_visual_row_step_up_into_wrapped_continuation_row() {
    let rows = vec![(0, 0, 5), (0, 6, 11), (1, 0, 3)];
    assert_eq!(
        visual_row_step(&rows, 2, 0, -1, &[], 11.0, 1.0, FONT_FAMILY,),
        Some((0, 6))
    );
}

#[test]
fn test_visual_row_step_down_into_wrapped_continuation_row() {
    let rows = vec![(0, 0, 5), (0, 6, 11), (1, 0, 3)];
    assert_eq!(
        visual_row_step(&rows, 0, 3, 1, &[], 11.0, 1.0, FONT_FAMILY,),
        Some((0, 9))
    );
}

#[test]
fn test_visual_row_step_preserves_screen_column() {
    let rows = vec![(0, 0, 10), (1, 0, 10)];
    assert_eq!(
        visual_row_step(&rows, 0, 4, 1, &[], 11.0, 1.0, FONT_FAMILY,),
        Some((1, 4))
    );
}

#[test]
fn test_visual_row_step_clamps_to_shorter_target_row() {
    let rows = vec![(0, 0, 10), (1, 0, 3)];
    assert_eq!(
        visual_row_step(&rows, 0, 8, 1, &[], 11.0, 1.0, FONT_FAMILY,),
        Some((1, 3))
    );
}

#[test]
fn test_visual_row_step_up_past_first_row_is_none() {
    let rows = vec![(0, 0, 5)];
    assert_eq!(
        visual_row_step(&rows, 0, 2, -1, &[], 11.0, 1.0, FONT_FAMILY,),
        None
    );
}

#[test]
fn test_visual_row_step_lands_on_pixel_equivalent_column_across_a_font_size_change() {
    let paragraphs = vec![
        Paragraph {
            runs: vec![Run {
                text: "0123456789abcdefghij".into(),
                size: 32,
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        },
        Paragraph {
            runs: vec![Run {
                text: "0123456789abcdefghij".into(),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        },
    ];
    let rows = vec![(0, 0, 20), (1, 0, 20)];
    // Moving up (line 1, col 18) -> (line 0, the 16pt row).
    assert_eq!(
        visual_row_step(&rows, 1, 18, -1, &paragraphs, 11.0, 1.0, FONT_FAMILY,),
        Some((0, 12)),
        "must preserve on-screen X position, not the raw character index"
    );
}

#[test]
fn test_visual_row_step_down_past_last_row_is_none() {
    let rows = vec![(0, 0, 5)];
    assert_eq!(
        visual_row_step(&rows, 0, 2, 1, &[], 11.0, 1.0, FONT_FAMILY,),
        None
    );
}

// ── highlight_color_hex / heading_font_size_px ──────────────────────────

#[test]
fn block_cursor_uses_highlight_colors_instead_of_page_colors() {
    use crate::editor::color::{darken_for_light_text, run_colors};

    let mut run = Run {
        highlight: true,
        highlight_color: "yellow".into(),
        ..Run::default()
    };
    // The block swaps this pair: its glyph must use the highlight, not
    // the page background. Match the normal highlight's dark-mode tint.
    assert_eq!(
        run_colors(Some(&run), 0xffffff, 0x202020),
        (0xffffff, darken_for_light_text(0xffd700))
    );
    assert_eq!(
        run_colors(Some(&run), 0x000000, 0xffffff),
        (0x000000, 0xffd700)
    );
    run.color = Some("123456".into());
    run.highlight_color = "00ff88".into();
    assert_eq!(
        run_colors(Some(&run), 0xffffff, 0x202020),
        (0x123456, 0x00ff88)
    );
    run.highlight = false;
    assert_eq!(
        run_colors(Some(&run), 0xffffff, 0x202020),
        (0x123456, 0x202020)
    );
    run.color = Some("invalid".into());
    assert_eq!(
        run_colors(Some(&run), 0xffffff, 0x202020),
        (0xffffff, 0x202020)
    );
    assert_eq!(run_colors(None, 0xffffff, 0x202020), (0xffffff, 0x202020));
}

#[test]
fn test_highlight_color_hex_known_names() {
    assert_eq!(
        crate::editor::color::highlight_color_hex("yellow"),
        0xFFD700
    );
    assert_eq!(crate::editor::color::highlight_color_hex("green"), 0x00FF00);
    assert_eq!(crate::editor::color::highlight_color_hex("black"), 0x000000);
    assert_eq!(crate::editor::color::highlight_color_hex("white"), 0xFFFFFF);
}

#[test]
fn test_highlight_color_hex_unknown_name_falls_back() {
    assert_eq!(
        crate::editor::color::highlight_color_hex("nonexistent"),
        0x888888
    );
}

/// The names must match `docx_parser`'s highlight list, and selection alpha packing must reproduce
/// #264F78.
#[test]
fn test_selection_alpha_packing_preserves_the_original_color() {
    assert_eq!((0x264F78u32 << 8) | 0x80, 0x264F7880);
    // Every theme's selection keeps its RGB intact and gains the alpha.
    for kind in crate::theme::ThemeKind::all() {
        for mode in crate::theme::ThemeMode::all() {
            let selection = crate::theme::palette(*kind, *mode).selection;
            let packed = (selection << 8) | 0x80;
            assert_eq!(packed >> 8, selection, "{} lost its RGB", kind.label());
            assert_eq!(packed & 0xFF, 0x80, "{} lost its alpha", kind.label());
        }
    }
}

#[test]
fn test_every_word_highlight_name_has_a_color() {
    for name in crate::docx_parser::WORD_HIGHLIGHT_NAMES {
        assert_ne!(
            crate::editor::color::highlight_color_hex(name),
            0x888888,
            "{name} falls through to the unknown-color fallback",
        );
    }
}

#[test]
fn test_highlight_color_hex_raw_hex_string() {
    assert_eq!(
        crate::editor::color::highlight_color_hex("00ff88"),
        0x00ff88
    );
    assert_eq!(
        crate::editor::color::highlight_color_hex("0000FF"),
        0x0000ff
    );
}

#[test]
fn test_highlight_color_hex_blue_named() {
    assert_eq!(crate::editor::color::highlight_color_hex("blue"), 0x0000ff);
}

#[test]
fn test_heading_font_size_body_text_has_no_override() {
    assert_eq!(heading_font_size_px(0, 1.0), None);
}

#[test]
fn test_heading_font_size_levels_1_through_3_each_distinct() {
    assert_eq!(heading_font_size_px(1, 1.0), Some(24.0));
    assert_eq!(heading_font_size_px(2, 1.0), Some(20.0));
    assert_eq!(heading_font_size_px(3, 1.0), Some(18.0));
}

#[test]
fn test_heading_font_size_levels_4_to_6_share_one_size() {
    assert_eq!(heading_font_size_px(4, 1.0), Some(16.0));
    assert_eq!(heading_font_size_px(5, 1.0), Some(16.0));
    assert_eq!(heading_font_size_px(6, 1.0), Some(16.0));
}

#[test]
fn test_heading_font_size_levels_7_to_9_share_one_size() {
    assert_eq!(heading_font_size_px(7, 1.0), Some(14.0));
    assert_eq!(heading_font_size_px(9, 1.0), Some(14.0));
}

#[test]
fn test_heading_font_size_scales_with_zoom() {
    assert_eq!(heading_font_size_px(1, 2.0), Some(48.0));
    assert_eq!(heading_font_size_px(0, 2.0), None);
}

// ── relative_luminance / is_light_color / darken_for_light_text ────────

#[test]
fn test_relative_luminance_white_is_one() {
    assert!((crate::editor::color::relative_luminance(0xFFFFFF) - 1.0).abs() < 0.001);
}

#[test]
fn test_relative_luminance_black_is_zero() {
    assert!((crate::editor::color::relative_luminance(0x000000) - 0.0).abs() < 0.001);
}

#[test]
fn test_relative_luminance_yellow_is_high() {
    // 0.2126*1 + 0.7152*1 + 0.0722*0 = 0.9278
    assert!((crate::editor::color::relative_luminance(0xFFFF00) - 0.9278).abs() < 0.001);
}

#[test]
fn test_is_light_color_white_is_light() {
    assert!(crate::editor::color::is_light_color(0xFFFFFF));
}

#[test]
fn test_is_light_color_black_is_not_light() {
    assert!(!crate::editor::color::is_light_color(0x000000));
}

#[test]
fn test_is_light_color_yellow_highlight_is_light() {
    assert!(crate::editor::color::is_light_color(
        crate::editor::color::highlight_color_hex("yellow")
    ));
}

#[test]
fn test_is_light_color_dark_blue_highlight_is_not_light() {
    assert!(!crate::editor::color::is_light_color(
        crate::editor::color::highlight_color_hex("darkBlue")
    ));
}

#[test]
fn test_darken_for_light_text_reduces_each_channel() {
    let darkened = crate::editor::color::darken_for_light_text(0xFFD700); // yellow highlight
    let r = (darkened >> 16) & 0xFF;
    let g = (darkened >> 8) & 0xFF;
    let b = darkened & 0xFF;
    assert!(r < 0xFF);
    assert!(g < 0xD7);
    assert!(b < 0x01 || b == 0);
}

#[test]
fn test_darken_for_light_text_preserves_hue_ratio() {
    // Darkening scales channels uniformly, so a pure-red channel stays
    // proportionally larger than a zero channel.
    let darkened = crate::editor::color::darken_for_light_text(0xFFFF00);
    let r = (darkened >> 16) & 0xFF;
    let g = (darkened >> 8) & 0xFF;
    let b = darkened & 0xFF;
    assert!(r > 0);
    assert!(g > 0);
    assert_eq!(b, 0);
}

#[test]
fn test_darken_for_light_text_result_is_no_longer_light() {
    assert!(crate::editor::color::is_light_color(0xFFD700));
    assert!(!crate::editor::color::is_light_color(
        crate::editor::color::darken_for_light_text(0xFFD700)
    ));
}

// Diagnostic timings, not a pass/fail benchmark: `cargo test bench_diagnostic -- --nocapture`.
#[test]
fn bench_diagnostic_large_document_per_keystroke_costs() {
    let big_text: String = "the quick brown fox jumps over the lazy dog ".repeat(340); // ~15,300 chars, one giant paragraph
    let mut state = AppState::new();
    state.insert_str(&big_text);

    // (1) 100x insert_char: covers push_undo_snapshot + sync_insert_char
    //     (which calls resolve_position) — the whole mutation path.
    let t0 = Instant::now();
    for _ in 0..100 {
        state.insert_char('a');
    }
    let insert_100_elapsed = t0.elapsed();

    let t1 = Instant::now();
    let _cloned = state.workspace().tabs[0].document.paragraphs().to_vec();
    let clone_elapsed = t1.elapsed();

    let content = state.workspace().tabs[0].document.content();
    let lines = document_lines(&content);
    let mut synthetic_width_of = |_: usize, _: usize, c: char| if c == ' ' { 4.0 } else { 8.4 };
    let t2 = Instant::now();
    let _rows = build_visual_rows(&lines, usable_wrap_width(800.0), &mut synthetic_width_of);
    let wrap_elapsed = t2.elapsed();

    let occurrences = big_text.chars().count();
    let unique: std::collections::HashSet<char> = big_text.chars().collect();

    eprintln!(
        "bench_diagnostic: 100x insert_char = {:?} ({:?}/keystroke), \
             paragraphs.clone() = {:?}, build_visual_rows (synthetic width) = {:?}, \
             expensive layout_width calls per wrap pass: before={} (one per char) \
             after={} (one per unique char) = {:.0}x fewer",
        insert_100_elapsed,
        insert_100_elapsed / 100,
        clone_elapsed,
        wrap_elapsed,
        occurrences,
        unique.len(),
        occurrences as f64 / unique.len() as f64,
    );

    assert!(insert_100_elapsed.as_secs() < 5);
}

#[test]
fn bench_diagnostic_row_cache_hit_vs_miss_on_large_heavily_formatted_document() {
    // Many-run document: compares a RowCache miss with a hit.
    let paragraph_count = 500;
    let runs_per_paragraph = 6;
    let mut paragraphs = Vec::with_capacity(paragraph_count);
    for i in 0..paragraph_count {
        let mut runs = Vec::with_capacity(runs_per_paragraph);
        for r in 0..runs_per_paragraph {
            runs.push(Run {
                text: format!("segment {i}-{r} of a heavily formatted line "),
                bold: r % 2 == 0,
                italic: r % 3 == 0,
                highlight: r % 4 == 0,
                highlight_color: if r % 4 == 0 {
                    "yellow".to_string()
                } else {
                    String::new()
                },
                size: 24,
                ..Run::default()
            });
        }
        paragraphs.push(Paragraph {
            list: None,
            runs: runs.into(),
            heading: 0,
            alignment: Alignment::default(),
            ..Default::default()
        });
    }
    let content: String = paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");

    let mut synthetic_width_of = |_: usize, _: usize, c: char| if c == ' ' { 4.0 } else { 8.4 };
    let lines = document_lines(&content);

    // (1) Cache MISS: the full rebuild render() pays without a cached
    // row table — clone paragraphs, collect per-line chars, word-wrap.
    let t0 = Instant::now();
    let _miss_paragraphs = paragraphs.clone();
    let _miss_line_chars: Vec<Vec<char>> = lines.iter().map(|l| l.chars().collect()).collect();
    let _miss_rows = build_visual_rows(&lines, usable_wrap_width(800.0), &mut synthetic_width_of);
    let miss_elapsed = t0.elapsed();

    // (2) Cache HIT: the same data, but already `Rc`-wrapped the way
    // `RowCache` stores it — a hit is just cloning these 5 handles.
    let rc_paragraphs = Rc::new(paragraphs.clone());
    let rc_lines = Rc::new(lines.clone());
    let rc_line_chars: Rc<Vec<Vec<char>>> =
        Rc::new(lines.iter().map(|l| l.chars().collect()).collect());
    let rc_rows = Rc::new(build_visual_rows(
        &lines,
        usable_wrap_width(800.0),
        &mut synthetic_width_of,
    ));
    let t1 = Instant::now();
    let _hit_paragraphs = rc_paragraphs.clone();
    let _hit_lines = rc_lines.clone();
    let _hit_line_chars = rc_line_chars.clone();
    let _hit_rows = rc_rows.clone();
    let hit_elapsed = t1.elapsed();

    eprintln!(
        "bench_diagnostic_row_cache: {} paragraphs x {} runs each ({} bytes) — \
             cache MISS (full rebuild) = {:?}, cache HIT (Rc clones) = {:?}, {:.0}x faster on hit",
        paragraph_count,
        runs_per_paragraph,
        content.len(),
        miss_elapsed,
        hit_elapsed,
        miss_elapsed.as_nanos() as f64 / (hit_elapsed.as_nanos().max(1) as f64),
    );

    assert!(
        hit_elapsed < miss_elapsed,
        "a cache hit must be cheaper than a full rebuild"
    );
}

// ── row_cache_is_valid ─────────────────────

fn test_row_cache(tab_id: usize, content_version: u64, viewport_width: f32, zoom: f32) -> RowCache {
    RowCache {
        invisibility: false,
        fold_version: 0,
        tab_id,
        content_version,
        viewport_width_bits: viewport_width.to_bits(),
        zoom_bits: zoom.to_bits(),
        // These helpers predate the setting; 1.0 is the "spacing never
        // touched" case they were all written against.
        line_spacing_bits: 1.0f32.to_bits(),
        text: Default::default(),
        line_starts: vec![0],
        note_ids: Default::default(),
        facts: Vec::new(),
        rows: Rc::new(Vec::new()),
        paragraphs: Rc::new(Vec::new()),
        display_to_wrap: Rc::new(Vec::new()),
        wrap_to_display: Rc::new(Vec::new()),
        wrap_key: crate::editor::layout::WrapKey {
            wrap_width_px: viewport_width,
            zoom,
            normal_size_px: 14.0,
            body_font: FONT_FAMILY.to_string(),
        },
        pictures: Rc::new(Vec::new()),
    }
}

// ── invisibility mode ────────────────────────────────────────────────────

/// (invisibility, heading, highlighted, bold, size, cite_size)
#[test]
fn test_invisibility_keeps_highlights_and_every_card_style() {
    const CITE: u16 = 26; // settings.conf cite_size=13pt

    // Off: nothing is ever hidden.
    assert!(!run_is_hidden(false, 0, false, false, 0, CITE));

    // Plain body text hides.
    assert!(run_is_hidden(true, 0, false, false, 0, CITE));
    // Highlighted text stays.
    assert!(!run_is_hidden(true, 0, true, false, 0, CITE));

    // Pocket/Hat/Block/Tag are heading levels 1..4 — all stay, whole line.
    for heading in 1..=4 {
        assert!(
            !run_is_hidden(true, heading, false, false, 0, CITE),
            "heading {heading} hidden"
        );
    }

    // Cite: bold at the configured cite size.
    assert!(!run_is_hidden(true, 0, false, true, CITE, CITE));
    // Emphasis is bold at body size (0 = inherit) and is *not* a cite.
    assert!(run_is_hidden(true, 0, false, true, 0, CITE));
    // Bold at some other explicit size is not a cite either.
    assert!(run_is_hidden(true, 0, false, true, 52, CITE));
    // Cite size without bold is not a cite.
    assert!(run_is_hidden(true, 0, false, false, CITE, CITE));
}

fn run_plain(text: &str) -> Run {
    Run {
        text: text.into(),
        ..Run::default()
    }
}

fn para_plain(text: &str) -> Paragraph {
    Paragraph {
        list: None,
        runs: vec![run_plain(text)].into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    }
}

fn hl_run(text: &str) -> Run {
    Run {
        text: text.into(),
        highlight: true,
        highlight_color: "yellow".into(),
        ..Run::default()
    }
}

fn no_folds(paragraphs: &[Paragraph]) -> Vec<bool> {
    vec![false; paragraphs.len()]
}

/// What "collapse every heading" produces: each body paragraph hidden.
fn all_body_folded(paragraphs: &[Paragraph]) -> Vec<bool> {
    paragraphs.iter().map(|p| p.heading == 0).collect()
}

fn card_para(text: &str, heading: u8) -> Paragraph {
    Paragraph {
        list: None,
        runs: vec![run_plain(text)].into(),
        heading,
        alignment: Alignment::default(),
        ..Default::default()
    }
}

/// Fold leaves every card-style line and hides every body paragraph — the
/// document's outline, Word's collapse-under-headings.
#[test]
fn test_fold_hides_body_and_keeps_every_heading_level() {
    let paragraphs = vec![
        card_para("pocket", 1),
        para_plain("body under pocket"),
        card_para("hat", 2),
        para_plain("body under hat"),
        card_para("block", 3),
        card_para("tag", 4),
        para_plain("body under tag"),
    ];
    let rows: Vec<(usize, usize, usize)> =
        (0..paragraphs.len()).map(|i| (i, 0usize, 1usize)).collect();

    let hidden = hidden_wrap_rows(&rows, &paragraphs, false, 26, &all_body_folded(&paragraphs));
    assert_eq!(hidden, vec![false, true, false, true, false, false, true]);

    // Off, nothing folds.
    assert_eq!(
        hidden_wrap_rows(&rows, &paragraphs, false, 26, &no_folds(&paragraphs)),
        vec![false; 7]
    );
}

/// Fold is the coarser rule: a folded body row goes even if it holds
/// highlighted text that invisibility mode would have kept.
#[test]
fn test_fold_hides_body_rows_that_invisibility_would_keep() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![hl_run("highlighted body")].into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    }];
    let rows = vec![(0usize, 0usize, 16usize)];

    // Invisibility alone keeps it (it is highlighted)...
    assert_eq!(
        hidden_wrap_rows(&rows, &paragraphs, true, 26, &no_folds(&paragraphs)),
        vec![false]
    );
    // ...but folding hides it regardless.
    assert_eq!(
        hidden_wrap_rows(&rows, &paragraphs, true, 26, &all_body_folded(&paragraphs)),
        vec![true]
    );
}

#[test]
fn test_hidden_wrap_rows_marks_only_fully_hidden_rows() {
    let paragraphs = vec![
        // 0: body text with a highlight in it — stays.
        Paragraph {
            list: None,
            runs: vec![run_plain("plain "), hl_run("read this")].into(),
            heading: 0,
            alignment: Alignment::default(),
            ..Default::default()
        },
        // 1: body text with nothing marked — goes.
        para_plain("unread body text"),
        // 2: a Tag line — stays whole.
        Paragraph {
            list: None,
            runs: vec![run_plain("a tag")].into(),
            heading: 4,
            alignment: Alignment::default(),
            ..Default::default()
        },
    ];
    let rows = vec![(0usize, 0usize, 15usize), (1, 0, 16), (2, 0, 5)];

    let hidden = hidden_wrap_rows(&rows, &paragraphs, true, 26, &no_folds(&paragraphs));
    assert_eq!(hidden, vec![false, true, false]);

    // Off, nothing hides.
    assert_eq!(
        hidden_wrap_rows(&rows, &paragraphs, false, 26, &no_folds(&paragraphs)),
        vec![false; 3]
    );
}

/// Only the runs actually on a row decide it: a highlight later in a
/// wrapped paragraph must not keep an earlier all-plain row visible.
#[test]
fn test_hidden_wrap_rows_judges_each_wrapped_row_separately() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![run_plain("aaaaa"), hl_run("bbbbb")].into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    }];
    // Row 0 covers only the plain run, row 1 only the highlighted one.
    let rows = vec![(0usize, 0usize, 5usize), (0, 5, 10)];
    assert_eq!(
        hidden_wrap_rows(&rows, &paragraphs, true, 26, &no_folds(&paragraphs)),
        vec![true, false]
    );
}

#[test]
fn test_hidden_rows_get_no_display_slot() {
    let paragraphs = vec![para_plain("a"), para_plain("b"), para_plain("c")];
    let rows = vec![(0usize, 0usize, 1usize), (1, 0, 1), (2, 0, 1)];

    let (display_to_wrap, wrap_to_display) = expand_rows_for_display(
        &rows,
        &paragraphs,
        1.0,
        &[false, true, false],
        14.0,
        1.0,
        f32::INFINITY,
        &para_facts(&paragraphs, 1.0, 14.0, 1.0, None),
    );

    let n = ROW_SUBDIVISIONS;
    assert_eq!(display_to_wrap.len(), 2 * n);
    assert_eq!(
        display_to_wrap
            .iter()
            .flatten()
            .copied()
            .collect::<Vec<_>>(),
        vec![0, 2]
    );
    assert_eq!(display_to_wrap[n - 1], Some(0));
    assert_eq!(display_to_wrap[2 * n - 1], Some(2));
    // ...and the hidden row points at where the next visible one landed,
    // so scroll-to-cursor still resolves.
    assert_eq!(wrap_to_display, vec![n - 1, n, 2 * n - 1]);
}

// ── read mode pagination ─────────────────────────────────────────────────
#[test]
fn read_pages_cover_every_row_once_and_never_split_a_line() {
    // Lines 1 to 9 slots tall: blank slots, then the text.
    let mut rows = Vec::new();
    for line in 0..200usize {
        rows.extend(vec![None; (line * 7) % 9]);
        rows.push(Some(line));
    }
    for per_page in [9, 10, 23, 64, 5000] {
        let starts = page_starts(&rows, per_page);
        assert_eq!(starts[0], 0);
        let ends = starts[1..].iter().copied().chain([rows.len()]);
        for (&start, end) in starts.iter().zip(ends) {
            assert!(start < end && end - start <= per_page, "{per_page}");
            assert!(rows[end - 1].is_some(), "a page ended inside a line");
        }
    }
}
#[test]
fn a_line_taller_than_a_page_is_split_and_short_documents_are_one_page() {
    let mut rows = vec![Some(0)];
    rows.extend([None; 24]);
    rows.push(Some(1));
    // The tall line starts its own page, then fills pages to its end.
    assert_eq!(page_starts(&rows, 10), [0, 1, 11, 21]);
    assert_eq!(page_starts(&rows, 0).len(), rows.len());
    assert_eq!(page_starts(&[Some(0)], 10), [0]);
    assert_eq!(page_starts(&[], 10), [0]);
    assert_eq!(page_starts(&[Some(0); 20], 10), [0, 10]);
}

// ── spell cache ──────────────────────────────────────────────────────────

#[test]
fn test_spell_cache_returns_same_allocation_on_hit() {
    let cache = Rc::new(RefCell::new(SpellCache::default()));
    let dict = HashSet::new();
    let first = spell_ranges_cached(&cache, "hello wrold", &dict);
    let second = spell_ranges_cached(&cache, "hello wrold", &dict);
    assert_eq!(*first, vec![(6, 11)]);
    // Same `Rc`, i.e. the second call didn't re-run the checker.
    assert!(Rc::ptr_eq(&first, &second));
    assert_eq!(cache.borrow().entries.len(), 1);
}

#[test]
fn test_spell_cache_keyed_on_line_text_not_position() {
    let cache = Rc::new(RefCell::new(SpellCache::default()));
    let dict = HashSet::new();
    spell_ranges_cached(&cache, "hello wrold", &dict);
    spell_ranges_cached(&cache, "a different line", &dict);
    // Editing one line must not evict the other — that's the whole reason
    // this is keyed on text rather than on `content_version`.
    assert_eq!(cache.borrow().entries.len(), 2);
    assert!(cache.borrow().entries.contains_key("hello wrold"));
}

#[test]
fn test_spell_cache_invalidated_by_user_dictionary_growth() {
    let cache = Rc::new(RefCell::new(SpellCache::default()));
    let mut dict = HashSet::new();

    let before = spell_ranges_cached(&cache, "hello wrold", &dict);
    assert_eq!(*before, vec![(6, 11)]);

    dict.insert("wrold".to_string());
    let after = spell_ranges_cached(&cache, "hello wrold", &dict);
    assert!(
        after.is_empty(),
        "squiggle should clear after Add to Dictionary"
    );
}

#[test]
fn test_row_cache_is_valid_when_everything_matches() {
    let cache = test_row_cache(1, 5, 800.0, 1.0);
    assert!(row_cache_is_valid_for(
        &cache, 1, 5, 800.0, 1.0, 1.0, false, false, 0
    ));
}

#[test]
fn test_row_cache_is_valid_false_when_tab_id_differs() {
    let cache = test_row_cache(1, 5, 800.0, 1.0);
    assert!(!row_cache_is_valid_for(
        &cache, 2, 5, 800.0, 1.0, 1.0, false, false, 0
    ));
}

#[test]
fn test_row_cache_is_valid_false_when_content_version_differs() {
    let cache = test_row_cache(1, 5, 800.0, 1.0);
    assert!(!row_cache_is_valid_for(
        &cache, 1, 6, 800.0, 1.0, 1.0, false, false, 0
    ));
}

#[test]
fn test_row_cache_survives_a_width_change_while_the_divider_is_dragging() {
    let cache = test_row_cache(1, 5, 800.0, 1.0);
    assert!(!row_cache_is_valid_for(
        &cache, 1, 5, 640.0, 1.0, 1.0, false, false, 0
    ));
    assert!(row_cache_is_valid_for(
        &cache, 1, 5, 640.0, 1.0, 1.0, true, false, 0
    ));
}

/// Dragging must not make the cache accept a *different document* or a
/// stale edit — only a different width.
#[test]
fn test_dragging_still_invalidates_on_content_or_tab_change() {
    let cache = test_row_cache(1, 5, 800.0, 1.0);
    assert!(
        !row_cache_is_valid_for(&cache, 2, 5, 640.0, 1.0, 1.0, true, false, 0),
        "wrong tab accepted"
    );
    assert!(
        !row_cache_is_valid_for(&cache, 1, 6, 640.0, 1.0, 1.0, true, false, 0),
        "stale content accepted"
    );
    assert!(
        !row_cache_is_valid_for(&cache, 1, 5, 640.0, 1.25, 1.0, true, false, 0),
        "stale zoom accepted"
    );
}

#[test]
fn test_row_cache_is_valid_false_when_viewport_width_differs() {
    // A window resize must invalidate the cache — the old wrap width no
    // longer matches where lines should actually break.
    let cache = test_row_cache(1, 5, 800.0, 1.0);
    assert!(!row_cache_is_valid_for(
        &cache, 1, 5, 801.0, 1.0, 1.0, false, false, 0
    ));
}

#[test]
fn test_row_cache_is_valid_false_when_zoom_differs() {
    let cache = test_row_cache(1, 5, 800.0, 1.0);
    assert!(!row_cache_is_valid_for(
        &cache, 1, 5, 800.0, 1.25, 1.0, false, false, 0
    ));
}

// ── slot_count_for_paragraph / expand_rows_for_display ────────────────────
// card-style row overlap

fn plain_paragraph() -> Paragraph {
    Paragraph {
        list: None,
        runs: vec![Run::default()].into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    }
}

fn pocket_paragraph() -> Paragraph {
    // Mirrors AppState::apply_card_style(CardStyleKind::Pocket): bold +
    // FontSize(52 half-points = 26px) + Box(true), heading level 1.
    Paragraph {
        list: None,
        runs: vec![Run {
            size: 52,
            bold: true,
            box_format: true,
            ..Run::default()
        }]
        .into(),
        heading: 1,
        alignment: Alignment::default(),
        ..Default::default()
    }
}

#[test]
fn test_line_height_tracks_normal_size_not_the_stale_14px_reference() {
    let default_normal_size_px = 22.0 / 2.0; // AppState::new's normal_text_size_half_points
    assert!(line_height_px(default_normal_size_px, 1.0) < LINE_HEIGHT_PX);
    // And it keeps scaling in both directions with the configured size,
    // rather than flooring at the old hardcoded reference.
    assert!(line_height_px(9.0, 1.0) < line_height_px(default_normal_size_px, 1.0));
    assert!(line_height_px(default_normal_size_px, 1.0) < line_height_px(18.0, 1.0));
}

// `normal_size_px: 14.0` matches `FONT_SIZE_PX`.
#[test]
fn test_slot_count_plain_paragraph_is_one_slot() {
    assert_eq!(
        slot_count_for_paragraph(Some(&plain_paragraph()), 1.0, 14.0, 1.0),
        ROW_SUBDIVISIONS
    );
}

#[test]
fn test_slot_count_no_paragraph_data_is_one_slot() {
    // A brand-new tab has no parsed paragraphs yet — must not panic or
    // under/over-count when formatting data is simply absent.
    assert_eq!(
        slot_count_for_paragraph(None, 1.0, 14.0, 1.0),
        ROW_SUBDIVISIONS
    );
}

#[test]
fn test_slot_count_pocket_needs_multiple_slots() {
    // 26px font (~1.86x LINE_HEIGHT_PX/FONT_SIZE_PX ratio) plus the box's
    // padding/border comfortably needs more than one 20px slot.
    let slots = slot_count_for_paragraph(Some(&pocket_paragraph()), 1.0, 14.0, 1.0);
    assert!(
        slots > ROW_SUBDIVISIONS,
        "expected Pocket line to need more than one line, got {slots}"
    );
}

#[test]
fn test_slot_count_scales_with_zoom() {
    // CARD_BOX_EXTRA_PX doesn't scale with zoom, so at very low zoom it
    // dominates and needs relatively more slots than at 1x.
    let at_1x = slot_count_for_paragraph(Some(&pocket_paragraph()), 1.0, 14.0, 1.0);
    let at_half = slot_count_for_paragraph(Some(&pocket_paragraph()), 0.5, 14.0, 1.0);
    assert!(at_half >= at_1x);
}

#[test]
fn test_slot_count_tag_needs_only_one_slot() {
    let para = Paragraph {
        list: None,
        runs: vec![Run {
            size: 26,
            bold: true,
            ..Run::default()
        }]
        .into(),
        heading: 4,
        alignment: Alignment::default(),
        ..Default::default()
    };
    assert_eq!(
        slot_count_for_paragraph(Some(&para), 1.0, 14.0, 1.0),
        ROW_SUBDIVISIONS
    );
}

/// Use the real 11px default: at 14px the rounding hides the problem.
#[test]
fn test_slot_count_tag_needs_only_one_slot_at_the_real_default_normal_size() {
    let para = Paragraph {
        list: None,
        runs: vec![Run {
            size: 26,
            bold: true,
            ..Run::default()
        }]
        .into(),
        heading: 4,
        alignment: Alignment::default(),
        ..Default::default()
    };
    assert_eq!(
        slot_count_for_paragraph(Some(&para), 1.0, 11.0, 1.0),
        ROW_SUBDIVISIONS
    );
}

#[test]
fn test_slot_count_cite_needs_only_one_slot_at_the_real_default_normal_size() {
    let para = Paragraph {
        list: None,
        runs: vec![Run {
            size: 26,
            bold: true,
            style: Some(crate::docx_parser::CardStyle::Cite),
            ..Run::default()
        }]
        .into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    };
    assert_eq!(
        slot_count_for_paragraph(Some(&para), 1.0, 11.0, 1.0),
        ROW_SUBDIVISIONS
    );
}

#[test]
fn test_slot_count_heading_without_box_still_oversized() {
    let para = Paragraph {
        list: None,
        runs: vec![Run::default()].into(),
        heading: 1,
        alignment: Alignment::default(),
        ..Default::default()
    };
    let slots = slot_count_for_paragraph(Some(&para), 1.0, 14.0, 1.0);
    assert!(
        slots > ROW_SUBDIVISIONS && slots <= 2 * ROW_SUBDIVISIONS,
        "got {slots}"
    );
}

#[test]
fn test_slot_count_emphasis_boxed_alone_does_not_reserve_extra_slots() {
    let para = Paragraph {
        list: None,
        runs: vec![
            Run::default(),
            Run {
                text: "word".into(),
                emphasis: true,
                emphasis_boxed: true,
                ..Run::default()
            },
            Run::default(),
        ]
        .into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    };
    let slots = slot_count_for_paragraph(Some(&para), 1.0, 11.0, 1.0);
    assert!(
        slots > ROW_SUBDIVISIONS,
        "the box needs clearance, got {slots}"
    );
    assert!(
        slots < 2 * ROW_SUBDIVISIONS,
        "but never a whole extra line, got {slots}"
    );
}

#[test]
fn test_slot_count_emphasis_size_bump_does_not_inflate_paragraph_slots() {
    let para = Paragraph {
        list: None,
        runs: vec![
            Run::default(),
            Run {
                text: "word".into(),
                emphasis: true,
                size: 24,
                ..Run::default()
            },
            Run::default(),
        ]
        .into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    };
    let plain = slot_count_for_paragraph(Some(&plain_paragraph()), 1.0, 11.0, 1.0);
    let slots = slot_count_for_paragraph(Some(&para), 1.0, 11.0, 1.0);
    assert!(
        slots < plain + ROW_SUBDIVISIONS,
        "one emphasized word must not cost a whole line: {slots} vs plain {plain}"
    );
}

#[test]
fn test_expand_rows_for_display_plain_rows_are_untouched() {
    let rows = vec![(0, 0, 5), (1, 0, 5)];
    let paragraphs = vec![plain_paragraph(), plain_paragraph()];
    let (display_to_wrap, wrap_to_display) = expand_rows_for_display(
        &rows,
        &paragraphs,
        1.0,
        &vec![false; rows.len()],
        14.0,
        1.0,
        f32::INFINITY,
        &para_facts(&paragraphs, 1.0, 14.0, 1.0, None),
    );
    // Two ordinary lines, each one line tall — ROW_SUBDIVISIONS slots
    // apiece, content in the last slot of its own group.
    let n = ROW_SUBDIVISIONS;
    assert_eq!(display_to_wrap.len(), 2 * n);
    assert_eq!(display_to_wrap[n - 1], Some(0));
    assert_eq!(display_to_wrap[2 * n - 1], Some(1));
    assert_eq!(
        display_to_wrap.iter().flatten().count(),
        2,
        "no extra content rows"
    );
    assert_eq!(wrap_to_display, vec![n - 1, 2 * n - 1]);
}

#[test]
fn scroll_extent_reaches_last_display_slot() {
    use crate::editor::geometry::max_scroll_for_display_rows;

    // Wrapped content, a large-font line, and a hidden row must all use
    // the rendered slot count, not the number of wrapped rows.
    let rows = vec![(0, 0, 2), (0, 2, 5), (1, 0, 5), (2, 0, 5)];
    let paragraphs = vec![pocket_paragraph(), plain_paragraph(), plain_paragraph()];
    for zoom in [0.5, 1.0, 2.0] {
        for spacing in [0.8, 1.0, 2.0] {
            let (display, wrap) = expand_rows_for_display(
                &rows,
                &paragraphs,
                zoom,
                &[false, false, true, false],
                14.0,
                spacing,
                f32::INFINITY,
                &para_facts(&paragraphs, zoom, 14.0, spacing, None),
            );
            let slot = row_slot_px(14.0, spacing, zoom);
            let line = line_height_px(14.0, spacing) * zoom;
            let viewport = line * 2.5;
            let max_y = max_scroll_for_display_rows(&display, slot, viewport);
            let last_bottom = (wrap[3] + 1) as f32 * slot;
            assert!((max_y + viewport - last_bottom).abs() < 0.001);
            assert_eq!(
                max_scroll_for_display_rows(&display, slot, last_bottom * 2.0),
                0.0
            );
            assert_eq!(max_scroll_for_display_rows(&[], slot, viewport), 0.0);
        }
    }
}

#[test]
fn test_expand_rows_for_display_inserts_spacers_before_oversized_row() {
    let rows = vec![(0, 0, 5), (1, 0, 5)];
    let paragraphs = vec![pocket_paragraph(), plain_paragraph()];
    let slots = slot_count_for_paragraph(Some(&pocket_paragraph()), 1.0, 14.0, 1.0);
    let plain = slot_count_for_paragraph(Some(&plain_paragraph()), 1.0, 14.0, 1.0);
    let (display_to_wrap, wrap_to_display) = expand_rows_for_display(
        &rows,
        &paragraphs,
        1.0,
        &vec![false; rows.len()],
        14.0,
        1.0,
        f32::INFINITY,
        &para_facts(&paragraphs, 1.0, 14.0, 1.0, None),
    );

    let mut expected = std::iter::repeat_n(None, slots - 1).collect::<Vec<_>>();
    expected.push(Some(0));
    expected.extend(std::iter::repeat_n(None, plain - 1));
    expected.push(Some(1));
    assert_eq!(display_to_wrap, expected);
    assert!(
        slots > plain,
        "the Pocket line must reserve more than a plain one"
    );

    // Each row's content sits in the last of its own reserved slots.
    assert_eq!(wrap_to_display, vec![slots - 1, slots + plain - 1]);
}

// ── line spacing setting ─────────────────────────────────────────────────

/// The whole point of the setting: spacing multiplies row height, and 1.0
/// reproduces exactly what shipped before it existed.
#[test]
fn line_spacing_scales_row_height_and_one_is_the_old_behaviour() {
    assert_eq!(line_height_px(11.0, 1.0), 11.0 * LINE_HEIGHT_RATIO);
    assert_eq!(line_height_px(11.0, 2.0), line_height_px(11.0, 1.0) * 2.0);
    assert!(line_height_px(11.0, 0.8) < line_height_px(11.0, 1.0));
}

#[test]
fn tighter_line_spacing_reserves_more_slots_for_an_oversized_line() {
    let single = slot_count_for_paragraph(Some(&pocket_paragraph()), 1.0, 11.0, 1.0);
    let tight = slot_count_for_paragraph(Some(&pocket_paragraph()), 1.0, 11.0, 0.5);
    let loose = slot_count_for_paragraph(Some(&pocket_paragraph()), 1.0, 11.0, 2.0);
    assert!(
        tight > single,
        "half spacing must need more slots, got {tight} vs {single}"
    );
    assert!(
        loose < single,
        "double spacing must need fewer slots, got {loose} vs {single}"
    );
}

#[test]
fn row_cache_invalidates_when_line_spacing_changes() {
    let cache = test_row_cache(1, 5, 800.0, 1.0);
    assert!(row_cache_is_valid_for(
        &cache, 1, 5, 800.0, 1.0, 1.0, false, false, 0
    ));
    assert!(!row_cache_is_valid_for(
        &cache, 1, 5, 800.0, 1.0, 1.5, false, false, 0
    ));
}

// ── document scrollbar ──────────────────────────────────────────────────

/// The thumb must span the track exactly.
#[test]
fn scrollbar_thumb_spans_the_whole_track() {
    let (viewport, content) = (400.0f32, 2000.0f32);
    let max_scroll = content - viewport;

    let top =
        crate::editor::geometry::scrollbar_geometry(viewport, content, 0.0, SCROLLBAR_MIN_THUMB_PX);
    assert_eq!(top.thumb_top, 0.0);

    let bottom = crate::editor::geometry::scrollbar_geometry(
        viewport,
        content,
        max_scroll,
        SCROLLBAR_MIN_THUMB_PX,
    );
    assert!(
        (bottom.thumb_top + bottom.thumb_h - viewport).abs() < 0.01,
        "fully scrolled thumb must end at the track's bottom: {} + {} vs {viewport}",
        bottom.thumb_top,
        bottom.thumb_h
    );

    let middle = crate::editor::geometry::scrollbar_geometry(
        viewport,
        content,
        max_scroll / 2.0,
        SCROLLBAR_MIN_THUMB_PX,
    );
    assert!((middle.thumb_top - bottom.thumb_top / 2.0).abs() < 0.01);
}

/// Thumb size tracks how much of the document is on screen.
#[test]
fn scrollbar_thumb_is_proportional_to_the_visible_fraction() {
    let short =
        crate::editor::geometry::scrollbar_geometry(400.0, 800.0, 0.0, SCROLLBAR_MIN_THUMB_PX);
    let long =
        crate::editor::geometry::scrollbar_geometry(400.0, 8000.0, 0.0, SCROLLBAR_MIN_THUMB_PX);
    assert!(short.thumb_h > long.thumb_h);
    // Half the document visible -> half the track.
    assert!(
        (short.thumb_h - 200.0).abs() < 0.01,
        "got {}",
        short.thumb_h
    );
}

/// A very long document must not shrink the thumb to something
/// unclickable, and a short one must not overflow the track.
#[test]
fn scrollbar_thumb_is_clamped_at_both_ends() {
    let huge = crate::editor::geometry::scrollbar_geometry(
        400.0,
        1_000_000.0,
        0.0,
        SCROLLBAR_MIN_THUMB_PX,
    );
    assert!(
        huge.thumb_h >= SCROLLBAR_MIN_THUMB_PX,
        "got {}",
        huge.thumb_h
    );
    assert!(
        huge.travel > 0.0,
        "a floored thumb must still have room to move"
    );

    let barely =
        crate::editor::geometry::scrollbar_geometry(400.0, 401.0, 0.0, SCROLLBAR_MIN_THUMB_PX);
    assert!(
        barely.thumb_h <= 400.0,
        "thumb overflowed the track: {}",
        barely.thumb_h
    );
}

/// No divide-by-zero or NaN on degenerate frames.
#[test]
fn scrollbar_geometry_survives_a_document_that_fits_on_screen() {
    let exact =
        crate::editor::geometry::scrollbar_geometry(400.0, 400.0, 0.0, SCROLLBAR_MIN_THUMB_PX);
    assert_eq!(exact.thumb_top, 0.0);
    assert!(exact.thumb_h.is_finite() && exact.travel.is_finite());
}

#[test]
fn wrap_width_reserves_a_gutter_for_the_scrollbar() {
    let laid_out = usable_wrap_width(500.0);
    assert!(
        (laid_out - (500.0 - 32.0 - SCROLLBAR_GUTTER_PX)).abs() < 0.01,
        "got {laid_out}"
    );
    // Still unbounded before first layout, and the gutter must not push a
    // narrow-but-real viewport into the sentinel by accident.
    assert_eq!(usable_wrap_width(0.0), f32::MAX);
}

/// The fade holds at full opacity, then eases down, and never leaves the
/// legal 0..=1 range at any point on the curve.
#[test]
fn scrollbar_fade_holds_then_fades() {
    assert_eq!(scrollbar_fade_opacity(0.0), 1.0);
    assert_eq!(scrollbar_fade_opacity(0.5), 1.0, "still inside the hold");
    assert!((scrollbar_fade_opacity(1.0) - SCROLLBAR_IDLE_OPACITY).abs() < 0.001);

    let mut prev = 1.0;
    for i in 0..=100 {
        let v = scrollbar_fade_opacity(i as f32 / 100.0);
        assert!((0.0..=1.0).contains(&v), "opacity {v} out of range");
        assert!(
            v <= prev + 0.001,
            "fade must not brighten: {v} after {prev}"
        );
        prev = v;
    }
}

// ── painted line box vs reserved row pitch ──────────────────────────────

/// The painted line box must fit the reserved row, or highlights cover the line above.
#[test]
fn painted_line_box_never_exceeds_the_row_pitch_reserved_for_it() {
    for &font_px in &[8.0f32, 9.0, 11.0, 12.0, 14.0, 16.0, 24.0, 26.0] {
        let pitch = line_height_px(font_px, 1.0);
        let painted = text_line_box_px(font_px);
        assert!(
            painted <= pitch,
            "{font_px}px: painted {painted}px must fit the {pitch}px row"
        );
        // GPUI rounds the resolved line height to whole pixels; the value
        // we hand it must still fit after that rounding.
        assert!(
            painted.round() <= pitch,
            "{font_px}px: {painted}px rounds past the {pitch}px row"
        );
    }
}

/// Same, for whole paragraphs of every shape.
#[test]
fn every_paragraph_shape_paints_inside_its_reserved_row() {
    let highlighted = |size: u16| Paragraph {
        list: None,
        runs: vec![
            Run::default(),
            Run {
                text: "X".into(),
                size,
                highlight: true,
                ..Run::default()
            },
        ]
        .into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    };

    let cases: Vec<(&str, Paragraph)> = vec![
        // Highlight_Cover.docx itself: plain default-size text, one
        // highlighted run, no sizes anywhere.
        ("plain highlighted", highlighted(0)),
        ("manually enlarged highlight", highlighted(52)),
        (
            "emphasis box",
            Paragraph {
                list: None,
                runs: vec![
                    Run::default(),
                    Run {
                        emphasis: true,
                        emphasis_boxed: true,
                        size: 24,
                        ..Run::default()
                    },
                ]
                .into(),
                heading: 0,
                alignment: Alignment::default(),
                ..Default::default()
            },
        ),
        ("pocket", pocket_paragraph()),
        (
            "tag",
            Paragraph {
                list: None,
                runs: vec![Run {
                    size: 26,
                    bold: true,
                    ..Run::default()
                }]
                .into(),
                heading: 4,
                alignment: Alignment::default(),
                ..Default::default()
            },
        ),
        (
            "cite",
            Paragraph {
                list: None,
                runs: vec![Run {
                    size: 26,
                    bold: true,
                    highlight: true,
                    style: Some(crate::docx_parser::CardStyle::Cite),
                    ..Run::default()
                }]
                .into(),
                heading: 0,
                alignment: Alignment::default(),
                ..Default::default()
            },
        ),
        ("plain", plain_paragraph()),
    ];

    for (name, para) in cases {
        let pitch = slot_count_for_paragraph(Some(&para), 1.0, 11.0, 1.0) as f32
            * row_slot_px(11.0, 1.0, 1.0);
        let painted = text_line_box_px(line_font_px(Some(&para), 1.0, 11.0));
        assert!(
            painted <= pitch,
            "{name}: paints {painted}px into a {pitch}px row"
        );
    }

    // A row with no paragraph data must still resolve to one ordinary line.
    assert!(text_line_box_px(line_font_px(None, 1.0, 11.0)) <= line_height_px(11.0, 1.0));
}

#[test]
fn gpui_default_golden_ratio_line_box_would_overlap_the_row_above() {
    const GPUI_DEFAULT_LINE_HEIGHT: f32 = 1.618_034; // gpui `phi()`
    let pitch = line_height_px(11.0, 1.0);
    let gpui_default = (11.0 * GPUI_DEFAULT_LINE_HEIGHT).round();
    assert!(
        gpui_default > pitch + 2.0,
        "expected the untamed default to overflow by >2px, got {gpui_default} vs {pitch}"
    );
    assert!(
        text_line_box_px(11.0) < gpui_default,
        "the fix must shrink it"
    );
}

// ── line-spacing continuity and overlap ──

fn painted_height_px(para: &Paragraph, zoom: f32, normal_size_px: f32) -> f32 {
    let run_max_px = para
        .runs
        .iter()
        .filter(|r| r.size > 0)
        .map(|r| r.size as f32 / 2.0 * zoom)
        .fold(0.0_f32, f32::max);
    let heading_px = heading_font_size_px(para.heading, zoom).unwrap_or(0.0);
    let font_px = if run_max_px > 0.0 {
        run_max_px
    } else {
        heading_px
    }
    .max(normal_size_px * zoom);
    let has_box = para.runs.iter().any(|r| r.box_format);
    font_px * LINE_HEIGHT_RATIO + if has_box { CARD_BOX_EXTRA_PX } else { 0.0 }
}

/// Height `expand_rows_for_display` actually reserves for that paragraph:
/// its slot count times the height of one `uniform_list` row.
fn reserved_height_px(para: &Paragraph, zoom: f32, normal_size_px: f32) -> f32 {
    slot_count_for_paragraph(Some(para), zoom, normal_size_px, 1.0) as f32
        * row_slot_px(normal_size_px, 1.0, zoom)
}

#[test]
fn font_sizes_twelve_to_twentytwo_no_longer_all_get_the_same_line_height() {
    let heights: Vec<usize> = (12..=22)
        .map(|pt| {
            let para = Paragraph {
                list: None,
                runs: vec![Run {
                    size: pt * 2,
                    ..Run::default()
                }]
                .into(),
                heading: 0,
                alignment: Alignment::default(),
                ..Default::default()
            };
            slot_count_for_paragraph(Some(&para), 1.0, 11.0, 1.0)
        })
        .collect();

    let distinct: std::collections::BTreeSet<_> = heights.iter().copied().collect();
    assert!(
        distinct.len() >= 4,
        "12-22pt must span several row heights, got {distinct:?} from {heights:?}"
    );
    // Monotonic: a bigger font never reserves less room than a smaller one.
    assert!(
        heights.windows(2).all(|w| w[0] <= w[1]),
        "not monotonic: {heights:?}"
    );
    // And no single step may be a whole line — that is the "harsh" jump.
    assert!(
        heights.windows(2).all(|w| w[1] - w[0] < ROW_SUBDIVISIONS),
        "a step of a full line remains: {heights:?}"
    );
}

#[test]
fn emphasis_box_at_size_twelve_has_clearance_from_the_line_above() {
    let para = Paragraph {
        list: None,
        runs: vec![
            Run::default(),
            Run {
                text: "word".into(),
                emphasis: true,
                emphasis_boxed: true,
                size: 24,
                ..Run::default()
            },
            Run::default(),
        ]
        .into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    };
    let pitch = reserved_height_px(&para, 1.0, 11.0);
    let painted = painted_height_px(&para, 1.0, 11.0);
    assert!(
        pitch >= painted + EMPHASIS_BOX_EXTRA_PX,
        "box needs {EMPHASIS_BOX_EXTRA_PX}px clearance: pitch {pitch}px vs painted {painted}px"
    );
}

#[test]
fn emphasis_run_no_longer_paints_past_the_row_reserved_for_it() {
    let para = Paragraph {
        list: None,
        runs: vec![
            Run::default(),
            Run {
                size: 52,
                emphasis: true,
                highlight: true,
                ..Run::default()
            },
        ]
        .into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    };
    assert!(reserved_height_px(&para, 1.0, 11.0) >= painted_height_px(&para, 1.0, 11.0));
}

/// Known and deliberate: Cite, and boxed Tag, can paint past their reservation; reserving for them
/// would change every Tag/Cite layout.
#[test]
fn cite_and_boxed_tag_still_paint_past_their_reservation() {
    let cite = Paragraph {
        list: None,
        runs: vec![
            Run::default(),
            Run {
                size: 26,
                bold: true,
                highlight: true,
                style: Some(crate::docx_parser::CardStyle::Cite),
                ..Run::default()
            },
        ]
        .into(),
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    };
    assert!(
        painted_height_px(&cite, 1.0, 11.0) > reserved_height_px(&cite, 1.0, 11.0),
        "Cite exclusion still lets the run overflow"
    );

    let boxed_tag = Paragraph {
        list: None,
        runs: vec![Run {
            size: 26,
            bold: true,
            box_format: true,
            ..Run::default()
        }]
        .into(),
        heading: 4,
        alignment: Alignment::default(),
        ..Default::default()
    };
    let overflow =
        painted_height_px(&boxed_tag, 1.0, 11.0) - reserved_height_px(&boxed_tag, 1.0, 11.0);
    assert!(
        overflow > CARD_BOX_EXTRA_PX - 1.0,
        "the whole box inset is still unreserved, got {overflow}px"
    );
}

// ── list marker rendering (non-GPUI pure logic only) ─────────────────────

#[test]
fn test_list_marker_text_bullets() {
    assert_eq!(list_marker_text(ListKind::BulletHollow, 1), "o");
}

#[test]
fn test_list_marker_text_number_formats() {
    assert_eq!(list_marker_text(ListKind::NumberDecimalDot, 3), "3.");
    assert_eq!(list_marker_text(ListKind::NumberDecimalParen, 3), "3)");
    assert_eq!(list_marker_text(ListKind::NumberUpperLetter, 3), "C.");
    assert_eq!(list_marker_text(ListKind::NumberLowerLetterDot, 3), "c.");
    assert_eq!(list_marker_text(ListKind::NumberLowerRoman, 3), "iii.");
    assert_eq!(list_marker_text(ListKind::NumberUpperRoman, 4), "IV.");
}

#[test]
fn test_to_letter_and_to_roman_ranges() {
    assert_eq!(to_letter(1), "a");
    assert_eq!(to_letter(26), "z");
    assert_eq!(to_roman(1), "i");
    assert_eq!(to_roman(9), "ix");
    assert_eq!(to_roman(40), "xl");
}

#[test]
fn test_list_item_ordinal_counts_within_contiguous_run() {
    let paragraphs = vec![
        Paragraph {
            runs: vec![Run {
                text: "a".into(),
                ..Run::default()
            }]
            .into(),
            list: Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
                marker: None,
            }),
            ..Paragraph::default()
        },
        Paragraph {
            runs: vec![Run {
                text: "b".into(),
                ..Run::default()
            }]
            .into(),
            list: Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
                marker: None,
            }),
            ..Paragraph::default()
        },
        Paragraph {
            runs: vec![Run {
                text: "not a list".into(),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        },
        Paragraph {
            runs: vec![Run {
                text: "c".into(),
                ..Run::default()
            }]
            .into(),
            list: Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
                marker: None,
            }),
            ..Paragraph::default()
        },
    ];
    assert_eq!(list_item_ordinal(&paragraphs, 0), 1);
    assert_eq!(list_item_ordinal(&paragraphs, 1), 2);
    // A fresh run after the non-list break restarts at 1.
    assert_eq!(list_item_ordinal(&paragraphs, 3), 1);
}

#[test]
fn test_list_item_ordinal_ignores_nested_levels() {
    let item = |level| Paragraph {
        runs: vec![Run {
            text: "x".into(),
            ..Run::default()
        }]
        .into(),
        list: Some(ListItem {
            kind: ListKind::NumberDecimalDot,
            level,
            marker: None,
        }),
        ..Paragraph::default()
    };
    let paragraphs = vec![item(0), item(1), item(1), item(0)];
    assert_eq!(list_item_ordinal(&paragraphs, 1), 1);
    assert_eq!(list_item_ordinal(&paragraphs, 2), 2);
    assert_eq!(list_item_ordinal(&paragraphs, 3), 2);
}

#[test]
fn test_list_item_ordinal_restarts_on_list_kind_change_with_no_break_between() {
    let paragraphs = vec![
        Paragraph {
            runs: vec![Run {
                text: "a".into(),
                ..Run::default()
            }]
            .into(),
            list: Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0,
                marker: None,
            }),
            ..Paragraph::default()
        },
        Paragraph {
            runs: vec![Run {
                text: "b".into(),
                ..Run::default()
            }]
            .into(),
            list: Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0,
                marker: None,
            }),
            ..Paragraph::default()
        },
        // Different kind, immediately adjacent — no non-list paragraph
        // between them, but this must still be a fresh run.
        Paragraph {
            runs: vec![Run {
                text: "c".into(),
                ..Run::default()
            }]
            .into(),
            list: Some(ListItem {
                kind: ListKind::NumberUpperRoman,
                level: 0,
                marker: None,
            }),
            ..Paragraph::default()
        },
    ];
    assert_eq!(list_item_ordinal(&paragraphs, 0), 1);
    assert_eq!(list_item_ordinal(&paragraphs, 1), 2);
    assert_eq!(list_item_ordinal(&paragraphs, 2), 1);
}

// ── multi-level marker cascade ──────────────────────────────────

#[test]
fn test_list_marker_text_for_level_0_matches_the_picked_style() {
    assert_eq!(
        list_marker_text(ListKind::BulletSolid.at_level(0), 1),
        list_marker_text(ListKind::BulletSolid, 1)
    );
    assert_eq!(
        list_marker_text(ListKind::NumberUpperRoman.at_level(0), 4),
        list_marker_text(ListKind::NumberUpperRoman, 4)
    );
}

#[test]
fn test_list_marker_text_for_level_cascades_regardless_of_level_0_style() {
    // Two different level-0 styles should converge to the same level-1/2 marker.
    assert_eq!(
        list_marker_text(ListKind::BulletCheckmark.at_level(1), 1),
        list_marker_text(ListKind::BulletSolid.at_level(1), 1),
    );
    assert_eq!(
        list_marker_text(ListKind::NumberUpperRoman.at_level(1), 3),
        list_marker_text(ListKind::NumberLowerLetterParen.at_level(1), 3),
    );
}

#[test]
fn test_list_marker_text_for_level_bullet_cascade_values() {
    assert_eq!(list_marker_text(ListKind::BulletSolid.at_level(1), 1), "o");
    assert_eq!(
        list_marker_text(ListKind::BulletSolid.at_level(2), 1),
        "\u{25aa}"
    );
    assert_eq!(
        list_marker_text(ListKind::BulletSolid.at_level(3), 1),
        "\u{2022}"
    );
    assert_eq!(list_marker_text(ListKind::BulletSolid.at_level(4), 1), "o");
}

#[test]
fn test_list_marker_text_for_level_number_cascade_values() {
    assert_eq!(
        list_marker_text(ListKind::NumberDecimalDot.at_level(1), 3),
        "c."
    );
    assert_eq!(
        list_marker_text(ListKind::NumberDecimalDot.at_level(2), 3),
        "iii."
    );
    assert_eq!(
        list_marker_text(ListKind::NumberDecimalDot.at_level(3), 3),
        "3."
    );
    assert_eq!(
        list_marker_text(ListKind::NumberUpperRoman.at_level(3), 3),
        "3."
    );
}

#[test]
fn test_line_col_from_mouse_position_accounts_for_list_gutter_width() {
    use gpui::{point, px, size, Bounds};
    let list_para = Paragraph {
        runs: vec![Run {
            text: "hello".into(),
            ..Run::default()
        }]
        .into(),
        list: Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
            marker: None,
        }),
        ..Paragraph::default()
    };
    let plain_para = Paragraph {
        runs: vec![Run {
            text: "hello".into(),
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let rows = vec![(0usize, 0usize, 5usize)];
    let display_to_wrap = vec![Some(0usize)];
    let content_bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(1000.0), px(1000.0)));
    // A click positioned past one gutter width but still within the
    // first character or two.
    let x = 16.0 + LIST_GUTTER_PX + 4.0;
    let position = point(px(x), px(0.0));

    let (_line, col_list) = line_col_from_mouse_position(
        position,
        content_bounds,
        0.0,
        &rows,
        &display_to_wrap,
        1.0,
        11.0,
        &[list_para],
        line_height_px(11.0, 1.0),
        FONT_FAMILY,
    );
    let (_line, col_plain) = line_col_from_mouse_position(
        position,
        content_bounds,
        0.0,
        &rows,
        &display_to_wrap,
        1.0,
        11.0,
        &[plain_para],
        line_height_px(11.0, 1.0),
        FONT_FAMILY,
    );
    assert!(
        col_list < col_plain,
        "list col {col_list} should be earlier than plain col {col_plain}"
    );
}

/// Guards against a per-character linear scan over runs.
#[test]
fn test_char_style_lookup_is_not_linear_in_run_count() {
    let runs: Vec<Run> = (0..5000)
        .map(|i| Run {
            text: "card".to_string(),
            size: if i % 2 == 0 { 22 } else { 0 },
            ..Run::default()
        })
        .collect();
    let para = Paragraph {
        runs: runs.into(),
        ..Paragraph::default()
    };
    let spans = crate::document_ops::paragraph_run_char_spans(&para);
    let started = std::time::Instant::now();
    let mut total = 0.0;
    for ci in 0..20_000 {
        total += effective_char_size_px(Some(&para), &spans, ci, 14.0, 1.0);
        let _ = crate::editor::style::effective_char_font(Some(&para), &spans, ci, FONT_FAMILY);
    }
    let elapsed = started.elapsed();
    // Even runs are 11px, odd runs fall back to the 14px body size.
    assert_eq!(total, 10_000.0 * 11.0 + 10_000.0 * 14.0);
    assert!(
        elapsed < std::time::Duration::from_millis(300),
        "20k lookups over 5k runs took {elapsed:?}"
    );
}

// ── incremental re-wrap ──────────────────────────────────────────────────

fn rewrap_paras(texts: &[&str]) -> (Vec<String>, Vec<Paragraph>) {
    let paras: Vec<Paragraph> = texts
        .iter()
        .map(|t| Paragraph {
            runs: vec![Run {
                text: t.to_string(),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        })
        .collect();
    (texts.iter().map(|t| t.to_string()).collect(), paras)
}

/// Re-wraps `new` reusing `old`'s rows, and checks the result is exactly
/// what a full re-wrap gives. Returns which lines had to be measured.
fn rewrap_and_compare(old: &[&str], new: &[&str]) -> Vec<usize> {
    let (old_lines, old_paras) = rewrap_paras(old);
    let (new_lines, new_paras) = rewrap_paras(new);
    let old_rows = build_visual_rows(&old_lines, 64.0, &mut |_, _, _| 8.0);
    let full = build_visual_rows(&new_lines, 64.0, &mut |_, _, _| 8.0);
    let mut measured = Vec::new();
    let reused = build_visual_rows_reusing(
        &new_lines,
        &new_paras,
        Some((&old_paras, &old_rows)),
        64.0,
        &mut |li, _, _| {
            if measured.last() != Some(&li) {
                measured.push(li);
            }
            8.0
        },
    );
    assert_eq!(reused, full, "reused rows differ from a full re-wrap");
    measured
}

// 64px at 8px/char = 8 chars a row, so "aaaa bbbb cccc" wraps to 2 rows.

#[test]
fn test_rewrap_only_measures_the_edited_paragraph() {
    let measured = rewrap_and_compare(
        &["one", "aaaa bbbb cccc", "three", "four"],
        &["one", "aaaa bbbb cccc dddd eeee", "three", "four"],
    );
    assert_eq!(measured, vec![1]);
}

/// Enter / a multi-line paste: every paragraph after the edit moves down,
/// so reused rows must have their line numbers shifted, not just copied.
#[test]
fn test_rewrap_shifts_rows_after_inserted_paragraphs() {
    let measured = rewrap_and_compare(
        &["one", "two", "aaaa bbbb cccc", "four"],
        &["one", "new a", "new b", "two", "aaaa bbbb cccc", "four"],
    );
    assert_eq!(measured, vec![1, 2]);
}

#[test]
fn test_rewrap_shifts_rows_after_deleted_paragraphs() {
    let measured = rewrap_and_compare(
        &["one", "gone", "gone too", "aaaa bbbb cccc", "four"],
        &["one", "aaaa bbbb cccc", "four"],
    );
    assert!(
        measured.is_empty(),
        "pure deletion re-measured {measured:?}"
    );
}

#[test]
fn test_rewrap_handles_edits_at_both_ends() {
    assert_eq!(
        rewrap_and_compare(&["a", "b", "c"], &["A", "b", "c"]),
        vec![0]
    );
    assert_eq!(
        rewrap_and_compare(&["a", "b", "c"], &["a", "b", "C"]),
        vec![2]
    );
    assert_eq!(rewrap_and_compare(&["a", "b"], &["a", "b", "c"]), vec![2]);
    assert_eq!(
        rewrap_and_compare(&["a", "b", "c"], &["a"]),
        Vec::<usize>::new()
    );
}

/// Identical paragraphs on both sides of an edit must not be double-counted
/// as both "unchanged prefix" and "unchanged suffix".
#[test]
fn test_rewrap_repeated_paragraphs_do_not_overlap() {
    rewrap_and_compare(&["x", "x", "x"], &["x", "x"]);
    rewrap_and_compare(&["x", "x"], &["x", "x", "x"]);
    rewrap_and_compare(&["x", "y", "x"], &["x", "x"]);
}

/// Nothing to reuse (first wrap of a tab) is just a full wrap.
#[test]
fn test_rewrap_without_previous_rows_is_a_full_wrap() {
    let (lines, paras) = rewrap_paras(&["aaaa bbbb cccc", "two"]);
    assert_eq!(
        build_visual_rows_reusing(&lines, &paras, None, 64.0, &mut |_, _, _| 8.0),
        build_visual_rows(&lines, 64.0, &mut |_, _, _| 8.0)
    );
}

// ── caret anchoring across relayout ──────────────────────────────────────

#[test]
fn test_caret_stays_put_when_text_above_it_shrinks() {
    // Caret was 300px down the viewport, its row 1500px into the document.
    let prev = caret_anchor_if_visible(7, 40, 3, 1500.0, -1200.0, 600.0);
    assert_eq!(prev.map(|a| a.screen_y), Some(300.0));
    // Shrinking the text above moved its row up to 1200px.
    let offset = caret_anchored_offset(prev, 7, 40, 3, 1200.0, 5000.0);
    assert_eq!(offset, Some(-900.0));
    assert_eq!(1200.0 + offset.unwrap(), 300.0, "caret back at 300px");
}

/// Typing, Enter, arrow keys: the caret moving is the change, so the view
/// keeps its ordinary behaviour instead of being re-pinned to the caret.
#[test]
fn test_caret_anchor_ignores_a_caret_that_moved() {
    let prev = caret_anchor_if_visible(7, 40, 3, 1500.0, -1200.0, 600.0);
    assert_eq!(caret_anchored_offset(prev, 7, 40, 4, 1500.0, 5000.0), None);
    assert_eq!(caret_anchored_offset(prev, 7, 41, 3, 1500.0, 5000.0), None);
    assert_eq!(
        caret_anchored_offset(prev, 8, 40, 3, 1500.0, 5000.0),
        None,
        "other tab"
    );
}

#[test]
fn test_caret_anchor_never_scrolls_past_either_end() {
    let prev = caret_anchor_if_visible(7, 2, 0, 400.0, -100.0, 600.0); // y = 300
                                                                       // The document shrank so much the caret's row is now only 100px down:
                                                                       // keeping it at 300px would need a positive (past-the-top) offset.
    assert_eq!(
        caret_anchored_offset(prev, 7, 2, 0, 100.0, 5000.0),
        Some(0.0)
    );
    // And never past the bottom.
    assert_eq!(
        caret_anchored_offset(prev, 7, 2, 0, 9000.0, 5000.0),
        Some(-5000.0)
    );
}

/// An off-screen caret (the user scrolled away with the wheel) is not an
/// anchor — re-pinning it would yank the view back to the caret.
#[test]
fn test_off_screen_caret_is_not_an_anchor() {
    assert_eq!(caret_anchor_if_visible(7, 40, 3, 1500.0, 0.0, 600.0), None);
    assert_eq!(
        caret_anchor_if_visible(7, 40, 3, 100.0, -500.0, 600.0),
        None
    );
}

// ── inline pictures ──────────────────────────────────────────────────────

fn picture(cx_px: u64, cy_px: u64) -> crate::docx_parser::Drawing {
    crate::docx_parser::Drawing {
        xml: "<w:drawing/>".into(),
        embed: Some("rId5".into()),
        cx: cx_px * 9525,
        cy: cy_px * 9525,
        new_media: None,
    }
}

fn picture_paragraph(before: &str, after: &str) -> Paragraph {
    let text = |t: &str| Run {
        text: t.to_string(),
        ..Run::default()
    };
    Paragraph {
        runs: vec![
            text(before),
            Run {
                text: crate::docx_parser::OBJECT_CHAR.to_string(),
                drawing: Some(picture(200, 100)),
                ..Run::default()
            },
            text(after),
        ]
        .into(),
        ..Paragraph::default()
    }
}

/// Shown at its own size (96 DPI) times zoom, and scaled down — keeping its
/// proportions — when that's wider than the text column.
#[test]
fn test_picture_size_is_natural_size_scaled_to_fit() {
    use crate::editor::layout::drawing_size_px;
    assert_eq!(
        drawing_size_px(&picture(200, 100), 1.0, 600.0),
        (200.0, 100.0)
    );
    assert_eq!(
        drawing_size_px(&picture(200, 100), 2.0, 600.0),
        (400.0, 200.0)
    );
    assert_eq!(
        drawing_size_px(&picture(1200, 600), 1.0, 600.0),
        (600.0, 300.0)
    );
}

#[test]
fn test_object_spans_are_split_out_of_their_run() {
    use crate::editor::layout::split_object_spans;
    let mut para = picture_paragraph("ab", "cd");
    para.runs[1].text.push_str("xy"); // typed right after the picture
    let chars: Vec<char> = crate::docx_parser::paragraphs_to_plain_text(&[para.clone()])
        .chars()
        .collect();
    let spans = crate::document_ops::paragraph_run_char_spans(&para);
    assert_eq!(
        split_object_spans(&spans, &chars, Some(&para)),
        vec![(0, 2, 0), (2, 3, 1), (3, 5, 1), (5, 7, 2)]
    );
    // A paragraph without pictures is untouched.
    let plain = plain_paragraph();
    assert_eq!(
        split_object_spans(&[(0, 3, 0)], &['a', 'b', 'c'], Some(&plain)),
        vec![(0, 3, 0)]
    );
}

/// A picture's row reserves enough fixed-height slots for the picture, the
/// same bottom-aligned way an oversized heading reserves them.
#[test]
fn test_picture_row_reserves_slots_for_its_height() {
    let paragraphs = vec![picture_paragraph("a", "b"), plain_paragraph()];
    let rows = vec![(0, 0, 3), (1, 0, 0)];
    let slot = row_slot_px(14.0, 1.0, 1.0);
    let (display_to_wrap, wrap_to_display) = expand_rows_for_display(
        &rows,
        &paragraphs,
        1.0,
        &[false, false],
        14.0,
        1.0,
        600.0,
        &para_facts(&paragraphs, 1.0, 14.0, 1.0, None),
    );
    let picture_slots = (100.0 / slot).ceil() as usize;
    assert_eq!(wrap_to_display[0], picture_slots - 1, "100px picture row");
    let plain = slot_count_for_paragraph(Some(&plain_paragraph()), 1.0, 14.0, 1.0);
    assert_eq!(display_to_wrap.len(), picture_slots + plain);
    // A wrapped row of the same paragraph without the picture stays normal.
    let rows = vec![(0, 0, 1), (0, 1, 3)];
    let (_, wrap_to_display) = expand_rows_for_display(
        &rows,
        &paragraphs,
        1.0,
        &[false, false],
        14.0,
        1.0,
        600.0,
        &para_facts(&paragraphs, 1.0, 14.0, 1.0, None),
    );
    let normal = slot_count_for_paragraph(Some(&paragraphs[0]), 1.0, 14.0, 1.0);
    assert_eq!(
        wrap_to_display[0],
        normal - 1,
        "text-only row before the picture"
    );
}

#[test]
fn test_picture_format_is_detected_from_its_bytes() {
    use gpui::ImageFormat;
    assert_eq!(
        picture_format(b"\x89PNG\r\n\x1a\nrest"),
        Some(ImageFormat::Png)
    );
    assert_eq!(
        picture_format(b"\xff\xd8\xff\xe0rest"),
        Some(ImageFormat::Jpeg)
    );
    assert_eq!(picture_format(b"GIF89arest"), Some(ImageFormat::Gif));
    assert_eq!(picture_format(b"BMrest"), Some(ImageFormat::Bmp));
    assert_eq!(
        picture_format(b"RIFF\0\0\0\0WEBPrest"),
        Some(ImageFormat::Webp)
    );
    assert_eq!(picture_format(b"\x01\0\0\0emf"), None);
}

#[test]
fn test_picture_placements_find_each_visible_picture() {
    use crate::editor::layout::picture_placements;
    let paragraphs = vec![plain_paragraph(), picture_paragraph("ab", "")];
    let rows = vec![(0, 0, 0), (1, 0, 3)];
    let (_, wrap_to_display) = expand_rows_for_display(
        &rows,
        &paragraphs,
        1.0,
        &[false, false],
        14.0,
        1.0,
        600.0,
        &para_facts(&paragraphs, 1.0, 14.0, 1.0, None),
    );
    let placements = picture_placements(
        &rows,
        &paragraphs,
        &wrap_to_display,
        &[false, false],
        &para_facts(&paragraphs, 1.0, 14.0, 1.0, None),
    );
    assert_eq!(placements.len(), 1);
    assert_eq!(placements[0].content_slot, wrap_to_display[1]);
    assert_eq!((placements[0].wrap_row, placements[0].col_in_row), (1, 2));
    assert_eq!(placements[0].drawing.embed.as_deref(), Some("rId5"));

    assert!(picture_placements(
        &rows,
        &paragraphs,
        &wrap_to_display,
        &[false, true],
        &para_facts(&paragraphs, 1.0, 14.0, 1.0, None)
    )
    .is_empty());
}

/// Click and caret math measure a picture as its own width, not as one
/// glyph, so clicking after a picture lands after it.
#[test]
fn test_click_math_measures_a_picture_at_its_width() {
    let para = picture_paragraph("", "x");
    let spans = crate::document_ops::paragraph_run_char_spans(&para);
    let x = x_for_col_in_row(1, Some(&para), &spans, 0, 2, 14.0, 1.0, FONT_FAMILY);
    assert_eq!(x, 200.0);
    assert_eq!(
        column_for_x_in_row(203.0, Some(&para), &spans, 0, 2, 14.0, 1.0, FONT_FAMILY),
        1
    );
}

#[test]
fn text_column_caps_and_centers() {
    assert_eq!(text_column(1000.0, 600.0), (200.0, 600.0));
    assert_eq!(text_column(1000.0, 0.0), (0.0, 1000.0)); // off
    assert_eq!(text_column(500.0, 600.0), (0.0, 500.0)); // narrower than the cap
}

#[test]
fn reduce_motion_removes_the_fade_but_not_the_hold() {
    assert_eq!(scrollbar_fade_ms(false), (900, 400));
    assert_eq!(scrollbar_fade_ms(true), (900, 0));
}
