/// Stable identity for a tab across reordering and asynchronous work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TabId(pub usize);

#[derive(Clone, Debug, Default)]
pub struct PlainTextIndex {
    pub text: String,
    pub paragraph_starts: Vec<usize>,
}

/// The editable document state kept together so text, formatting, and history
/// cannot be independently replaced by a future caller.
#[derive(Clone, Debug)]
pub struct DocumentBuffer {
    paragraphs: Vec<Paragraph>,
    index: std::cell::RefCell<Option<std::sync::Arc<PlainTextIndex>>>,
    pub content_version: u64,
    pub is_modified: bool,
    pub undo_stack: Vec<Vec<Paragraph>>,
    pub redo_stack: Vec<Vec<Paragraph>>,
    pub last_edit_at: Option<std::time::Instant>,
    /// The current undo step is typing, which only more typing may join.
    pub typing: bool,
    /// The text as saved, once edited, so undoing back to it is not "unsaved". `None` when unknown.
    pub saved: Option<Vec<Paragraph>>,
    /// Time of the last content change of any kind (typing, undo, AI);
    /// autosave idles on this, not on the undo-coalescing `last_edit_at`.
    pub last_change_at: Option<std::time::Instant>,
}

impl DocumentBuffer {
    pub fn new(paragraphs: Vec<Paragraph>) -> Self {
        Self {
            paragraphs,
            index: std::cell::RefCell::new(None),
            content_version: 0,
            is_modified: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit_at: None,
            typing: false,
            saved: None,
            last_change_at: None,
        }
    }

    /// Counts a content change: bumps `content_version`, stamps `last_change_at`.
    pub fn mark_changed(&mut self) {
        self.content_version += 1;
        self.last_change_at = Some(std::time::Instant::now());
    }

    /// Call before changing the text: remembers it if it is what's on disk.
    pub fn remember_saved(&mut self) {
        if !self.is_modified {
            self.saved = Some(self.paragraphs.clone());
        }
    }

    pub fn paragraphs(&self) -> &[Paragraph] {
        &self.paragraphs
    }

    /// Mutates text or formatting without allowing callers to change the
    /// paragraph count. Structural edits use the focused methods below.
    pub fn paragraphs_mut_slice(&mut self) -> &mut [Paragraph] {
        *self.index.borrow_mut() = None;
        &mut self.paragraphs
    }

    pub fn replace_paragraphs(&mut self, paragraphs: Vec<Paragraph>) -> Vec<Paragraph> {
        *self.index.borrow_mut() = None;
        std::mem::replace(&mut self.paragraphs, paragraphs)
    }

    pub fn retain_paragraphs(&mut self, keep: impl FnMut(&Paragraph) -> bool) {
        *self.index.borrow_mut() = None;
        self.paragraphs.retain(keep);
    }

    /// For changes of formatting only: the text index stays as it is.
    pub(crate) fn paragraphs_mut_same_text(&mut self) -> &mut [Paragraph] {
        &mut self.paragraphs
    }

    /// Edits `[start, end]`. If that is within one paragraph, `edit` gets only that one, with the
    /// range moved to match, and the text index is patched rather than built again.
    pub(crate) fn edit_range<R>(
        &mut self,
        start: usize,
        end: usize,
        edit: impl FnOnce(&mut Vec<Paragraph>, usize, usize) -> R,
    ) -> R {
        let index = self.plain_text_index();
        let (para, _) = self.line_at(start);
        let from = index.paragraph_starts.get(para).copied().unwrap_or(0);
        let to = match self.paragraphs.get(para + 1) {
            Some(_) => index.paragraph_starts[para + 1] - 1,
            None => index.text.len(),
        };
        if self.paragraphs.is_empty() || end > to || start > to {
            return self.edit_structure(|p| edit(p, start, end));
        }
        drop(index);
        let mut one = vec![std::mem::take(&mut self.paragraphs[para])];
        let result = edit(&mut one, start - from, end - from);
        if let [only] = one.as_slice() {
            if let Some(index) = self.index.get_mut() {
                let index = std::sync::Arc::make_mut(index);
                let text: String = only.runs.iter().map(|r| r.text.as_str()).collect();
                for s in &mut index.paragraph_starts[para + 1..] {
                    *s = *s - (to - from) + text.len();
                }
                index.text.replace_range(from..to, &text);
            }
        } else {
            *self.index.get_mut() = None;
        }
        self.paragraphs.splice(para..=para, one);
        result
    }

