//! Turns positioned glyphs into lines, and a selection over them into clean text.
//! Coordinates are PDF points from the page's top-left corner.

use std::ops::Range;
use std::sync::Arc;

/// One drawn glyph; `text` may hold several chars (ligatures).
#[derive(Clone, Debug)]
pub struct Glyph {
    pub text: String,
    pub x0: f32,
    pub x1: f32,
    pub baseline: f32,
    /// Em size.
    pub size: f32,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    /// Left edge of each char, then the right edge of the last one.
    pub edges: Vec<f32>,
    pub y0: f32,
    pub y1: f32,
    /// 1.0 for embedded text.
    pub confidence: f32,
}

impl Line {
    fn x0(&self) -> f32 {
        self.edges.first().copied().unwrap_or(0.0)
    }
    fn x1(&self) -> f32 {
        self.edges.last().copied().unwrap_or(0.0)
    }
    fn height(&self) -> f32 {
        self.y1 - self.y0
    }
    fn mid_y(&self) -> f32 {
        (self.y0 + self.y1) / 2.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Embedded,
    Ocr,
}

pub struct PageText {
    pub lines: Vec<Line>,
    pub source: Source,
}

/// A place in the document. `col` counts chars.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub page: usize,
    pub line: usize,
    pub col: usize,
}

/// A gap wider than this many ems is a space: many PDFs store none.
/// ponytail: no value suits every file; widely letter-spaced headings come out as single letters.
const SPACE_EM: f32 = 0.15;

/// Groups glyphs into lines, in the order the file draws them (nearly always reading order).
pub fn lines_from_glyphs(glyphs: &[Glyph]) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut open: Option<Line> = None;
    // Baseline, size and right edge of the previous glyph.
    let mut prev = (0.0f32, 0.0f32, 0.0f32);
    for g in glyphs {
        let (baseline, size, end) = prev;
        let em = size.max(g.size);
        let breaks = (g.baseline - baseline).abs() > em * 0.5 || g.x0 < end - em;
        if breaks {
            lines.extend(open.take().and_then(|l| finish(l, end)));
        }
        prev = (g.baseline, g.size, g.x1);
        let line = open.get_or_insert_with(|| Line {
            text: String::new(),
            edges: Vec::new(),
            y0: f32::MAX,
            y1: f32::MIN,
            confidence: 1.0,
        });
        let text: String = g.text.chars().filter(|c| !c.is_control()).collect();
        let spaced = line.text.is_empty() || line.text.ends_with(' ');
        if text.chars().all(char::is_whitespace) {
            if !spaced && !text.is_empty() {
                line.text.push(' ');
                line.edges.push(g.x0);
            }
            continue;
        }
        if !spaced && g.x0 - end > em * SPACE_EM {
            line.text.push(' ');
            line.edges.push(end);
        }
        let n = text.chars().count() as f32;
        for (i, c) in text.chars().enumerate() {
            line.text.push(c);
            line.edges.push(g.x0 + (g.x1 - g.x0) * i as f32 / n);
        }
        line.y0 = line.y0.min(g.baseline - g.size * 0.8);
        line.y1 = line.y1.max(g.baseline + g.size * 0.25);
    }
    lines.extend(open.and_then(|l| finish(l, prev.2)));
    lines
}

/// Trims a trailing space and closes the edge list; `None` for a line without text.
fn finish(mut line: Line, end: f32) -> Option<Line> {
    if line.text.ends_with(' ') {
        line.text.pop();
        line.edges.pop();
    }
    if line.text.is_empty() {
        return None;
    }
    line.edges.push(end);
    // Kerning can step back a little; hit testing needs the edges in order.
    for i in 1..line.edges.len() {
        line.edges[i] = line.edges[i].max(line.edges[i - 1]);
    }
    Some(line)
}

/// Sorts recognised lines into reading order: full-width lines split the page into bands,
/// and each band reads column by column.
pub fn column_order(lines: Vec<Line>) -> Vec<Line> {
    order(lines, 2)
}

fn order(lines: Vec<Line>, depth: usize) -> Vec<Line> {
    let lines = by_rows(lines);
    let Some(cut) = (depth > 0).then(|| column_cut(&lines)).flatten() else {
        return lines;
    };
    fn flush(out: &mut Vec<Line>, sides: &mut [Vec<Line>; 2], depth: usize) {
        for side in sides {
            out.extend(order(std::mem::take(side), depth - 1));
        }
    }
    let mut out = Vec::with_capacity(lines.len());
    let mut sides = [Vec::new(), Vec::new()];
    for line in lines {
        match side_of(&line, cut) {
            Some(i) => sides[i].push(line),
            None => {
                flush(&mut out, &mut sides, depth);
                out.push(line);
            }
        }
    }
    flush(&mut out, &mut sides, depth);
    out
}

