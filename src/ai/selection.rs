//! Mouse text selection across the chat's text blocks. GPUI has no
//! selectable text, so the sidebar numbers every text block it draws, maps
//! mouse positions to `(block, byte)` through each block's `TextLayout`, and
//! paints the selected range as one more highlight.
use gpui::{HighlightStyle, Hsla};
use std::ops::Range;

/// A place in the chat: block number in draw order, byte offset in it.
pub type Pos = (usize, usize);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextSelection {
    pub anchor: Option<Pos>,
    pub head: Option<Pos>,
    pub dragging: bool,
}

/// Steps `i` back onto a character boundary of `s`, clamped to its length.
fn boundary(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

impl TextSelection {
    pub fn start(&mut self, at: Pos) {
        *self = Self {
            anchor: Some(at),
            head: Some(at),
            dragging: true,
        };
    }
    /// The selection in reading order, or `None` when nothing is selected.
    fn ordered(&self) -> Option<(Pos, Pos)> {
        let (a, h) = (self.anchor?, self.head?);
        (a != h).then(|| if a < h { (a, h) } else { (h, a) })
    }
    /// The selected part of block `block`, whose text is `text`.
    pub fn in_block(&self, block: usize, text: &str) -> Option<Range<usize>> {
        let (s, e) = self.ordered()?;
        if block < s.0 || block > e.0 {
            return None;
        }
        let from = if block == s.0 { boundary(text, s.1) } else { 0 };
        let to = if block == e.0 {
            boundary(text, e.1)
        } else {
            text.len()
        };
        (from < to).then_some(from..to)
    }
    /// The selected text, one line per block.
    pub fn text(&self, blocks: &[String]) -> String {
        blocks
            .iter()
            .enumerate()
            .filter_map(|(k, t)| self.in_block(k, t).map(|r| &t[r]))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Adds the selection's background to a block's existing highlights.
/// `with_highlights` wants ranges that don't overlap, so the existing ranges
/// are split at the selection's edges rather than overlaid.
pub fn with_selection(
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    selected: Option<Range<usize>>,
    background: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let Some(sel) = selected else {
        return highlights;
    };
    let mut cuts: Vec<usize> = highlights
        .iter()
        .flat_map(|(r, _)| [r.start, r.end])
        .chain([sel.start, sel.end])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .filter_map(|w| {
            let (a, b) = (w[0], w[1]);
            let base = highlights
                .iter()
                .find(|(r, _)| r.start <= a && b <= r.end)
                .map(|(_, h)| *h);
            let lit = sel.start <= a && b <= sel.end;
            let style = match (base, lit) {
                (base, true) => HighlightStyle {
                    background_color: Some(background),
                    ..base.unwrap_or_default()
                },
                (Some(base), false) => base,
                (None, false) => return None,
            };
            Some((a..b, style))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::FontWeight;

    fn sel(anchor: Pos, head: Pos) -> TextSelection {
        TextSelection {
            anchor: Some(anchor),
            head: Some(head),
            dragging: false,
        }
    }

    #[test]
    fn selection_spans_blocks_in_either_drag_direction() {
        let blocks: Vec<String> = ["first block", "middle", "café last"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let forward = sel((0, 6), (2, 5));
        assert_eq!(forward.text(&blocks), "block\nmiddle\ncafé");
        assert_eq!(sel((2, 5), (0, 6)).text(&blocks), forward.text(&blocks));
        assert_eq!(sel((1, 2), (1, 2)).text(&blocks), "");
        // A byte inside "é" snaps back, and an offset past the end clamps.
        assert_eq!(sel((2, 4), (2, 99)).text(&blocks), "é last");
        assert_eq!(forward.in_block(3, "x"), None);
    }

    #[test]
    fn selection_splits_existing_highlights_without_overlap() {
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let bg = gpui::red();
        let out = with_selection(vec![(2..8, bold)], Some(5..10), bg);
        let ranges: Vec<_> = out.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(ranges, vec![2..5, 5..8, 8..10]);
        assert_eq!(out[0].1, bold);
        assert_eq!(out[1].1.font_weight, Some(FontWeight::BOLD));
        assert_eq!(out[1].1.background_color, Some(bg));
        assert_eq!(out[2].1.font_weight, None);
        assert_eq!(
            with_selection(vec![(2..8, bold)], None, bg),
            vec![(2..8, bold)]
        );
    }
}