    pub(crate) fn edit_structure<R>(&mut self, edit: impl FnOnce(&mut Vec<Paragraph>) -> R) -> R {
        *self.index.borrow_mut() = None;
        edit(&mut self.paragraphs)
    }

    pub fn plain_text_index(&self) -> std::sync::Arc<PlainTextIndex> {
        if let Some(index) = self.index.borrow().as_ref() {
            return index.clone();
        }

        let mut text = String::with_capacity(32 * 1024);
        let mut paragraph_starts = Vec::with_capacity(self.paragraphs.len() + 1);

        for p in &self.paragraphs {
            paragraph_starts.push(text.len());
            for r in &p.runs {
                text.push_str(&r.text);
            }
            text.push('\n');
        }
        if !self.paragraphs.is_empty() {
            text.pop();
        }
        paragraph_starts.push(text.len());

        let idx = std::sync::Arc::new(PlainTextIndex {
            text,
            paragraph_starts,
        });
        *self.index.borrow_mut() = Some(idx.clone());
        idx
    }

    /// The line holding a byte offset, and the char column in it.
    pub fn line_col(&self, byte_offset: usize) -> (usize, usize) {
        let (line, start) = self.line_at(byte_offset);
        let text = &self.plain_text_index().text;
        (line, text[start..byte_offset].chars().count())
    }

    /// The line holding a byte offset, and where it starts.
    fn line_at(&self, byte_offset: usize) -> (usize, usize) {
        let index = self.plain_text_index();
        // The last entry is the end of the text, not a line.
        let starts = &index.paragraph_starts[..self.paragraphs.len()];
        let line = starts.partition_point(|&s| s <= byte_offset).max(1) - 1;
        (line, starts.get(line).copied().unwrap_or(0))
    }

    /// Resolves a byte offset into `content()` into a `(paragraph_index, run_index, byte_offset_within_run)` triple.
    /// Fast O(log N) lookup using the cached text index mappings.
    pub fn resolve_position(&self, byte_offset: usize) -> (usize, usize, usize) {
        let idx = self.plain_text_index();
        let p_idx = match idx.paragraph_starts.binary_search(&byte_offset) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
        .min(self.paragraphs.len().saturating_sub(1));

        if self.paragraphs.is_empty() {
            return (0, 0, 0);
        }

        // The last run starting at or before the offset.
        let runs = &self.paragraphs[p_idx].runs;
        let (mut r_idx, mut run_start) = (0, idx.paragraph_starts[p_idx]);
        for (i, pair) in runs.windows(2).enumerate() {
            let next = run_start + pair[0].text.len();
            if next > byte_offset {
                break;
            }
            (r_idx, run_start) = (i + 1, next);
        }
        let offset = byte_offset
            .saturating_sub(run_start)
            .min(runs.get(r_idx).map_or(0, |r| r.text.len()));
        (p_idx, r_idx, offset)
    }

    /// The paragraphs that `[start, end]` touches, and where the first one starts in the text.
    pub fn paragraphs_in(&self, start: usize, end: usize) -> (&[Paragraph], usize) {
        let (first, last) = (self.resolve_position(start).0, self.resolve_position(end).0);
        let from = self.plain_text_index().paragraph_starts[first];
        (self.paragraphs.get(first..=last).unwrap_or(&[]), from)
    }

    /// Whether changing `[start, end)` would alter part of a table. Deleting whole rows doesn't.
    pub fn edit_hits_table(&self, start: usize, end: usize) -> bool {
        if self.paragraphs.iter().all(|p| p.table.is_none()) {
            return false;
        }
        let index = self.plain_text_index();
        let line = |i: usize| {
            let from = index.paragraph_starts[i];
            (from, index.paragraph_starts[i + 1])
        };
        let first = self.resolve_position(start).0;
        let last = self.resolve_position(end).0;
        // Whole lines: the line `end` sits at the start of stays as it is.
        let whole_lines = start < end && start == line(first).0 && end == line(last).0;
        (first..=last).any(|i| {
            let (from, next) = line(i);
            // `next` is past the '\n', except after the last paragraph.
            let to = next - usize::from(i + 1 < self.paragraphs.len());
            self.paragraphs[i].table.is_some()
                && !(whole_lines && i == last)
                && (start == end || start > from || end < to)
        })
    }

