//! Pure presentation style calculations.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use crate::docx_parser::{Paragraph, Run};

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

/// Font size used to reserve a paragraph's visual row.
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
    // Emphasis runs are no longer excluded. They were, because the quantum
    // used to be a whole line: one emphasized word in a plain paragraph cost
    // the entire paragraph a full extra line of spacing (that bug report is
    // what added the filter). With `ROW_SUBDIVISIONS` the same run now costs
    // a fraction of a line, which is small enough to be the honest answer —
    // and excluding it is what left an emphasis box painting outside the row
    // reserved for it, overlapping the box on the line above.
    let run_max_px = para
        .runs
        .iter()
        .filter(|r| r.size > 0 && r.style != Some(crate::docx_parser::CardStyle::Cite))
        .map(|r| r.size as f32 / 2.0 * zoom)
        .fold(0.0_f32, f32::max);
    // An explicit run-level size (card styles always set one, covering the
    // whole line) already reflects what's actually drawn and wins over the
    // heading fallback below it — using both would over-reserve whenever the
    // card style's real size is smaller than its heading level's generic
    // default (e.g. Tag: 13px run size vs. heading level 4's 16px fallback),
    // padding in a spurious blank row under every Tag line. `heading_px` is
    // only relevant when no run carries an explicit size — plain document
    // headings with no card-style override.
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

    /// A Word file names Word's fonts; those paint in the bundled stand-in
    /// with the same character widths. Anything unbundled has no answer, so
    /// callers fall back to the document's body font.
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

    /// Wrap and click math must measure what's painted: a run with no font
    /// of its own paints in the document's body font, so it's measured in it
    /// too — not in `FONT_FAMILY`.
    #[test]
    fn effective_char_font_falls_back_to_the_body_font() {
        let (para, spans) = para_with_runs(&[None, Some("Georgia"), Some("Times New Roman")]);
        let font = |ci| effective_char_font(Some(&para), &spans, ci, CARLITO).into_owned();
        assert_eq!(font(0), CARLITO, "no run font: body font");
        assert_eq!(font(2), GELASIO, "Word font: its stand-in");
        assert_eq!(font(4), CARLITO, "unbundled font: body font");
    }

    /// Click-to-position uses one mean advance per font. Re-measured from
    /// the bundled files the same way `SERIF_CHAR_ADVANCE_RATIO` was, so a
    /// font update can't leave a stale constant behind.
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
/// A literal, well-known monospace family name rather than the generic
/// CSS-style alias `"monospace"`. GPUI's font matching (`cosmic_text`'s
/// `load_family`) filters real system fonts by an *exact string* match
/// against each font file's own embedded family name — no font ever
/// declares its family as literally "monospace", so that name always
/// missed and fell through to GPUI's hardcoded fallback stack, which
/// resolves each candidate at default weight/style, discarding any
/// requested bold/italic before it ever reaches font matching. Separately,
/// `find_best_match` short-circuits (`candidates.len() == 1 => Ok(0)`)
/// without checking weight/style whenever the resolved family has only one
/// loaded face — together these silently dropped every bold/italic
/// request. "DejaVu Sans Mono" ships with separate Book/Bold/Oblique/Bold
/// Oblique faces under one family name on essentially all Linux/WSL
/// systems, giving `find_best_match` real candidates to choose between.
pub(crate) const FONT_FAMILY: &str = "DejaVu Sans Mono";

/// The one other font this app can vouch for the same way it vouches for
/// `FONT_FAMILY`: bundled (`main.rs`'s `load_bundled_fonts`) with all 4
/// weight/style faces, so GPUI's `find_best_match` short-circuit (see
/// `FONT_FAMILY`'s own doc comment) can't silently drop bold/italic for it.
/// Not literally "Georgia" (the font a tester actually asked for) — Georgia
/// is a proprietary Microsoft font with no redistribution rights, so it
/// can't be bundled the same way. `formatting_ribbon.rs`'s Font Family
/// picker only offers `CURATED_FONTS`, not every font installed on the
/// host, specifically so a selection always renders correctly; a `run.font`
/// read from a real imported `.docx` (naming e.g. actual Georgia, Calibri,
/// Times New Roman) still round-trips on save, it just isn't rendered as
/// that font on screen — see `apply_run_style`.
pub(crate) const CURATED_SERIF_FONT: &str = "DejaVu Serif";

/// Bundled, freely-licensed (SIL OFL) stand-ins for proprietary Word fonts,
/// with the same character widths, so a Word document wraps where Word
/// wraps it. See `WORD_FONT_STAND_INS`.
pub(crate) const CARLITO: &str = "Carlito";
pub(crate) const GELASIO: &str = "Gelasio";

