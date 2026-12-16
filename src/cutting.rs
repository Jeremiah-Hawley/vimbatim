use crate::document::{CardStyle, Paragraph, Run};
use crate::document_ops::{
    apply_formatting, heading_at_or_above, is_structural, paragraphs_in_range, resolve_position,
    section_end, FormatOp,
};
use crate::docx_parser::is_undertag;
use std::ops::Range;

fn para_start(p: &[Paragraph], idx: usize) -> usize {
    p[..idx]
        .iter()
        .map(|q| q.runs.iter().map(|r| r.text.len()).sum::<usize>() + 1)
        .sum()
}

fn para_text(p: &Paragraph) -> String {
    p.runs.iter().map(|r| r.text.as_str()).collect()
}

/// Byte range `(start, end)` of the card at `cursor`. `end` is exclusive and
/// excludes the trailing newline.
pub fn card_byte_range(p: &[Paragraph], cursor: usize) -> Option<(usize, usize)> {
    let h = heading_at_or_above(p, resolve_position(p, cursor).0)?;
    let e = section_end(p, h)?;
    Some((para_start(p, h), para_start(p, e) - 1))
}

pub fn previous_cite(p: &[Paragraph], from: usize) -> Option<usize> {
    (0..from.min(p.len())).rev().find(|&i| {
        p[i].runs
            .iter()
            .any(|r| !r.text.is_empty() && r.style == Some(CardStyle::Cite))
    })
}

pub fn cite_text(p: &Paragraph) -> String {
    p.runs
        .iter()
        .filter(|r| r.style == Some(CardStyle::Cite))
        .map(|r| r.text.as_str())
        .collect()
}

#[derive(Debug, PartialEq)]
pub enum CiteLine {
    Url(String),
    Spans(Vec<Range<usize>>),
    NotACite,
}