    /// Whether `[start, end]` touches any table row.
    pub fn has_table_in(&self, start: usize, end: usize) -> bool {
        let (first, last) = (self.resolve_position(start).0, self.resolve_position(end).0);
        self.paragraphs[first..=last]
            .iter()
            .any(|p| p.table.is_some())
    }

    /// Plain text derived from the canonical rich paragraph representation.
    pub fn content(&self) -> Text {
        Text(self.plain_text_index())
    }

    pub fn debug_assert_valid(&self, cursor: usize, selection: Option<(usize, usize)>) {
        debug_assert!(!self.paragraphs.is_empty());
        debug_assert!(self
            .paragraphs
            .iter()
            .all(|paragraph| !paragraph.runs.is_empty()));
        debug_assert_eq!(
            self.paragraphs
                .iter()
                .map(|paragraph| paragraph
                    .runs
                    .iter()
                    .map(|run| run.text.as_str())
                    .collect::<String>())
                .collect::<Vec<_>>()
                .join("\n"),
            *self.content()
        );
        debug_assert!(cursor <= self.content().len() && self.content().is_char_boundary(cursor));
        if let Some((anchor, focus)) = selection {
            debug_assert!(anchor <= self.content().len() && focus <= self.content().len());
            debug_assert!(
                self.content().is_char_boundary(anchor) && self.content().is_char_boundary(focus)
            );
        }
    }
}

impl Default for DocumentBuffer {
    fn default() -> Self {
        Self::new(vec![Paragraph {
            list: None,
            runs: vec![Run::default()].into(),
            heading: 0,
            alignment: Alignment::default(),
            ..Default::default()
        }])
    }
}

impl From<usize> for TabId {
    fn from(value: usize) -> Self {
        Self(value)
    }
}

/// Named debate style marker, so detection doesn't guess from formatting; round-trips as
/// `<w:rStyle>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardStyle {
    Pocket,
    Hat,
    Block,
    Tag,
    Cite,
    Analytic,
    Undertag,
}

