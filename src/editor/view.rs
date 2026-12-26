use gpui::prelude::*;
use gpui::*;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use crate::auto_scroll::AutoScroller;
use crate::document::{FootnoteRef, VertAlign};
use crate::document_ops::paragraph_run_char_spans;
use crate::docx_parser::{Paragraph, Run, OBJECT_CHAR};
use crate::editor::geometry::{
    caret_anchor_if_visible, caret_anchored_offset, max_scroll_for_display_rows, page_starts,
    CaretAnchor,
};
use crate::editor::layout::{
    build_visual_rows_reusing, column_for_x_in_row, display_line, document_lines, drawing_size_px,
    expand_rows_for_display, hidden_wrap_rows, line_for_y, line_height_px, list_item_ordinal,
    list_marker_text, nearest_wrap_row_for_display_row, paints_run_box, para_facts, picture_key,
    picture_placements, row_cache_is_valid_for, row_edge_target_col, row_slot_px,
    selection_span_for_line, split_object_spans, sub_cursor_for_run, text_line_box_px,
    visual_row_for_line_col, x_for_col_in_row, PicturePlacement, RowCache, RowEdge, WrapKey,
};
#[cfg(test)]
use crate::editor::layout::{slot_count_for_paragraph, to_letter, to_roman};
#[cfg(test)]
use crate::editor::layout::{CARD_BOX_EXTRA_PX, EMPHASIS_BOX_EXTRA_PX, ROW_SUBDIVISIONS};
pub(crate) use crate::editor::style::{
    all_curated_font_names, always_read, body_render_font, char_drawing, effective_char_font,
    effective_char_size_px, imported_font_names, register_imported_font, render_font,
    run_is_hidden, unregister_imported_font, CURATED_SERIF_FONT, FONT_FAMILY,
};
use crate::editor::style::{
    char_note, heading_font_size_px, is_script, line_font_px, line_segments, note_mark_width_px,
    run_base_size_px, SegmentStyle, SCRIPT_SCALE,
};
#[cfg(test)]
use crate::editor::style::{CHAR_ADVANCE_RATIO, SERIF_CHAR_ADVANCE_RATIO};
use crate::keybinds::{CopyAction, CutAction, PasteAction};
use crate::state::{AppState, EditorContextMenu, Pane, SpellTarget, VimMode};
use crate::theme::{Palette, ThemeMode};

#[path = "input_adapter.rs"]
mod input_adapter;
mod render;

/// 100%-zoom baseline; multiplied by the tab's zoom. App chrome doesn't zoom. `CHAR_WIDTH_PX` is
/// only a monospace estimate for click math; wrapping measures real widths.
const FONT_SIZE_PX: f32 = 14.0;
/// A fixed width, so the gap doesn't grow with the preceding font size.
const HIDDEN_TEXT_GAP_PX: f32 = 4.0;
/// Shows the fold marker when the cursor is anywhere on the heading row.
const FOLD_ROW_GROUP: &str = "fold-row";

/// Advance per font size; multiply by the real rendered size.
const LINE_HEIGHT_PX: f32 = 20.0;
/// Line height per font size; use `line_height_px`, not `LINE_HEIGHT_PX` directly.
#[cfg(test)]
const LINE_HEIGHT_RATIO: f32 = LINE_HEIGHT_PX / FONT_SIZE_PX;

/// Matches the outer editor div's padding.
const CONTENT_PADDING_PX: f32 = 16.0;
/// Like Vim's `scrolloff`.
const SCROLL_MARGIN_LINES: f32 = 6.0;
const SCROLLBAR_WIDTH_PX: f32 = 10.0;
const SCROLLBAR_THUMB_INSET_PX: f32 = 2.0;
/// Shortest the thumb is allowed to get. Without a floor, a long document
/// shrinks it to a few unclickable pixels.
const SCROLLBAR_MIN_THUMB_PX: f32 = 24.0;
/// Reserved on the right so text never wraps under the scrollbar; also affects hit-testing.
const SCROLLBAR_GUTTER_PX: f32 = SCROLLBAR_WIDTH_PX + 6.0;
/// Set `SCROLLBAR_IDLE_OPACITY` above 0 to keep the bar faintly visible.
const SCROLLBAR_HOLD_MS: u64 = 900;
const SCROLLBAR_FADE_MS: u64 = 400;
const SCROLLBAR_IDLE_OPACITY: f32 = 0.0;

/// `(left margin, width)` of the centered text column. Off (`max_px <= 0`) or
/// wider than the pane gives the full pane.
pub(crate) fn text_column(available_px: f32, max_px: f32) -> (f32, f32) {
    if max_px <= 0.0 || max_px >= available_px {
        (0.0, available_px)
    } else {
        ((available_px - max_px) / 2.0, max_px)
    }
}

/// `(hold, fade)` in ms. Reduce motion drops the fade: the bar shows while
/// scrolling and disappears at once.
pub(crate) fn scrollbar_fade_ms(reduce_motion: bool) -> (u64, u64) {
    (
        SCROLLBAR_HOLD_MS,
        if reduce_motion { 0 } else { SCROLLBAR_FADE_MS },
    )
}

/// Text column capped at `max_px` (0 = off), used by wrap, click math and padding alike.
pub(crate) fn text_bounds(b: Bounds<Pixels>, max_px: u32) -> (f32, Bounds<Pixels>) {
    let usable = usable_wrap_width(b.size.width.as_f32());
    // `usable_wrap_width`'s not-laid-out sentinel: no column yet.
    let m = if usable == f32::MAX {
        0.0
    } else {
        text_column(usable, max_px as f32).0
    };
    let mut out = b;
    out.origin.x += px(m);
    out.size.width -= px(2.0 * m);
    (m, out)
}

/// Hold, then ease out.
pub(crate) fn scrollbar_fade_opacity(delta: f32) -> f32 {
    let total = (SCROLLBAR_HOLD_MS + SCROLLBAR_FADE_MS) as f32;
    let hold = SCROLLBAR_HOLD_MS as f32 / total;
    if delta <= hold {
        return 1.0;
    }
    let t = ((delta - hold) / (1.0 - hold)).clamp(0.0, 1.0);
    1.0 + t * (SCROLLBAR_IDLE_OPACITY - 1.0)
}

/// Captured at drag start; the document can't reflow mid-drag.
#[derive(Clone)]
pub struct ScrollbarDragPayload {
    /// Window-space Y of the top of the track.
    track_top: f32,
    /// Distance the thumb can travel: track height minus thumb height.
    travel: f32,
    /// Scrollable distance in content pixels: content height minus viewport.
    max_scroll: f32,
}

impl Render for ScrollbarDragPayload {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI requires a drag preview; this one is empty.
        div()
    }
}

/// Pictures are painted as a list decoration: painted from its own row, a tall picture would stay
/// blank until that row scrolled into view.
struct PictureDecoration {
    placements: Rc<Vec<PicturePlacement>>,
    rows: Rc<Vec<(usize, usize, usize)>>,
    paragraphs: Rc<Vec<Paragraph>>,
    /// Decoded pictures by relationship id; a missing entry (a format GPUI
    /// can't draw, or a linked picture) gets a labelled placeholder.
    decoded: Rc<HashMap<String, Arc<Image>>>,
    zoom: f32,
    normal_size_px: f32,
    body_font: SharedString,
    palette: Palette,
    /// Display rows of the read mode page; pictures on other pages aren't drawn.
    page: Option<std::ops::Range<usize>>,
}

impl UniformListDecoration for PictureDecoration {
    fn compute(
        &self,
        _visible_range: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        scroll_offset: Point<Pixels>,
        item_height: Pixels,
        _item_count: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        // Scrolled-content coordinates, so no scroll correction. The root is relative to contain
        // the absolute children.
        let slot = item_height.as_f32();
        let view_top = -scroll_offset.y.as_f32();
        let view_bottom = view_top + bounds.size.height.as_f32();
        let avail = usable_wrap_width(bounds.size.width.as_f32() + 2.0 * CONTENT_PADDING_PX);
        let mut layer = div().relative().size_full();
        for placement in self.placements.iter() {
            let (w, h) = drawing_size_px(&placement.drawing, self.zoom, avail);
            let bottom = (placement.content_slot + 1) as f32 * slot;
            let top = bottom - h;
            if bottom < view_top || top > view_bottom {
                continue;
            }
            let on_page = |r: &std::ops::Range<usize>| {
                placement.content_slot >= r.start && top + 0.5 < r.end as f32 * slot
            };
            if !self.page.as_ref().is_none_or(on_page) {
                continue;
            }
            let (li, row_start, row_end) = self.rows[placement.wrap_row];
            let para = self.paragraphs.get(li);
            let spans = para.map(paragraph_run_char_spans).unwrap_or_default();
            let x_at = |col: usize| {
                x_for_col_in_row(
                    col,
                    para,
                    &spans,
                    row_start,
                    row_end,
                    self.normal_size_px,
                    self.zoom,
                    &self.body_font,
                )
            };
            // Click math measures the picture at its natural width; a picture
            // scaled down to the column is narrower than that.
            let natural_w = drawing_size_px(&placement.drawing, self.zoom, f32::INFINITY).0;
            let row_w = x_at(row_end - row_start) - natural_w + w;
            let gutter = match para.and_then(|p| p.list) {
                Some(item) if row_start == 0 => {
                    LIST_GUTTER_PX * (item.level as f32 + 1.0) * self.zoom
                }
                _ => 0.0,
            };
            let indent = match para.map(|p| p.alignment) {
                Some(crate::docx_parser::Alignment::Center) => ((avail - row_w) / 2.0).max(0.0),
                Some(crate::docx_parser::Alignment::Right) => (avail - row_w).max(0.0),
                _ => 0.0,
            };
            let left = gutter + indent + x_at(placement.col_in_row);
            let frame = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .h(px(h));
            let decoded = picture_key(&placement.drawing).and_then(|k| self.decoded.get(&k));
            layer = layer.child(match decoded {
                Some(image) => frame
                    .child(img(image.clone()).size_full())
                    .into_any_element(),
                None => frame
                    .border_1()
                    .border_color(rgb(self.palette.border))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(self.palette.text_muted))
                    .child("Picture")
                    .into_any_element(),
            });
        }
        layer.into_any_element()
    }
}

