//! Opens a PDF, renders its pages and reads their built-in text.

use super::text::{lines_from_glyphs, Glyph, PageText, Source};
use hayro::hayro_interpret::font::{Glyph as PdfGlyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    interpret_page, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image,
    ImageDrawProps, InterpreterCache, InterpreterSettings, RenderContent, SoftMask,
};
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::{Affine, BezPath, Point, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Arc;

/// Longest side of a rendered page in pixels; hayro casts sizes to `u16`.
pub const MAX_SIDE: u32 = 4096;

#[derive(Clone)]
pub struct PdfFile(pub(super) Arc<Pdf>);

pub struct Extract {
    pub text: PageText,
    /// The page looks scanned, or its text can't be read.
    pub needs_ocr: bool,
}

pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    /// Opaque RGBA.
    pub rgba: Vec<u8>,
}

/// Files come from anywhere, so a panic in the PDF library is an error, not a crash.
pub(super) fn guard<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err("Couldn't read this PDF".into()))
}

/// Has glibc give freed blocks of 1 MB and up straight back to the system. Page pictures and OCR
/// use hundreds of megabytes, which it would otherwise keep for as long as the app runs.
fn return_large_blocks() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::ffi::c_int;
        const M_MMAP_THRESHOLD: c_int = -3;
        extern "C" {
            fn mallopt(param: c_int, value: c_int) -> c_int;
        }
        // SAFETY: glibc's documented signature. It takes no pointers and may be called repeatedly.
        unsafe { mallopt(M_MMAP_THRESHOLD, 1 << 20) };
    }
}

impl PdfFile {
    pub fn open(path: &Path) -> Result<Self, String> {
        return_large_blocks();
        Self::from_bytes(std::fs::read(path).map_err(|_| "Couldn't open this file")?)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        Self::from_shared(Arc::new(bytes))
    }

    pub fn from_shared(bytes: Arc<Vec<u8>>) -> Result<Self, String> {
        guard(|| {
            let pdf = Pdf::new(bytes).map_err(|e| match e {
                LoadPdfError::Decryption(DecryptionError::PasswordProtected) => {
                    "This PDF is password-protected"
                }
                LoadPdfError::Decryption(_) => "This PDF uses encryption that isn't supported",
                LoadPdfError::Invalid => "Couldn't read this PDF",
            })?;
            if pdf.pages().is_empty() {
                return Err("This PDF has no pages".into());
            }
            Ok(Self(Arc::new(pdf)))
        })
    }

    /// Width and height of every page in points, as displayed.
    pub fn page_sizes(&self) -> Vec<(f32, f32)> {
        let sizes = || {
            let pages = self.0.pages().iter();
            Ok(pages.map(|p| p.render_dimensions()).collect())
        };
        guard(sizes).unwrap_or_default()
    }

    pub fn extract(&self, page: usize) -> Result<Extract, String> {
        guard(|| {
            let page = self.0.pages().get(page).ok_or("No such page")?;
            let (w, h) = page.render_dimensions();
            let cache = InterpreterCache::new();
            let mut context = Context::new(
                page.initial_transform(true).to_kurbo(),
                Rect::new(0.0, 0.0, w as f64, h as f64),
                &cache,
                page.xref(),
                InterpreterSettings::default(),
            );
            let mut found = Collector {
                page: Rect::new(0.0, 0.0, w as f64, h as f64),
                ..Default::default()
            };
            interpret_page(page, &mut context, &mut found);
            let needs_ocr = found.needs_ocr();
            Ok(Extract {
                text: PageText {
                    lines: lines_from_glyphs(&found.glyphs),
                    source: Source::Embedded,
                },
                needs_ocr,
            })
        })
    }

    /// `scale` is pixels per point, reduced if the page would pass `MAX_SIDE`.
    pub fn render(&self, page: usize, scale: f32) -> Result<Bitmap, String> {
        self.draw(page, scale, RenderContent::all())
    }

    /// Without highlights, underlines and stamps, which get in the way of OCR.
    pub fn render_unmarked(&self, page: usize, scale: f32) -> Result<Bitmap, String> {
        self.draw(page, scale, RenderContent::PAGE)
    }

    fn draw(&self, page: usize, scale: f32, content: RenderContent) -> Result<Bitmap, String> {
        guard(|| {
            let page = self.0.pages().get(page).ok_or("No such page")?;
            let (w, h) = page.render_dimensions();
            let scale = scale.min(MAX_SIDE as f32 / w.max(h));
            if (w * scale) < 1.0 || (h * scale) < 1.0 {
                return Err("This page is empty".into());
            }
            let pixmap = hayro::render(
                page,
                &RenderCache::new(),
                &InterpreterSettings {
                    render_content: content,
                    ..Default::default()
                },
                &RenderSettings::default(),
                &PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                },
            );
            Ok(Bitmap {
                width: pixmap.width().into(),
                height: pixmap.height().into(),
                rgba: pixmap.data_as_u8_slice().to_vec(),
            })
        })
    }
}

/// Codes that stand for no character: private ones, whose meaning only the font knows.
fn is_meaningless(c: char) -> bool {
    matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{fffd}')
}

/// Collects a page's glyphs and measures its pictures instead of drawing.
#[derive(Default)]
struct Collector {
    page: Rect,
    glyphs: Vec<Glyph>,
    unreadable: usize,
    /// Share of the page under pictures. A scan may be stored as several strips.
    image_share: f64,
    /// The last filled run: outlined text is drawn a second time as a stroke.
    filled: Vec<Affine>,
}

impl Collector {
    fn needs_ocr(&self) -> bool {
        let letters = self.glyphs.iter().filter(|g| !g.text.trim().is_empty());
        let letters = letters.count();
        // A stamp such as "Downloaded from JSTOR" doesn't make a scan readable.
        self.image_share > 0.7 && letters < 400
            || self.image_share > 0.0 && letters == 0
            || self.unreadable * 10 > letters + self.unreadable
    }
}

impl<'a> Device<'a> for Collector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let pixels = Rect::new(0.0, 0.0, image.width() as f64, image.height() as f64);
        let shown = props.transform.transform_rect_bbox(pixels);
        let share = shown.intersect(self.page).area() / self.page.area().max(1.0);
        self.image_share += share;
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        let places: Vec<Affine> = run
            .glyphs()
            .iter()
            .map(|g| props.transform * g.transform())
            .collect();
        if matches!(mode, DrawMode::Stroke(_)) && places == self.filled {
            return;
        }
        for (glyph, &place) in run.glyphs().iter().zip(&places) {
            let start = place * Point::ZERO;
            let em = place * Point::new(1000.0, 0.0) - start;
            // Sideways text is margin stamps and chart labels.
            if em.x <= 0.0 || em.y.abs() > em.x * 0.18 {
                continue;
            }
            let text = match glyph.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => {
                    self.unreadable += 1;
                    continue;
                }
            };
            if text.chars().any(is_meaningless) {
                self.unreadable += 1;
            }
            let advance = match &**glyph {
                PdfGlyph::Outline(g) => g.advance_width(),
                PdfGlyph::Type3(g) => g.advance_width(),
            };
            let end = place * Point::new(advance.unwrap_or(500.0) as f64, 0.0);
            if !(start.is_finite() && end.is_finite()) {
                continue;
            }
            self.glyphs.push(Glyph {
                text,
                x0: start.x as f32,
                x1: end.x as f32,
                baseline: start.y as f32,
                size: em.hypot() as f32,
            });
        }
        self.filled = places;
    }
}

#[cfg(test)]
#[path = "page_tests.rs"]
pub(crate) mod tests;