impl CardStyle {
    /// `<w:rStyle w:val>` id. Word ignores unknown ids; the parser reads it back directly.
    pub fn style_id(&self) -> &'static str {
        match self {
            CardStyle::Pocket => "VimbatimPocket",
            CardStyle::Hat => "VimbatimHat",
            CardStyle::Block => "VimbatimBlock",
            CardStyle::Tag => "VimbatimTag",
            CardStyle::Cite => "VimbatimCite",
            CardStyle::Analytic => "VimbatimAnalytic",
            CardStyle::Undertag => "VimbatimUndertag",
        }
    }

    /// `None` for Pocket/Hat/Block/Tag: real Verbatim marks those only with `<w:pStyle>`. Cite and
    /// Emphasis use Verbatim's ids; Analytic is defined in `build_new_doc_styles_xml`.
    pub fn docx_rstyle_id(&self) -> Option<&'static str> {
        match self {
            CardStyle::Pocket | CardStyle::Hat | CardStyle::Block | CardStyle::Tag => None,
            CardStyle::Cite => Some("Style13ptBold"),
            CardStyle::Analytic => Some("VimbatimAnalytic"),
            CardStyle::Undertag => Some("UndertagChar"),
        }
    }

    pub fn from_style_id(id: &str) -> Option<CardStyle> {
        match id {
            // Verbatim's own ids, and this app's for Analytic — what
            // `docx_rstyle_id` writes today.
            "Style13ptBold" => Some(CardStyle::Cite),
            "VimbatimAnalytic" | "AnalyticChar" | "Analytic" => Some(CardStyle::Analytic),
            "UndertagChar" | "Undertag" => Some(CardStyle::Undertag),

            // LEGACY read-only ids from older saves; dropping these strips Cite from those
            // documents.
            "VimbatimPocket" => Some(CardStyle::Pocket),
            "VimbatimHat" => Some(CardStyle::Hat),
            "VimbatimBlock" => Some(CardStyle::Block),
            "VimbatimTag" => Some(CardStyle::Tag),
            "VimbatimCite" => Some(CardStyle::Cite),
            _ => None,
        }
    }

    pub fn from_heading(level: u8) -> Option<CardStyle> {
        match level {
            1 => Some(CardStyle::Pocket),
            2 => Some(CardStyle::Hat),
            3 => Some(CardStyle::Block),
            4 => Some(CardStyle::Tag),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListItem {
    /// The list's style at level 0.
    pub kind: ListKind,
    pub level: u8,
    /// This level's own style, when the file gives one that `ListKind::at_level` wouldn't.
    pub marker: Option<ListKind>,
}

impl ListItem {
    pub fn marker_kind(&self) -> ListKind {
        self.marker
            .unwrap_or_else(|| self.kind.at_level(self.level))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    BulletSolid,
    BulletHollow,
    BulletSolidBox,
    BulletDiamond,
    BulletArrow,
    BulletCheckmark,
    NumberDecimalDot,
    NumberDecimalParen,
    NumberUpperRoman,
    NumberUpperLetter,
    NumberLowerLetterParen,
    NumberLowerLetterDot,
    NumberLowerRoman,
}

impl ListKind {
    pub fn is_bullet(&self) -> bool {
        matches!(
            self,
            ListKind::BulletSolid
                | ListKind::BulletHollow
                | ListKind::BulletSolidBox
                | ListKind::BulletDiamond
                | ListKind::BulletArrow
                | ListKind::BulletCheckmark
        )
    }

    /// Word's default marker below level 0; must match `docx_parser::cascade_level_xml`.
    pub fn at_level(self, level: u8) -> ListKind {
        match (level, self.is_bullet()) {
            (0, _) => self,
            (1 | 4 | 7, true) => ListKind::BulletHollow,
            (2 | 5 | 8, true) => ListKind::BulletSolidBox,
            (_, true) => ListKind::BulletSolid,
            (1 | 4 | 7, false) => ListKind::NumberLowerLetterDot,
            (2 | 5 | 8, false) => ListKind::NumberLowerRoman,
            (_, false) => ListKind::NumberDecimalDot,
        }
    }

    /// Maps a foreign list's (numFmt, lvlText, font) to the nearest supported style; never drops
    /// it.
    pub fn classify(num_fmt: &str, lvl_text: &str, font: Option<&str>) -> ListKind {
        match (num_fmt, lvl_text, font) {
            ("bullet", "\u{f0b7}", Some("Symbol")) => ListKind::BulletSolid,
            ("bullet", "o", Some("Courier New")) => ListKind::BulletHollow,
            ("bullet", "\u{f0a7}", Some("Wingdings")) => ListKind::BulletSolidBox,
            ("bullet", "\u{f076}", Some("Wingdings")) => ListKind::BulletDiamond,
            ("bullet", "\u{f0d8}", Some("Wingdings")) => ListKind::BulletArrow,
            ("bullet", "\u{f0fc}", Some("Wingdings")) => ListKind::BulletCheckmark,
            ("decimal", "%1.", _) => ListKind::NumberDecimalDot,
            ("decimal", "%1)", _) => ListKind::NumberDecimalParen,
            ("upperRoman", "%1.", _) => ListKind::NumberUpperRoman,
            ("upperLetter", "%1.", _) => ListKind::NumberUpperLetter,
            ("lowerLetter", "%1)", _) => ListKind::NumberLowerLetterParen,
            ("lowerLetter", "%1.", _) => ListKind::NumberLowerLetterDot,
            ("lowerRoman", "%1.", _) => ListKind::NumberLowerRoman,
            ("bullet", _, _) => ListKind::BulletSolid,
            ("decimal", _, _) => ListKind::NumberDecimalDot,
            ("upperRoman", _, _) => ListKind::NumberUpperRoman,
            ("upperLetter", _, _) => ListKind::NumberUpperLetter,
            ("lowerLetter", _, _) => ListKind::NumberLowerLetterDot,
            ("lowerRoman", _, _) => ListKind::NumberLowerRoman,
            _ => ListKind::NumberDecimalDot,
        }
    }
}

/// Superscript, subscript or neither (`<w:vertAlign>`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VertAlign {
    #[default]
    Baseline,
    Super,
    Sub,
}

impl VertAlign {
    /// The `<w:vertAlign w:val>` value, or `None` for baseline.
    pub fn docx_val(self) -> Option<&'static str> {
        match self {
            VertAlign::Super => Some("superscript"),
            VertAlign::Sub => Some("subscript"),
            VertAlign::Baseline => None,
        }
    }

    /// Reads a `<w:vertAlign w:val>` value; anything unknown is baseline.
    pub fn from_docx_val(v: &str) -> VertAlign {
        match v {
            "superscript" => VertAlign::Super,
            "subscript" => VertAlign::Sub,
            _ => VertAlign::Baseline,
        }
    }
}

/// Footnote or endnote, as in `word/footnotes.xml` and `word/endnotes.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteKind {
    Footnote,
    Endnote,
}