/// Scrollbar as a `UniformListDecoration` (Zed's `ui::Scrollbar` needs crates and a theme global we
/// don't have).
struct ScrollbarDecoration {
    /// The list's own scroll handle — the same one `track_scroll` was given,
    /// so dragging and every other scroll path move the identical offset.
    scroll_handle: ScrollHandle,
    /// Grab point within the thumb; shared because the decoration is rebuilt each frame.
    grab_offset: Rc<Cell<f32>>,
    /// Covers the gap before `has_active_drag()` turns true, so no text flashes selected.
    pressed: Rc<Cell<bool>>,
    /// Part of the fade animation id, so scrolling restarts it.
    activity: usize,
    /// Left text-column margin; the bar stays on the pane's right edge.
    margin: f32,
    reduce_motion: bool,
    track: u32,
    thumb: u32,
    thumb_hover: u32,
}

impl UniformListDecoration for ScrollbarDecoration {
    fn compute(
        &self,
        _visible_range: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        scroll_offset: Point<Pixels>,
        item_height: Pixels,
        item_count: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        // `item_count` is display rows. Use the measured `item_height`, which may be snapped to
        // device pixels.
        let viewport_h = bounds.size.height.as_f32();
        let content_h = item_height.as_f32() * item_count as f32;
        let max_scroll = content_h - viewport_h;
        if max_scroll <= 0.0 || viewport_h <= 0.0 {
            return div().into_any_element(); // nothing to scroll
        }

        // `scroll_offset.y` grows more negative the further down the document
        // is scrolled, which is why this negates before taking a fraction.
        let scrolled = (-scroll_offset.y.as_f32()).clamp(0.0, max_scroll);
        let crate::editor::geometry::ScrollbarGeometry {
            thumb_h,
            travel,
            thumb_top,
        } = crate::editor::geometry::scrollbar_geometry(
            viewport_h,
            content_h,
            scrolled,
            SCROLLBAR_MIN_THUMB_PX,
        );

        // Prepainted in scrolled-content space, so subtract the offset on a child; the root's own
        // absolute inset is ignored.
        let pin_x = -scroll_offset.x.as_f32();
        let pin_y = -scroll_offset.y.as_f32();
        // `bounds` is the padded box; paint out to the true right edge.
        let track_left = bounds.size.width.as_f32() + CONTENT_PADDING_PX + self.margin
            - SCROLLBAR_WIDTH_PX
            + pin_x;
        // ...and in window space, which is what the pointer is compared against.
        let track_top_window = bounds.origin.y.as_f32() + pin_y;

        let payload = ScrollbarDragPayload {
            track_top: track_top_window,
            travel,
            max_scroll,
        };
        let grab = self.grab_offset.clone();
        let thumb_top_window = track_top_window + thumb_top;
        let track_handle = self.scroll_handle.clone();
        let (track_pressed, thumb_pressed) = (self.pressed.clone(), self.pressed.clone());
        let (thumb_color, thumb_hover) = (self.thumb, self.thumb_hover);
        let (hold_ms, fade_ms) = scrollbar_fade_ms(self.reduce_motion);

        let track = div()
            .id("editor-scrollbar-track")
            .absolute()
            .left(px(track_left))
            .top(px(pin_y))
            .w(px(SCROLLBAR_WIDTH_PX))
            .h(px(viewport_h))
            .bg(rgb(self.track))
            .hover(|st| st.opacity(1.0))
            .on_mouse_down(
                MouseButton::Left,
                move |ev: &MouseDownEvent, _window, cx| {
                    // Keep the click from moving the text cursor.
                    cx.stop_propagation();
                    track_pressed.set(true);
                    if travel <= 0.0 {
                        return;
                    }
                    let want_top = ev.position.y.as_f32() - track_top_window - thumb_h / 2.0;
                    let fraction = (want_top / travel).clamp(0.0, 1.0);
                    let offset = track_handle.offset();
                    track_handle.set_offset(point(offset.x, px(-(fraction * max_scroll))));
                    cx.refresh_windows();
                },
            )
            .child(
                div()
                    .id("editor-scrollbar-thumb")
                    .absolute()
                    .top(px(thumb_top))
                    .left(px(SCROLLBAR_THUMB_INSET_PX))
                    .w(px(SCROLLBAR_WIDTH_PX - 2.0 * SCROLLBAR_THUMB_INSET_PX))
                    .h(px(thumb_h))
                    .rounded(px(
                        (SCROLLBAR_WIDTH_PX - 2.0 * SCROLLBAR_THUMB_INSET_PX) / 2.0
                    ))
                    .bg(rgb(thumb_color))
                    .cursor_pointer()
                    .hover(move |st| st.bg(rgb(thumb_hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        move |ev: &MouseDownEvent, _window, cx| {
                            // Don't also register a track click.
                            cx.stop_propagation();
                            thumb_pressed.set(true);
                            grab.set(ev.position.y.as_f32() - thumb_top_window);
                        },
                    )
                    .on_drag(payload, |p: &ScrollbarDragPayload, _offset, _window, cx| {
                        cx.new(|_| p.clone())
                    }),
            )
            .with_animation(
                ElementId::named_usize("editor-scrollbar-fade", self.activity),
                Animation::new(std::time::Duration::from_millis(hold_ms + fade_ms)),
                move |el, delta| {
                    el.opacity(if fade_ms > 0 {
                        scrollbar_fade_opacity(delta)
                    } else if delta < 1.0 {
                        1.0
                    } else {
                        SCROLLBAR_IDLE_OPACITY
                    })
                },
            );

        // A plain relative root, sized to the viewport, purely so the track's
        // absolute inset above has something to resolve against.
        div()
            .w(px(bounds.size.width.as_f32()))
            .h(px(viewport_h))
            .child(track)
            .into_any_element()
    }
}

/// The main document editing area.
pub struct TextEditor {
    state: Entity<AppState>,
    /// GPUI focus handle — required to receive raw keyboard events.
    focus_handle: FocusHandle,
    /// `.bounds()` is the viewport in window coordinates, unaffected by scroll.
    scroll_handle: ScrollHandle,
    /// Its `base_handle` is shared with `scroll_handle`.
    uniform_list_scroll_handle: UniformListScrollHandle,
    /// Rows in the list GPUI last measured, read mode's blank ones included.
    list_len: Rc<Cell<usize>>,
    /// Drives continuous scrolling while a click-drag sits near the top/
    /// bottom edge of the viewport — see `auto_scroll::AutoScroller`.
    auto_scroller: AutoScroller,
    /// `@` was pressed, awaiting the register.
    macro_at_pending: bool,
    /// One per tab lately shown here, the current one first. Shared with the auto-scroller.
    row_cache: Rc<RefCell<Vec<Rc<RowCache>>>>,
    /// `row_cache` was rebuilt since the last frame.
    rows_rebuilt: Cell<bool>,
    /// Lives here because the decoration is rebuilt every frame.
    scrollbar_grab: Rc<Cell<f32>>,
    /// Whether the pointer is currently down on the scrollbar — see
    /// `ScrollbarDecoration::pressed`.
    scrollbar_pressed: Rc<Cell<bool>>,
    /// Card drag: `(heading line, hovered line)` while Ctrl+Shift+Alt dragging a heading. Drops
    /// below; copies if Alt is released.
    card_drag: Option<(usize, usize)>,
    /// Counts scroll movements, to re-arm the scrollbar's fade — see
    /// `ScrollbarDecoration::activity`.
    scrollbar_activity: usize,
    /// Scroll offset as of the last render, for spotting that movement.
    last_scrollbar_offset_y: Option<f32>,
    /// Scroll offsets by tab id: one scroll handle serves all tabs.
    tab_scroll_offsets: std::collections::HashMap<usize, Point<Pixels>>,
    last_seen_active_tab: Option<usize>,
    /// Where the caret was on screen at the end of the last render, so the
    /// next row-table rebuild can keep it there (`caret_anchored_offset`).
    caret_anchor: Option<CaretAnchor>,
    /// Decoded pictures, keyed by (tab id, relationship id); `None` records a
    /// picture that couldn't be decoded, so it isn't retried every frame.
    decoded_pictures: HashMap<(usize, String), Option<Arc<Image>>>,
    /// Spellcheck memo keyed by line text, so only edited lines are re-checked. `Rc` for the
    /// `'static` list closure.
    spell_cache: Rc<RefCell<SpellCache>>,
    /// Read tabs through `tab_index`, never `active_tab`, or a split pane paints the other's
    /// document.
    pane: Pane,
}

/// The spellcheck memo plus the one thing besides line text that its results
/// depend on.
#[derive(Default)]
struct SpellCache {
    /// Dictionary generation: the dictionary only grows, so its length invalidates the cache.
    dict_len: usize,
    entries: HashMap<String, Rc<Vec<(usize, usize)>>>,
}

/// Bound, since entries are never evicted individually.
const SPELL_CACHE_MAX_LINES: usize = 4096;

fn spell_ranges_cached(
    cache: &Rc<RefCell<SpellCache>>,
    line: &str,
    user_dictionary: &HashSet<String>,
) -> Rc<Vec<(usize, usize)>> {
    {
        let mut cache = cache.borrow_mut();
        // A dictionary addition invalidates every entry, since any of them
        // could contain the newly-accepted word.
        if cache.dict_len != user_dictionary.len() {
            cache.entries.clear();
            cache.dict_len = user_dictionary.len();
        } else if let Some(hit) = cache.entries.get(line) {
            return hit.clone();
        }
    }

    let ranges = Rc::new(crate::spellcheck::misspelled_ranges(line, user_dictionary));
    let mut cache = cache.borrow_mut();
    // Clear rather than evict: there's no recency data to evict *by*, and the
    // refill cost is one screenful of checks.
    if cache.entries.len() >= SPELL_CACHE_MAX_LINES {
        cache.entries.clear();
    }
    cache.entries.insert(line.to_string(), ranges.clone());
    ranges
}
/// How many tabs' layouts a pane keeps, so that switching back to a long document is instant.
const ROW_CACHE_TABS: usize = 6;

impl TextEditor {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        Self::for_pane(state, Pane::Primary, cx)
    }

    /// `None` for the secondary pane while the split is closed. All tab reads go through here.
    fn tab_index(&self, cx: &App) -> Option<usize> {
        self.state.read(cx).pane_tab_index(self.pane)
    }

    pub fn for_pane(state: Entity<AppState>, pane: Pane, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let uniform_list_scroll_handle = UniformListScrollHandle::new();
        let scroll_handle = uniform_list_scroll_handle.0.borrow().base_handle.clone();
        let auto_scroll_state = state.clone();
        let auto_scroll_list = uniform_list_scroll_handle.clone();
        let list_len = Rc::new(Cell::new(0));
        let auto_scroll_list_len = list_len.clone();
        let row_cache = Rc::new(RefCell::new(Vec::new()));
        let auto_scroll_rows = row_cache.clone();
        let auto_scroller = AutoScroller::new(
            scroll_handle.clone(),
            Rc::new(move |position, bounds, scroll_y, cx| {
                extend_auto_scroll_selection(
                    &auto_scroll_state,
                    &auto_scroll_rows,
                    &auto_scroll_list,
                    auto_scroll_list_len.get(),
                    position,
                    bounds,
                    scroll_y,
                    cx,
                );
            }),
        );
        TextEditor {
            state,
            focus_handle,
            scroll_handle,
            uniform_list_scroll_handle,
            list_len,
            auto_scroller,
            macro_at_pending: false,
            row_cache,
            rows_rebuilt: Cell::new(false),
            scrollbar_grab: Rc::new(Cell::new(0.0)),
            scrollbar_pressed: Rc::new(Cell::new(false)),
            card_drag: None,
            scrollbar_activity: 0,
            last_scrollbar_offset_y: None,
            tab_scroll_offsets: std::collections::HashMap::new(),
            last_seen_active_tab: None,
            caret_anchor: None,
            decoded_pictures: HashMap::new(),
            spell_cache: Rc::new(RefCell::new(SpellCache::default())),
            pane,
        }
    }

    fn scroll_to_cursor(&self, cx: &Context<Self>) {
        // Keeps the cursor's row `SCROLL_MARGIN_LINES` inside the viewport. Offsets are <= 0;
        // positions are display rows, and bounds include the padding.
        let Some((cursor_top, viewport_h, max_y, offset_x, zoom, normal_size_px, line_spacing)) =
            self.cursor_scroll_geometry(cx)
        else {
            return;
        };
        let line_height = line_height_px(normal_size_px, line_spacing) * zoom;
        let cursor_bottom = cursor_top + line_height;
        let margin = SCROLL_MARGIN_LINES * line_height;

        let offset = self.scroll_handle.offset();
        let visible_top = -offset.y.as_f32();
        let visible_bottom = visible_top + viewport_h;

        if cursor_top < visible_top + margin {
            let new_y = (margin - cursor_top).clamp(-max_y.max(0.0), 0.0);
            self.scroll_handle.set_offset(point(offset_x, px(new_y)));
        } else if cursor_bottom > visible_bottom - margin {
            // Cursor is within `margin` of the bottom edge (or below it) —
            // scroll down so `margin` worth of buffer opens below the line.
            let new_y = (viewport_h - margin - cursor_bottom).clamp(-max_y.max(0.0), 0.0);
            self.scroll_handle.set_offset(point(offset_x, px(new_y)));
        }
    }

    /// Cursor's content-space Y, viewport height and max scroll; `None` before first layout.
    fn cursor_scroll_geometry(
        &self,
        cx: &Context<Self>,
    ) -> Option<(f32, f32, f32, Pixels, f32, f32, f32)> {
        let state = self.state.read(cx);
        let (cursor_line, cursor_col) = state.pane_cursor_line_col(self.pane);
        let zoom = state.zoom();
        let normal_size_px = state.effective_normal_size_half_points() as f32 / 2.0;
        let line_spacing = state.preferences().line_spacing;
        let _ = state;

        // Reuses the row cache: this runs on nearly every keystroke.
        let viewport_width = text_bounds(
            self.scroll_handle.bounds(),
            self.state.read(cx).preferences().max_text_width_px,
        )
        .1
        .size
        .width
        .as_f32();
        let (rows, display_to_wrap, wrap_to_display) =
            self.cached_or_fresh_row_tables(cx, viewport_width);
        let visual_row = visual_row_for_line_col(&rows, cursor_line, cursor_col);
        let display_row = wrap_to_display[visual_row];
        // `display_row` is the bottom slot of the line; its glyphs paint upward.
        let slot_px = real_row_height_px(
            &self.uniform_list_scroll_handle,
            self.list_len.get(),
            normal_size_px,
            zoom,
            line_spacing,
        );
        let cursor_top = (display_row + 1) as f32 * slot_px
            - line_height_px(normal_size_px, line_spacing) * zoom;

        let viewport_h =
            self.scroll_handle.bounds().size.height.as_f32() - 2.0 * CONTENT_PADDING_PX;
        if viewport_h <= 0.0 {
            return None;
        }

        let max_scroll = max_scroll_for_display_rows(&display_to_wrap, slot_px, viewport_h);
        Some((
            cursor_top,
            viewport_h,
            max_scroll,
            self.scroll_handle.offset().x,
            zoom,
            normal_size_px,
            line_spacing,
        ))
    }

    /// The parts of `row_tables` that most callers want.
    fn cached_or_fresh_row_tables(
        &self,
        cx: &Context<Self>,
        viewport_width: f32,
    ) -> (
        Rc<Vec<(usize, usize, usize)>>,
        Rc<Vec<Option<usize>>>,
        Rc<Vec<usize>>,
    ) {
        let cache = self.row_tables(cx, viewport_width);
        (
            cache.rows.clone(),
            cache.display_to_wrap.clone(),
            cache.wrap_to_display.clone(),
        )
    }

    /// This pane's document laid out in rows: built once per change, and kept for painting,
    /// scrolling and hit-testing alike.
    fn row_tables(&self, cx: &Context<Self>, viewport_width: f32) -> Rc<RowCache> {
        let state = self.state.read(cx);
        let tab = self
            .tab_index(cx)
            .and_then(|i| state.workspace().tabs.get(i));
        let dragging = state.workspace().split_dragging;
        let invisibility = state.ui().invisibility_mode;
        let fold_version = tab.map_or(0, |t| t.fold_version);
        let tab_id = tab.map_or(usize::MAX, |t| t.id.0);
        let content_version = tab.map_or(0, |t| t.document.content_version);
        let zoom = state.zoom();
        let line_spacing = state.preferences().line_spacing;
        let mut caches = self.row_cache.borrow_mut();
        if let Some(i) = caches.iter().position(|c| c.tab_id == tab_id) {
            caches[..=i].rotate_right(1);
        }
        let old = caches.first().filter(|c| c.tab_id == tab_id).cloned();
        if let Some(cache) = old.as_ref().filter(|cache| {
            row_cache_is_valid_for(
                cache,
                tab_id,
                content_version,
                viewport_width,
                zoom,
                line_spacing,
                dragging,
                invisibility,
                fold_version,
            )
        }) {
            return cache.clone();
        }

        let text = state.pane_content(self.pane);
        let paragraphs = tab.map_or_else(Vec::new, |t| t.document.paragraphs().to_vec());
        let normal_size_px = state.effective_normal_size_half_points() as f32 / 2.0;
        let lines = document_lines(&text);
        let mut line_starts = Vec::with_capacity(lines.len());
        let mut start = 0;
        for line in &lines {
            line_starts.push(start);
            start += line.len() + 1; // the '\n'
        }
        let (rows, wrap_key) = visual_rows_for_viewport(
            cx,
            &lines,
            viewport_width,
            zoom,
            &paragraphs,
            normal_size_px,
            old.as_deref(),
            &body_render_font(state.effective_body_font()),
        );
        let no_folds = HashSet::new();
        let folds = tab.map_or(&no_folds, |t| &t.folded_headings);
        let hidden = hidden_wrap_rows(
            &rows,
            &paragraphs,
            invisibility,
            state.preferences().cite_size_half_points,
            &AppState::folded_paragraphs(&paragraphs, folds),
        );
        let same_sizes = old
            .as_ref()
            .filter(|c| c.wrap_key == wrap_key && c.line_spacing_bits == line_spacing.to_bits());
        let facts = para_facts(
            &paragraphs,
            zoom,
            normal_size_px,
            line_spacing,
            same_sizes.map(|c| (c.paragraphs.as_slice(), c.facts.as_slice())),
        );
        let (display_to_wrap, wrap_to_display) = expand_rows_for_display(
            &rows,
            &paragraphs,
            zoom,
            &hidden,
            normal_size_px,
            line_spacing,
            wrap_key.wrap_width_px,
            &facts,
        );
        let pictures = picture_placements(&rows, &paragraphs, &wrap_to_display, &hidden, &facts);
        let note_ids = match facts.iter().any(|f| f.note) {
            true => crate::document::note_numbers(&paragraphs),
            false => Vec::new(),
        };
        let cache = Rc::new(RowCache {
            tab_id,
            content_version,
            invisibility,
            fold_version,
            viewport_width_bits: viewport_width.to_bits(),
            zoom_bits: zoom.to_bits(),
            line_spacing_bits: line_spacing.to_bits(),
            line_starts,
            rows: Rc::new(rows),
            note_ids: Rc::new(note_ids),
            facts,
            paragraphs: Rc::new(paragraphs),
            display_to_wrap: Rc::new(display_to_wrap),
            wrap_to_display: Rc::new(wrap_to_display),
            wrap_key,
            pictures: Rc::new(pictures),
            text,
        });
        let open = |c: &Rc<RowCache>| state.workspace().tabs.iter().any(|t| t.id.0 == c.tab_id);
        caches.retain(|c| c.tab_id != tab_id && open(c));
        caches.insert(0, cache.clone());
        caches.truncate(ROW_CACHE_TABS);
        self.rows_rebuilt.set(true);
        cache
    }

    /// The list's bounds and row height as last laid out, which pages are computed from.
    fn page_layout(&self, cx: &Context<Self>) -> (Bounds<Pixels>, f32) {
        let st = self.state.read(cx);
        let slot = real_row_height_px(
            &self.uniform_list_scroll_handle,
            self.list_len.get(),
            st.effective_normal_size_half_points() as f32 / 2.0,
            st.zoom(),
            st.preferences().line_spacing,
        );
        (self.scroll_handle.bounds(), slot)
    }

    /// Scrolls to this pane's read mode page and returns its display rows. Both panes work the
    /// pages out from the same wrap, so the right one starts where the left one ends.
    fn pin_read_mode_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::ops::Range<usize> {
        let layout = self.page_layout(cx);
        // That was the last frame's layout: page again if this frame's turns out different.
        cx.on_next_frame(window, move |this, _, cx| {
            if this.page_layout(cx) != layout {
                cx.notify();
            }
        });
        let (bounds, slot) = layout;
        let viewport_h = bounds.size.height.as_f32() - 2.0 * CONTENT_PADDING_PX;
        if viewport_h <= 0.0 || slot <= 0.0 {
            return 0..0;
        }
        let max_px = self.state.read(cx).preferences().max_text_width_px;
        let width = text_bounds(bounds, max_px).1.size.width.as_f32();
        let (wrap_rows, rows, _) = self.cached_or_fresh_row_tables(cx, width);
        let pages = page_starts(&rows, (viewport_h / slot) as usize);
        let offset = self.scroll_handle.offset();
        let left = if self.pane == Pane::Primary {
            let top_row = ((0.5 - offset.y.as_f32()) / slot).max(0.0) as usize;
            // Pages as byte offsets, so markers and relayouts can find the text shown.
            let (scroll_top, starts) = {
                let st = self.state.read(cx);
                let index = st
                    .pane_tab_index(self.pane)
                    .and_then(|i| st.workspace().tabs.get(i))
                    .map(|t| t.document.plain_text_index());
                let byte_at = |row: usize| {
                    let index = index.as_ref()?;
                    let row = row.min(rows.len().checked_sub(1)?);
                    let w = nearest_wrap_row_for_display_row(&rows, row);
                    let &(li, start, _) = wrap_rows.get(w)?;
                    let ls = *index.paragraph_starts.get(li)?;
                    let line = &index.text[ls..];
                    Some(
                        ls + line
                            .char_indices()
                            .nth(start)
                            .map_or(line.len(), |(b, _)| b),
                    )
                };
                let starts: Vec<usize> = pages.iter().filter_map(|&row| byte_at(row)).collect();
                (byte_at(top_row).unwrap_or(0), starts)
            };
            self.state
                .update(cx, |s, _| s.sync_read_page(scroll_top, starts))
        } else {
            self.state.read(cx).ui().read_page.unwrap_or(0)
        };
        let page = left + usize::from(self.pane == Pane::Secondary);
        let start = pages.get(page).copied().unwrap_or(rows.len());
        let end = pages.get(page + 1).copied().unwrap_or(rows.len());
        self.scroll_handle
            .set_offset(point(offset.x, px(-(start as f32 * slot))));
        start..end
    }

    /// Centers the cursor's line, so a Nav jump to a visible line still moves.
    fn scroll_to_cursor_centered(&self, cx: &Context<Self>) {
        let Some((cursor_top, viewport_h, max_y, offset_x, zoom, normal_size_px, line_spacing)) =
            self.cursor_scroll_geometry(cx)
        else {
            return;
        };
        let target_visible_top =
            cursor_top - (viewport_h - line_height_px(normal_size_px, line_spacing) * zoom) / 2.0;
        let new_y = (-target_visible_top).clamp(-max_y.max(0.0), 0.0);
        self.scroll_handle.set_offset(point(offset_x, px(new_y)));
    }

    /// Vim `zt`.
    fn scroll_to_cursor_top(&self, cx: &Context<Self>) {
        let Some((cursor_top, _viewport_h, max_y, offset_x, _zoom, _normal_size_px, _line_spacing)) =
            self.cursor_scroll_geometry(cx)
        else {
            return;
        };
        let new_y = (-cursor_top).clamp(-max_y.max(0.0), 0.0);
        self.scroll_handle.set_offset(point(offset_x, px(new_y)));
    }

    /// Real vim's `zb`: scrolls so the cursor's line sits at the bottom
    /// edge of the viewport.
    fn scroll_to_cursor_bottom(&self, cx: &Context<Self>) {
        let Some((cursor_top, viewport_h, max_y, offset_x, zoom, normal_size_px, line_spacing)) =
            self.cursor_scroll_geometry(cx)
        else {
            return;
        };
        let target_visible_top =
            cursor_top - (viewport_h - line_height_px(normal_size_px, line_spacing) * zoom);
        let new_y = (-target_visible_top).clamp(-max_y.max(0.0), 0.0);
        self.scroll_handle.set_offset(point(offset_x, px(new_y)));
    }

    /// `$`/`0`/Home/End target the visual row, not the paragraph (debate paragraphs are very long);
    /// `g$`/`g0` give the logical line.
    fn move_cursor_to_row_edge(&self, cx: &mut Context<Self>, edge: RowEdge, extend: bool) {
        let (cursor_line, cursor_col) = self.state.read(cx).pane_cursor_line_col(self.pane);
        let viewport_width = text_bounds(
            self.scroll_handle.bounds(),
            self.state.read(cx).preferences().max_text_width_px,
        )
        .1
        .size
        .width
        .as_f32();
        let cache = self.row_tables(cx, viewport_width);
        let current_row = visual_row_for_line_col(&cache.rows, cursor_line, cursor_col);
        let (line, row_start, row_end) = cache.rows[current_row];
        let line_chars: Vec<char> = cache.line(line).chars().collect();
        let target_col = row_edge_target_col(edge, &line_chars, row_start, row_end);

        self.state.update(cx, |state, cx| {
            if extend {
                state.extend_selection_to_line_col(line, target_col);
            } else {
                state.set_cursor_from_line_col(line, target_col);
            }
            cx.notify();
        });
        self.scroll_to_cursor(cx);
    }

    fn move_cursor_visual_row(&self, cx: &mut Context<Self>, delta: isize, extend: bool) {
        // Up/Down by visual row, preserving on-screen position; `extend` for Shift.
        let idx = self.tab_index(cx);
        let state = self.state.read(cx);
        let (cursor_line, cursor_col) = state.pane_cursor_line_col(self.pane);
        let zoom = state.zoom();
        let normal_size_px = state.effective_normal_size_half_points() as f32 / 2.0;
        let paragraphs = idx
            .and_then(|i| state.workspace().tabs.get(i))
            .map(|t| t.document.paragraphs())
            .unwrap_or_default();

        let viewport_width = text_bounds(
            self.scroll_handle.bounds(),
            self.state.read(cx).preferences().max_text_width_px,
        )
        .1
        .size
        .width
        .as_f32();
        let (rows, _, _) = self.cached_or_fresh_row_tables(cx, viewport_width);

        let current_row = visual_row_for_line_col(&rows, cursor_line, cursor_col);
        let (_, row_start, _) = rows[current_row];
        let col_in_row = cursor_col - row_start;

        let Some((target_line, target_col)) = visual_row_step(
            &rows,
            current_row,
            col_in_row,
            delta,
            paragraphs,
            normal_size_px,
            zoom,
            &body_render_font(self.state.read(cx).effective_body_font()),
        ) else {
            return; // no-op past the first/last visual row
        };

        self.state.update(cx, |state, cx| {
            if extend {
                state.extend_selection_to_line_col(target_line, target_col);
            } else {
                state.set_cursor_from_line_col(target_line, target_col);
            }
            cx.notify();
        });
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Separate from `process_key` so macro replay can reuse it.
        // A real keystroke dismisses the context menu; not in `process_key`, which macro replay
        // uses.
        if self.state.read(cx).ui().editor_context_menu.is_some() {
            self.state.update(cx, |s, cx| {
                s.close_editor_context_menu();
                cx.notify();
            });
        }

        // Match ranges are byte offsets that can't follow edits. Bound keys never reach here.
        if self
            .state
            .read(cx)
            .workspace()
            .tabs
            .get(self.tab_index(cx).unwrap_or(usize::MAX))
            .is_some_and(|t| !t.similar_ranges.is_empty())
        {
            self.state.update(cx, |s, cx| {
                s.clear_similar_selection();
                cx.notify();
            });
        }

        let ks = &event.keystroke;

        self.process_key(
            &ks.key,
            ks.modifiers.shift,
            ks.modifiers.control,
            ks.modifiers.platform,
            ks.key_char.as_deref(),
            window,
            cx,
        );
    }
}

/// Right-click menu; clipboard items dispatch the existing global actions.
fn render_context_menu(
    menu: EditorContextMenu,
    p: Palette,
    has_selection: bool,
    state_handle: &Entity<AppState>,
) -> AnyElement {
    let (x, y) = menu.position;

    // Shared row chrome. Every item closes the menu; what it does *after* that
    // is the caller's closure.
    let row = |id: ElementId, label: String, enabled: bool, color: u32| {
        div()
            .id(id)
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .text_sm()
            .text_color(rgb(if enabled { color } else { p.text_faint }))
            .when(enabled, |d| {
                d.cursor_pointer().hover(move |s| s.bg(rgb(p.chrome_hover)))
            })
            .child(label)
    };
    let separator = || div().h(px(1.0)).my(px(4.0)).bg(rgb(p.border_subtle));

    // Cut/Copy are no-ops without a selection; show them muted rather than
    // hiding them so the menu doesn't change shape between clicks.
    let action_item = |id: &'static str,
                       label: &'static str,
                       enabled: bool,
                       action: fn() -> Box<dyn Action>,
                       state: Entity<AppState>| {
        row(id.into(), label.to_string(), enabled, p.text).when(enabled, |d| {
            d.on_click(move |_ev, window, cx| {
                state.update(cx, |s, cx| {
                    s.close_editor_context_menu();
                    cx.notify();
                });
                window.dispatch_action(action(), cx);
            })
        })
    };

    let mut panel = div()
        .flex()
        .flex_col()
        // Wide enough for "Add to Dictionary" without wrapping; suggestions
        // are single words and comfortably shorter.
        .w(px(180.0))
        .bg(rgb(p.chrome))
        .border_1()
        .border_color(rgb(p.border))
        .rounded(px(6.0))
        .shadow_lg()
        .py(px(4.0))
        // Keeps the editor's own left-mouse-down (which closes this menu and
        // moves the caret) from firing before the item's on_click.
        .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation());