/// Which side of `cut` the line lies on; `None` if it crosses.
fn side_of(line: &Line, cut: f32) -> Option<usize> {
    const CLEAR: f32 = 3.0;
    if line.x1() <= cut - CLEAR {
        Some(0)
    } else if line.x0() >= cut + CLEAR {
        Some(1)
    } else {
        None
    }
}

/// The x of the gutter with the fewest lines across it, or `None` for a single column.
fn column_cut(lines: &[Line]) -> Option<f32> {
    let mut best: Option<(usize, f32, f32)> = None;
    for left in lines {
        // The gutter right of this line: up to the nearest line starting beyond it.
        let next = lines
            .iter()
            .map(Line::x0)
            .filter(|x| *x > left.x1())
            .fold(f32::MAX, f32::min);
        if next == f32::MAX {
            continue;
        }
        let (gap, cut) = (next - left.x1(), (next + left.x1()) / 2.0);
        // Count and vertical extent per side.
        let mut n = [0usize; 2];
        let mut y = [(f32::MAX, f32::MIN); 2];
        for l in lines {
            if let Some(i) = side_of(l, cut) {
                n[i] += 1;
                y[i] = (y[i].0.min(l.y0), y[i].1.max(l.y1));
            }
        }
        let crossing = lines.len() - n[0] - n[1];
        let beside = y[0].0 < y[1].1 && y[1].0 < y[0].1;
        if n[0] < 2 || n[1] < 2 || !beside || crossing > n[0] + n[1] {
            continue;
        }
        if best.is_none_or(|(c, g, _)| crossing < c || crossing == c && gap > g) {
            best = Some((crossing, gap, cut));
        }
    }
    best.map(|b| b.2)
}

/// Top to bottom, and left to right within a row.
fn by_rows(mut lines: Vec<Line>) -> Vec<Line> {
    lines.sort_by(|a, b| a.mid_y().total_cmp(&b.mid_y()));
    let mut start = 0;
    for i in 1..=lines.len() {
        if i == lines.len() || lines[i].mid_y() - lines[start].mid_y() > lines[start].height() * 0.4
        {
            lines[start..i].sort_by(|a, b| a.x0().total_cmp(&b.x0()));
            start = i;
        }
    }
    lines
}

/// The `(line, col)` boundary nearest to a point.
pub fn hit_test(page: &PageText, x: f32, y: f32) -> Option<(usize, usize)> {
    let away = |v: f32, lo: f32, hi: f32| (lo - v).max(v - hi).max(0.0);
    let distance = |l: &Line| {
        // Vertical distance counts more, so a margin belongs to the line beside it.
        away(x, l.x0(), l.x1()).powi(2) + (3.0 * away(y, l.y0, l.y1)).powi(2)
    };
    let nearest =
        |n: usize, d: &dyn Fn(usize) -> f32| (0..n).min_by(|a, b| d(*a).total_cmp(&d(*b)));
    let line = nearest(page.lines.len(), &|i| distance(&page.lines[i]))?;
    let edges = &page.lines[line].edges;
    Some((line, nearest(edges.len(), &|i| (edges[i] - x).abs())?))
}

/// The char range of the word touching `col`; empty between words.
pub fn word_at(line: &Line, col: usize) -> std::ops::Range<usize> {
    let chars: Vec<char> = line.text.chars().collect();
    let col = col.min(chars.len());
    let start = chars[..col]
        .iter()
        .rposition(|c| c.is_whitespace())
        .map_or(0, |i| i + 1);
    let end = chars[col..]
        .iter()
        .position(|c| c.is_whitespace())
        .map_or(chars.len(), |i| col + i);
    start..end
}

/// Cleaned text between two positions, in either order: lines joined into paragraphs, words
/// split at a line end rejoined, ligatures expanded. Pages not read yet are skipped.
#[cfg(test)]
pub fn selected_text(pages: &[Option<Arc<PageText>>], a: Pos, b: Pos) -> String {
    selected_styled(pages, a, b, |_, _| Vec::new()).0
}

/// The columns of line `line` that lie between `a` and `b` (in order), or `None`.
pub fn cols_between(
    page: usize,
    index: usize,
    line: &Line,
    (a, b): (Pos, Pos),
) -> Option<Range<usize>> {
    let at = (page, index);
    if at < (a.page, a.line) || at > (b.page, b.line) {
        return None;
    }
    let end = line.edges.len() - 1;
    let from = if at == (a.page, a.line) { a.col } else { 0 };
    let to = if at == (b.page, b.line) { b.col } else { end };
    Some(from.min(end)..to.min(end))
}