/// A reference to a note in a run's text. The note body stays in the
/// .docx's notes part and is looked up by `id`.
#[derive(Debug, Clone, PartialEq)]
pub struct FootnoteRef {
    pub kind: NoteKind,
    pub id: String,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    /// `<w:i/>`
    pub italic: bool,
    pub underline: bool,
    pub double_underline: bool,
    pub strikethrough: bool,
    pub highlight: bool,
    pub highlight_color: String,
    pub size: u16,
    /// `<w:rFonts>`'s Latin font — `None` means "inherit the document
    /// default", same convention as `color` below.
    pub font: Option<String>,
    /// `<w:color w:val="RRGGBB">`, Word's own hex format. `None` (or
    /// `w:val="auto"`, parsed the same as absent) means "inherit".
    pub color: Option<String>,
    pub box_format: bool,
    /// True when `xml:space="preserve"` is set on `<w:t>` — required to keep
    /// leading/trailing whitespace that XML parsers would otherwise strip.
    pub whitespace_preserve: bool,
    /// The debate style this run was given, if any. See `CardStyle`.
    pub style: Option<CardStyle>,
    pub emphasis: bool,
    /// Inline emphasis box around the run, unlike the paragraph-wide `box_format`.
    pub emphasis_boxed: bool,
    /// An inline picture this run holds. Its place in the text is one
    /// `OBJECT_CHAR` in `text`; see `Drawing`.
    pub drawing: Option<Drawing>,
    /// `<w:vertAlign>`
    pub vert_align: VertAlign,
    /// The note this run refers to (its text is one `OBJECT_CHAR`).
    pub footnote: Option<FootnoteRef>,
    /// Ids of the Word comments covering this run; saving writes each one's range around the runs
    /// that still carry it.
    pub comments: Vec<String>,
}

/// Stands in for an inline picture (U+FFFC) so it can be selected, edited and undone like text.
pub const OBJECT_CHAR: char = '\u{FFFC}';

/// The original `<w:drawing>` is written back verbatim; image bytes stay in the source
/// `word/media/`.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawing {
    /// The whole `<w:drawing>…</w:drawing>` element.
    pub xml: std::sync::Arc<str>,
    /// The picture's `<a:blip r:embed>` relationship id, if it has one.
    pub embed: Option<String>,
    /// Display size from `<wp:extent>`, in EMUs (914,400 per inch).
    pub cx: u64,
    pub cy: u64,
    /// Image bytes for a picture Vimbatim inserted itself. `None` for one read
    /// from a .docx, whose bytes stay in the original `word/media/`.
    pub new_media: Option<std::sync::Arc<NewMedia>>,
}

/// Image bytes for a picture inserted in Vimbatim, not yet written to a .docx.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMedia {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
}

/// A paragraph's runs, shared until changed, so that copying a document for undo, drawing or saving
/// doesn't copy its text. Reads like a `Vec<Run>`; any `&mut` use makes this copy its own.
#[derive(Default, Clone)]
pub struct Runs(std::sync::Arc<Vec<Run>>);