    if let Some(target) = &menu.spell_target {
        if target.suggestions.is_empty() {
            panel = panel.child(
                div()
                    .h(px(26.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .text_sm()
                    .italic()
                    .text_color(rgb(p.text_faint))
                    .child("No suggestions"),
            );
        } else {
            for (i, suggestion) in target.suggestions.iter().enumerate() {
                let state = state_handle.clone();
                let target = target.clone();
                let replacement = suggestion.clone();
                panel = panel.child(
                    row(
                        ("editor-ctx-suggestion", i).into(),
                        suggestion.clone(),
                        true,
                        p.text,
                    )
                    .on_click(move |_ev, _window, cx| {
                        state.update(cx, |s, cx| {
                            s.replace_spell_target(&target, &replacement);
                            s.close_editor_context_menu();
                            cx.notify();
                        });
                    }),
                );
            }
        }
        panel = panel.child(separator());
    }

    // ── Clipboard ──────────────────────────────────────────────────────────
    panel = panel
        .child(action_item(
            "editor-ctx-cut",
            "Cut",
            has_selection,
            || Box::new(CutAction),
            state_handle.clone(),
        ))
        .child(action_item(
            "editor-ctx-copy",
            "Copy",
            has_selection,
            || Box::new(CopyAction),
            state_handle.clone(),
        ))
        .child(action_item(
            "editor-ctx-paste",
            "Paste",
            true,
            || Box::new(PasteAction),
            state_handle.clone(),
        ));

    // ── Add to Dictionary ──────────────────────────────────────────────────
    if let Some(target) = &menu.spell_target {
        let state = state_handle.clone();
        let word = target.word.clone();
        panel = panel.child(separator()).child(
            row(
                "editor-ctx-add-to-dict".into(),
                "Add to Dictionary".to_string(),
                true,
                p.text,
            )
            .on_click(move |_ev, _window, cx| {
                state.update(cx, |s, cx| {
                    s.add_to_user_dictionary(&word);
                    s.close_editor_context_menu();
                    cx.notify();
                });
            }),
        );
    }

    let dismiss_state = state_handle.clone();
    deferred(
        anchored()
            .position(point(px(x), px(y)))
            .snap_to_window()
            .child(
                div()
                    .id("editor-context-menu-dismiss")
                    .on_mouse_down_out(move |_ev: &MouseDownEvent, _window, cx| {
                        dismiss_state.update(cx, |s, cx| {
                            if s.ui().editor_context_menu.is_some() {
                                s.close_editor_context_menu();
                                cx.notify();
                            }
                        });
                    })
                    .child(panel),
            ),
    )
    .with_priority(1)
    .into_any_element()
}
fn render_line(
    line: &str,
    cursor_col: Option<usize>,
    selections: &[(usize, usize)],
    run_spans: &[(usize, usize, usize)],
    para: Option<&Paragraph>,
    prev_has_box: bool,
    zoom: f32,
    pal: Palette,
    cursor_style: CursorStyle,
    misspelled: &[(usize, usize)],
    misspelled_color: u32,
    // Paint only what is read aloud; layout is unchanged.
    invisibility: bool,
    cite_size_half_points: u16,
    // The fold marker must sit inside the box, beside a `flex_1` line wrapper or centering breaks.
    fold_toggle: Option<AnyElement>,
    // List marker for the first row, composed like `fold_toggle`.
    list_marker: Option<AnyElement>,
    // Pictures wider than this are shown scaled down to it — the gap this row
    // reserves for one has to match `PictureDecoration`'s drawing of it.
    max_picture_width_px: f32,
    // The configured body size (unzoomed), for sizing superscripts.
    normal_size_px: f32,
    // A note reference's on-screen label (its number) and its text.
    note_label: &dyn Fn(&FootnoteRef) -> (String, String),
    // The text of the comments with these ids.
    comment_label: &dyn Fn(&[String]) -> String,
    // Show formatting mode: this row's wrap index (a stable id base). Each
    // run is outlined and names its formatting on hover.
    show_formatting: Option<usize>,
) -> Div {
    // Renders one visual row: split by formatting run, then by cursor/selection.
    let line = display_line(line);
    let chars: Vec<char> = line.chars().collect();

    // Tag is the card style at heading level 4 (`CardStyleKind::heading_level`),
    // and a Tag line is read aloud in full.
    let heading = para.map(|p| p.heading).unwrap_or(0);
    // Could plain body text hide here? If not, take the fast path.
    let hides_anything = run_is_hidden(
        invisibility,
        heading,
        false,
        false,
        0,
        cite_size_half_points,
    );

    // Single-element fast paths can't express hidden runs, list markers, pictures or note numbers.
    let has_pictures = para.is_some_and(|p| {
        p.runs
            .iter()
            .any(|r| r.drawing.is_some() || r.footnote.is_some() || !r.comments.is_empty())
    });
    // Superscripts are wrapped in their own lifted span (below), which the
    // fast paths can't express either.
    let has_scripts = para.is_some_and(|p| p.runs.iter().any(is_script));
    if !hides_anything
        && !has_pictures
        && !has_scripts
        && cursor_col.is_none()
        && selections.is_empty()
        && misspelled.is_empty()
        && list_marker.is_none()
        && show_formatting.is_none()
    {
        // Alignment and box-shaped paint need the full path; a bare div would stretch highlights
        // and ignore alignment.
        use crate::docx_parser::Alignment;
        let needs_alignment = para.is_some_and(|p| !matches!(p.alignment, Alignment::Left));
        if run_spans.is_empty() {
            if !needs_alignment {
                return div().flex_shrink_0().child(line.to_string());
            }
        } else if let [(start, end, run_idx)] = run_spans {
            if *start == 0 && *end == chars.len() {
                let run = para.and_then(|p| p.runs.get(*run_idx));
                if run.is_none() && !needs_alignment {
                    return div().flex_shrink_0().child(line.to_string());
                }
                if !needs_alignment && !paints_run_box(run) {
                    return apply_run_style(div().flex_shrink_0(), run, zoom, pal)
                        .child(line.to_string());
                }
            }
        }
    }

    let effective_spans: Vec<(usize, usize, usize)> = if run_spans.is_empty() {
        vec![(0, chars.len(), usize::MAX)]
    } else if has_pictures {
        split_object_spans(run_spans, &chars, para)
    } else {
        run_spans.to_vec()
    };

    // A plain loop so the gap separator carries across runs and segments.
    let mut spans: Vec<AnyElement> = Vec::new();
    // Something was dropped since the last painted fragment.
    let mut pending_gap = false;
    // A fragment has already been painted on this row, so a gap would sit
    // between two things rather than indenting the row.
    let mut emitted_any = false;

    for (run_start, run_end, run_idx) in effective_spans {
        let run = para.and_then(|p| p.runs.get(run_idx));
        let sub_len = run_end - run_start;
        let sub_cursor = sub_cursor_for_run(cursor_col, run_start, run_end, chars.len());
        let sub_selections: Vec<(usize, usize)> = selections
            .iter()
            .filter_map(|&(s, e)| {
                let (clipped_start, clipped_end) = (s.max(run_start), e.min(run_end));
                (clipped_start < clipped_end)
                    .then(|| (clipped_start - run_start, clipped_end - run_start))
            })
            .collect();
        // Same clip-and-rebase as `sub_selection`, for each squiggle
        // range that overlaps this run.
        let sub_misspelled: Vec<(usize, usize)> = misspelled
            .iter()
            .filter_map(|&(s, e)| {
                let (clipped_start, clipped_end) = (s.max(run_start), e.min(run_end));
                (clipped_start < clipped_end)
                    .then(|| (clipped_start - run_start, clipped_end - run_start))
            })
            .collect();
        let hidden = run_is_hidden(
            invisibility,
            heading,
            run.is_some_and(always_read),
            run.is_some_and(|r| r.bold),
            run.map(|r| r.size).unwrap_or(0),
            cite_size_half_points,
        );

        for (start, end, style, is_misspelled) in
            line_segments(sub_len, sub_cursor, &sub_selections, &sub_misspelled)
        {
            // Hidden text is dropped from layout; only the cursor cell survives.
            if hidden && style != SegmentStyle::Cursor {
                pending_gap = true;
                continue;
            }

            // One separator per hidden stretch; none leading or trailing.
            if pending_gap && emitted_any {
                spans.push(
                    div()
                        .flex_shrink_0()
                        .w(px(HIDDEN_TEXT_GAP_PX * zoom))
                        .into_any_element(),
                );
            }
            pending_gap = false;

            // Reserve the picture's width; `PictureDecoration` paints over the gap.
            if start < end && chars[run_start + start] == OBJECT_CHAR {
                if let Some(drawing) = run.and_then(|r| r.drawing.as_ref()) {
                    let (width, _) = drawing_size_px(drawing, zoom, max_picture_width_px);
                    spans.push(
                        div()
                            .flex_shrink_0()
                            .w(px(width))
                            .when(style != SegmentStyle::Plain, |d| {
                                d.border_b_2().border_color(rgb(pal.accent))
                            })
                            .into_any_element(),
                    );
                    emitted_any = true;
                    continue;
                }
            }

            // Cursor past end of line: render a space.
            let note = run
                .and_then(|r| r.footnote.as_ref())
                .filter(|_| start < end && chars[run_start + start] == OBJECT_CHAR);
            let (text, note_text) = match note {
                Some(note) => {
                    let (label, text) = note_label(note);
                    (label, Some(text))
                }
                None if start == end => (" ".to_string(), None),
                None => (
                    chars[run_start + start..run_start + end].iter().collect(),
                    None,
                ),
            };
            let segment = render_segment(
                text,
                run,
                style,
                zoom,
                pal,
                cursor_style,
                is_misspelled.then_some(misspelled_color),
                hidden,
            );
            spans.push(match (run.filter(|r| is_script(r)), note.zip(note_text)) {
                // The note id is unique per reference until the paragraph is edited.
                (Some(r), Some((note, note_text))) => {
                    let size = run_base_size_px(para, Some(r), normal_size_px, zoom);
                    script_span(para, r, normal_size_px, zoom)
                        .w(px(note_mark_width_px(size * SCRIPT_SCALE)))
                        .id(ElementId::named_usize(
                            "note-ref",
                            note as *const FootnoteRef as usize,
                        ))
                        .tooltip(move |_window, cx| {
                            cx.new(|_| crate::formatting_ribbon::RibbonTooltip {
                                label: note_text.clone().into(),
                                palette: pal,
                            })
                            .into()
                        })
                        .child(segment)
                        .into_any_element()
                }
                (Some(r), None) => script_span(para, r, normal_size_px, zoom)
                    .child(segment)
                    .into_any_element(),
                _ => segment,
            });
            // Commented text: underlined, with the comment on hover. The negative margin keeps the
            // line from taking layout space.
            if let Some(r) = run.filter(|r| !r.comments.is_empty()) {
                let inner = spans.pop().expect("just pushed");
                let label: SharedString = comment_label(&r.comments).into();
                spans.push(
                    div()
                        .id(ElementId::named_usize(
                            "comment",
                            (r as *const crate::document::Run as usize)
                                .wrapping_add(run_start + start),
                        ))
                        .flex_shrink_0()
                        .border_b_2()
                        .mb(px(-2.0))
                        .border_color(rgb(pal.accent))
                        .tooltip(move |_window, cx| {
                            cx.new(|_| crate::formatting_ribbon::RibbonTooltip {
                                label: label.clone(),
                                palette: pal,
                            })
                            .into()
                        })
                        .child(inner)
                        .into_any_element(),
                );
            }
            // Outlined with negative margins so the 1px border takes no
            // layout space: wrap and click math stay unchanged.
            if let (Some(row), Some(r), None) = (show_formatting, run, note) {
                let inner = spans.pop().expect("just pushed");
                let desc: SharedString =
                    crate::document_ops::describe_run(r, (normal_size_px * 2.0).round() as u16)
                        .into();
                spans.push(
                    div()
                        .id(ElementId::named_usize(
                            "fmt-run",
                            row * 4096 + run_start + start,
                        ))
                        .flex_shrink_0()
                        .border_1()
                        .m(px(-1.0))
                        .border_color(rgb(pal.border))
                        .tooltip(move |_window, cx| {
                            cx.new(|_| crate::formatting_ribbon::RibbonTooltip {
                                label: desc.clone(),
                                palette: pal,
                            })
                            .into()
                        })
                        .child(inner)
                        .into_any_element(),
                );
            }
            emitted_any = true;
        }
    }

    // `items_end` keeps mixed sizes on a baseline; `w_full` is needed for alignment. Content must
    // overflow its slot upward, never shrink, on every path.
    let mut line_div = div()
        .flex_shrink_0()
        .flex()
        .flex_row()
        .w_full()
        .items_end()
        .children(spans);
    // Apply paragraph-level alignment if available
    if let Some(p) = para {
        use crate::docx_parser::Alignment;
        line_div = match p.alignment {
            Alignment::Center => line_div.justify_center(),
            Alignment::Right => line_div.justify_end(),
            // Justify draws as Left: spreading spans apart would open gaps mid-word, and hit-testing
            // assumes no stretch.
            Alignment::Left | Alignment::Justify => line_div.justify_start(),
        };

        // Full-width box wrapper, content aligned inside.
        let has_box = p.runs.iter().any(|r| r.box_format);
        if has_box {
            let mut box_div = div()
                .w_full()
                .border_color(rgb(pal.text))
                .px(px(8.0))
                .py(px(8.0));

            // Markers go inside the border.
            let leading: Vec<AnyElement> = fold_toggle.into_iter().chain(list_marker).collect();
            box_div = if leading.is_empty() {
                box_div.child(line_div)
            } else {
                box_div
                    .flex()
                    .flex_row()
                    .items_center()
                    .children(leading)
                    .child(div().flex_1().min_w_0().child(line_div))
            };

            // Merge adjacent boxes. Border width must match `CARD_BOX_EXTRA_PX`.
            if prev_has_box {
                box_div = box_div.border_b_2().border_l_2().border_r_2();
            } else {
                box_div = box_div.border_2();
            }

            return box_div.flex_shrink_0();
        }
    }
    let leading: Vec<AnyElement> = fold_toggle.into_iter().chain(list_marker).collect();
    match leading.is_empty() {
        false => div()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .children(leading)
            .child(div().flex_1().min_w_0().child(line_div)),
        true => line_div,
    }
}

/// Shrinks and raises/lowers superscript, subscript and note numbers.
fn script_span(para: Option<&Paragraph>, run: &Run, normal_size_px: f32, zoom: f32) -> Div {
    let size = run_base_size_px(para, Some(run), normal_size_px, zoom);
    let lift = if run.vert_align == VertAlign::Sub {
        -0.15
    } else {
        0.33
    };
    div()
        .flex_shrink_0()
        .text_size(px(size * SCRIPT_SCALE))
        .mb(px(size * lift))
}

fn render_segment(
    text: String,
    run: Option<&Run>,
    style: SegmentStyle,
    zoom: f32,
    pal: Palette,
    cursor_style: CursorStyle,
    misspelled: Option<u32>,
    hidden: bool,
) -> AnyElement {
    // Run style first so the cursor/selection overlay wins; `flex_shrink(0)` keeps highlights to
    // the text width.
    let el = apply_run_style(div().flex_shrink(0.0), run, zoom, pal);
    let el = match style {
        SegmentStyle::Cursor => match cursor_style {
            // Invert the run's actual colors, not the unhighlighted page:
            // using editor_bg here punches a page-colored glyph into highlights.
            CursorStyle::Block => {
                let (foreground, background) =
                    crate::editor::color::run_colors(run, pal.text, pal.editor_bg);
                el.bg(rgb(foreground)).text_color(rgb(background))
            }
            // The line caret is an overlay, so text doesn't shift.
            CursorStyle::Line => el.relative().child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px((2.0 * zoom).max(1.0)))
                    .bg(rgb(pal.text)),
            ),
        },
        // A div has one bg, so the selection tint is an overlay above any run highlight.
        SegmentStyle::Selection => el.relative().child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .w_full()
                .h_full()
                .bg(rgba((pal.selection << 8) | 0x80)),
        ),
        SegmentStyle::Plain => el,
    };
    // A div has one `underline`, so an underlined misspelled run paints a transparent copy carrying
    // the squiggle.
    // Applied last to win the glyph color; caret and selection backgrounds stay.
    let el = if hidden {
        el.text_color(transparent_black())
    } else {
        el
    };

    let formatting_underline = run.is_some_and(|r| r.underline || r.double_underline);
    let double_underline = !hidden && run.is_some_and(|r| r.double_underline);

    // GPUI has no double underline: a transparent copy draws the second stroke, with an explicit
    // color.
    let underline_hex = run
        .and_then(|r| r.color.as_deref())
        .and_then(|c| u32::from_str_radix(c, 16).ok())
        .unwrap_or(pal.text);
    let double_underline_overlay = double_underline.then(|| {
        div()
            .absolute()
            .left_0()
            .top(px(3.0 * zoom))
            .text_color(transparent_black())
            .underline()
            .text_decoration_color(rgb(underline_hex))
            .child(text.clone())
    });

    match misspelled {
        Some(color) if formatting_underline => el
            .relative()
            .child(text.clone())
            .children(double_underline_overlay)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .text_color(transparent_black())
                    .underline()
                    .text_decoration_wavy()
                    .text_decoration_color(rgb(color))
                    .child(text),
            )
            .into_any_element(),
        Some(color) => el
            .underline()
            .text_decoration_wavy()
            .text_decoration_color(rgb(color))
            .child(text)
            .into_any_element(),
        None if double_underline => el
            .relative()
            .child(text.clone())
            .children(double_underline_overlay)
            .into_any_element(),
        None => el.child(text).into_any_element(),
    }
}