/// The selection as clean text, and a style number for each of its bytes. `styles` gives a line's
/// style numbers by column; columns it leaves out are 0.
pub fn selected_styled(
    pages: &[Option<Arc<PageText>>],
    a: Pos,
    b: Pos,
    styles: impl Fn(usize, &Line) -> Vec<usize>,
) -> (String, Vec<usize>) {
    let (a, b) = (a.min(b), a.max(b));
    let mut out = String::new();
    let mut marked: Vec<usize> = Vec::new();
    let mut prev: Option<(usize, &Line)> = None;
    for (n, page) in pages.iter().enumerate().skip(a.page) {
        if n > b.page {
            break;
        }
        let Some(page) = page else { continue };
        let pitch = median_pitch(&page.lines);
        for (i, line) in page.lines.iter().enumerate() {
            let Some(cols) = cols_between(n, i, line, (a, b)) else {
                continue;
            };
            let piece: String = line
                .text
                .chars()
                .skip(cols.start)
                .take(cols.len())
                .collect();
            if piece.trim().is_empty() {
                continue;
            }
            let of_line = styles(n, line);
            let skipped = piece.chars().take_while(|c| c.is_whitespace()).count();
            let style = |k: usize| of_line.get(cols.start + skipped + k).copied().unwrap_or(0);
            if let Some((page, last)) = prev {
                let paragraph = page == n && starts_paragraph(last, line, pitch);
                join(&mut out, &piece, paragraph);
            }
            // Joining removed a hyphen, or added a space that belongs to a mark on both sides.
            let both = marked.last().copied().filter(|m| *m == style(0));
            let gap = both.filter(|_| out.ends_with(' ')).unwrap_or(0);
            marked.resize(out.len(), gap);
            for (k, c) in piece.trim().chars().enumerate() {
                out.push(c);
                marked.resize(out.len(), style(k));
            }
            prev = Some((n, line));
        }
    }
    let (mut text, mut of_byte) = (String::with_capacity(out.len()), Vec::new());
    for (i, c) in out.char_indices() {
        expand(c, &mut text);
        of_byte.resize(text.len(), marked[i]);
    }
    (text, of_byte)
}

/// Adds `c`: ligatures as plain letters, soft hyphens dropped.
fn expand(c: char, out: &mut String) {
    match c {
        '\u{ad}' => {}
        '\u{fb00}' => out.push_str("ff"),
        '\u{fb01}' => out.push_str("fi"),
        '\u{fb02}' => out.push_str("fl"),
        '\u{fb03}' => out.push_str("ffi"),
        '\u{fb04}' => out.push_str("ffl"),
        '\u{fb05}' | '\u{fb06}' => out.push_str("st"),
        c => out.push(c),
    }
}

/// Usual distance between a line and the next one down.
fn median_pitch(lines: &[Line]) -> f32 {
    let mut steps: Vec<f32> = lines
        .windows(2)
        .map(|w| w[1].y0 - w[0].y0)
        .filter(|d| *d > 1.0)
        .collect();
    steps.sort_by(f32::total_cmp);
    steps.get(steps.len() / 2).copied().unwrap_or(f32::MAX)
}

fn starts_paragraph(prev: &Line, line: &Line, pitch: f32) -> bool {
    let step = line.y0 - prev.y0;
    let indent = line.x0() - prev.x0();
    let same_column = step > 0.0 && line.x0() < prev.x1() && prev.x0() < line.x1();
    if !same_column {
        return false;
    }
    let ended = prev
        .text
        .trim_end_matches(['"', '\'', '”', '’', ')', ']'])
        .ends_with(['.', '?', '!', ':']);
    step > pitch * 1.5 || ended && indent > line.height()
}

/// Adds what belongs between `out` and the next line's `piece`.
fn join(out: &mut String, piece: &str, paragraph: bool) {
    if out.ends_with('\u{ad}') {
        out.pop();
        return;
    }
    let head = out.strip_suffix(['-', '\u{2010}']).unwrap_or("");
    if head.ends_with(char::is_alphanumeric) {
        let word = |c: char| !c.is_alphabetic();
        let before = head.rsplit(word).next().unwrap_or_default();
        let next = piece.split_whitespace().next().unwrap_or_default();
        let after = next.trim_end_matches(word);
        let mut whole = String::new();
        let parts = before.chars().chain(after.chars());
        parts.for_each(|c| expand(c, &mut whole));
        let split_word = !before.is_empty()
            && next.starts_with(char::is_lowercase)
            && !after.contains('-')
            && crate::spellcheck::is_word(&whole);
        if split_word {
            out.pop();
        }
        return;
    }
    out.push(if paragraph { '\n' } else { ' ' });
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