pub fn classify_cite_line(text: &str, this_year: u16) -> CiteLine {
    let trimmed = text.trim();
    if (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        && !trimmed.contains(char::is_whitespace)
    {
        return CiteLine::Url(trimmed.to_string());
    }
    if let Some(bracket) = text.find('[') {
        let head = &text[..bracket];
        let before = head.trim();
        let start = head.len() - head.trim_start().len();
        let last = before
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or_default();
        if (2..=4).contains(&last.len()) && last.bytes().all(|b| b.is_ascii_digit()) {
            #[allow(clippy::single_range_in_vec_init)] // one span, not a range's items
            return CiteLine::Spans(vec![start..start + before.len()]);
        }
    }
    let spans = auto_cite_spans(text, this_year);
    if spans.is_empty() {
        CiteLine::NotACite
    } else {
        CiteLine::Spans(spans)
    }
}

/// Verbatim's AutoFormatCite rule: the word before the first comma (plus one
/// more word back if it is a year), then the date after it, then the year or
/// the month/day part of that date.
pub fn auto_cite_spans(text: &str, this_year: u16) -> Vec<Range<usize>> {
    let Some(comma) = text.find(',') else {
        return vec![];
    };
    let head = text[..comma].trim_end();
    let word_start = head.len()
        - head
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or_default()
            .len();
    let word = &head[word_start..];
    if word.is_empty() {
        return vec![];
    }
    let mut start = word_start;
    if word.bytes().all(|b| b.is_ascii_digit()) {
        let before = head[..word_start].trim_end();
        start = before.len()
            - before
                .rsplit(char::is_whitespace)
                .next()
                .unwrap_or_default()
                .len();
    }
    let span1 = start..head.len();

    let from = span1.end;
    let Some(found) = text[from..].find(|c: char| c.is_ascii_digit()) else {
        return vec![span1];
    };
    let d = from + found;
    let e = d + text[d..]
        .find(|c: char| !"-/0123456789".contains(c))
        .unwrap_or(text.len() - d);
    let date = &text[d..e];

    let tail_len = date
        .bytes()
        .rev()
        .take_while(|b| b.is_ascii_digit())
        .count()
        .min(4);
    if !date.ends_with(&format!("{:02}", this_year % 100)) {
        return vec![span1, (d + date.len() - tail_len)..e];
    }
    let pre = &date[..date.len() - tail_len];
    let pre = pre
        .strip_suffix(|c: char| c == '-' || c == '/')
        .unwrap_or(pre);
    if pre.is_empty() {
        vec![span1]
    } else {
        vec![span1, d..d + pre.len()]
    }
}

pub fn style_cite_spans(p: &mut [Paragraph], para: usize, spans: &[Range<usize>], cite_size: u16) {
    let base = para_start(p, para);
    for r in spans {
        let (s, e) = (base + r.start, base + r.end);
        apply_formatting(p, s, e, FormatOp::Bold(true));
        apply_formatting(p, s, e, FormatOp::FontSize(cite_size));
        apply_formatting(p, s, e, FormatOp::Style(Some(CardStyle::Cite)));
    }
}

/// Re-derives the cite formatting of every paragraph with a Cite run. Only
/// paragraphs that classify as `Spans` are touched; URLs and non-cites keep
/// their formatting. Returns whether any paragraph was restyled.
pub fn reformat_cites(p: &mut [Paragraph], this_year: u16, cite_size: u16, normal: u16) -> bool {
    let mut changed = false;
    for i in 0..p.len() {
        if !p[i].runs.iter().any(|r| r.style == Some(CardStyle::Cite)) {
            continue;
        }
        let text = para_text(&p[i]);
        let CiteLine::Spans(spans) = classify_cite_line(&text, this_year) else {
            continue;
        };
        let s = para_start(p, i);
        let e = s + text.len();
        apply_formatting(p, s, e, FormatOp::Bold(false));
        apply_formatting(p, s, e, FormatOp::FontSize(normal));
        apply_formatting(p, s, e, FormatOp::Style(None));
        style_cite_spans(p, i, &spans, cite_size);
        changed = true;
    }
    changed
}

/// `(tag, section_end)` for each Tag section containing a paragraph whose cite
/// text equals `cite` (both trimmed). Empty `cite` matches nothing.
pub fn cards_with_cite(p: &[Paragraph], cite: &str) -> Vec<(usize, usize)> {
    let cite = cite.trim();
    if cite.is_empty() {
        return vec![];
    }
    (0..p.len())
        .filter(|&i| p[i].heading == 4)
        .map(|i| (i, section_end(p, i).unwrap_or(p.len())))
        .filter(|&(i, e)| (i..e).any(|j| cite_text(&p[j]).trim() == cite))
        .collect()
}

/// Byte offsets of the letters to mark. Words are maximal runs of alphanumeric
/// characters; a rule phrase picks its LETTERS from the words in order.
pub fn acronym_offsets(text: &str, rules: &[(String, String)]) -> Vec<usize> {
    let words: Vec<(usize, char)> = text
        .char_indices()
        .filter(|&(i, c)| {
            c.is_alphanumeric()
                && text[..i]
                    .chars()
                    .next_back()
                    .is_none_or(|prev| !prev.is_alphanumeric())
        })
        .collect();
    let t = text.trim();
    if let Some((_, letters)) = rules
        .iter()
        .find(|(phrase, _)| t.eq_ignore_ascii_case(phrase))
    {
        let mut next = 0;
        let mut out = Vec::new();
        for l in letters.chars() {
            if let Some(k) = (next..words.len()).find(|&k| words[k].1.eq_ignore_ascii_case(&l)) {
                out.push(words[k].0);
                next = k + 1;
            }
        }
        return out;
    }
    words.iter().map(|&(i, _)| i).collect()
}

/// Lines `phrase = LETTERS`. Malformed lines are ignored.
pub fn parse_acronym_rules(s: &str) -> Vec<(String, String)> {
    s.lines()
        .filter_map(|line| {
            let (phrase, letters) = line.split_once('=')?;
            let (phrase, letters) = (phrase.trim(), letters.trim());
            (!phrase.is_empty() && !letters.is_empty())
                .then(|| (phrase.to_string(), letters.to_string()))
        })
        .collect()
}

pub fn highlight_underlined(p: &mut [Paragraph], start: usize, end: usize, color: &str) -> bool {
    let mut hits = Vec::new();
    let mut base = 0;
    for para in p.iter() {
        for run in &para.runs {
            let (rs, re) = (base, base + run.text.len());
            base = re;
            if (run.underline || run.emphasis) && rs.max(start) < re.min(end) {
                hits.push(rs.max(start)..re.min(end));
            }
        }
        base += 1;
    }
    for r in &hits {
        apply_formatting(
            p,
            r.start,
            r.end,
            FormatOp::Highlight(Some(color.to_string())),
        );
    }
    !hits.is_empty()
}

pub const LOCK_COLOR: &str = "D9D9D9";

pub fn lock_highlighting(p: &mut [Paragraph], start: usize, end: usize) -> bool {
    let mut hits = Vec::new();
    let mut base = 0;
    for para in p.iter() {
        for run in &para.runs {
            let (rs, re) = (base, base + run.text.len());
            base = re;
            if run.highlight && run.highlight_color != LOCK_COLOR && rs.max(start) < re.min(end) {
                hits.push(rs.max(start)..re.min(end));
            }
        }
        base += 1;
    }
    for r in &hits {
        apply_formatting(
            p,
            r.start,
            r.end,
            FormatOp::Highlight(Some(LOCK_COLOR.to_string())),
        );
    }
    !hits.is_empty()
}

/// Heading `<<cite FOR REFERENCE>>`, then the card's body paragraphs with runs
/// shrunk by `body_shrink` (size 0 counts as `normal`) and highlights set to
/// `LOCK_COLOR`.
pub fn reference_copy(
    card: &[Paragraph],
    cite: &str,
    body_shrink: u16,
    normal: u16,
) -> Vec<Paragraph> {
    let heading = Paragraph {
        runs: vec![Run {
            text: format!("<<{cite} FOR REFERENCE>>"),
            bold: true,
            ..Default::default()
        }],
        heading: 4,
        ..Default::default()
    };
    let mut out = vec![heading];
    out.extend(card.iter().filter(|p| p.heading == 0).map(|p| {
        let mut q = p.clone();
        // Raw XML would ignore the shrink and highlight edits on save.
        q.unsupported_xml = None;
        for r in &mut q.runs {
            let base = if r.size == 0 { normal } else { r.size };
            r.size = base.saturating_sub(body_shrink);
            if r.highlight {
                r.highlight_color = LOCK_COLOR.to_string();
            }
        }
        q
    }));
    out
}

/// Paragraph indices overlapping the byte range `[start, end)`.
pub fn para_range(p: &[Paragraph], start: usize, end: usize) -> Range<usize> {
    let mut base = 0;
    let (mut lo, mut hi) = (p.len(), 0);
    for (i, para) in p.iter().enumerate() {
        let len: usize = para.runs.iter().map(|r| r.text.len()).sum();
        if base + len >= start && (base < end || base <= start) {
            lo = lo.min(i);
            hi = i + 1;
        }
        base += len + 1;
    }
    lo.min(hi)..hi
}

/// Smart Shrink (D5): a body paragraph with no underline or emphasis drops to
/// 5pt; otherwise only its plain (not underlined, not emphasized) runs drop to
/// `small`.
pub fn smart_shrink(body: &mut [Paragraph], small: u16) -> bool {
    let mut changed = false;
    for p in body
        .iter_mut()
        .filter(|p| p.heading == 0 && !p.runs.iter().any(|r| r.style.is_some()))
    {
        let marked = p
            .runs
            .iter()
            .any(|r| !r.text.is_empty() && (r.underline || r.emphasis));
        let mut touched = false;
        for r in &mut p.runs {
            let plain = !(r.underline || r.emphasis);
            let target = if !marked {
                10
            } else if plain {
                small
            } else {
                continue;
            };
            if r.size != target {
                r.size = target;
                touched = true;
            }
        }
        if touched {
            p.unsupported_xml = None;
            changed = true;
        }
    }
    changed
}

/// Regrow (D5): plain body runs (not underlined, not emphasized) go back to
/// `normal`.
pub fn regrow(body: &mut [Paragraph], normal: u16) -> bool {
    let mut changed = false;
    for p in body
        .iter_mut()
        .filter(|p| p.heading == 0 && !p.runs.iter().any(|r| r.style.is_some()))
    {
        let mut touched = false;
        for r in p.runs.iter_mut().filter(|r| !(r.underline || r.emphasis)) {
            if r.size != normal {
                r.size = normal;
                touched = true;
            }
        }
        if touched {
            p.unsupported_xml = None;
            changed = true;
        }
    }
    changed
}

/// Shrink All (D4): every card's unmarked (not underlined or emphasized) body text drops to `small`.
pub fn shrink_all(p: &mut [Paragraph], small: u16) -> bool {
    let q: &[Paragraph] = &*p;
    let sections: Vec<(usize, usize)> = (0..q.len())
        .filter(|&i| q[i].heading == 4)
        .map(|i| (i, section_end(q, i).unwrap_or(q.len())))
        .collect();
    let mut changed = false;
    for (h, e) in sections {
        for para in p[h + 1..e]
            .iter_mut()
            .filter(|q| q.heading == 0 && !q.runs.iter().any(|r| r.style.is_some()))
        {
            let mut touched = false;
            for r in para
                .runs
                .iter_mut()
                .filter(|r| !r.text.is_empty() && !(r.underline || r.emphasis))
            {
                if r.size != small {
                    r.size = small;
                    touched = true;
                }
            }
            if touched {
                para.unsupported_xml = None;
                changed = true;
            }
        }
    }
    changed
}

/// Unshrink All (D4): body runs that are neither underlined nor emphasized, and sized
/// below `normal`, go back to `normal`.
pub fn unshrink_all(p: &mut [Paragraph], normal: u16) -> bool {
    let mut changed = false;
    for para in p
        .iter_mut()
        .filter(|q| q.heading == 0 && !q.runs.iter().any(|r| r.style.is_some()))
    {
        let mut touched = false;
        for r in para
            .runs
            .iter_mut()
            .filter(|r| !(r.underline || r.emphasis))
        {
            if r.size > 0 && r.size < normal {
                r.size = normal;
                touched = true;
            }
        }
        if touched {
            para.unsupported_xml = None;
            changed = true;
        }
    }
    changed
}

/// Shrink Pilcrows (D6): every `¶` in `[start, end)` becomes 6pt, not
/// underlined, not bold.
pub fn shrink_pilcrows(p: &mut [Paragraph], start: usize, end: usize) -> bool {
    let mut hits = Vec::new();
    let mut base = 0;
    for para in p.iter() {
        for r in &para.runs {
            hits.extend(r.text.match_indices('¶').map(|(i, _)| base + i));
            base += r.text.len();
        }
        base += 1;
    }
    hits.retain(|h| (start..end).contains(h));
    for &h in &hits {
        let e = h + '¶'.len_utf8();
        apply_formatting(p, h, e, FormatOp::Underline(false));
        apply_formatting(p, h, e, FormatOp::Bold(false));
        apply_formatting(p, h, e, FormatOp::FontSize(12));
    }
    !hits.is_empty()
}

/// Byte offsets of the paragraph-separating `\n` inside `[start, end)` that sit
/// next to a structural paragraph (heading or all-Analytic) on either side.
pub fn heading_newlines(p: &[Paragraph], start: usize, end: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut base = 0;
    for (i, para) in p.iter().enumerate() {
        let nl = base + para.runs.iter().map(|r| r.text.len()).sum::<usize>();
        base = nl + 1;
        if (start..end).contains(&nl)
            && (is_structural(para) || p.get(i + 1).is_some_and(is_structural))
        {
            out.push(nl);
        }
    }
    out
}

/// `[start, end)` cut into sub-ranges that exclude each byte in `skip` (sorted).
/// Empty sub-ranges are dropped.
pub fn split_around(start: usize, end: usize, skip: &[usize]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut s = start;
    for &k in skip {
        if k < s || k >= end {
            continue;
        }
        if k > s {
            out.push((s, k));
        }
        s = k + 1;
    }
    if end > s {
        out.push((s, end));
    }
    out
}

/// Fix Formatting Gaps (F1): for each `[0-9A-Za-z][.,;:?()\-! ]+[0-9A-Za-z]`
/// match in `[start, end)`, format the gap from its two end characters. Both
/// emphasized: emphasize the gap. Otherwise both underlined or emphasized: underline it. Both
/// highlighted: highlight it with the left end's color. Matches stay inside one
/// paragraph.
pub fn fix_formatting_gaps(p: &mut [Paragraph], start: usize, end: usize) -> bool {
    let re = regex::Regex::new(r"[0-9A-Za-z][.,;:?()\-! ]+[0-9A-Za-z]").unwrap();
    let mut ops: Vec<(usize, usize, FormatOp)> = Vec::new();
    let mut base = 0;
    for para in p.iter() {
        let text = para_text(para);
        let pb = base;
        base += text.len() + 1;
        // Byte offset within this paragraph -> the run holding it.
        let run_at = |off: usize| {
            let mut acc = 0;
            para.runs.iter().find(|r| {
                acc += r.text.len();
                off < acc
            })
        };
        for m in re.find_iter(&text) {
            let (s, e) = (pb + m.start(), pb + m.end());
            if s < start || e > end {
                continue;
            }
            let (gap_s, gap_e) = (s + 1, e - 1);
            let (Some(l), Some(r)) = (run_at(m.start()), run_at(m.end() - 1)) else {
                continue;
            };
            if l.emphasis && r.emphasis {
                ops.push((gap_s, gap_e, FormatOp::Emphasis(true)));
            } else if (l.underline || l.emphasis) && (r.underline || r.emphasis) {
                ops.push((gap_s, gap_e, FormatOp::Underline(true)));
            }
            if l.highlight && r.highlight {
                ops.push((
                    gap_s,
                    gap_e,
                    FormatOp::Highlight(Some(l.highlight_color.clone())),
                ));
            }
        }
    }
    let changed = !ops.is_empty();
    for (s, e, op) in ops {
        apply_formatting(p, s, e, op);
    }
    changed
}

/// Fix Fake Tags (F2): a body paragraph whose non-empty runs are all bold and
/// larger than `normal` becomes a Tag of size `tag_size`. Returns the count.
pub fn fix_fake_tags(p: &mut [Paragraph], normal: u16, tag_size: u16) -> usize {
    let mut count = 0;
    for para in p.iter_mut() {
        let fake = para.heading == 0
            && para.runs.iter().any(|r| !r.text.is_empty())
            && para
                .runs
                .iter()
                .filter(|r| !r.text.is_empty())
                .all(|r| r.bold && r.size > normal);
        if !fake {
            continue;
        }
        count += 1;
        para.heading = 4;
        para.list = None;
        para.unsupported_xml = None;
        for r in &mut para.runs {
            r.bold = true;
            r.size = tag_size;
            r.style = Some(CardStyle::Tag);
            r.underline = false;
            r.double_underline = false;
            r.box_format = false;
        }
    }
    count
}

/// Swaps curly single and double quotes in `[start, end)`, in place. All four
/// are 3 bytes, so offsets stay valid.
pub fn flip_quotes_in_range(p: &mut [Paragraph], start: usize, end: usize) -> bool {
    fn flip(c: char) -> char {
        match c {
            '‘' => '’',
            '’' => '‘',
            '“' => '”',
            '”' => '“',
            c => c,
        }
    }
    let mut changed = false;
    let mut base = 0;
    for para in p.iter_mut() {
        let mut touched = false;
        for run in &mut para.runs {
            let rb = base;
            base += run.text.len();
            if rb >= end || base <= start {
                continue;
            }
            let new: String = run
                .text
                .char_indices()
                .map(|(i, c)| {
                    if (start..end).contains(&(rb + i)) {
                        flip(c)
                    } else {
                        c
                    }
                })
                .collect();
            if new != run.text {
                run.text = new;
                touched = true;
            }
        }
        base += 1;
        if touched {
            para.unsupported_xml = None;
            changed = true;
        }
    }
    changed
}

/// Unique phrase match (D7): `Ok(offset)` when `phrase` occurs exactly once in
/// `body_text`, ASCII case-insensitively. `Err(count)` otherwise.
pub fn unique_match(body_text: &str, phrase: &str) -> Result<usize, usize> {
    if phrase.is_empty() {
        return Err(0);
    }
    let hay = body_text.to_ascii_lowercase();
    let needle = phrase.to_ascii_lowercase();
    let found: Vec<usize> = hay
        .as_bytes()
        .windows(needle.len())
        .enumerate()
        .filter(|(_, w)| *w == needle.as_bytes())
        .map(|(i, _)| i)
        .collect();
    match found.as_slice() {
        [one] => Ok(*one),
        _ => Err(found.len()),
    }
}

/// Splits paragraph `para` at byte `offset` into two paragraphs with the same
/// heading, alignment and run formatting. Only the first keeps `list`. `false`
/// when `offset` is 0 or at the end.
pub fn split_paragraph_at_offset(p: &mut Vec<Paragraph>, para: usize, offset: usize) -> bool {
    let len: usize = p[para].runs.iter().map(|r| r.text.len()).sum();
    if offset == 0 || offset >= len {
        return false;
    }
    let (heading, alignment) = (p[para].heading, p[para].alignment);
    let runs = std::mem::take(&mut p[para].runs);
    let (mut first, mut second) = (Vec::new(), Vec::new());
    let mut acc = 0;
    for mut r in runs {
        let end = acc + r.text.len();
        if end <= offset {
            first.push(r);
        } else if acc >= offset {
            second.push(r);
        } else {
            let tail = r.text.split_off(offset - acc);
            second.push(Run {
                text: tail,
                ..r.clone()
            });
            first.push(r);
        }
        acc = end;
    }
    p[para].runs = first;
    p[para].unsupported_xml = None;
    p.insert(
        para + 1,
        Paragraph {
            runs: second,
            heading,
            alignment,
            ..Default::default()
        },
    );
    true
}

/// The body of card `card` (its non-heading paragraphs up to the section end)
/// joined by `\n`, with each paragraph's `(index, start in the joined text,
/// start in the document)`.
pub fn card_body(p: &[Paragraph], card: usize) -> (String, Vec<(usize, usize, usize)>) {
    let (mut text, mut parts) = (String::new(), Vec::new());
    let Some(end) = section_end(p, card) else {
        return (text, parts);
    };
    let mut doc = para_start(p, card);
    for (i, q) in p.iter().enumerate().take(end).skip(card) {
        let t = para_text(q);
        if i > card && q.heading == 0 {
            if !parts.is_empty() {
                text.push('\n');
            }
            parts.push((i, text.len(), doc));
            text.push_str(&t);
        }
        doc += t.len() + 1;
    }
    (text, parts)
}

/// Extract Card: the new card's paragraphs (a copy of the tag, the card's cite
/// if any, then the selected body) and the index to insert them at.
pub fn extract_card(
    p: &[Paragraph],
    card: usize,
    sel: (usize, usize),
) -> Result<(usize, Vec<Paragraph>), String> {
    if p.get(card).map(|t| t.heading) != Some(4) {
        return Err("Extract Card needs the cursor in a card".into());
    }
    let end = section_end(p, card).ok_or("Extract Card needs the cursor in a card")?;
    let first = resolve_position(p, sel.0).0;
    let last = resolve_position(p, sel.1.saturating_sub(1)).0;
    if !(card < first && first <= last && last < end)
        || p[first..=last].iter().any(|x| x.heading != 0)
    {
        return Err("Select body text inside one card".into());
    }
    let mut new_card = vec![p[card].clone()];
    if let Some(cite) =
        (card + 1..end).find(|&i| p[i].runs.iter().any(|r| r.style == Some(CardStyle::Cite)))
    {
        new_card.push(p[cite].clone());
    }
    new_card.extend(paragraphs_in_range(p, sel.0, sel.1));
    Ok((end, new_card))
}

/// Extract Undertag: the insert index (after the tag and its existing
/// undertags) and the new undertag paragraph.
pub fn extract_undertag(
    p: &[Paragraph],
    card: usize,
    mut runs: Vec<Run>,
    quotes: bool,
) -> (usize, Paragraph) {
    let mut at = card + 1;
    while at < p.len() && is_undertag(&p[at]) {
        at += 1;
    }
    for r in &mut runs {
        r.style = Some(CardStyle::Undertag);
        r.italic = true;
        r.color = Some("385623".into());
        r.size = 24;
        r.font = Some("Times New Roman".into());
        r.underline = false;
        r.double_underline = false;
        r.highlight = false;
    }
    if quotes {
        if let Some(r) = runs.first_mut() {
            r.text.insert(0, '\u{201C}');
        }
        if let Some(r) = runs.last_mut() {
            r.text.push('\u{201D}');
        }
    }
    (
        at,
        Paragraph {
            runs,
            ..Default::default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn para(text: &str) -> Paragraph {
        Paragraph {
            runs: vec![Run {
                text: text.into(),
                ..Run::default()
            }],
            ..Paragraph::default()
        }
    }

    fn hp(text: &str, heading: u8) -> Paragraph {
        Paragraph {
            heading,
            ..para(text)
        }
    }

    #[test]
    fn unique_match_reports_the_offset_or_the_count() {
        assert_eq!(unique_match("a b. A c", "a "), Err(2));
        assert_eq!(unique_match("a b. A c", "A c"), Ok(5));
        assert_eq!(unique_match("abc", "zzz"), Err(0));
        assert_eq!(unique_match("abc", ""), Err(0));
    }

    #[test]
    fn split_paragraph_keeps_formatting_on_both_halves() {
        let mut b = para("");
        b.runs = vec![Run {
            text: "one two".into(),
            bold: true,
            ..Run::default()
        }];
        let mut p = vec![b];
        assert!(split_paragraph_at_offset(&mut p, 0, 4));
        assert_eq!(p.len(), 2);
        assert_eq!(
            (p[0].runs[0].text.as_str(), p[1].runs[0].text.as_str()),
            ("one ", "two")
        );
        assert!(p[0].runs[0].bold && p[1].runs[0].bold);
        assert!(!split_paragraph_at_offset(&mut p, 0, 0));
    }

    #[test]
    fn card_byte_range_covers_the_heading_through_its_section() {
        let p = vec![hp("T1", 4), para("b1"), hp("T2", 4), para("b2")];
        assert_eq!(card_byte_range(&p, 4), Some((0, 5))); // "T1\nb1"
        assert_eq!(card_byte_range(&p, 8), Some((6, 11))); // last card runs to the end
        assert_eq!(card_byte_range(&[para("intro"), hp("T", 4)], 1), None);
    }

    fn spans(t: &str, year: u16) -> Vec<&str> {
        auto_cite_spans(t, year)
            .iter()
            .map(|r| &t[r.clone()])
            .collect()
    }

    #[test]
    fn auto_cite_styles_name_and_old_year() {
        assert_eq!(
            spans("Smith, professor at MIT, 3-14-2019, \"Title\"", 2026),
            ["Smith", "2019"]
        );
    }

    #[test]
    fn auto_cite_styles_month_day_for_this_year() {
        assert_eq!(
            spans("Smith, professor, 3-14-2026, \"Title\"", 2026),
            ["Smith", "3-14"]
        );
    }

    #[test]
    fn auto_cite_takes_two_words_when_the_comma_follows_a_year() {
        assert_eq!(spans("Smith 19, professor", 2026)[0], "Smith 19");
    }

    #[test]
    fn auto_cite_without_comma_or_digits() {
        assert!(spans("no comma here", 2026).is_empty());
        assert_eq!(spans("Smith, professor", 2026), ["Smith"]); // name only, no date
    }

    #[test]
    fn cite_flow_picks_the_case() {
        let t = "Smith 24 [John Smith, Professor, 3-1-2024, Title, Pub, https://x.y]";
        match classify_cite_line(t, 2026) {
            CiteLine::Spans(s) => assert_eq!(&t[s[0].clone()], "Smith 24"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            classify_cite_line("  https://example.com/a  ", 2026),
            CiteLine::Url("https://example.com/a".into())
        );
        assert_eq!(classify_cite_line("just words", 2026), CiteLine::NotACite);
        assert!(matches!(
            classify_cite_line("Smith, prof, 2019", 2026),
            CiteLine::Spans(_)
        ));
        assert_eq!(
            classify_cite_line("[no name] here", 2026),
            CiteLine::NotACite
        );
    }

    #[test]
    fn previous_cite_and_cite_text_use_the_cite_style() {
        let mut cite = para("Smith 19 more");
        cite.runs = vec![
            Run {
                text: "Smith 19".into(),
                style: Some(CardStyle::Cite),
                ..Run::default()
            },
            Run {
                text: " more".into(),
                ..Run::default()
            },
        ];
        let p = vec![hp("T", 4), cite.clone(), para("body"), para("body2")];
        assert_eq!(previous_cite(&p, 3), Some(1));
        assert_eq!(previous_cite(&p, 1), None);
        assert_eq!(cite_text(&cite), "Smith 19");
    }

    #[test]
    fn style_cite_spans_makes_only_the_span_bold_cite() {
        let mut p = vec![para("Smith, prof")];
        #[allow(clippy::single_range_in_vec_init)]
        style_cite_spans(&mut p, 0, &[0..5], 26);
        let r: Vec<_> = p[0]
            .runs
            .iter()
            .map(|r| (r.text.as_str(), r.bold, r.size, r.style))
            .collect();
        assert_eq!(
            r,
            [
                ("Smith", true, 26, Some(CardStyle::Cite)),
                (", prof", false, 0, None)
            ]
        );
    }

    #[test]
    fn reformat_cites_restyles_cites_and_never_touches_url_lines() {
        let cite_run = |t: &str| Run {
            text: t.into(),
            bold: true,
            size: 26,
            style: Some(CardStyle::Cite),
            ..Run::default()
        };
        let mut wrong = para("");
        wrong.runs = vec![cite_run("Smith, prof, 2019")]; // whole line wrongly styled
        let mut url = para("");
        url.runs = vec![cite_run("https://example.com/a")];
        let mut p = vec![wrong, url.clone()];
        assert!(reformat_cites(&mut p, 2026, 26, 22));
        assert_eq!(p[0].runs[0].text, "Smith");
        assert!(p[0].runs[0].bold);
        // the old year "2019" is cite-styled too (B2), so only the gap is plain
        assert!(p[0].runs[1..2].iter().all(|r| !r.bold && r.style.is_none()));
        assert_eq!(p[1], url);
    }

    #[test]
    fn cards_with_cite_finds_every_card_sharing_it() {
        let cite = |t: &str| {
            let mut c = para("");
            c.runs = vec![Run {
                text: t.into(),
                style: Some(CardStyle::Cite),
                ..Run::default()
            }];
            c
        };
        let p = vec![
            hp("T1", 4),
            cite("Smith 19"),
            hp("T2", 4),
            cite("Jones 20"),
            hp("T3", 4),
            cite("Smith 19"),
        ];
        assert_eq!(cards_with_cite(&p, "Smith 19"), [(0, 2), (4, 6)]);
    }

    #[test]
    fn acronym_offsets_default_to_each_word_start() {
        assert_eq!(acronym_offsets("United States", &[]), [0, 7]);
    }

    #[test]
    fn acronym_rule_picks_letters_in_order_and_skips_other_words() {
        let rules = parse_acronym_rules("weapons of mass destruction = WMD\nbad line");
        assert_eq!(rules.len(), 1);
        assert_eq!(
            acronym_offsets("weapons of mass destruction", &rules),
            [0, 11, 16]
        );
    }

    fn underlined(t: &str) -> Run {
        Run {
            text: t.into(),
            underline: true,
            ..Run::default()
        }
    }

    #[test]
    fn highlight_underlined_marks_only_underlined_text() {
        let mut p = vec![para("")];
        p[0].runs = vec![
            underlined("ab"),
            Run {
                text: "cd".into(),
                ..Run::default()
            },
        ];
        assert!(highlight_underlined(&mut p, 0, 4, "yellow"));
        assert!(p[0].runs[0].highlight && !p[0].runs[1].highlight);
        let mut none = vec![para("plain")];
        assert!(!highlight_underlined(&mut none, 0, 5, "yellow"));
    }

    #[test]
    fn lock_highlighting_grays_highlights_only() {
        let mut p = vec![para("")];
        p[0].runs = vec![
            Run {
                text: "hl".into(),
                highlight: true,
                highlight_color: "yellow".into(),
                ..Run::default()
            },
            Run {
                text: "plain".into(),
                ..Run::default()
            },
        ];
        assert!(lock_highlighting(&mut p, 0, 7));
        assert_eq!(p[0].runs[0].highlight_color, "D9D9D9");
        assert!(!p[0].runs[1].highlight);
        assert!(!lock_highlighting(&mut p[1..], 0, 0));
    }

    #[test]
    fn reference_copy_has_a_heading_smaller_body_and_gray_highlights() {
        let mut body = para("");
        body.runs = vec![Run {
            text: "x".into(),
            size: 22,
            highlight: true,
            highlight_color: "yellow".into(),
            ..Run::default()
        }];
        let out = reference_copy(&[hp("Tag", 4), body], "Smith 19", 6, 22);
        assert_eq!(out[0].runs[0].text, "<<Smith 19 FOR REFERENCE>>");
        assert_eq!(out[0].heading, 4);
        assert_eq!(out.len(), 2); // the original tag is dropped
        assert_eq!(
            (out[1].runs[0].size, out[1].runs[0].highlight_color.as_str()),
            (16, "D9D9D9")
        );
    }

    fn sized(text: &str, size: u16, underline: bool) -> Run {
        Run {
            text: text.into(),
            size,
            underline,
            ..Run::default()
        }
    }

    #[test]
    fn smart_shrink_drops_unmarked_paragraphs_to_5pt_and_shrinks_connective_text() {
        let mut a = para("");
        a.runs = vec![sized("plain only", 22, false)];
        let mut b = para("");
        b.runs = vec![sized("keep", 22, true), sized(" filler", 22, false)];
        let mut body = vec![a, b];
        assert!(smart_shrink(&mut body, 12));
        assert_eq!(body[0].runs[0].size, 10);
        assert_eq!((body[1].runs[0].size, body[1].runs[1].size), (22, 12));
        assert!(!smart_shrink(&mut body, 12)); // second run changes nothing
    }

    #[test]
    fn regrow_restores_only_non_underlined_text() {
        let mut a = para("");
        a.runs = vec![sized("keep", 22, true), sized(" filler", 12, false)];
        let mut body = vec![a];
        assert!(regrow(&mut body, 22));
        assert_eq!((body[0].runs[0].size, body[0].runs[1].size), (22, 22));
    }

    #[test]
    fn shrink_and_unshrink_all_cover_every_card_and_skip_headings() {
        let mut b1 = para("");
        b1.runs = vec![sized("x", 22, false)];
        let mut p = vec![hp("T1", 4), b1.clone(), hp("T2", 4), b1];
        assert!(shrink_all(&mut p, 12));
        assert_eq!((p[1].runs[0].size, p[3].runs[0].size), (12, 12));
        assert_eq!(p[0].runs[0].size, 0); // headings untouched
        assert!(unshrink_all(&mut p, 22));
        assert_eq!((p[1].runs[0].size, p[3].runs[0].size), (22, 22));
    }

    #[test]
    fn shrink_all_keeps_emphasis_and_unshrink_all_restores_bold() {
        let emph = Run {
            emphasis: true,
            bold: true,
            ..sized("e", 22, false)
        };
        let bold = Run {
            bold: true,
            ..sized("b", 12, false)
        };
        let mut b = para("");
        b.runs = vec![emph, bold];
        let mut p = vec![hp("T", 4), b];
        shrink_all(&mut p, 12);
        assert_eq!(p[1].runs[0].size, 22);
        assert!(unshrink_all(&mut p, 22));
        assert_eq!(p[1].runs[1].size, 22);
    }

    #[test]
    fn shrink_pilcrows_targets_only_pilcrow_characters() {
        let mut b = para("");
        b.runs = vec![Run {
            text: "a¶b".into(),
            bold: true,
            underline: true,
            size: 22,
            ..Run::default()
        }];
        let mut p = vec![b];
        assert!(shrink_pilcrows(&mut p, 0, 4));
        let r: Vec<_> = p[0]
            .runs
            .iter()
            .map(|r| (r.text.as_str(), r.size, r.bold, r.underline))
            .collect();
        assert_eq!(
            r,
            [
                ("a", 22, true, true),
                ("¶", 12, false, false),
                ("b", 22, true, true)
            ]
        );
        let mut none = vec![para("abc")];
        assert!(!shrink_pilcrows(&mut none, 0, 3));
    }

    #[test]
    fn heading_newlines_and_split_around() {
        let p = vec![para("a"), hp("T", 4), para("b"), para("c")];
        // text: "a\nT\nb\nc" -> newlines at 1, 3, 5
        assert_eq!(heading_newlines(&p, 0, 7), [1, 3]);
        assert_eq!(split_around(0, 7, &[1, 3]), [(0, 1), (2, 3), (4, 7)]);
        assert_eq!(split_around(0, 3, &[]), [(0, 3)]);
    }

    fn marked(text: &str, underline: bool, emphasis: bool) -> Run {
        Run {
            text: text.into(),
            underline,
            emphasis,
            ..Run::default()
        }
    }

    #[test]
    fn fix_gaps_underlines_punctuation_between_underlined_words() {
        let mut p = vec![para("")];
        p[0].runs = vec![
            marked("warming", true, false),
            marked(", ", false, false),
            marked("which", true, false),
        ];
        assert!(fix_formatting_gaps(&mut p, 0, 14));
        assert!(p[0].runs.iter().all(|r| r.underline));
    }

    #[test]
    fn fix_gaps_bridges_underline_and_emphasis() {
        let mut p = vec![para("")];
        p[0].runs = vec![
            marked("warming", true, false),
            marked(", ", false, false),
            marked("which", false, true),
        ];
        assert!(fix_formatting_gaps(&mut p, 0, 14));
        assert!(
            p[0].runs
                .iter()
                .find(|r| r.text.contains(','))
                .unwrap()
                .underline
        );
    }

    #[test]
    fn fix_gaps_emphasis_and_one_sided_cases() {
        let mut e = vec![para("")];
        e[0].runs = vec![
            marked("a", true, true),
            marked(" ", false, false),
            marked("b", true, true),
        ];
        assert!(fix_formatting_gaps(&mut e, 0, 3));
        assert!(e[0].runs.iter().all(|r| r.emphasis));
        let mut one = vec![para("")];
        one[0].runs = vec![
            marked("a", true, false),
            marked(", ", false, false),
            marked("b", false, false),
        ];
        assert!(!fix_formatting_gaps(&mut one, 0, 4));
    }

    #[test]
    fn fix_gaps_spreads_the_left_highlight_color() {
        let hl = |t: &str, c: &str| Run {
            text: t.into(),
            highlight: !c.is_empty(),
            highlight_color: c.into(),
            ..Run::default()
        };
        let mut p = vec![para("")];
        p[0].runs = vec![hl("a", "cyan"), hl(", ", ""), hl("b", "yellow")];
        assert!(fix_formatting_gaps(&mut p, 0, 4));
        assert!(p[0].runs.iter().all(|r| r.highlight));
        assert_eq!(
            p[0].runs
                .iter()
                .find(|r| r.text.contains(','))
                .unwrap()
                .highlight_color,
            "cyan"
        );
    }

    #[test]
    fn fix_fake_tags_converts_bold_oversized_body_lines_only() {
        let bold = |t: &str, size: u16| {
            let mut p = para("");
            p.runs = vec![Run {
                text: t.into(),
                bold: true,
                size,
                ..Run::default()
            }];
            p
        };
        let mut p = vec![bold("Fake tag", 26), bold("bold body", 22), para("plain")];
        assert_eq!(fix_fake_tags(&mut p, 22, 26), 1);
        assert_eq!(
            (p[0].heading, p[0].runs[0].style),
            (4, Some(CardStyle::Tag))
        );
        assert_eq!(p[1].heading, 0);
    }

    #[test]
    fn flip_quotes_swaps_direction_in_place() {
        let mut p = vec![para("‘a’ “b”")];
        let len = p[0].runs[0].text.len();
        assert!(flip_quotes_in_range(&mut p, 0, len));
        assert_eq!(p[0].runs[0].text, "’a‘ ”b“");
        let mut none = vec![para("plain")];
        assert!(!flip_quotes_in_range(&mut none, 0, 5));
    }

    fn card() -> Vec<Paragraph> {
        let mut cite = para("Smith 19");
        cite.runs[0].style = Some(CardStyle::Cite);
        vec![
            hp("T1", 4),
            cite,
            para("body-a"),
            para("body-b"),
            hp("T2", 4),
        ]
    }

    #[test]
    fn extract_card_copies_tag_cite_and_selected_text_below_the_card() {
        let p = card();
        let start = "T1\nSmith 19\nbo".len();
        let (at, new) = extract_card(&p, 0, (start, start + 3)).unwrap(); // "dy-"
        assert_eq!(at, 4); // directly below the card, before T2
        assert_eq!(new[0].runs[0].text, "T1");
        assert_eq!(new[0].heading, 4);
        assert_eq!(new[1].runs[0].text, "Smith 19");
        assert_eq!(new[2].runs[0].text, "dy-");
    }

    #[test]
    fn extract_card_refuses_a_selection_across_cards_or_in_the_tag() {
        let p = card();
        let into_next = "T1\nSmith 19\nbody-a\nbo".len();
        assert!(extract_card(&p, 0, (into_next - 2, into_next + 12)).is_err());
        assert!(extract_card(&p, 0, (0, 2)).is_err()); // inside the tag
        assert!(extract_card(&p, 1, (4, 6)).is_err()); // not a tag index
    }

    #[test]
    fn extract_undertag_goes_below_existing_undertags_and_can_quote() {
        let mut u = para("first note");
        u.runs[0].style = Some(CardStyle::Undertag);
        let p = vec![hp("T1", 4), u, para("body")];
        let (at, para_) = extract_undertag(
            &p,
            0,
            vec![Run {
                text: "quote me".into(),
                underline: true,
                ..Run::default()
            }],
            true,
        );
        assert_eq!(at, 2);
        assert_eq!(para_.runs[0].text, "“quote me”");
        assert_eq!(para_.runs[0].style, Some(CardStyle::Undertag));
        assert!(para_.runs[0].italic && !para_.runs[0].underline);
        let (at, _) = extract_undertag(&[hp("T", 4), para("b")], 0, vec![Run::default()], false);
        assert_eq!(at, 1);
    }
}