fn apply_run_style(el: Div, run: Option<&Run>, zoom: f32, pal: Palette) -> Div {
    // Maps `Run` fields to GPUI styles.
    let Some(run) = run else { return el };
    let mut el = el;
    if run.bold {
        el = el.font_weight(FontWeight::BOLD);
    }
    if run.italic {
        el = el.italic();
    }
    if run.underline {
        el = el.underline();
    }
    if run.double_underline {
        el = el.underline();
    }
    if run.strikethrough {
        el = el.line_through();
    }
    // Inset box-shadow, not a border: a border would add to layout height.
    if run.emphasis_boxed {
        el = el.shadow(vec![BoxShadow {
            color: rgb(pal.text).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.0),
            inset: true,
        }]);
    }
    if run.highlight {
        let (_, highlight_hex) =
            crate::editor::color::run_colors(Some(run), pal.text, pal.editor_bg);
        el = el.bg(rgb(highlight_hex));
    }
    // A script run's size is set by its `script_span` wrapper instead.
    if run.size > 0 && !is_script(run) {
        el = el.text_size(px(run.size as f32 / 2.0 * zoom));
    }
    // Only fonts with all four faces are applied, or GPUI drops bold/italic. The run keeps its own
    // name for saving.
    if let Some(font_name) = run.font.as_deref().and_then(render_font) {
        el = el.font_family(font_name.into_owned());
    }
    if let Some(color) = &run.color {
        if let Ok(value) = u32::from_str_radix(color, 16) {
            el = el.text_color(rgb(value));
        }
    }
    el
}