/// Word font → the bundled stand-in that paints in its place. Calibri is
/// Verbatim's and Word's default, so most debate files are set in it; Georgia
/// was the serif a tester first asked for. The *Word* name is what the picker
/// offers and what gets saved, so the file still opens in the real font in
/// Word — only Vimbatim's own rendering substitutes.
pub(crate) const WORD_FONT_STAND_INS: &[(&str, &str)] =
    &[("Calibri", CARLITO), ("Georgia", GELASIO)];

pub(crate) const CURATED_FONTS: &[&str] = &[FONT_FAMILY, CURATED_SERIF_FONT, "Calibri", "Georgia"];

/// A user-imported font family (`font_import.rs`), registered at runtime
/// rather than baked into `CURATED_FONTS`. `ratio` is `char_advance_ratio`'s
/// equivalent for this family — same "advance as a fraction of font size"
/// idea as `SERIF_CHAR_ADVANCE_RATIO`, but measured automatically (via
/// `measure_advance_ratio`, real glyph shaping) instead of hand-derived,
/// since there's no fixed set of imported fonts to hand-tune for. `dir` is
/// where its face files live under `recovery::app_data_dir()`, kept so
/// removing the font can delete them.
struct ImportedFontMeta {
    ratio: f32,
    dir: PathBuf,
}

/// Fonts the user has imported this run (or reloaded from disk at startup —
/// see `font_import::load_persisted`), keyed by family name. Lives here
/// rather than on `AppState`: every consumer (`render_font`,
/// `effective_char_font`, `effective_char_advance_ratio`,
/// `visual_rows_for_viewport`) is a free function taking `Option<&Paragraph>`
/// data, not an `AppState` handle, so threading it through as a parameter
/// would touch every call site for no benefit over one process-wide table.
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

/// Registers a newly-imported (or freshly-reloaded) font family so it starts
/// rendering and appears in the picker. Called by `font_import.rs` after the
/// faces are already handed to `cx.text_system().add_fonts`.
pub(crate) fn register_imported_font(name: String, ratio: f32, dir: PathBuf) {
    imported_fonts()
        .write()
        .unwrap()
        .insert(name, ImportedFontMeta { ratio, dir });
}

/// Drops a font from the picker/render path and returns where its face
/// files live on disk, for the caller to delete. The face bytes already
/// handed to `cx.text_system().add_fonts` have no unload API and stay
/// resident until restart — harmless, since nothing can reach them by name
/// once this returns, but a run still explicitly naming this font (e.g. a
/// freshly-reopened `.docx`) falls back to `FONT_FAMILY` immediately, not
/// just after restart.
pub(crate) fn unregister_imported_font(name: &str) -> Option<PathBuf> {
    imported_fonts()
        .write()
        .unwrap()
        .remove(name)
        .map(|m| m.dir)
}

/// The family to actually paint for a font name a document or the picker
/// uses: the bundled families as themselves, a Word font as its stand-in
/// (`WORD_FONT_STAND_INS`), an imported font as itself. `None` for anything
/// else — fonts Vimbatim can't vouch for having real bold/italic faces (see
/// `apply_run_style`), which callers render in the document's body font.
///
/// The one resolver painting, wrapping and click-mapping all go through, so
/// they can't disagree about which font a character is in. An imported font
/// is checked first, so a user who imports their own real Calibri gets it
/// rather than the stand-in.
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

/// The family a document's body text paints in: its own `<w:docDefaults>`
/// font when Vimbatim can render it (`render_font`), otherwise
/// `FONT_FAMILY`. Every Verbatim file names Calibri here, so this is what
/// makes them paint (and measure) in Carlito.
pub(crate) fn body_render_font(doc_default: Option<&str>) -> Cow<'static, str> {
    doc_default
        .and_then(render_font)
        .unwrap_or(Cow::Borrowed(FONT_FAMILY))
}

/// `CURATED_SERIF_FONT`'s counterpart to `CHAR_ADVANCE_RATIO` below — same
/// "advance as a fraction of font size" idea, but DejaVu Serif is
/// proportional (unlike the monospace primary font), so no single ratio is
/// exact per-character the way `CHAR_ADVANCE_RATIO` is for a font where
/// every glyph is identically wide. Measured as the mean advance across
/// a-z/0-9 at the font's own units-per-em (via `ttf_parser`, same
/// empirical-constant approach `CHAR_ADVANCE_RATIO` itself already uses —
/// see its doc comment), which is close enough to `CHAR_ADVANCE_RATIO`
/// (0.6) that this remains a reasonable approximation for click-to-position
/// and Up/Down column math, the same "not real glyph shaping" tradeoff
/// `CHAR_ADVANCE_RATIO`'s own doc comment already accepts. Word-wrap
/// decisions do *not* use this — `visual_rows_for_viewport` measures each
/// character's real rendered width per font instead.
pub(crate) const SERIF_CHAR_ADVANCE_RATIO: f32 = 0.589;

