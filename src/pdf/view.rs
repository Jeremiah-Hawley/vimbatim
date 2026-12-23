//! The PDF side pane: shows pages, selects their text and inserts it into the document.
//!
//! Page windowing, zoom anchoring and texture handling follow `gpui-pdf` (MIT,
//! `assets/gpui-pdf.LICENSE`).

use super::ocr::{ocr_scale, Ocr};
use super::page::{guard, Extract, PdfFile};
use super::text::{hit_test, selected_text, word_at, Line, PageText, Pos, Source};
use crate::editor::geometry::scrollbar_geometry;
use crate::file_safety::{disk_stamp, DiskStamp};
use crate::keybinds::{CopyAction, CutAction, SelectAllAction};
use crate::state::AppState;
use crate::theme::{radius, space, Palette};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

/// Space around and between pages.
const GAP: f32 = 12.0;
const SCROLLBAR_W: f32 = 10.0;
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 4.0;
/// OCR lines below this are underlined: check them first.
const DOUBTFUL: f32 = 0.9;

#[derive(Clone, Copy, PartialEq, Debug)]
enum OcrState {
    No,
    Queued,
    Done,
    Failed,
}

struct Slot {
    /// The rendered page and the scale it was asked for at.
    image: Option<(Arc<RenderImage>, f32)>,
    rendering: bool,
    render_failed: bool,
    text_asked: bool,
    ocr: OcrState,
}

/// Marks a drag of the scrollbar thumb.
struct ThumbDrag;

impl Render for ThumbDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub struct PdfView {
    state: Entity<AppState>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The page area, measured while drawing.
    viewport: Bounds<Pixels>,
    path: Option<PathBuf>,
    /// The file as it was when opened, to notice that it changed.
    stamp: Option<DiskStamp>,
    /// `workspace.pdf_requests` when last looked at.
    requests: usize,
    /// Goes up with every PDF opened or closed, so results for an earlier one are dropped.
    generation: usize,
    file: Option<PdfFile>,
    error: Option<String>,
    /// Page sizes in points.
    sizes: Vec<(f32, f32)>,
    slots: Vec<Slot>,
    texts: Vec<Option<Arc<PageText>>>,
    /// Loaded on first use, dropped with the PDF.
    ocr: Option<Arc<Ocr>>,
    /// The page being read, even if its PDF has been closed since: one page at a time.
    ocr_running: Option<usize>,
    zoom: f32,
    fit: bool,
    selection: Option<(Pos, Pos)>,
    selecting: bool,
    /// Where on the thumb it was grabbed.
    thumb_grab: f32,
}