/// Marker gutter, first visual row only. ponytail: wrapped rows are flush-left; add a hanging
/// indent if that matters.
pub(crate) const LIST_GUTTER_PX: f32 = 28.0;
fn usable_wrap_width(viewport_width_px: f32) -> f32 {
    // Viewport minus padding; `f32::MAX` before first layout.
    // Always reserve the scrollbar gutter, so its appearance doesn't rewrap the document.
    let usable = viewport_width_px - 2.0 * CONTENT_PADDING_PX - SCROLLBAR_GUTTER_PX;
    if usable <= 0.0 {
        f32::MAX
    } else {
        usable
    }
}

pub(crate) fn char_width_fn(cx: &App, font: Font, font_size_px: f32) -> impl FnMut(char) -> f32 {
    // Real glyph widths, cached per char: documents call this once per occurrence. `FnMut`, since a
    // RefCell cache hit a double borrow.
    let text_system = cx.text_system().clone();
    let font_id = text_system.resolve_font(&font);
    let mut ascii_cache: [Option<f32>; 128] = [None; 128];
    let mut other_cache: std::collections::HashMap<char, f32> = std::collections::HashMap::new();
    move |c: char| {
        // Must match `display_line`'s control-char substitution.
        let c = if c.is_control() { ' ' } else { c };
        if (c as u32) < 128 {
            let idx = c as usize;
            if let Some(w) = ascii_cache[idx] {
                return w;
            }
            let w = text_system
                .layout_width(font_id, px(font_size_px), c)
                .as_f32();
            ascii_cache[idx] = Some(w);
            w
        } else if let Some(&w) = other_cache.get(&c) {
            w
        } else {
            let w = text_system
                .layout_width(font_id, px(font_size_px), c)
                .as_f32();
            other_cache.insert(c, w);
            w
        }
    }
}

