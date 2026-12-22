//! Pure presentation style calculations.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use crate::docx_parser::{CardStyle, Paragraph, Run};

/// Monospace glyph advance as a fraction of its font size.
pub(crate) const CHAR_ADVANCE_RATIO: f32 = 8.4 / 14.0;

/// Returns the zoomed font size for a heading; body text has no override.
pub(crate) fn heading_font_size_px(heading: u8, zoom: f32) -> Option<f32> {
    match heading {
        0 => None,
        1 => Some(24.0 * zoom),
        2 => Some(20.0 * zoom),
        3 => Some(18.0 * zoom),
        4..=6 => Some(16.0 * zoom),
        _ => Some(14.0 * zoom),
    }
}

pub(crate) fn line_font_px(
    para: Option<&crate::docx_parser::Paragraph>,
    zoom: f32,
    normal_size_px: f32,
) -> f32 {
    let Some(para) = para else {
        return normal_size_px * zoom;
    };
    if para.heading == 4 {
        return normal_size_px * zoom;
    }
    let run_max_px = para
        .runs
        .iter()
        .filter(|r| r.size > 0 && r.style != Some(CardStyle::Cite))
        .map(|r| r.size as f32 / 2.0 * zoom)
        .fold(0.0_f32, f32::max);
    // A run size wins over the heading fallback; using both would over-reserve.
    let heading_px = heading_font_size_px(para.heading, zoom).unwrap_or(0.0);
    if run_max_px > 0.0 {
        run_max_px
    } else {
        heading_px
    }
    .max(normal_size_px * zoom)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_sizes_are_zoomed() {
        assert_eq!(heading_font_size_px(0, 2.0), None);
        assert_eq!(heading_font_size_px(2, 1.5), Some(30.0));
    }

    /// Word fonts paint in bundled stand-ins with the same widths.
    #[test]
    fn render_font_maps_word_fonts_to_their_stand_ins() {
        assert_eq!(render_font("Calibri").as_deref(), Some(CARLITO));
        assert_eq!(render_font("Georgia").as_deref(), Some(GELASIO));
        // A file from LibreOffice may already name the stand-in itself.
        assert_eq!(render_font(CARLITO).as_deref(), Some(CARLITO));
        assert_eq!(render_font(FONT_FAMILY).as_deref(), Some(FONT_FAMILY));
        assert_eq!(
            render_font(CURATED_SERIF_FONT).as_deref(),
            Some(CURATED_SERIF_FONT)
        );
        assert_eq!(render_font("Times New Roman"), None);
        assert_eq!(render_font("calibri"), None, "rFonts names are exact");
    }

    fn para_with_runs(fonts: &[Option<&str>]) -> (Paragraph, Vec<(usize, usize, usize)>) {
        let para = Paragraph {
            runs: fonts
                .iter()
                .map(|f| crate::docx_parser::Run {
                    text: "ab".to_string(),
                    font: f.map(str::to_string),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let spans = crate::document_ops::paragraph_run_char_spans(&para);
        (para, spans)
    }

    /// Wrap and click math must measure the font that is painted.
    #[test]
    fn effective_char_font_falls_back_to_the_body_font() {
        let (para, spans) = para_with_runs(&[None, Some("Georgia"), Some("Times New Roman")]);
        let font = |ci| effective_char_font(Some(&para), &spans, ci, CARLITO).into_owned();
        assert_eq!(font(0), CARLITO, "no run font: body font");
        assert_eq!(font(2), GELASIO, "Word font: its stand-in");
        assert_eq!(font(4), CARLITO, "unbundled font: body font");
    }

    #[test]
    fn stand_in_advance_ratios_match_the_bundled_files() {
        fn mean_advance(bytes: &[u8]) -> f32 {
            let face = ttf_parser::Face::parse(bytes, 0).unwrap();
            let sample = "abcdefghijklmnopqrstuvwxyz0123456789";
            let total: u32 = sample
                .chars()
                .map(|c| {
                    u32::from(
                        face.glyph_hor_advance(face.glyph_index(c).unwrap())
                            .unwrap(),
                    )
                })
                .sum();
            total as f32 / (sample.len() as f32 * f32::from(face.units_per_em()))
        }
        for (name, bytes, constant) in [
            (
                CARLITO,
                include_bytes!("../../assets/Carlito-Regular.ttf").as_slice(),
                CARLITO_CHAR_ADVANCE_RATIO,
            ),
            (
                GELASIO,
                include_bytes!("../../assets/Gelasio-Regular.ttf").as_slice(),
                GELASIO_CHAR_ADVANCE_RATIO,
            ),
        ] {
            let measured = mean_advance(bytes);
            assert!(
                (measured - constant).abs() < 0.001,
                "{name}: constant {constant}, measured {measured}"
            );
        }
    }
}

// Font selection and per-character metrics are presentation policy, not GPUI view code.
/// A real family name: GPUI matches names exactly, and "monospace" fell back to a stack that loses
/// bold/italic.
pub(crate) const FONT_FAMILY: &str = "DejaVu Sans Mono";

/// Bundled with all four faces; GPUI drops bold/italic for single-face families.
pub(crate) const CURATED_SERIF_FONT: &str = "DejaVu Serif";

/// Bundled OFL stand-ins with the same widths as Word fonts.
pub(crate) const CARLITO: &str = "Carlito";
pub(crate) const GELASIO: &str = "Gelasio";

/// Word font -> stand-in painted in its place; the Word name is what gets saved.
pub(crate) const WORD_FONT_STAND_INS: &[(&str, &str)] =
    &[("Calibri", CARLITO), ("Georgia", GELASIO)];

pub(crate) const CURATED_FONTS: &[&str] = &[FONT_FAMILY, CURATED_SERIF_FONT, "Calibri", "Georgia"];

/// A user-imported font: measured advance ratio and the directory holding its faces.
struct ImportedFontMeta {
    ratio: f32,
    dir: PathBuf,
}

/// Global because its readers are free functions without an `AppState`.
static IMPORTED_FONTS: OnceLock<RwLock<HashMap<String, ImportedFontMeta>>> = OnceLock::new();

fn imported_fonts() -> &'static RwLock<HashMap<String, ImportedFontMeta>> {
    IMPORTED_FONTS.get_or_init(|| RwLock::new(HashMap::new()))
}

fn is_imported_font(name: &str) -> bool {
    imported_fonts().read().unwrap().contains_key(name)
}

fn imported_font_ratio(name: &str) -> Option<f32> {
    imported_fonts().read().unwrap().get(name).map(|m| m.ratio)
}

/// Names of every imported font, sorted for a stable picker order.
pub(crate) fn imported_font_names() -> Vec<String> {
    let mut names: Vec<String> = imported_fonts().read().unwrap().keys().cloned().collect();
    names.sort();
    names
}

/// `CURATED_FONTS` plus every imported font — what the Font Family picker
/// (`formatting_ribbon.rs`) actually offers.
pub(crate) fn all_curated_font_names() -> Vec<String> {
    let mut names: Vec<String> = CURATED_FONTS.iter().map(|s| s.to_string()).collect();
    names.extend(imported_font_names());
    names
}

pub(crate) fn register_imported_font(name: String, ratio: f32, dir: PathBuf) {
    imported_fonts()
        .write()
        .unwrap()
        .insert(name, ImportedFontMeta { ratio, dir });
}

/// Returns the font's directory for the caller to delete. GPUI can't unload faces, so they stay
/// until restart.
pub(crate) fn unregister_imported_font(name: &str) -> Option<PathBuf> {
    imported_fonts()
        .write()
        .unwrap()
        .remove(name)
        .map(|m| m.dir)
}

/// The family to paint for `name`, used by painting, wrap and click math alike. Imported fonts win
/// over stand-ins; `None` means use the body font.
pub(crate) fn render_font(name: &str) -> Option<Cow<'static, str>> {
    if is_imported_font(name) {
        return Some(Cow::Owned(name.to_string()));
    }
    match name {
        FONT_FAMILY => Some(Cow::Borrowed(FONT_FAMILY)),
        CURATED_SERIF_FONT => Some(Cow::Borrowed(CURATED_SERIF_FONT)),
        _ => WORD_FONT_STAND_INS
            .iter()
            .find(|&&(word, stand_in)| word == name || stand_in == name)
            .map(|&(_, stand_in)| Cow::Borrowed(stand_in)),
    }
}

/// The document's `<w:docDefaults>` font if renderable, else `FONT_FAMILY`.
pub(crate) fn body_render_font(doc_default: Option<&str>) -> Cow<'static, str> {
    doc_default
        .and_then(render_font)
        .unwrap_or(Cow::Borrowed(FONT_FAMILY))
}

