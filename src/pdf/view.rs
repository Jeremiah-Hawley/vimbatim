//! A PDF tab: shows pages, selects their text and inserts it into the document.
//!
//! Page windowing, zoom anchoring and texture handling follow `gpui-pdf` (MIT,
//! `assets/gpui-pdf.LICENSE`).

use super::marks::{
    covered, formatted_text, read, Edit, Edited, Editor, Id, Kind, Mark, Paint, Quad, Refused, Spot,
};
use super::ocr::{ocr_scale, Ocr};
use super::page::{guard, Extract, PdfFile};
use super::text::{cols_between, hit_test, word_at, Line, PageText, Pos, Source};
use crate::ai::pdf_section::PdfSection;
use crate::document::{Run, TabId};
use crate::editor::color::highlight_color_hex;
use crate::editor::geometry::scrollbar_geometry;
use crate::file_safety::{disk_stamp, DiskStamp};
use crate::keybinds::{
    CopyAction, CutAction, HighlightAction, RedoAction, SelectAllAction, UnderlineAction,
    UnderlineKeyAction, UndoAction,
};
use crate::state::{AppState, TabKind};
use crate::theme::{radius, space, Palette};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Space around and between pages.
const GAP: f32 = 12.0;
const SCROLLBAR_W: f32 = 10.0;
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 4.0;
/// Space left above a section jumped to.
const JUMP_MARGIN: f32 = 40.0;
const SECTION_COLOR: u32 = 0xf59e0b;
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

/// The open PDF's marks waiting to be saved, and what saves them, in order. Edits already asked
/// for are saved even if the PDF is closed meanwhile.
struct Pen {
    editor: Mutex<Editor>,
    waiting: Mutex<VecDeque<Edit>>,
}

