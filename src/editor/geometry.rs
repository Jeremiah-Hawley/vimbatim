pub(crate) struct ScrollbarGeometry {
    pub thumb_h: f32,
    pub travel: f32,
    pub thumb_top: f32,
}

pub(crate) fn scrollbar_geometry(
    viewport_h: f32,
    content_h: f32,
    scrolled: f32,
    min_thumb_px: f32,
) -> ScrollbarGeometry {
    let thumb_h = (viewport_h * (viewport_h / content_h))
        .max(min_thumb_px)
        .min(viewport_h);
    let travel = viewport_h - thumb_h;
    let max_scroll = content_h - viewport_h;
    let thumb_top = if max_scroll > 0.0 {
        (scrolled / max_scroll).clamp(0.0, 1.0) * travel
    } else {
        0.0
    };
    ScrollbarGeometry {
        thumb_h,
        travel,
        thumb_top,
    }
}

/// Display slots include the spacers reserved for each rendered line.
pub(crate) fn max_scroll_for_display_rows(
    display_rows: &[Option<usize>],
    slot_px: f32,
    viewport_h: f32,
) -> f32 {
    (display_rows.len() as f32 * slot_px - viewport_h).max(0.0)
}

// ── Read mode pagination ──────────────────────────────────────────────────
/// One page's scroll distance in whole rows, with at least one row per page.
pub(crate) fn page_step(viewport_h: f32, slot_px: f32) -> f32 {
    (viewport_h / slot_px).floor().max(1.0) * slot_px
}

/// Pages needed to show content, always at least one.
pub(crate) fn page_count(content_h: f32, viewport_h: f32, slot_px: f32) -> usize {
    let step = page_step(viewport_h, slot_px);
    (((content_h - 0.5).max(0.0) / step).ceil() as usize).max(1)
}

/// Page whose top is at or just above the given negative scroll offset.
pub(crate) fn page_index_for_offset(offset_y: f32, viewport_h: f32, slot_px: f32) -> usize {
    let step = page_step(viewport_h, slot_px);
    ((-offset_y + 0.5) / step).floor().max(0.0) as usize
}

// ── Caret anchoring across relayout ───────────────────────────────────────

/// Where the caret sat on screen at the end of the last frame, and which
/// document position it was at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CaretAnchor {
    pub(crate) tab_id: usize,
    pub(crate) line: usize,
    pub(crate) col: usize,
    /// Caret row top relative to the viewport top, in px.
    pub(crate) screen_y: f32,
}

/// Anchor only an on-screen caret, or relayout would yank the view back to it.
pub(crate) fn caret_anchor_if_visible(
    tab_id: usize,
    line: usize,
    col: usize,
    cursor_top: f32,
    offset_y: f32,
    viewport_h: f32,
) -> Option<CaretAnchor> {
    let screen_y = cursor_top + offset_y;
    (0.0..=viewport_h)
        .contains(&screen_y)
        .then_some(CaretAnchor {
            tab_id,
            line,
            col,
            screen_y,
        })
}

/// Scroll offset keeping the caret on screen after a relayout; `None` if the caret itself moved.
pub(crate) fn caret_anchored_offset(
    prev: Option<CaretAnchor>,
    tab_id: usize,
    line: usize,
    col: usize,
    cursor_top: f32,
    max_y: f32,
) -> Option<f32> {
    let prev = prev.filter(|a| a.tab_id == tab_id && a.line == line && a.col == col)?;
    Some((prev.screen_y - cursor_top).clamp(-max_y.max(0.0), 0.0))
}
