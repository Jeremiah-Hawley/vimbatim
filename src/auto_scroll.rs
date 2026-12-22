use std::cell::Cell;
use std::rc::Rc;

use gpui::{point, px, App, Bounds, Pixels, Point, ScrollHandle, Window};

type TickHandler = Rc<dyn Fn(Point<Pixels>, Bounds<Pixels>, f32, &mut App)>;

/// How close a click-drag has to get to the top/bottom of the viewport
/// before auto-scroll kicks in.
const EDGE_MARGIN_PX: f32 = 24.0;
/// How far to scroll per tick (either a real `on_mouse_move` event or a
/// re-armed animation frame) while a drag sits in the trigger zone.
const SCROLL_STEP_PX: f32 = 12.0;

fn auto_scroll_delta(
    mouse_y: f32,
    viewport_top: f32,
    viewport_height: f32,
    edge_margin: f32,
    scroll_step: f32,
) -> f32 {
    // Scroll delta for a drag near the top (positive) or bottom (negative) edge; 0 elsewhere.
    if viewport_height <= 0.0 {
        return 0.0;
    }
    let viewport_bottom = viewport_top + viewport_height;
    if mouse_y < viewport_top + edge_margin {
        scroll_step
    } else if mouse_y > viewport_bottom - edge_margin {
        -scroll_step
    } else {
        0.0
    }
}

fn clamp_scroll_offset(offset_y: f32) -> f32 {
    // Only the top is clamped: UniformList doesn't reliably populate `max_offset`.
    offset_y.min(0.0)
}

/// Keeps scrolling while a drag is held still in an edge zone (`on_mouse_move` alone stops firing).
#[derive(Clone)]
pub struct AutoScroller {
    scroll_handle: ScrollHandle,
    on_tick: TickHandler,
    last_mouse_position: Rc<Cell<Point<Pixels>>>,
    running: Rc<Cell<bool>>,
}

impl AutoScroller {
    pub fn new(scroll_handle: ScrollHandle, on_tick: TickHandler) -> Self {
        // `scroll_handle` must be the one the editor tracks with `.track_scroll()`.
        AutoScroller {
            scroll_handle,
            on_tick,
            last_mouse_position: Rc::new(Cell::new(Point::default())),
            running: Rc::new(Cell::new(false)),
        }
    }

    pub fn notify(&self, position: Point<Pixels>, window: &mut Window) {
        self.last_mouse_position.set(position);
        if self.running.get() {
            return;
        }
        let bounds = self.scroll_handle.bounds();
        let delta = auto_scroll_delta(
            position.y.as_f32(),
            bounds.origin.y.as_f32(),
            bounds.size.height.as_f32(),
            EDGE_MARGIN_PX,
            SCROLL_STEP_PX,
        );
        if delta != 0.0 {
            self.running.set(true);
            self.arm(window);
        }
    }

    pub fn stop(&self) {
        // Call on mouse-up, including release outside the editor.
        self.running.set(false);
    }

    fn arm(&self, window: &Window) {
        let this = self.clone();
        window.on_next_frame(move |window, cx| this.tick(window, cx));
    }

    fn tick(&self, window: &mut Window, cx: &mut App) {
        if !self.running.get() {
            return;
        }
        let bounds = self.scroll_handle.bounds();
        let position = self.last_mouse_position.get();
        let delta = auto_scroll_delta(
            position.y.as_f32(),
            bounds.origin.y.as_f32(),
            bounds.size.height.as_f32(),
            EDGE_MARGIN_PX,
            SCROLL_STEP_PX,
        );
        if delta == 0.0 {
            self.running.set(false);
            return;
        }

        let current = self.scroll_handle.offset();
        let new_y = clamp_scroll_offset(current.y.as_f32() + delta);
        self.scroll_handle.set_offset(point(current.x, px(new_y)));

        (self.on_tick)(position, bounds, self.scroll_handle.offset().y.as_f32(), cx);

        self.arm(window);
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's `test` macro would shadow std's `#[test]`.
    use super::{auto_scroll_delta, clamp_scroll_offset};

    // ── auto_scroll_delta ────────────────────────────────────────────────────

    #[test]
    fn test_auto_scroll_delta_middle_of_viewport_is_zero() {
        assert_eq!(auto_scroll_delta(100.0, 0.0, 200.0, 20.0, 12.0), 0.0);
    }

    #[test]
    fn test_auto_scroll_delta_near_top_edge_scrolls_up() {
        assert_eq!(auto_scroll_delta(10.0, 0.0, 200.0, 20.0, 12.0), 12.0);
    }

    #[test]
    fn test_auto_scroll_delta_near_bottom_edge_scrolls_down() {
        assert_eq!(auto_scroll_delta(195.0, 0.0, 200.0, 20.0, 12.0), -12.0);
    }

    #[test]
    fn test_auto_scroll_delta_at_top_margin_boundary_is_zero() {
        // Exactly at the margin boundary: not yet inside the trigger zone.
        assert_eq!(auto_scroll_delta(20.0, 0.0, 200.0, 20.0, 12.0), 0.0);
    }

    #[test]
    fn test_auto_scroll_delta_at_bottom_margin_boundary_is_zero() {
        assert_eq!(auto_scroll_delta(180.0, 0.0, 200.0, 20.0, 12.0), 0.0);
    }

    #[test]
    fn test_auto_scroll_delta_respects_viewport_top_offset() {
        // Viewport starts at y=50 (not 0); top edge trigger zone is [50, 70).
        assert_eq!(auto_scroll_delta(55.0, 50.0, 200.0, 20.0, 12.0), 12.0);
    }

    #[test]
    fn test_auto_scroll_delta_zero_height_viewport_is_zero() {
        assert_eq!(auto_scroll_delta(10.0, 0.0, 0.0, 20.0, 12.0), 0.0);
    }

    // ── clamp_scroll_offset ──────────────────────────────────────────────────

    #[test]
    fn test_clamp_scroll_offset_within_range_unchanged() {
        assert_eq!(clamp_scroll_offset(-50.0), -50.0);
    }

    #[test]
    fn test_clamp_scroll_offset_positive_clamps_to_zero() {
        // Offset can never be positive — that would scroll past the top.
        assert_eq!(clamp_scroll_offset(10.0), 0.0);
    }
}