impl PartialEq for Runs {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl std::fmt::Debug for Runs {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::ops::Deref for Runs {
    type Target = Vec<Run>;
    fn deref(&self) -> &Vec<Run> {
        &self.0
    }
}

impl std::ops::DerefMut for Runs {
    fn deref_mut(&mut self) -> &mut Vec<Run> {
        std::sync::Arc::make_mut(&mut self.0)
    }
}

impl From<Vec<Run>> for Runs {
    fn from(runs: Vec<Run>) -> Self {
        Self(std::sync::Arc::new(runs))
    }
}

impl From<Runs> for Vec<Run> {
    fn from(runs: Runs) -> Self {
        std::sync::Arc::unwrap_or_clone(runs.0)
    }
}

impl FromIterator<Run> for Runs {
    fn from_iter<I: IntoIterator<Item = Run>>(runs: I) -> Self {
        runs.into_iter().collect::<Vec<_>>().into()
    }
}

impl IntoIterator for Runs {
    type Item = Run;
    type IntoIter = std::vec::IntoIter<Run>;
    fn into_iter(self) -> Self::IntoIter {
        Vec::from(self).into_iter()
    }
}

impl<'a> IntoIterator for &'a Runs {
    type Item = &'a Run;
    type IntoIter = std::slice::Iter<'a, Run>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a mut Runs {
    type Item = &'a mut Run;
    type IntoIter = std::slice::IterMut<'a, Run>;
    fn into_iter(self) -> Self::IntoIter {
        std::ops::DerefMut::deref_mut(self).iter_mut()
    }
}

/// A document's plain text, shared with its index rather than copied. Reads like a `str`.
#[derive(Clone, Default)]
pub struct Text(std::sync::Arc<PlainTextIndex>);

impl std::ops::Deref for Text {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0.text
    }
}

impl<T: AsRef<str> + ?Sized> PartialEq<T> for Text {
    fn eq(&self, other: &T) -> bool {
        **self == *other.as_ref()
    }
}

impl PartialEq<Text> for &str {
    fn eq(&self, other: &Text) -> bool {
        **self == **other
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self
    }
}

impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self)
    }
}

/// One paragraph of the document, composed of zero or more runs.
/// `heading` is 0 for body text, or 1–9 mirroring Word's Heading 1–9 styles.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Paragraph {
    pub runs: Runs,
    pub heading: u8,
    pub alignment: Alignment, // left, center, right, justify
    /// The list style/level this paragraph carries, if any. See `ListItem`.
    pub list: Option<ListItem>,
    /// Raw paragraph XML, kept only for unmodelled inline elements and re-emitted on save. Cleared
    /// (and that content dropped) once the paragraph is edited.
    pub unsupported_xml: Option<String>,
    /// Set when this paragraph shows one row of a Word table. The row is read-only: saving writes
    /// this XML, whatever `runs` says.
    pub table: Option<TableRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableRow {
    /// Shared by the rows of one table, and compared by pointer to tell neighbouring tables apart.
    pub table: std::sync::Arc<TableShell>,
    pub xml: std::sync::Arc<str>,
}

/// A table's XML before its first row and after its last.
#[derive(Debug, Default, PartialEq)]
pub struct TableShell {
    pub open: String,
    pub close: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

/// Document defaults. Never fold into `Run`s: size 0 / font None mean "inherit" and must stay
/// unwritten.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocDefaults {
    /// `<w:rPrDefault>`'s `<w:rFonts w:ascii>`, when the document names one.
    pub font: Option<String>,
    /// `<w:rPrDefault>`'s `<w:sz>`, half-points. `0` means the document
    /// declares no default size.
    pub size: u16,
}

/// Settings baked into a new .docx's styles.xml (without them Word applies its own defaults).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NewDocStyle {
    /// Body text size, half-points (`normal_text_size`).
    pub normal_size: u16,
    /// Line spacing multiplier (`line_spacing`): 1.0 single, 2.0 double.
    pub line_spacing: f32,
    /// Card style sizes, half-points.
    pub pocket_size: u16,
    pub hat_size: u16,
    pub block_size: u16,
    pub tag_size: u16,
    pub cite_size: u16,
    pub emphasis_bold: bool,
    pub emphasis_underline: bool,
    pub emphasis_box: bool,
    /// `Some(half_points)` when Emphasis also resizes, `None` when it leaves
    /// size alone (`emphasis_change_size`).
    pub emphasis_size: Option<u16>,
}

impl Default for NewDocStyle {
    fn default() -> Self {
        Self {
            normal_size: 22,
            line_spacing: 1.0,
            pocket_size: 52,
            hat_size: 44,
            block_size: 32,
            tag_size: 26,
            cite_size: 26,
            emphasis_bold: true,
            emphasis_underline: false,
            emphasis_box: false,
            emphasis_size: None,
        }
    }
}