/// Same mean-advance measurement for the bundled Word stand-ins — pinned
/// against the bundled files by `stand_in_advance_ratios_match_the_bundled_files`.
pub(crate) const CARLITO_CHAR_ADVANCE_RATIO: f32 = 0.470;
pub(crate) const GELASIO_CHAR_ADVANCE_RATIO: f32 = 0.513;

/// Whether a run should be left unpainted in invisibility mode.
///
/// What survives is highlighted text plus every card style:
/// * `heading != 0` covers Pocket/Hat/Block/Tag, which are paragraph-level
///   (`CardStyleKind::heading_level`), so the whole line stays.
/// * Cite is run-level and has no marker of its own — `apply_cite_style` only
///   sets bold plus `cite_size_half_points` — so it is identified by exactly
///   that pair. Any other bold run at the configured cite size is
///   indistinguishable from a real cite and will also stay visible; that is a
///   limit of how cites are stored, not a choice made here.
///
/// Hiding is purely visual — the run keeps its space, so wrap points, click
/// mapping and cursor math are untouched, and the document itself is never
/// modified.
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

/// The font size one character actually paints at, mirroring exactly how
/// The run character `char_idx` falls in, given `spans` from
/// `paragraph_run_char_spans` (contiguous and in order). A binary search, not
/// a scan: re-wrap calls this for every character of the document after every
/// edit, and a highlighted card paragraph can have hundreds of runs, so a
/// linear scan made each re-wrap (chars × runs). Empty runs (`start == end`)
/// never match, same as before.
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

/// `render()` layers its three sources: a run-level `FontSize` wins (card
/// styles Pocket/Hat/Block/Tag/Cite and Shrink all set one), otherwise the
/// paragraph's heading level, otherwise the configured body size. Already
/// multiplied by `zoom`.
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
    // Text typed right after a picture can share its run, so the character
    // itself has to be the picture's — a picture run is a handful of
    // characters at most, so this scan is cheap.
    let is_object = run.text.chars().nth(char_idx - start) == Some(crate::docx_parser::OBJECT_CHAR);
    is_object.then_some(run)
}

/// The width a note number takes on its row, at its painted size.
// ponytail: fixed two-digit width; a note numbered 100+ overflows into its
// neighbour. Measure the real label if documents get that many notes.
pub(crate) fn note_mark_width_px(size_px: f32) -> f32 {
    size_px * 2.0 * CHAR_ADVANCE_RATIO
}

/// The font family one character actually paints at — mirrors
/// `apply_run_style`'s own rule exactly (a renderable `run.font` wins,
/// anything else inherits the document's body font, `body_font`, from the
/// row it sits in), so wrap/click/scroll math always measures against the
/// same font that's actually painted. Measuring unstyled runs in
/// `FONT_FAMILY` instead of the body font put every click in a Calibri
/// document on the wrong character. No allocation on the hot path except
/// for a run naming an imported font, whose name isn't `'static`.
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

/// `column_for_x_in_row`/`x_for_col_in_row`'s per-character advance-ratio
/// lookup: `CHAR_ADVANCE_RATIO` for the monospace primary font,
/// `SERIF_CHAR_ADVANCE_RATIO` for the curated serif font, an imported font's
/// own `measure_advance_ratio` result for anything registered via
/// `font_import.rs`, mirroring `effective_char_font`'s own font selection
/// exactly (so click-mapping and wrap agree on which font a character
/// belongs to, even though wrap uses real glyph measurement and this stays
/// the cheaper ratio approximation — see `SERIF_CHAR_ADVANCE_RATIO`'s doc
/// comment for why that's an acceptable tradeoff here).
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
    /*
     * Splits a line of `len` characters into styled segments by merging the
     * cursor position (if this is the cursor's line) and the selection's
     * char-column range (if any) into one ordered list of breakpoints, then
     * classifying each resulting [start, end) run. The cursor always gets
     * its own single-character segment even where it sits inside a
     * selection — real editors draw the block cursor on top of selection
     * highlighting, not the other way around. A cursor sitting past the
     * last character (end of line) produces a synthetic zero-width segment
     * (`len, len`) that the renderer turns into a single highlighted space.
     *
     * Misspelled ranges are a *third*, orthogonal overlay rather than another
     * `SegmentStyle` variant: a misspelled word can also be selected, or sit
     * under the cursor, and those have to keep their own background. So they
     * contribute breakpoints like the others but come back as the trailing
     * `bool` on each segment — "paint a squiggle under this run too".
     */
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