/// Detected from the signature, not the file name; `None` (e.g. EMF/WMF) gets a placeholder.
pub(crate) fn picture_format(bytes: &[u8]) -> Option<ImageFormat> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some(ImageFormat::Png),
        [0xFF, 0xD8, 0xFF, ..] => Some(ImageFormat::Jpeg),
        [b'G', b'I', b'F', b'8', ..] => Some(ImageFormat::Gif),
        [b'B', b'M', ..] => Some(ImageFormat::Bmp),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(ImageFormat::Webp),
        _ => None,
    }
}

/// `family` must already be registered, or a fallback font gets measured.
pub(crate) fn measure_advance_ratio(cx: &App, family: &str) -> f32 {
    const SAMPLE: &str = "abcdefghijklmnopqrstuvwxyz0123456789";
    let mut measure = char_width_fn(cx, font(family.to_string()), FONT_SIZE_PX);
    let total: f32 = SAMPLE.chars().map(&mut measure).sum();
    total / (SAMPLE.chars().count() as f32 * FONT_SIZE_PX)
}

pub(crate) fn visual_rows_for_viewport(
    cx: &App,
    lines: &[&str],
    viewport_width_px: f32,
    zoom: f32,
    paragraphs: &[Paragraph],
    normal_size_px: f32,
    prev: Option<&RowCache>,
    body_font: &str,
) -> (Vec<(usize, usize, usize)>, WrapKey) {
    // The single entry point for building rows, so all callers agree.
    let reference_px = FONT_SIZE_PX * zoom;
    // A Vec, not a HashMap: consulted per character, and hashing the font name dominated re-wrap.
    let mut measures: Vec<(String, Box<dyn FnMut(char) -> f32>)> = vec![
        (
            FONT_FAMILY.to_string(),
            Box::new(char_width_fn(cx, font(FONT_FAMILY), reference_px)),
        ),
        (
            CURATED_SERIF_FONT.to_string(),
            Box::new(char_width_fn(cx, font(CURATED_SERIF_FONT), reference_px)),
        ),
    ];

    // Measure each char at the size and font it paints at. The list gutter reserves the deepest
    // marker for all lines (one wrap width).
    let list_gutter = paragraphs
        .iter()
        .filter_map(|p| p.list)
        .map(|item| LIST_GUTTER_PX * (item.level as f32 + 1.0) * zoom)
        .fold(0.0, f32::max);
    let wrap_width_px = (usable_wrap_width(viewport_width_px) - list_gutter).max(1.0);

    let mut cached_spans: Option<(usize, Vec<(usize, usize, usize)>)> = None;
    // The run last measured: its line, char range, index in `measures`, and size.
    let mut in_run: Option<(usize, std::ops::Range<usize>, usize, f32)> = None;
    let scale = |size: f32| match reference_px > 0.0 {
        // Advances scale linearly with size, so one measurement covers all sizes.
        true => size / reference_px,
        false => 1.0,
    };
    let mut width_at = |line_idx: usize, char_idx: usize, ch: char| {
        if let Some((line, chars, slot, size)) = &in_run {
            if *line == line_idx && chars.contains(&char_idx) && ch != OBJECT_CHAR {
                return (measures[*slot].1)(ch) * scale(*size);
            }
        }
        if cached_spans.as_ref().map(|(i, _)| *i) != Some(line_idx) {
            let spans = paragraphs
                .get(line_idx)
                .map(paragraph_run_char_spans)
                .unwrap_or_default();
            cached_spans = Some((line_idx, spans));
        }
        let spans = cached_spans
            .as_ref()
            .map(|(_, s)| s.as_slice())
            .unwrap_or(&[]);
        let para = paragraphs.get(line_idx);
        // A picture is as wide as it's shown, so a wide one gets a row of
        // its own instead of being measured as one glyph.
        if ch == OBJECT_CHAR {
            if let Some(drawing) = char_drawing(para, spans, char_idx) {
                return drawing_size_px(drawing, zoom, wrap_width_px).0;
            }
        }
        let size = effective_char_size_px(para, spans, char_idx, normal_size_px, zoom);
        if ch == OBJECT_CHAR && char_note(para, spans, char_idx).is_some() {
            return note_mark_width_px(size);
        }
        let font_name = effective_char_font(para, spans, char_idx, body_font);
        // An imported font's measurement is built the first time a run
        // names it, and reused for the rest of this pass.
        let slot = match measures
            .iter()
            .position(|(name, _)| name == font_name.as_ref())
        {
            Some(i) => i,
            None => {
                measures.push((
                    font_name.to_string(),
                    Box::new(char_width_fn(cx, font(font_name.to_string()), reference_px)),
                ));
                measures.len() - 1
            }
        };
        let span = spans.partition_point(|&(_, end, _)| end <= char_idx);
        in_run = spans
            .get(span)
            .map(|&(start, end, _)| (line_idx, start..end, slot, size));
        (measures[slot].1)(ch) * scale(size)
    };

    let key = WrapKey {
        wrap_width_px,
        zoom,
        normal_size_px,
        body_font: body_font.to_string(),
    };
    // `prev`'s rows are reusable only if they were measured the same way.
    let reuse = prev
        .filter(|cache| cache.wrap_key == key)
        .map(|cache| (cache.paragraphs.as_slice(), cache.rows.as_slice()));
    let rows =
        build_visual_rows_reusing(lines, paragraphs, reuse, key.wrap_width_px, &mut width_at);
    (rows, key)
}