impl PdfView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |this, _, cx| this.sync(cx)).detach();
        let mut this = Self {
            state,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            viewport: Bounds::default(),
            path: None,
            stamp: None,
            requests: 0,
            generation: 0,
            file: None,
            error: None,
            sizes: Vec::new(),
            slots: Vec::new(),
            texts: Vec::new(),
            ocr: None,
            ocr_running: None,
            zoom: 1.0,
            fit: true,
            selection: None,
            selecting: false,
            thumb_grab: 0.0,
        };
        this.sync(cx);
        this
    }

    /// Follows `workspace.pdf`: loads a newly opened file, lets go of a closed one.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let workspace = self.state.read(cx).workspace();
        let path = workspace.pdf.clone();
        let asked_again = self.requests != workspace.pdf_requests;
        self.requests = workspace.pdf_requests;
        if path == self.path && !asked_again {
            return;
        }
        let stamp = path.as_deref().and_then(disk_stamp);
        if path == self.path && self.error.is_none() && stamp == self.stamp {
            return;
        }
        self.stamp = stamp;
        // GPUI keeps a page's texture until told otherwise.
        for (image, _) in self.slots.drain(..).filter_map(|s| s.image) {
            cx.drop_image(image, None);
        }
        self.path = path.clone();
        self.generation += 1;
        self.file = None;
        self.error = None;
        self.sizes.clear();
        self.texts.clear();
        self.ocr = None;
        self.selection = None;
        self.selecting = false;
        self.fit = true;
        self.scroll.set_offset(Point::default());
        cx.notify();
        let Some(path) = path else { return };
        let generation = self.generation;
        let load = cx.background_executor().spawn(async move {
            let file = PdfFile::open(&path)?;
            let sizes = file.page_sizes();
            Ok::<_, String>((file, sizes))
        });
        cx.spawn(async move |this, cx| {
            let loaded = load.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match loaded {
                    Ok((file, sizes)) => {
                        this.file = Some(file);
                        this.texts = vec![None; sizes.len()];
                        let blank = || Slot {
                            image: None,
                            rendering: false,
                            render_failed: false,
                            text_asked: false,
                            ocr: OcrState::No,
                        };
                        this.slots = sizes.iter().map(|_| blank()).collect();
                        this.sizes = sizes;
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ── Geometry: pages are stacked in one column, positions in logical pixels ──

    fn page_top(&self, page: usize) -> f32 {
        let above = self.sizes[..page].iter();
        GAP + above.map(|s| s.1 * self.zoom + GAP).sum::<f32>()
    }

    fn content_size(&self) -> (f32, f32) {
        let widest = self.sizes.iter().map(|s| s.0).fold(0.0, f32::max);
        (
            (widest * self.zoom + 2.0 * GAP).max(self.viewport.size.width.as_f32()),
            self.page_top(self.sizes.len()),
        )
    }

    fn page_left(&self, page: usize) -> f32 {
        (self.content_size().0 - self.sizes[page].0 * self.zoom) / 2.0
    }

    /// The page at a height in the column, or the nearest one.
    fn page_at(&self, y: f32) -> usize {
        let mut bottom = GAP / 2.0;
        for (i, s) in self.sizes.iter().enumerate() {
            bottom += s.1 * self.zoom + GAP;
            if y < bottom {
                return i;
            }
        }
        self.sizes.len().saturating_sub(1)
    }

    fn scrolled(&self) -> f32 {
        -self.scroll.offset().y.as_f32()
    }

    /// The page in the middle of the pane.
    fn current_page(&self) -> usize {
        self.page_at(self.scrolled() + self.viewport.size.height.as_f32() / 2.0)
    }

    /// Pages in view, plus one either side.
    fn window_pages(&self) -> Range<usize> {
        if self.sizes.is_empty() || self.viewport.size.height <= px(0.0) {
            return 0..0;
        }
        let top = self.scrolled();
        let first = self.page_at(top).saturating_sub(1);
        let last = self.page_at(top + self.viewport.size.height.as_f32()) + 1;
        first..(last + 1).min(self.sizes.len())
    }

    /// The text position nearest to a point in the window; `None` on a page without text.
    fn pos_at(&self, at: Point<Pixels>) -> Option<Pos> {
        if self.sizes.is_empty() {
            return None;
        }
        let local = at - self.viewport.origin - self.scroll.offset();
        let page = self.page_at(local.y.as_f32());
        let x = (local.x.as_f32() - self.page_left(page)) / self.zoom;
        let y = (local.y.as_f32() - self.page_top(page)) / self.zoom;
        let (line, col) = hit_test(self.texts[page].as_deref()?, x, y)?;
        Some(Pos { page, line, col })
    }

    fn scroll_to(&self, y: f32) {
        let max = self.content_size().1 - self.viewport.size.height.as_f32();
        let x = self.scroll.offset().x;
        self.scroll
            .set_offset(point(x, px(-y.clamp(0.0, max.max(0.0)))));
    }

    /// Zooms, keeping the middle of the pane in place.
    fn set_zoom(&mut self, zoom: f32) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if self.sizes.is_empty() || (zoom - self.zoom).abs() < 0.001 {
            return;
        }
        let half = self.viewport.size.height.as_f32() / 2.0;
        let page = self.current_page();
        let into = (self.scrolled() + half - self.page_top(page)) / self.zoom;
        // Still at the very top: stay there.
        let at_top = self.scrolled() <= 0.0;
        self.zoom = zoom;
        let y = self.page_top(page) + into * zoom - half;
        self.scroll_to(if at_top { 0.0 } else { y });
    }

    fn apply_fit(&mut self) {
        if !self.fit || self.sizes.is_empty() || self.viewport.size.width <= px(0.0) {
            return;
        }
        // The usual page: one wide fold-out shouldn't shrink the rest.
        let mut widths: Vec<f32> = self.sizes.iter().map(|s| s.0).collect();
        widths.sort_by(f32::total_cmp);
        let page = widths[widths.len() / 2].max(1.0);
        let room = self.viewport.size.width.as_f32() - 2.0 * GAP - SCROLLBAR_W;
        self.set_zoom(room / page);
    }

    // ── Background work ──

    /// Starts whatever the pages in view still need, and frees the pictures of the others.
    fn load_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pages = self.window_pages();
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if !pages.contains(&i) {
                if let Some((image, _)) = slot.image.take() {
                    cx.drop_image(image, Some(window));
                }
            }
        }
        let scale = self.zoom * window.scale_factor();
        for page in pages {
            self.render_page(page, scale, cx);
            self.extract_page(page, cx);
        }
        self.run_ocr(cx);
    }

    fn render_page(&mut self, page: usize, scale: f32, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let slot = &mut self.slots[page];
        let fresh = slot.image.as_ref().is_some_and(|(_, s)| *s == scale);
        if fresh || slot.rendering || slot.render_failed {
            return;
        }
        slot.rendering = true;
        let generation = self.generation;
        let job = cx.background_executor().spawn(async move {
            let mut bitmap = file.render(page, scale)?;
            for pixel in bitmap.rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2); // GPUI wants BGRA
            }
            let buffer = image::RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.rgba)
                .ok_or("bad size")?;
            Ok::<_, String>(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
        });
        cx.spawn(async move |this, cx| {
            let done = job.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let wanted = this.window_pages().contains(&page);
                let slot = &mut this.slots[page];
                slot.rendering = false;
                match done {
                    Ok(image) if wanted => {
                        if let Some((old, _)) = slot.image.replace((image, scale)) {
                            cx.drop_image(old, None);
                        }
                    }
                    Ok(_) => {}
                    Err(_) => slot.render_failed = true,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn extract_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else {
            return;
        };
        if std::mem::replace(&mut self.slots[page].text_asked, true) {
            return;
        }
        let generation = self.generation;
        let job = cx
            .background_executor()
            .spawn(async move { file.extract(page) });
        cx.spawn(async move |this, cx| {
            let done = job.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let needs_ocr = match done {
                    Ok(Extract { text, needs_ocr }) => {
                        // Text about to be replaced isn't offered; "Read with OCR" may have
                        // been faster.
                        if !needs_ocr && this.slots[page].ocr != OcrState::Done {
                            this.texts[page] = Some(Arc::new(text));
                        }
                        needs_ocr
                    }
                    Err(_) => true,
                };
                if needs_ocr && this.slots[page].ocr == OcrState::No {
                    this.slots[page].ocr = OcrState::Queued;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the waiting page nearest the middle of the pane, one at a time. Pages scrolled
    /// past keep waiting until they are back in view.
    fn run_ocr(&mut self, cx: &mut Context<Self>) {
        let (Some(file), None) = (self.file.clone(), self.ocr_running) else {
            return;
        };
        let current = self.current_page();
        let Some(page) = self
            .window_pages()
            .filter(|&i| self.slots[i].ocr == OcrState::Queued)
            .min_by_key(|i| i.abs_diff(current))
        else {
            return;
        };
        self.ocr_running = Some(page);
        let generation = self.generation;
        let size = self.sizes[page];
        let engine = self.ocr.clone();
        let job = cx.background_executor().spawn(async move {
            let bitmap = file.render(page, ocr_scale(size))?;
            guard(|| {
                let engine = match engine {
                    Some(engine) => engine,
                    None => Arc::new(Ocr::new()?),
                };
                let text = engine.read(&bitmap, bitmap.width as f32 / size.0)?;
                Ok((engine, text))
            })
        });
        cx.spawn(async move |this, cx| {
            let done = job.await;
            this.update(cx, |this, cx| {
                this.ocr_running = None;
                if this.generation == generation {
                    this.slots[page].ocr = match done {
                        Ok((engine, text)) => {
                            this.ocr = Some(engine);
                            this.texts[page] = Some(Arc::new(text));
                            // Its lines are other lines now.
                            let touched = |(a, b): (Pos, Pos)| {
                                (a.min(b).page..=a.max(b).page).contains(&page)
                            };
                            if this.selection.is_some_and(touched) {
                                this.selection = None;
                            }
                            OcrState::Done
                        }
                        Err(_) => OcrState::Failed,
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ── Actions ──

    fn selection_text(&self) -> String {
        self.selection
            .map(|(a, b)| selected_text(&self.texts, a, b))
            .unwrap_or_default()
    }

    fn insert(&mut self, cx: &mut Context<Self>) {
        let text = self.selection_text();
        if !text.is_empty() {
            self.state.update(cx, |s, cx| {
                s.insert_from_pdf(&text);
                cx.notify();
            });
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = self.selection_text();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Selects the current page: other pages may not have been read yet.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        let page = self.current_page();
        let text = self.texts.get(page).and_then(|t| t.as_ref());
        if let Some(last) = text.and_then(|t| t.lines.len().checked_sub(1)) {
            let end = Pos {
                page,
                line: last,
                col: usize::MAX,
            };
            let start = Pos {
                page,
                line: 0,
                col: 0,
            };
            self.selection = Some((start, end));
            cx.notify();
        }
    }

    fn read_with_ocr(&mut self, cx: &mut Context<Self>) {
        let page = self.current_page();
        if let Some(slot) = self.slots.get_mut(page) {
            slot.ocr = OcrState::Queued;
            cx.notify();
        }
    }

    fn zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.fit = false;
        self.set_zoom(self.zoom * factor);
        cx.notify();
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selection = self.pos_at(e.position).map(|at| {
            let line = self.texts[at.page].as_ref().map(|t| &t.lines[at.line]);
            let cols = match (e.click_count, line) {
                (2, Some(line)) => word_at(line, at.col),
                (3.., Some(line)) => 0..line.text.chars().count(),
                _ => at.col..at.col,
            };
            let to = |col| Pos { col, ..at };
            (to(cols.start), to(cols.end))
        });
        self.selecting = e.click_count == 1 && self.selection.is_some();
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        // A release outside the pane is never reported here.
        self.selecting &= e.pressed_button == Some(MouseButton::Left);
        if !self.selecting {
            return;
        }
        let at = self.pos_at(e.position);
        if let (Some((_, end)), Some(at)) = (self.selection.as_mut(), at) {
            *end = at;
            cx.notify();
        }
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        let page = self.viewport.size.height.as_f32() * 0.9;
        let vim = self.state.read(cx).global_vim().vim_enabled;
        match e.keystroke.key.as_str() {
            "enter" => self.insert(cx),
            "escape" => self.state.update(cx, |s, cx| {
                s.focus_editor();
                cx.notify();
            }),
            "j" if vim => self.scroll_to(self.scrolled() + 40.0),
            "k" if vim => self.scroll_to(self.scrolled() - 40.0),
            "down" => self.scroll_to(self.scrolled() + 40.0),
            "up" => self.scroll_to(self.scrolled() - 40.0),
            "pagedown" | "space" => self.scroll_to(self.scrolled() + page),
            "pageup" => self.scroll_to(self.scrolled() - page),
            "home" => self.scroll_to(0.0),
            "end" => self.scroll_to(f32::MAX),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ── Drawing ──

    fn draw_page(&self, page: usize, p: Palette) -> Div {
        let (w, h) = self.sizes[page];
        let zoom = self.zoom;
        let slot = &self.slots[page];
        let text = self.texts[page].as_deref();
        let lines = text.map_or(&[][..], |t| &t.lines[..]);
        let strip = move |line: &Line, cols: Range<usize>| {
            let (x0, x1) = (line.edges[cols.start], line.edges[cols.end]);
            div()
                .absolute()
                .left(px(x0 * zoom))
                .top(px(line.y0 * zoom))
                .w(px((x1 - x0) * zoom))
                .h(px((line.y1 - line.y0) * zoom))
        };
        let doubtful = lines.iter().filter(|l| l.confidence < DOUBTFUL).map(|l| {
            strip(l, 0..l.edges.len() - 1)
                .border_b_1()
                .border_dashed()
                .border_color(rgb(0xc2410c))
        });
        let (a, b) = self
            .selection
            .map_or((None, None), |(a, b)| (Some(a.min(b)), Some(a.max(b))));
        let selected = lines.iter().enumerate().filter_map(|(i, l)| {
            let (a, b) = (a?, b?);
            let end = l.edges.len() - 1;
            let at = (page, i);
            if at < (a.page, a.line) || at > (b.page, b.line) {
                return None;
            }
            let from = if at == (a.page, a.line) { a.col } else { 0 };
            let to = if at == (b.page, b.line) { b.col } else { end };
            let tint = rgba((p.accent << 8) | 0x59);
            Some(strip(l, from.min(end)..to.min(end)).bg(tint))
        });
        div()
            .absolute()
            .left(px(self.page_left(page)))
            .top(px(self.page_top(page)))
            .w(px(w * zoom))
            .h(px(h * zoom))
            .bg(white())
            .when_some(slot.image.as_ref(), |d, (image, _)| {
                d.child(img(image.clone()).size_full())
            })
            .when(slot.render_failed, |d| {
                d.child(
                    div()
                        .p(px(space::MD))
                        .text_color(rgb(0x555555))
                        .child("Couldn't draw this page"),
                )
            })
            .children(doubtful)
            .children(selected)
    }

    fn scrollbar(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let track = self.viewport.size.height.as_f32();
        let content = self.content_size().1;
        if track <= 0.0 || content <= track {
            return None;
        }
        let bar = scrollbar_geometry(track, content, self.scrolled(), 24.0);
        let top = self.viewport.origin.y.as_f32() + bar.thumb_top;
        Some(
            div()
                .id("pdf-scrollbar-thumb")
                .absolute()
                .top(px(bar.thumb_top))
                .right(px(2.0))
                .w(px(SCROLLBAR_W - 4.0))
                .h(px(bar.thumb_h))
                .rounded(px((SCROLLBAR_W - 4.0) / 2.0))
                .bg(rgb(p.text_faint))
                .hover(move |s| s.bg(rgb(p.text_muted)))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        this.thumb_grab = e.position.y.as_f32() - top;
                        cx.stop_propagation();
                    }),
                )
                .on_drag(ThumbDrag, |_, _, _, cx| cx.new(|_| ThumbDrag)),
        )
    }

    fn drag_thumb(&mut self, y: f32, cx: &mut Context<Self>) {
        let track = self.viewport.size.height.as_f32();
        let content = self.content_size().1;
        let bar = scrollbar_geometry(track, content, self.scrolled(), 24.0);
        if bar.travel > 0.0 {
            let top = y - self.viewport.origin.y.as_f32() - self.thumb_grab;
            self.scroll_to(top / bar.travel * (content - track));
            cx.notify();
        }
    }
}

fn button(id: &'static str, label: &'static str, enabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_none()
        .h(px(24.0))
        .min_w(px(24.0))
        .px(px(space::SM))
        .rounded(px(radius::MD))
        .text_xs()
        .text_color(rgb(if enabled { p.text } else { p.text_faint }))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(rgb(p.chrome_hover)))
                .active(move |s| s.bg(rgb(p.chrome_active)))
        })
        .child(label)
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.apply_fit();
        self.load_window(window, cx);
        let p = self.state.read(cx).current_palette();
        let name = self.path.as_ref().and_then(|p| p.file_name());
        let name = name.unwrap_or_default().to_string_lossy().into_owned();
        let loaded = self.file.is_some();
        let page = self.current_page();
        let has_selection = self.selection.is_some_and(|(a, b)| a != b);
        let is_ocr =
            |t: &Option<Arc<PageText>>| t.as_ref().is_some_and(|t| t.source == Source::Ocr);
        let warn = self.texts.get(page).is_some_and(is_ocr);
        let note = match self.slots.get(page).map(|s| s.ocr) {
            _ if self.ocr_running.is_some() && loaded => Some("Reading page…"),
            Some(OcrState::Failed) => Some("Couldn't read the text on this page"),
            _ if warn => Some("OCR text: check before using"),
            _ => None,
        };
        let can_ocr = loaded && !warn && self.ocr_running.is_none();
        let message = match &self.error {
            Some(e) => Some(e.clone()),
            None => (!loaded).then(|| "Opening…".to_string()),
        };
        let (content_w, content_h) = self.content_size();
        let pages: Vec<Div> = self.window_pages().map(|i| self.draw_page(i, p)).collect();
        let this = cx.entity();
        let measured = self.viewport;

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(space::XS))
            .px(px(space::SM))
            .py(px(space::XS))
            .border_b_1()
            .border_color(rgb(p.border))
            .text_xs()
            .child(div().flex_1().min_w_0().truncate().child(name))
            .when(loaded, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_color(rgb(p.text_muted))
                        .child(format!("{}/{}", page + 1, self.sizes.len())),
                )
                .child(
                    button("pdf-zoom-out", "\u{2212}", true, p)
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_by(1.0 / 1.2, cx))),
                )
                .child(
                    button("pdf-zoom-in", "+", true, p)
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_by(1.2, cx))),
                )
                .child(
                    button("pdf-fit", "Fit", true, p).on_click(cx.listener(|this, _, _, cx| {
                        this.fit = true;
                        cx.notify();
                    })),
                )
            })
            .child(
                button("pdf-close", "\u{00d7}", true, p).on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.close_pdf();
                        cx.notify();
                    });
                })),
            );

        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(space::XS))
            .px(px(space::SM))
            .py(px(space::XS))
            .border_t_1()
            .border_color(rgb(p.border))
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(p.accent_alt))
                    .children(note),
            )
            .child(
                button("pdf-ocr", "Read with OCR", can_ocr, p).when(can_ocr, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.read_with_ocr(cx)))
                }),
            )
            .child(
                button("pdf-copy", "Copy", has_selection, p)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
            .child(
                button("pdf-insert", "Insert", has_selection, p)
                    .on_click(cx.listener(|this, _, _, cx| this.insert(cx))),
            );

        div()
            .id("pdf-pane")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CopyAction, _, cx| this.copy(cx)))
            // Unhandled, these would act on the document.
            .on_action(cx.listener(|this, _: &CutAction, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &SelectAllAction, _, cx| this.select_all(cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    // The window's root would take the focus away. It also closes menus.
                    cx.stop_propagation();
                    this.state.update(cx, |s, cx| {
                        s.close_file_context_menu();
                        s.close_nav_context_menu();
                        s.close_editor_context_menu();
                        cx.notify();
                    });
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.chrome))
            .text_color(rgb(p.text))
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .bg(rgb(p.app_bg))
                    .child(
                        canvas(
                            move |bounds, _, cx| {
                                // Drawing can't ask for another draw, so ask once it's over.
                                if bounds != measured {
                                    cx.defer(move |cx| {
                                        this.update(cx, |this, cx| {
                                            this.viewport = bounds;
                                            cx.notify();
                                        });
                                    });
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .id("pdf-scroll")
                            .size_full()
                            .overflow_scroll()
                            .track_scroll(&self.scroll)
                            .cursor_text()
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                            .on_mouse_move(cx.listener(Self::mouse_move))
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .w(px(content_w))
                                    .h(px(content_h))
                                    .children(pages),
                            ),
                    )
                    .children(self.scrollbar(p, cx))
                    .on_drag_move(cx.listener(|this, e: &DragMoveEvent<ThumbDrag>, _, cx| {
                        this.drag_thumb(e.event.position.y.as_f32(), cx);
                    }))
                    .when_some(message, |d, message| {
                        d.child(
                            div()
                                .absolute()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(rgb(p.text_muted))
                                .child(message),
                        )
                    }),
            )
            .child(footer)
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