/// Mean advance of DejaVu Serif, for click and caret math only; wrapping measures real widths.
pub(crate) const SERIF_CHAR_ADVANCE_RATIO: f32 = 0.589;

/// Same mean-advance measurement for the bundled Word stand-ins — pinned
/// against the bundled files by `stand_in_advance_ratios_match_the_bundled_files`.
pub(crate) const CARLITO_CHAR_ADVANCE_RATIO: f32 = 0.470;
pub(crate) const GELASIO_CHAR_ADVANCE_RATIO: f32 = 0.513;

/// Text that invisibility mode reads whatever its size: highlighted, or marked as a cite.
pub(crate) fn always_read(run: &Run) -> bool {
    run.highlight || run.style == Some(CardStyle::Cite)
}

/// Invisibility mode keeps highlighted text and card styles (headings are paragraph-level). Hiding
/// is visual only; runs keep their space.
pub(crate) fn run_is_hidden(
    invisibility: bool,
    heading: u8,
    highlighted: bool,
    bold: bool,
    size_half_points: u16,
    cite_size_half_points: u16,
) -> bool {
    if !invisibility {
        return false;
    }
    let card_style_line = heading != 0;
    // `size == 0` means "inherit the body size" in this codebase, so it can
    // never be a cite even if the setting were somehow zero.
    let is_cite = bold && size_half_points != 0 && size_half_points == cite_size_half_points;
    !(card_style_line || highlighted || is_cite)
}