fn visual_row_step(
    rows: &[(usize, usize, usize)],
    current_row: usize,
    col_in_row: usize,
    delta: isize,
    paragraphs: &[Paragraph],
    normal_size_px: f32,
    zoom: f32,
    body_font: &str,
) -> Option<(usize, usize)> {
    // Up/Down carry the pixel x, not the column, since row sizes differ. `None` past the first/last
    // row.
    let target_row = current_row as isize + delta;
    if target_row < 0 || target_row as usize >= rows.len() {
        return None;
    }
    let (cur_line, cur_row_start, cur_row_end) = rows[current_row];
    let cur_spans = paragraphs
        .get(cur_line)
        .map(paragraph_run_char_spans)
        .unwrap_or_default();
    let target_x = x_for_col_in_row(
        col_in_row,
        paragraphs.get(cur_line),
        &cur_spans,
        cur_row_start,
        cur_row_end,
        normal_size_px,
        zoom,
        body_font,
    );

    let (target_line, target_row_start, target_row_end) = rows[target_row as usize];
    let target_spans = paragraphs
        .get(target_line)
        .map(paragraph_run_char_spans)
        .unwrap_or_default();
    let target_col_in_row = column_for_x_in_row(
        target_x,
        paragraphs.get(target_line),
        &target_spans,
        target_row_start,
        target_row_end,
        normal_size_px,
        zoom,
        body_font,
    );
    Some((target_line, target_row_start + target_col_in_row))
}
/// GPUI's measured row height (can differ from the computed one by device-pixel snapping).
/// `ItemSize.item` is the viewport, so use `contents.height / item_count`.
fn extend_auto_scroll_selection(
    state: &Entity<AppState>,
    row_cache: &RefCell<Vec<Rc<RowCache>>>,
    list_handle: &UniformListScrollHandle,
    list_len: usize,
    position: Point<Pixels>,
    bounds: Bounds<Pixels>,
    scroll_y: f32,
    cx: &mut App,
) {
    // What is on screen, so its layout is there already.
    let Some(cache) = row_cache.borrow().first().cloned() else {
        return;
    };
    let st = state.read(cx);
    let bounds = text_bounds(bounds, st.preferences().max_text_width_px).1;
    let zoom = st.zoom();
    let body_font = body_render_font(st.effective_body_font());
    let font_size_px = st.effective_normal_size_half_points() as f32 / 2.0;
    let line_spacing = st.preferences().line_spacing;
    let row_height_px = real_row_height_px(list_handle, list_len, font_size_px, zoom, line_spacing);
    let (line, col) = line_col_from_mouse_position(
        position,
        bounds,
        scroll_y,
        &cache.rows,
        &cache.display_to_wrap,
        zoom,
        font_size_px,
        &cache.paragraphs,
        row_height_px,
        &body_font,
    );
    state.update(cx, |state, cx| {
        state.extend_selection_to_line_col(line, col);
        cx.notify();
    });
}