#[derive(Clone)]
enum Menu {
    /// Right-click, at a point in the window: the section and the painted marks there.
    Context {
        at: Point<Pixels>,
        section: Option<Id>,
        painted: Vec<Id>,
    },
    Rename {
        at: Point<Pixels>,
        id: Id,
        name: String,
    },
    /// All sections, under the header's button.
    Sections,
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
    /// The tab this is the view of.
    tab: TabId,
    /// On screen in one of the panes. Hidden, it keeps its place but no pictures.
    shown: bool,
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
    marks: Vec<Mark>,
    pen: Option<Arc<Pen>>,
    /// Goes up when the marks change: pictures of the pages drawn before are out of date.
    revision: usize,
    menu: Option<Menu>,
    /// The section last jumped to, and the scroll position that left.
    jumped: Option<(Id, f32)>,
    /// Pages whose text is wanted although they are out of view.
    wanted: BTreeSet<usize>,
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
    pub fn new(state: Entity<AppState>, tab: TabId, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |this, _, cx| this.sync(cx)).detach();
        let mut this = Self {
            state,
            tab,
            shown: false,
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
            marks: Vec::new(),
            pen: None,
            revision: 0,
            menu: None,
            jumped: None,
            wanted: BTreeSet::new(),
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

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Follows its tab: loads a newly opened file, lets go of a closed one, and gives up what
    /// uses the most memory while another tab covers it.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let path = match state.view_kind(self.tab) {
            Some(TabKind::Pdf(path)) => Some(path.clone()),
            _ => None,
        };
        self.shown = state.is_on_screen(self.tab);
        if !self.shown {
            self.ocr = None;
            for (image, _) in self.slots.iter_mut().filter_map(|s| s.image.take()) {
                cx.drop_image(image, None);
            }
        }
        let workspace = self.state.read(cx).workspace();
        let asked_again = self.requests != workspace.pdf_requests;
        self.requests = workspace.pdf_requests;
        if path == self.path && !asked_again {
            return;
        }
        let stamp = path.as_deref().and_then(disk_stamp);
        if path == self.path && self.error.is_none() && stamp == self.stamp {
            return;
        }
        self.load(path, cx);
    }

    fn load(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.stamp = path.as_deref().and_then(disk_stamp);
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
        self.marks.clear();
        self.menu = None;
        self.jumped = None;
        self.wanted.clear();
        self.pen = path.clone().map(|path| {
            Arc::new(Pen {
                editor: Mutex::new(Editor::new(path, self.stamp)),
                waiting: Mutex::default(),
            })
        });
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
            let marks = read(&file);
            Ok::<_, String>((file, sizes, marks))
        });
        cx.spawn(async move |this, cx| {
            let loaded = load.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match loaded {
                    Ok((file, sizes, marks)) => {
                        this.file = Some(file);
                        this.marks = marks;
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
        for page in self.wanted.clone() {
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
        let revision = self.revision;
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
                let wanted = this.shown && this.window_pages().contains(&page);
                // Marked meanwhile: show it, but draw it again.
                let scale = if this.revision == revision {
                    scale
                } else {
                    0.0
                };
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
            .chain(self.wanted.iter().copied())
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
            let bitmap = file.render_unmarked(page, ocr_scale(size))?;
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
                            this.ocr = this.shown.then_some(engine);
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

    fn selection_text(&self) -> (String, Vec<Run>) {
        self.selection
            .map(|(a, b)| formatted_text(&self.texts, &self.marks, a, b))
            .unwrap_or_default()
    }

    fn insert(&mut self, cx: &mut Context<Self>) {
        let (text, runs) = self.selection_text();
        if !text.is_empty() {
            self.state.update(cx, |s, cx| {
                s.insert_from_pdf(&text, &runs);
                cx.notify();
            });
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let (text, runs) = self.selection_text();
        Self::write_clipboard(text, &runs, cx);
    }

    /// Other programs get the plain text; Vimbatim also gets the marks.
    fn write_clipboard(text: String, runs: &[Run], cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(match runs.is_empty() {
            true => ClipboardItem::new_string(text),
            false => {
                let marks = crate::rich_clipboard::encode_with_lengths(runs, &[]);
                ClipboardItem::new_string_with_metadata(text, marks)
            }
        });
    }

    fn tell(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.info(message);
            cx.notify();
        });
    }

    // ── Marks ──

    /// Saves `edit` in the PDF, in the background.
    fn edit(&mut self, edit: Edit, cx: &mut Context<Self>) {
        let Some(pen) = self.pen.clone().filter(|_| self.file.is_some()) else {
            return;
        };
        let lock = |m: &Mutex<VecDeque<Edit>>, f: &mut dyn FnMut(&mut VecDeque<Edit>)| {
            f(&mut m.lock().unwrap_or_else(|e| e.into_inner()))
        };
        lock(&pen.waiting, &mut |w| w.push_back(edit.clone()));
        let generation = self.generation;
        let state = self.state.clone();
        let job = cx.background_executor().spawn(async move {
            // Whichever job gets the editor first takes the oldest edit.
            let mut editor = pen.editor.lock().unwrap_or_else(|e| e.into_inner());
            let mut next = None;
            lock(&pen.waiting, &mut |w| next = w.pop_front());
            next.map_or(Ok(None), |edit| editor.apply(&edit))
        });
        cx.spawn(async move |this, cx| {
            let done = job.await;
            // Even if the tab has been closed since: a mark that wasn't saved is lost.
            let lost = match &done {
                Err(Refused::Because(why)) => Some(why.to_string()),
                Err(Refused::Changed) if this.upgrade().is_none() => Some(
                    "The last mark wasn't saved: the PDF was changed by another program".into(),
                ),
                _ => None,
            };
            if let Some(why) = lost {
                state.update(cx, |s, cx| {
                    s.info(why);
                    cx.notify();
                });
            }
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match done {
                    Ok(Some(Edited { file, marks, stamp })) => {
                        this.file = Some(file);
                        this.marks = marks;
                        this.stamp = stamp;
                        this.revision += 1;
                        for slot in &mut this.slots {
                            // The old picture stays until the new one is ready.
                            if let Some((_, scale)) = &mut slot.image {
                                *scale = 0.0;
                            }
                        }
                    }
                    Err(Refused::Changed) => {
                        this.tell(
                            "This PDF was changed by another program, so it was opened again. \
                             Mark it once more.",
                            cx,
                        );
                        let path = this.path.clone();
                        this.load(path, cx);
                    }
                    Ok(None) | Err(Refused::Because(_)) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The selection's part of each line it touches.
    fn strips(&self) -> Vec<(usize, Quad)> {
        let Some((a, b)) = self.selection else {
            return Vec::new();
        };
        let (a, b) = (a.min(b), a.max(b));
        let mut out = Vec::new();
        for (page, text) in self.texts.iter().enumerate().take(b.page + 1).skip(a.page) {
            for (i, l) in text.iter().flat_map(|t| t.lines.iter().enumerate()) {
                if let Some(cols) = cols_between(page, i, l, (a, b)) {
                    let quad = [l.edges[cols.start], l.y0, l.edges[cols.end], l.y1];
                    if quad[2] - quad[0] > 0.5 {
                        out.push((page, quad));
                    }
                }
            }
        }
        out
    }

    /// Marks the selection, or clears the mark if all of it already has it.
    fn paint(&mut self, paint: Paint, cx: &mut Context<Self>) {
        let strips = self.strips();
        if strips.is_empty() {
            return self.tell("Select text in the PDF first", cx);
        }
        let on = !covered(&self.marks, &paint, &strips);
        self.edit(Edit::Paint { paint, on, strips }, cx);
    }

    fn highlight(&mut self, cx: &mut Context<Self>) {
        let color = self.state.read(cx).preferences().highlight_color.clone();
        self.paint(Paint::Highlight(color), cx);
    }

    fn mark_section(&mut self, cx: &mut Context<Self>) {
        let strips = self.strips();
        let (Some((first, a)), Some((last, b))) = (strips.first(), strips.last()) else {
            return self.tell("Select the text of the section first", cx);
        };
        let (text, _) = self.selection_text();
        let mut name = String::new();
        for word in text.split_whitespace() {
            if name.chars().count() + word.chars().count() > 48 {
                name.push('…');
                break;
            }
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(word);
        }
        let edit = Edit::AddSection {
            name,
            start: Spot {
                page: *first,
                x: a[0],
                y: (a[1] + a[3]) / 2.0,
            },
            end: Spot {
                page: *last,
                x: b[2],
                y: (b[1] + b[3]) / 2.0,
            },
        };
        self.edit(edit, cx);
    }

    /// Where a spot is in the text, once its page has been read.
    fn pos_of(&self, spot: &Spot) -> Option<Pos> {
        let (line, col) = hit_test(self.texts.get(spot.page)?.as_deref()?, spot.x, spot.y)?;
        Some(Pos {
            page: spot.page,
            line,
            col,
        })
    }

    /// Cut sections in reading order.
    fn sections(&self) -> Vec<(Id, &str, &Spot, &Spot)> {
        let mut out: Vec<_> = self
            .marks
            .iter()
            .filter_map(|m| match &m.kind {
                Kind::Section { name, start, end } => Some((m.id, name.as_str(), start, end)),
                Kind::Paint(_) => None,
            })
            .collect();
        // By line, not height: a page may have columns.
        out.sort_by_cached_key(|(_, _, start, _)| {
            let line = self.pos_of(start).map_or(0, |p| p.line);
            (start.page, line, start.y as i32)
        });
        out
    }

    fn section(&self, id: Id) -> Option<(Id, &str, &Spot, &Spot)> {
        self.sections().into_iter().find(|s| s.0 == id)
    }

    /// The smallest section around a place in the text.
    fn section_at(&self, at: Pos) -> Option<Id> {
        let around = self
            .sections()
            .into_iter()
            .filter_map(|(id, _, start, end)| {
                let (a, b) = (self.pos_of(start)?, self.pos_of(end)?);
                let size = (b.page - a.page, b.line.abs_diff(a.line));
                (a <= at && at <= b).then_some((size, id))
            });
        around.min().map(|(_, id)| id)
    }

    fn jump_to(&mut self, id: Id, cx: &mut Context<Self>) {
        let Some((_, _, start, _)) = self.section(id) else {
            return;
        };
        self.scroll_to(self.page_top(start.page) + start.y * self.zoom - JUMP_MARGIN);
        self.jumped = Some((id, self.scrolled()));
        cx.notify();
    }

    /// The section after or before the one last jumped to, or else the scroll position.
    fn step_section(&mut self, forward: bool, cx: &mut Context<Self>) {
        let sections = self.sections();
        // Near the end the PDF can't scroll far enough to tell sections apart by position.
        let still = self.jumped.filter(|(_, y)| *y == self.scrolled());
        let current = still.and_then(|(id, _)| sections.iter().position(|s| s.0 == id));
        let here = self.scrolled() + JUMP_MARGIN;
        let top = |s: &Spot| self.page_top(s.page) + s.y * self.zoom;
        let next = match (current, forward) {
            (Some(i), true) => sections.get(i + 1),
            (Some(i), false) => i.checked_sub(1).and_then(|i| sections.get(i)),
            (None, true) => sections.iter().find(|s| top(s.2) > here + 1.0),
            (None, false) => sections.iter().rfind(|s| top(s.2) < here - 1.0),
        };
        if let Some(id) = next.map(|s| s.0) {
            self.jump_to(id, cx);
        }
    }

    /// Whether these pages have been read; if not, has it done and says so.
    fn have_read(&mut self, pages: impl Iterator<Item = usize>, cx: &mut Context<Self>) -> bool {
        let unread: Vec<usize> = pages
            .filter(|&p| self.texts[p].is_none() && self.slots[p].ocr != OcrState::Failed)
            .collect();
        if unread.is_empty() {
            return true;
        }
        self.wanted.extend(unread);
        self.tell("Still reading those pages. Try again in a moment.", cx);
        false
    }

    /// A section's text and marks, once all its pages have been read.
    fn section_text(&mut self, id: Id, cx: &mut Context<Self>) -> Option<(String, Vec<Run>)> {
        let (_, _, start, end) = self.section(id)?;
        let (start, end) = (*start, *end);
        if !self.have_read(start.page..=end.page, cx) {
            return None;
        }
        let ends = self.pos_of(&start).zip(self.pos_of(&end));
        let found = ends.map(|(a, b)| formatted_text(&self.texts, &self.marks, a, b));
        let found = found.filter(|(text, _)| !text.is_empty());
        if found.is_none() {
            self.tell("Couldn't read the text of this section", cx);
        }
        found
    }

    fn copy_section(&mut self, id: Id, cx: &mut Context<Self>) {
        if let Some((text, runs)) = self.section_text(id, cx) {
            Self::write_clipboard(text, &runs, cx);
        }
    }

    fn send_section(&mut self, id: Id, cut: bool, cx: &mut Context<Self>) {
        let Some(store) = crate::ai::store(cx) else {
            return;
        };
        // Some PDFs open with a cover sheet, so the first two pages.
        let opening = 0..self.sizes.len().min(2);
        if cut && !self.have_read(opening.clone(), cx) {
            return;
        }
        let Some((text, runs)) = self.section_text(id, cx) else {
            return;
        };
        let Some((_, name, start, end)) = self.section(id) else {
            return;
        };
        let read = |p: usize| self.texts[p].as_ref();
        let is_ocr = |p: usize| read(p).is_some_and(|t| t.source == Source::Ocr);
        let first_lines = |p: usize| {
            let lines = read(p).map_or(&[][..], |t| &t.lines[..]);
            let lines = lines.iter().take(60).map(|l| l.text.as_str());
            lines.collect::<Vec<_>>().join("\n")
        };
        let file = self.path.as_ref().and_then(|p| p.file_name());
        let section = PdfSection {
            name: name.into(),
            file: file.unwrap_or_default().to_string_lossy().into_owned(),
            pages: (start.page + 1, end.page + 1),
            text,
            runs,
            ocr: (start.page..=end.page).any(is_ocr),
            opening: opening.map(first_lines).collect::<Vec<_>>().join("\n\n"),
        };
        let sent = store.update(cx, |store, cx| {
            cx.notify();
            match cut {
                true => store.cut_pdf_section(&section, cx),
                false => store.explain_pdf_section(&section, cx),
            }
        });
        if let Err(why) = sent {
            self.tell(why, cx);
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

    fn right_click(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(at) = self.pos_at(e.position) else {
            return;
        };
        let local = e.position - self.viewport.origin - self.scroll.offset();
        let x = (local.x.as_f32() - self.page_left(at.page)) / self.zoom;
        let y = (local.y.as_f32() - self.page_top(at.page)) / self.zoom;
        let under = |q: &Quad| q[0] <= x && x <= q[2] && q[1] <= y && y <= q[3];
        let painted = self.marks.iter().filter(|m| m.page == at.page);
        let painted = painted.filter(|m| m.quads.iter().any(under)).map(|m| m.id);
        self.menu = Some(Menu::Context {
            at: e.position,
            section: self.section_at(at),
            painted: painted.collect(),
        });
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
        if let Some(Menu::Rename { id, name, .. }) = &mut self.menu {
            match e.keystroke.key.as_str() {
                "enter" => {
                    let edit = Edit::Rename(*id, name.trim().to_string());
                    let empty = name.trim().is_empty();
                    self.menu = None;
                    if !empty {
                        self.edit(edit, cx);
                    }
                }
                "escape" => self.menu = None,
                _ => {
                    crate::ai::input::apply_key(name, &e.keystroke, false);
                }
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if e.keystroke.modifiers.modified() {
            return;
        }
        let page = self.viewport.size.height.as_f32() * 0.9;
        let vim = self.state.read(cx).global_vim().vim_enabled;
        match e.keystroke.key.as_str() {
            "escape" if self.menu.is_some() => self.menu = None,
            "enter" => self.insert(cx),
            "]" => self.step_section(true, cx),
            "[" => self.step_section(false, cx),
            "escape" => self.state.update(cx, |s, cx| {
                s.focus_document();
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
            let tint = rgba((p.accent << 8) | 0x59);
            Some(strip(l, cols_between(page, i, l, (a?, b?))?).bg(tint))
        });
        // Marks whose program left drawing them to the reader.
        let marks = self.marks.iter().filter(|m| m.page == page && m.undrawn);
        let undrawn = marks.flat_map(|m| {
            m.quads.iter().filter_map(move |q| {
                let bar = div()
                    .absolute()
                    .left(px(q[0] * zoom))
                    .top(px(q[1] * zoom))
                    .w(px((q[2] - q[0]) * zoom))
                    .h(px((q[3] - q[1]) * zoom));
                match &m.kind {
                    Kind::Paint(Paint::Highlight(color)) => {
                        Some(bar.bg(rgba((highlight_color_hex(color) << 8) | 0x66)))
                    }
                    Kind::Paint(Paint::Underline) => Some(bar.border_b_1().border_color(black())),
                    Kind::Section { .. } => None,
                }
            })
        });
        // A bar beside each line of a cut section.
        let mut bars = Vec::new();
        for (id, _, start, end) in self.sections() {
            if !(start.page..=end.page).contains(&page) {
                continue;
            }
            // An end whose page hasn't been read is beyond this page anyway.
            let first = if start.page < page {
                Some(0)
            } else {
                self.pos_of(start).map(|p| p.line)
            };
            let last = if end.page > page {
                Some(usize::MAX)
            } else {
                self.pos_of(end).map(|p| p.line)
            };
            let (Some(first), Some(last)) = (first, last) else {
                continue;
            };
            let current = self.jumped.is_some_and(|j| j.0 == id);
            for l in lines.iter().take(last.saturating_add(1)).skip(first) {
                bars.push(
                    div()
                        .absolute()
                        .left(px(l.edges[0] * zoom - 8.0))
                        .top(px(l.y0 * zoom - 1.0))
                        .w(px(if current { 4.0 } else { 3.0 }))
                        .h(px((l.y1 - l.y0) * zoom + 2.0))
                        .bg(rgb(SECTION_COLOR)),
                );
            }
        }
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
            .children(undrawn)
            .children(bars)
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

    /// A tick beside the scrollbar for each section.
    fn ticks(&self) -> Vec<Div> {
        let track = self.viewport.size.height.as_f32();
        let content = self.content_size().1.max(1.0);
        let sections = self.sections().into_iter();
        sections
            .map(|(_, _, start, _)| {
                let y = self.page_top(start.page) + start.y * self.zoom;
                div()
                    .absolute()
                    .right_0()
                    .top(px(y / content * track))
                    .w(px(SCROLLBAR_W))
                    .h(px(2.0))
                    .bg(rgb(SECTION_COLOR))
            })
            .collect()
    }

    fn menu_item(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        p: Palette,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .flex_none()
            .h(px(26.0))
            .px(px(space::SM))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_sm()
            .hover(move |s| s.bg(rgb(p.chrome_hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                run(this, cx);
                cx.notify();
            }))
            .child(div().truncate().child(label.into()))
    }

    fn draw_menu(&self, p: Palette, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let panel = div()
            .id("pdf-menu")
            .w(px(240.0))
            .max_h(px(360.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .py(px(space::XXS))
            .bg(rgb(p.chrome))
            .text_color(rgb(p.text))
            .border_1()
            .border_color(rgb(p.border))
            .rounded(px(radius::MD))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        let line = || {
            div()
                .flex_none()
                .h(px(1.0))
                .my(px(space::XXS))
                .bg(rgb(p.border_subtle))
        };
        let menu = self.menu.clone()?;
        let at = match &menu {
            Menu::Context { at, .. } | Menu::Rename { at, .. } => *at,
            Menu::Sections => self.viewport.origin,
        };
        let panel = match menu {
            Menu::Sections => {
                let sections = self.sections();
                let rows: Vec<_> = sections
                    .iter()
                    .enumerate()
                    .map(|(i, (id, name, start, _))| {
                        let id = *id;
                        let label = format!("{}  ·  p. {}", name, start.page + 1);
                        self.menu_item(("pdf-section", i), label, p, cx, move |this, cx| {
                            this.jump_to(id, cx)
                        })
                    })
                    .collect();
                panel.children(rows)
            }
            Menu::Rename { name, .. } => panel.child(
                div()
                    .px(px(space::SM))
                    .py(px(space::XS))
                    .text_sm()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child("Section name"),
                    )
                    .child(format!("{name}▏")),
            ),
            Menu::Context {
                section, painted, ..
            } => {
                let selected = self.selection.is_some_and(|(a, b)| a != b);
                let ai = crate::ai::store(cx).is_some_and(|s| s.read(cx).settings.enabled);
                panel
                    .when_some(section, |d, id| {
                        d.child(self.menu_item(
                            "pdf-copy-section",
                            "Copy section",
                            p,
                            cx,
                            move |this, cx| this.copy_section(id, cx),
                        ))
                        .when(ai, |d| {
                            d.child(self.menu_item(
                                "pdf-explain",
                                "Send section to AI: explain it",
                                p,
                                cx,
                                move |this, cx| this.send_section(id, false, cx),
                            ))
                            .child(self.menu_item(
                                "pdf-cut",
                                "Send section to AI: cut a card",
                                p,
                                cx,
                                move |this, cx| this.send_section(id, true, cx),
                            ))
                        })
                        .child(self.menu_item(
                            "pdf-rename-section",
                            "Rename section",
                            p,
                            cx,
                            move |this, _| {
                                let name = this.section(id).map(|s| s.1.to_string());
                                this.menu = name.map(|name| Menu::Rename { at, id, name });
                            },
                        ))
                        .child(self.menu_item(
                            "pdf-remove-section",
                            "Remove section mark",
                            p,
                            cx,
                            move |this, cx| this.edit(Edit::Remove(id), cx),
                        ))
                        .child(line())
                    })
                    .when(selected, |d| {
                        d.child(self.menu_item("pdf-menu-copy", "Copy", p, cx, |t, cx| t.copy(cx)))
                            .child(self.menu_item(
                                "pdf-menu-insert",
                                "Insert into document",
                                p,
                                cx,
                                |t, cx| t.insert(cx),
                            ))
                            .child(self.menu_item(
                                "pdf-menu-highlight",
                                "Highlight",
                                p,
                                cx,
                                |t, cx| t.highlight(cx),
                            ))
                            .child(self.menu_item(
                                "pdf-menu-underline",
                                "Underline",
                                p,
                                cx,
                                |t, cx| t.paint(Paint::Underline, cx),
                            ))
                            .child(self.menu_item(
                                "pdf-menu-section",
                                "Mark as cut section",
                                p,
                                cx,
                                |t, cx| t.mark_section(cx),
                            ))
                    })
                    .when(!painted.is_empty(), |d| {
                        d.child(self.menu_item(
                            "pdf-menu-clear",
                            "Remove highlight or underline",
                            p,
                            cx,
                            move |this, cx| {
                                for id in &painted {
                                    this.edit(Edit::Remove(*id), cx);
                                }
                            },
                        ))
                    })
                    .when(section.is_none() && !selected, |d| {
                        d.child(
                            div()
                                .px(px(space::SM))
                                .py(px(space::XS))
                                .text_xs()
                                .text_color(rgb(p.text_muted))
                                .child("Select text to mark it"),
                        )
                    })
            }
        };
        Some(deferred(anchored().position(at).snap_to_window().child(panel)).with_priority(100))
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

fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
    p: Palette,
) -> Stateful<Div> {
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
        .child(label.into())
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
        let sections = self.sections().len();
        let tools = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(space::XS))
            .px(px(space::SM))
            .py(px(space::XXS))
            .border_b_1()
            .border_color(rgb(p.border))
            .child(
                button("pdf-highlight", "Highlight", has_selection, p)
                    .on_click(cx.listener(|this, _, _, cx| this.highlight(cx))),
            )
            .child(
                button("pdf-underline", "Underline", has_selection, p)
                    .on_click(cx.listener(|this, _, _, cx| this.paint(Paint::Underline, cx))),
            )
            .child(
                button("pdf-mark-section", "Mark cut section", has_selection, p)
                    .on_click(cx.listener(|this, _, _, cx| this.mark_section(cx))),
            )
            .child(div().flex_1())
            .when(sections > 0, |d| {
                d.child(
                    button("pdf-previous", "[", true, p)
                        .on_click(cx.listener(|this, _, _, cx| this.step_section(false, cx))),
                )
                .child(
                    button("pdf-sections", format!("Sections ({sections})"), true, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.menu = Some(Menu::Sections);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    button("pdf-next", "]", true, p)
                        .on_click(cx.listener(|this, _, _, cx| this.step_section(true, cx))),
                )
            });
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
            });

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
            // Not while typing a name, which may use the same keys.
            .when(!matches!(self.menu, Some(Menu::Rename { .. })), |d| {
                d.key_context("PdfView")
            })
            .on_action(cx.listener(|this, _: &CopyAction, _, cx| this.copy(cx)))
            // Unhandled, these would act on the document.
            .on_action(cx.listener(|this, _: &CutAction, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &SelectAllAction, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &UndoAction, _, cx| this.edit(Edit::Undo, cx)))
            .on_action(cx.listener(|this, _: &RedoAction, _, cx| this.edit(Edit::Redo, cx)))
            .on_action(cx.listener(|this, _: &HighlightAction, _, cx| this.highlight(cx)))
            .on_action(
                cx.listener(|this, _: &UnderlineAction, _, cx| this.paint(Paint::Underline, cx)),
            )
            .on_action(
                cx.listener(|this, _: &UnderlineKeyAction, _, cx| this.paint(Paint::Underline, cx)),
            )
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.menu = None;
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
            .when(loaded, |d| d.child(tools))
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
                            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_click))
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
                    .children(self.ticks())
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
            .children(self.draw_menu(p, cx))
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