/// Run containing `char_idx`. Binary search: re-wrap calls this for every character.
fn span_run<'a>(
    para: Option<&'a Paragraph>,
    spans: &[(usize, usize, usize)],
    char_idx: usize,
) -> Option<&'a Run> {
    let i = spans.partition_point(|&(_, end, _)| end <= char_idx);
    spans
        .get(i)
        .filter(|&&(start, _, _)| start <= char_idx)
        .and_then(|&(_, _, run_idx)| para.and_then(|p| p.runs.get(run_idx)))
}

/// Run size, else heading size, else body size; multiplied by zoom.
pub(crate) fn effective_char_size_px(
    para: Option<&Paragraph>,
    spans: &[(usize, usize, usize)],
    char_idx: usize,
    normal_size_px: f32,
    zoom: f32,
) -> f32 {
    let run = span_run(para, spans, char_idx);
    let size = run_base_size_px(para, run, normal_size_px, zoom);
    if run.is_some_and(is_script) {
        size * SCRIPT_SCALE
    } else {
        size
    }
}

/// How much smaller superscript, subscript and footnote numbers paint than
/// their run's size.
pub(crate) const SCRIPT_SCALE: f32 = 0.65;

/// A run painted small and off the baseline: superscript, subscript, or a
/// footnote reference.
pub(crate) fn is_script(run: &Run) -> bool {
    run.vert_align != crate::document::VertAlign::Baseline || run.footnote.is_some()
}

/// The size `run` would paint at on the baseline: its own size, else the
/// paragraph's heading size, else the body size. Already multiplied by `zoom`.
pub(crate) fn run_base_size_px(
    para: Option<&Paragraph>,
    run: Option<&Run>,
    normal_size_px: f32,
    zoom: f32,
) -> f32 {
    if let Some(run) = run.filter(|r| r.size > 0) {
        return run.size as f32 / 2.0 * zoom;
    }
    if let Some(size) = para.and_then(|p| heading_font_size_px(p.heading, zoom)) {
        return size;
    }
    normal_size_px * zoom
}

/// The picture character `char_idx` stands for, if it's a picture's
/// `OBJECT_CHAR`.
pub(crate) fn char_drawing<'p>(
    para: Option<&'p Paragraph>,
    spans: &[(usize, usize, usize)],
    char_idx: usize,
) -> Option<&'p crate::docx_parser::Drawing> {
    char_object_run(para, spans, char_idx)?.drawing.as_ref()
}

/// The note reference `char_idx` stands for, if it's a note's `OBJECT_CHAR`.
pub(crate) fn char_note<'p>(
    para: Option<&'p Paragraph>,
    spans: &[(usize, usize, usize)],
    char_idx: usize,
) -> Option<&'p crate::document::FootnoteRef> {
    char_object_run(para, spans, char_idx)?.footnote.as_ref()
}