pub(crate) fn real_row_height_px(
    handle: &UniformListScrollHandle,
    item_count: usize,
    font_size_px: f32,
    zoom: f32,
    line_spacing: f32,
) -> f32 {
    if item_count == 0 {
        return row_slot_px(font_size_px, line_spacing, zoom);
    }
    handle
        .0
        .borrow()
        .last_item_size
        .map(|s| s.contents.height.as_f32() / item_count as f32)
        .filter(|h| *h > 0.0)
        .unwrap_or_else(|| row_slot_px(font_size_px, line_spacing, zoom))
}

pub(crate) fn line_col_from_mouse_position(
    position: Point<Pixels>,
    content_bounds: Bounds<Pixels>,
    scroll_offset_y: f32,
    rows: &[(usize, usize, usize)],
    display_to_wrap: &[Option<usize>],
    zoom: f32,
    font_size_px: f32,
    paragraphs: &[Paragraph],
    // Measured row height (`real_row_height_px`); a computed one drifts over long files.
    row_height_px: f32,
    body_font: &str,
) -> (usize, usize) {
    // Window position to (line, column), shared by click and drag. `content_bounds` is the fixed
    // viewport; `scroll_offset_y` is <= 0.
    // Subtract the content padding.
    let local_x = position.x.as_f32() - content_bounds.origin.x.as_f32() - CONTENT_PADDING_PX;
    let local_y = position.y.as_f32()
        - content_bounds.origin.y.as_f32()
        - CONTENT_PADDING_PX
        - scroll_offset_y;
    let display_row = line_for_y(local_y, row_height_px, display_to_wrap.len());

    // Spacer slots belong to the content row they precede.
    let visual_row = nearest_wrap_row_for_display_row(display_to_wrap, display_row);

    // Resolve the row first: it determines character widths.
    let (logical_line, row_start, row_end) = rows[visual_row];
    let para = paragraphs.get(logical_line);
    let spans = para.map(paragraph_run_char_spans).unwrap_or_default();
    // Undo the center/right alignment indent.
    use crate::docx_parser::Alignment;
    let text_width = x_for_col_in_row(
        row_end - row_start,
        para,
        &spans,
        row_start,
        row_end,
        font_size_px,
        zoom,
        body_font,
    );
    let avail_width = usable_wrap_width(content_bounds.size.width.as_f32());
    let indent = match para.map(|p| p.alignment) {
        Some(Alignment::Center) => ((avail_width - text_width) / 2.0).max(0.0),
        Some(Alignment::Right) => (avail_width - text_width).max(0.0),
        _ => 0.0,
    };
    // A list row's text starts after its marker gutter.
    let gutter = match para.and_then(|p| p.list) {
        Some(item) if row_start == 0 => LIST_GUTTER_PX * (item.level as f32 + 1.0) * zoom,
        _ => 0.0,
    };
    let col_in_row = column_for_x_in_row(
        local_x - indent - gutter,
        para,
        &spans,
        row_start,
        row_end,
        font_size_px,
        zoom,
        body_font,
    );
    let col = row_start + col_in_row.min(row_end - row_start);
    (logical_line, col)
}

/// Block cursor for Vim, thin line otherwise (follows the setting, not the mode).
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum CursorStyle {
    Block,
    Line,
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