/// Footnote ids in document order, de-duplicated. A note's display number is
/// its index + 1.
pub fn note_numbers(paragraphs: &[Paragraph]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for r in paragraphs
        .iter()
        .flat_map(|p| &p.runs)
        .filter_map(|r| r.footnote.as_ref())
    {
        if r.kind == NoteKind::Footnote && !ids.contains(&r.id) {
            ids.push(r.id.clone());
        }
    }
    ids
}

/// Document-model normalization shared by editing and OOXML parsing.
pub mod normalize {
    use super::Run;

    pub fn merge_adjacent_same_format_runs(runs: &mut Vec<Run>) {
        // Drop empty runs first: they still affect rendering and get saved. An all-empty paragraph
        // keeps one.
        if runs.iter().all(|r| r.text.is_empty()) {
            runs.truncate(1);
        } else {
            runs.retain(|r| !r.text.is_empty());
        }

        let mut i = 0;
        while i + 1 < runs.len() {
            let same_format = runs[i].bold == runs[i + 1].bold
            && runs[i].italic == runs[i + 1].italic
            && runs[i].underline == runs[i + 1].underline
            && runs[i].double_underline == runs[i + 1].double_underline
            && runs[i].strikethrough == runs[i + 1].strikethrough
            && runs[i].highlight == runs[i + 1].highlight
            && runs[i].highlight_color == runs[i + 1].highlight_color
            && runs[i].size == runs[i + 1].size
            && runs[i].font == runs[i + 1].font
            && runs[i].color == runs[i + 1].color
            && runs[i].box_format == runs[i + 1].box_format
            && runs[i].whitespace_preserve == runs[i + 1].whitespace_preserve
            && runs[i].emphasis == runs[i + 1].emphasis
            && runs[i].emphasis_boxed == runs[i + 1].emphasis_boxed
            // Two runs that look identical but carry different markers are
            // different things — fusing them would erase one.
            && runs[i].style == runs[i + 1].style
            // A picture's run is never fused with anything: the merged run
            // would keep only one side's `drawing`.
            && runs[i].drawing.is_none()
            && runs[i + 1].drawing.is_none()
            && runs[i].vert_align == runs[i + 1].vert_align
            && runs[i].comments == runs[i + 1].comments
            // Same for a footnote reference: its run holds one object char.
            && runs[i].footnote.is_none()
            && runs[i + 1].footnote.is_none();
            if same_format {
                let next_text = runs[i + 1].text.clone();
                runs[i].text.push_str(&next_text);
                runs.remove(i + 1);
            } else {
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undertag_and_cardmirror_ids() {
        use crate::docx_parser::is_undertag;
        assert_eq!(
            CardStyle::from_style_id("UndertagChar"),
            Some(CardStyle::Undertag)
        );
        assert_eq!(
            CardStyle::from_style_id("Undertag"),
            Some(CardStyle::Undertag)
        );
        assert_eq!(
            CardStyle::from_style_id("Analytic"),
            Some(CardStyle::Analytic)
        );
        assert_eq!(
            CardStyle::from_style_id("AnalyticChar"),
            Some(CardStyle::Analytic)
        );
        assert_eq!(CardStyle::Undertag.docx_rstyle_id(), Some("UndertagChar"));
        let run = |t: &str, style| Run {
            text: t.into(),
            style,
            ..Run::default()
        };
        let para = |runs| Paragraph {
            runs,
            ..Paragraph::default()
        };
        assert!(!is_undertag(&Paragraph::default()));
        assert!(!is_undertag(&para(
            vec![run("", Some(CardStyle::Undertag))].into()
        )));
        assert!(!is_undertag(&para(
            vec![run("a", Some(CardStyle::Undertag)), run("b", None)].into()
        )));
        assert!(is_undertag(&para(
            vec![run("a", Some(CardStyle::Undertag)), run("", None)].into()
        )));
    }

    #[test]
    fn buffer_validation_accepts_synced_text_and_runs() {
        let buffer = DocumentBuffer::new(vec![Paragraph {
            list: None,
            runs: vec![Run {
                text: "hello".into(),
                ..Run::default()
            }]
            .into(),
            heading: 0,
            alignment: Alignment::default(),
            ..Default::default()
        }]);
        buffer.debug_assert_valid(5, Some((0, 5)));
    }

    #[test]
    fn plain_text_index_handles_unicode_and_invalidates_after_edits() {
        let mut buffer = DocumentBuffer::new(vec![
            Paragraph {
                runs: vec![Run {
                    text: "aé".into(),
                    ..Run::default()
                }]
                .into(),
                ..Paragraph::default()
            },
            Paragraph {
                runs: vec![Run {
                    text: "文".into(),
                    ..Run::default()
                }]
                .into(),
                ..Paragraph::default()
            },
        ]);

        let first = buffer.plain_text_index();
        assert_eq!(first.text, "aé\n文");
        assert_eq!(buffer.resolve_position("aé\n".len()), (1, 0, 0));
        assert!(std::sync::Arc::ptr_eq(&first, &buffer.plain_text_index()));

        buffer.paragraphs_mut_slice()[0].runs[0].text.push('!');
        assert_eq!(buffer.content(), "aé!\n文");
    }

    /// Editing one paragraph on its own gives the same document, and the same index, as editing the
    /// whole list and building the index again.
    #[test]
    fn edits_within_a_paragraph_match_edits_of_the_whole_document() {
        use crate::document_ops::*;
        let run = |text: &str, bold| Run {
            text: text.into(),
            bold,
            ..Run::default()
        };
        let para = |runs: Vec<Run>| Paragraph {
            runs: runs.into(),
            ..Paragraph::default()
        };
        let mut buffer = DocumentBuffer::new(vec![
            para(vec![run("aé", false), run("文b", true)]),
            para(vec![run("", false)]),
            para(vec![
                run("one ", true),
                run("two ", false),
                run("thrée", true),
            ]),
        ]);
        let mut whole = buffer.paragraphs.clone();
        let mut seed = 7usize;
        let mut random = |below: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % below.max(1)
        };
        for step in 0..3000 {
            let text = buffer.content();
            let ends: Vec<usize> = (0..=text.len())
                .filter(|&i| text.is_char_boundary(i))
                .collect();
            let i = random(ends.len());
            let j = (i + random(4)).min(ends.len() - 1);
            let (at, end) = (ends[i], ends[j]);
            match random(if text.len() > 60 { 9 } else { 6 }) {
                0..=2 => {
                    let ch = ['x', 'é', '文', '\n'][random(4)];
                    buffer_insert_char(&mut buffer, at, ch);
                    sync_insert_char(&mut whole, at, ch);
                }
                3 => {
                    let text = ["", "ab", "ü\nq"][random(3)];
                    buffer_insert_str(&mut buffer, at, text);
                    sync_insert_str(&mut whole, at, text);
                }
                _ => {
                    buffer_delete_range(&mut buffer, at, end);
                    sync_delete_range(&mut whole, at, end);
                }
            }
            assert_eq!(buffer.paragraphs, whole, "step {step}");
            let fresh = DocumentBuffer::new(whole.clone()).plain_text_index();
            let patched = buffer.plain_text_index();
            assert_eq!(patched.text, fresh.text, "step {step}");
            assert_eq!(
                patched.paragraph_starts, fresh.paragraph_starts,
                "step {step}"
            );
        }
    }

    #[test]
    fn focused_structural_edits_invalidate_the_plain_text_index() {
        let mut buffer = DocumentBuffer::new(vec![Paragraph {
            runs: vec![Run {
                text: "ab".into(),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        }]);
        let original = buffer.plain_text_index();

        crate::document_ops::buffer_insert_char(&mut buffer, 1, '\n');
        assert_eq!(buffer.content(), "a\nb");
        assert!(!std::sync::Arc::ptr_eq(
            &original,
            &buffer.plain_text_index()
        ));
        crate::document_ops::buffer_delete_range(&mut buffer, 1, 2);
        assert_eq!(buffer.content(), "ab");
        assert_eq!(buffer.paragraphs().len(), 1);
    }

    #[test]
    fn cloned_buffers_do_not_share_mutable_index_state() {
        let original = DocumentBuffer::new(vec![Paragraph {
            runs: vec![Run {
                text: "original".into(),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        }]);
        let mut cloned = original.clone();
        cloned.paragraphs_mut_slice()[0].runs[0].text = "clone".into();

        assert_eq!(cloned.content(), "clone");
        assert_eq!(original.content(), "original");
    }
}