/// The run of the `OBJECT_CHAR` at `char_idx`, if that character is one.
fn char_object_run<'p>(
    para: Option<&'p Paragraph>,
    spans: &[(usize, usize, usize)],
    char_idx: usize,
) -> Option<&'p Run> {
    let i = spans.partition_point(|&(_, end, _)| end <= char_idx);
    let &(start, _, _) = spans.get(i)?;
    let run = span_run(para, spans, char_idx)?;
    // Text typed after a picture can share its run, so check the character itself.
    let is_object = run.text.chars().nth(char_idx - start) == Some(crate::docx_parser::OBJECT_CHAR);
    is_object.then_some(run)
}

/// The width a note number takes on its row, at its painted size.
// ponytail: fixed two-digit width; a note numbered 100+ overflows into its
// neighbour. Measure the real label if documents get that many notes.
pub(crate) fn note_mark_width_px(size_px: f32) -> f32 {
    size_px * 2.0 * CHAR_ADVANCE_RATIO
}

/// The font a character paints in; wrap and click math must use the same as `apply_run_style`.
pub(crate) fn effective_char_font<'a>(
    para: Option<&Paragraph>,
    spans: &[(usize, usize, usize)],
    char_idx: usize,
    body_font: &'a str,
) -> Cow<'a, str> {
    span_run(para, spans, char_idx)
        .and_then(|r| r.font.as_deref())
        .and_then(render_font)
        .unwrap_or(Cow::Borrowed(body_font))
}

/// Advance ratio for click and caret math; font choice must mirror `effective_char_font`.
pub(crate) fn effective_char_advance_ratio(
    para: Option<&Paragraph>,
    spans: &[(usize, usize, usize)],
    char_idx: usize,
    body_font: &str,
) -> f32 {
    match effective_char_font(para, spans, char_idx, body_font).as_ref() {
        CURATED_SERIF_FONT => SERIF_CHAR_ADVANCE_RATIO,
        FONT_FAMILY => CHAR_ADVANCE_RATIO,
        CARLITO => CARLITO_CHAR_ADVANCE_RATIO,
        GELASIO => GELASIO_CHAR_ADVANCE_RATIO,
        name => imported_font_ratio(name).unwrap_or(CHAR_ADVANCE_RATIO),
    }
}

// Pure segment classification used by the GPUI renderer.
#[derive(Debug, PartialEq, Clone, Copy)]
pub(crate) enum SegmentStyle {
    Plain,
    Cursor,
    Selection,
}

pub(crate) fn line_segments(
    len: usize,
    cursor_col: Option<usize>,
    selections: &[(usize, usize)],
    misspelled: &[(usize, usize)],
) -> Vec<(usize, usize, SegmentStyle, bool)> {
    // Splits a line into segments at cursor, selection and misspelled boundaries. The cursor gets
    // its own segment (on top of selection); past end of line it is `(len, len)`. Misspelled is an
    // orthogonal flag.
    if cursor_col.is_none() && selections.is_empty() && misspelled.is_empty() {
        return vec![(0, len, SegmentStyle::Plain, false)];
    }

    let mut breaks: Vec<usize> = vec![0, len];
    if let Some(c) = cursor_col {
        let c = c.min(len);
        breaks.push(c);
        if c < len {
            breaks.push(c + 1);
        }
    }
    for &(s, e) in selections {
        breaks.push(s.min(len));
        breaks.push(e.min(len));
    }
    for &(s, e) in misspelled {
        breaks.push(s.min(len));
        breaks.push(e.min(len));
    }
    breaks.sort_unstable();
    breaks.dedup();

    let mut segments = Vec::new();
    for w in breaks.windows(2) {
        let (start, end) = (w[0], w[1]);
        let is_cursor = cursor_col
            .map(|c| c.min(len) == start && end == start + 1)
            .unwrap_or(false);
        let in_selection = selections
            .iter()
            .any(|&(s, e)| start >= s.min(len) && end <= e.min(len));
        let style = if is_cursor {
            SegmentStyle::Cursor
        } else if in_selection {
            SegmentStyle::Selection
        } else {
            SegmentStyle::Plain
        };
        let is_misspelled = misspelled
            .iter()
            .any(|&(s, e)| start >= s.min(len) && end <= e.min(len));
        segments.push((start, end, style, is_misspelled));
    }

    // A cursor at (or past) the end of the line has no character to occupy,
    // so the main loop above never produces a segment for it — append one.
    if let Some(c) = cursor_col {
        if c >= len {
            segments.push((len, len, SegmentStyle::Cursor, false));
        }
    }
    segments
}
