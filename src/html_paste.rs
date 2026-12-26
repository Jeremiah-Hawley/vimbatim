use crate::document::{normalize::merge_adjacent_same_format_runs, CardStyle, Paragraph, Run};

use crate::rich_clipboard::ParagraphAttrs;

/// Block tags that end the current paragraph.
const BLOCKS: [&str; 8] = ["p", "div", "li", "h1", "h2", "h3", "h4", "tr"];

/// Word's own highlight names and RGB values (not the on-screen palette).
const HIGHLIGHTS: [(&str, &str); 16] = [
    ("yellow", "FFFF00"),
    ("green", "00FF00"),
    ("cyan", "00FFFF"),
    ("magenta", "FF00FF"),
    ("blue", "0000FF"),
    ("red", "FF0000"),
    ("darkBlue", "000080"),
    ("darkCyan", "008080"),
    ("darkGreen", "008000"),
    ("darkMagenta", "800080"),
    ("darkRed", "800000"),
    ("darkYellow", "808000"),
    ("darkGray", "808080"),
    ("lightGray", "C0C0C0"),
    ("black", "000000"),
    ("white", "FFFFFF"),
];

pub fn hex_for_highlight_name(name: &str) -> Option<&'static str> {
    HIGHLIGHTS.iter().find(|(n, _)| *n == name).map(|(_, h)| *h)
}

/// Unknown hex is kept (lowercase, no `#`) and saved as shading.
pub fn highlight_name_for_hex(hex: &str) -> String {
    let h = hex.trim_start_matches('#');
    HIGHLIGHTS
        .iter()
        .find(|(_, x)| x.eq_ignore_ascii_case(h))
        .map_or_else(|| h.to_ascii_lowercase(), |(n, _)| n.to_string())
}

/// CSS color to 6-digit hex; `None` for names and fully transparent `rgba`.
fn css_hex(v: &str) -> Option<String> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(h) = v.strip_prefix('#') {
        let h: String = match h.len() {
            3 => h.chars().flat_map(|c| [c, c]).collect(),
            6 => h.into(),
            _ => return None,
        };
        return h.chars().all(|c| c.is_ascii_hexdigit()).then_some(h);
    }
    let inner = v
        .strip_prefix("rgba(")
        .or_else(|| v.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if !(3..=4).contains(&parts.len()) || parts.get(3).is_some_and(|a| a.parse() == Ok(0.0)) {
        return None;
    }
    // ponytail: comma syntax with 0-255 integers only; percentages and `rgb(r g b)` drop.
    let c: Vec<u8> = parts[..3]
        .iter()
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    Some(format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2]))
}

enum Tok {
    Open(String, String), // lowercased tag name, raw attribute text
    Close(String),
    Text(String),
}

fn tokens(html: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after.find("-->").map_or("", |i| &after[i + 3..]);
        } else if let Some(tag) = rest.strip_prefix('<') {
            let Some(end) = tag.find('>') else { break };
            rest = &tag[end + 1..];
            let inner = tag[..end].replace(['\n', '\r', '\t'], " ");
            if inner.starts_with(['!', '?']) {
                continue;
            }
            let closing = inner.starts_with('/');
            let body = inner.trim_start_matches('/');
            let name_len = body.find([' ', '/']).unwrap_or(body.len());
            let name = body[..name_len].to_ascii_lowercase();
            if closing {
                out.push(Tok::Close(name));
            } else if matches!(name.as_str(), "head" | "style" | "script" | "title") {
                // ponytail: skips to the first closing tag of the same name, no nesting
                rest = rest
                    .to_ascii_lowercase()
                    .find(&format!("</{name}"))
                    .and_then(|i| rest[i..].find('>').map(|j| &rest[i + j + 1..]))
                    .unwrap_or("");
            } else if name != "o:p" {
                out.push(Tok::Open(name, body[name_len..].to_string()));
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            out.push(Tok::Text(rest[..end].to_string()));
            rest = &rest[end..];
        }
    }
    out
}

/// Value of `name="..."` or `name='...'` in a raw attribute string, or "".
fn attr(attrs: &str, name: &str) -> String {
    // ponytail: substring match, so `style=` could also hit `xstyle=`; Word never writes that
    let lower = attrs.to_ascii_lowercase();
    let Some(i) = lower.find(&format!("{name}=")) else {
        return String::new();
    };
    let rest = &attrs[i + name.len() + 1..];
    match rest.chars().next() {
        Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or("").to_string(),
        _ => String::new(),
    }
}

fn style_val(style: &str, key: &str) -> Option<String> {
    style.split(';').find_map(|d| {
        let (k, v) = d.split_once(':')?;
        (k.trim() == key).then(|| v.trim().to_string())
    })
}

fn heading_level(name: &str) -> u8 {
    name.strip_prefix('h')
        .and_then(|n| n.parse::<u8>().ok())
        .filter(|l| (1..=4).contains(l))
        .unwrap_or(0)
}

fn entity(e: &str) -> Option<char> {
    match e {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let n = match e.strip_prefix("#x").or(e.strip_prefix("#X")) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => e.strip_prefix('#')?.parse().ok()?,
            };
            char::from_u32(n)
        }
    }
}

fn decode(s: &str) -> String {
    let mut out = String::new();
    for (i, part) in s.split('&').enumerate() {
        if i == 0 {
            out.push_str(part);
            continue;
        }
        match part
            .split_once(';')
            .and_then(|(e, rest)| Some((entity(e)?, rest)))
        {
            Some((c, rest)) => {
                out.push(c);
                out.push_str(rest);
            }
            None => {
                out.push('&');
                out.push_str(part);
            }
        }
    }
    out
}

/// Collapses each whitespace run to one space. `after_space` drops leading
/// whitespace when the text before it already ends in a space (or is empty).
fn collapse(s: &str, after_space: bool) -> String {
    let mut out = String::new();
    let mut space = after_space;
    for c in s.chars() {
        if c.is_whitespace() {
            if !space {
                out.push(' ');
                space = true;
            }
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

fn apply_format(mut f: Run, name: &str, style: &str, normal_size: u16) -> Run {
    let css = |k: &str| style_val(style, k);
    if let Some(s) = CardStyle::from_heading(heading_level(name)) {
        f.style = Some(s);
    }
    // An explicit CSS value decides, even inside `<b>` (Google Docs wraps
    // everything in `<b style="font-weight:normal">`).
    let tag_bold = matches!(name, "b" | "strong");
    f.bold = match css("font-weight") {
        Some(w) => {
            matches!(w.as_str(), "bold" | "bolder") || w.parse::<u32>().is_ok_and(|n| n >= 600)
        }
        None => f.bold || tag_bold,
    };
    f.underline = match css("text-decoration") {
        Some(d) => d.contains("underline"),
        None => f.underline || name == "u",
    };
    f.italic |= matches!(name, "i" | "em") || css("font-style").is_some_and(|s| s == "italic");
    if let Some(pt) = css("font-size").and_then(|s| s.strip_suffix("pt")?.parse::<f32>().ok()) {
        let size = (pt * 2.0).round() as u16;
        f.size = if size == normal_size { 0 } else { size };
    }
    // mso-highlight wins over background. A background of white, transparent
    // or windowtext means no highlight.
    let bg = css("background-color").or_else(|| css("background"));
    let bg = bg.filter(|b| !matches!(b.as_str(), "white" | "transparent" | "windowtext"));
    // Word names stay names; other colours become hex (then the Word name it
    // matches); an unreadable value counts as no background at all.
    let v = css("mso-highlight").or(bg).and_then(|v| {
        if v == "none" || hex_for_highlight_name(&v).is_some() {
            Some(v)
        } else {
            css_hex(&v).map(|h| highlight_name_for_hex(&h))
        }
    });
    if let Some(v) = v {
        f.highlight = v != "none";
        if f.highlight {
            f.highlight_color = v;
        }
    }
    f.emphasis_boxed |= css("border").is_some_and(|b| b.contains("solid"));
    f
}

/// Pushes the current paragraph if it has runs, or always when `keep_empty`.
fn flush(out: &mut Vec<Paragraph>, cur: &mut Paragraph, keep_empty: bool) {
    if keep_empty || !cur.runs.is_empty() {
        let mut p = cur.clone();
        merge_adjacent_same_format_runs(&mut p.runs);
        out.push(p);
        cur.runs.clear();
    }
}

pub fn html_to_paragraphs(html: &str, normal_size: u16) -> Vec<Paragraph> {
    let mut out = Vec::new();
    let mut cur = Paragraph::default();
    let mut stack: Vec<(String, Run)> = Vec::new();
    for tok in tokens(html) {
        let fmt = stack.last().map(|f| f.1.clone()).unwrap_or_default();
        match tok {
            Tok::Open(name, _) if name == "br" => flush(&mut out, &mut cur, true),
            Tok::Open(name, attrs) => {
                if BLOCKS.contains(&name.as_str()) {
                    flush(&mut out, &mut cur, false);
                    cur.heading = heading_level(&name);
                }
                let style = attr(&attrs, "style");
                stack.push((name.clone(), apply_format(fmt, &name, &style, normal_size)));
            }
            Tok::Close(name) => {
                if let Some(pos) = stack.iter().rposition(|f| f.0 == name) {
                    stack.truncate(pos);
                }
                if BLOCKS.contains(&name.as_str()) {
                    flush(&mut out, &mut cur, false);
                    cur.heading = 0;
                }
            }
            Tok::Text(t) => {
                let after_space = cur.runs.last().is_none_or(|r| r.text.ends_with(' '));
                let text = collapse(&decode(&t), after_space);
                if !text.is_empty() {
                    cur.runs.push(Run { text, ..fmt });
                }
            }
        }
    }
    flush(&mut out, &mut cur, false);
    if out.is_empty() {
        out.push(Paragraph::default());
    }
    out
}

pub fn paragraphs_to_paste(p: &[Paragraph]) -> (String, Vec<Run>, Vec<ParagraphAttrs>) {
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut meta = Vec::new();
    for (i, para) in p.iter().enumerate() {
        if i > 0 {
            text.push('\n');
            runs.push(Run {
                text: "\n".into(),
                ..Default::default()
            });
        }
        for r in &para.runs {
            text.push_str(&r.text);
            runs.push(r.clone());
        }
        // Lists aren't read from HTML, so say nothing about them.
        meta.push(ParagraphAttrs {
            list: None,
            ..para.into()
        });
    }
    (text, runs, meta)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn run_css(r: &Run) -> Vec<String> {
    let mut css = Vec::new();
    if r.bold {
        css.push("font-weight:bold".into());
    }
    if r.italic {
        css.push("font-style:italic".into());
    }
    if r.underline || r.double_underline {
        let style = if r.double_underline { " double" } else { "" };
        css.push(format!("text-decoration:underline{style}"));
    }
    if r.size != 0 {
        css.push(format!("font-size:{}pt", r.size as f32 / 2.0));
    }
    if r.highlight {
        let hex = hex_for_highlight_name(&r.highlight_color).unwrap_or(&r.highlight_color);
        css.push(format!("background-color:#{hex}"));
    }
    if r.emphasis_boxed {
        css.push("border:solid windowtext 1.0pt".into());
    }
    match r.vert_align {
        crate::document::VertAlign::Super => css.push("vertical-align:super".into()),
        crate::document::VertAlign::Sub => css.push("vertical-align:sub".into()),
        crate::document::VertAlign::Baseline => {}
    }
    css
}

pub fn paragraphs_to_html(p: &[Paragraph]) -> String {
    let mut html = String::new();
    for para in p {
        html += "<p style=\"margin:0";
        if para.heading != 0 {
            let size = para.runs.first().map_or(0, |r| r.size);
            let size = if size == 0 { 26 } else { size };
            html += &format!(";font-weight:bold;font-size:{}pt", size as f32 / 2.0);
        }
        html += "\">";
        for r in para.runs.iter().filter(|r| !r.text.is_empty()) {
            html += &format!(
                "<span style=\"{}\">{}</span>",
                run_css(r).join(";"),
                escape(&r.text)
            );
        }
        html += "</p>";
    }
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORD: &str = "<html><head><style>p {color:red}</style></head><body>\
<h4>Tag</h4><p class=MsoNormal><span style='font-size:13.0pt;font-weight:bold'>Smith 24</span> text \
<u>under</u><span style='background:yellow;mso-highlight:yellow'>hl</span></p></body></html>";

    fn text(p: &Paragraph) -> String {
        p.runs.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn word_html_gives_a_tag_and_a_formatted_body() {
        let p = html_to_paragraphs(WORD, 22);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].heading, text(&p[0])), (4, "Tag".to_string()));
        let r: Vec<_> = p[1]
            .runs
            .iter()
            .map(|r| {
                (
                    r.text.as_str(),
                    r.bold,
                    r.size,
                    r.underline,
                    r.highlight_color.as_str(),
                )
            })
            .collect();
        assert_eq!(
            r,
            [
                ("Smith 24", true, 26, false, ""),
                (" text ", false, 0, false, ""),
                ("under", false, 0, true, ""),
                ("hl", false, 0, false, "yellow"),
            ]
        );
        assert!(p[1].runs[3].highlight);
    }

    #[test]
    fn google_docs_html_maps_700_weight_and_hex_highlight() {
        let g = "<b id=\"docs-internal-guid-1\"><span style=\"font-weight:700;text-decoration:underline;background-color:#ffff00\">x</span></b>";
        let p = html_to_paragraphs(g, 22);
        let r = &p[0].runs[0];
        assert!(r.bold && r.underline && r.highlight);
        assert_eq!(r.highlight_color, "yellow");
    }

    #[test]
    fn google_docs_wrapper_b_is_not_bold() {
        let p = html_to_paragraphs("<b style=\"font-weight:normal;\" id=\"docs-internal-guid-1\"><p><span>plain</span><span style=\"font-weight:700\">bold</span></p></b>", 22);
        let r: Vec<_> = p[0]
            .runs
            .iter()
            .map(|r| (r.text.as_str(), r.bold))
            .collect();
        assert_eq!(r, [("plain", false), ("bold", true)]);
    }

    #[test]
    fn entities_decode_and_style_blocks_are_ignored() {
        let p = html_to_paragraphs("<style>.x{}</style><p>a &amp; b&nbsp;c</p>", 22);
        assert_eq!(text(&p[0]), "a & b c");
    }

    #[test]
    fn unknown_background_hex_is_kept_not_dropped() {
        let p = html_to_paragraphs("<span style='background:#12ab34'>x</span>", 22);
        assert!(p[0].runs[0].highlight);
        assert_eq!(p[0].runs[0].highlight_color, "12ab34");
    }

    #[test]
    fn boxed_spans_and_br_and_normal_size() {
        let p = html_to_paragraphs(
            "<p><span style='border:solid windowtext 1.0pt;font-size:11pt'>box</span><br>next</p>",
            22,
        );
        assert!(p[0].runs[0].emphasis_boxed);
        assert_eq!(p[0].runs[0].size, 0); // 11pt is the normal size, so inherit
        assert_eq!(text(&p[1]), "next");
    }

    #[test]
    fn paragraphs_to_paste_joins_with_newline_runs() {
        let p = html_to_paragraphs("<p>a</p><p>b</p>", 22);
        let (plain, runs, attrs) = paragraphs_to_paste(&p);
        assert_eq!(plain, "a\nb");
        assert_eq!(
            runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            ["a", "\n", "b"]
        );
        assert_eq!(attrs.len(), 2);
    }

    #[test]
    fn html_round_trip_keeps_bold_underline_highlight_and_size() {
        let r = Run {
            text: "card".into(),
            bold: true,
            underline: true,
            highlight: true,
            highlight_color: "yellow".into(),
            size: 26,
            ..Run::default()
        };
        let p = vec![Paragraph {
            runs: vec![r.clone()].into(),
            ..Paragraph::default()
        }];
        let back = html_to_paragraphs(&paragraphs_to_html(&p), 22);
        let b = &back[0].runs[0];
        assert_eq!(
            (b.bold, b.underline, b.highlight, b.size),
            (true, true, true, 26)
        );
        assert_eq!(b.highlight_color, "yellow");
    }

    #[test]
    fn html_export_escapes_markup_and_avoids_heading_tags() {
        let mut tag = Paragraph {
            runs: vec![Run {
                text: "a < b & c".into(),
                bold: true,
                size: 26,
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        };
        tag.heading = 4;
        let html = paragraphs_to_html(&[tag]);
        assert!(html.contains("a &lt; b &amp; c"), "{html}");
        assert!(!html.contains("<h4"), "{html}");
    }

    #[test]
    fn pasted_css_colours_become_word_names_or_hex_or_nothing() {
        let hl = |bg: &str| {
            let html = format!("<p><span style=\"background:{bg}\">x</span></p>");
            let r = html_to_paragraphs(&html, 22)[0].runs[0].clone();
            r.highlight.then_some(r.highlight_color)
        };
        assert_eq!(hl("rgb(255, 255, 0)").as_deref(), Some("yellow"));
        assert_eq!(hl("#ff0").as_deref(), Some("yellow"));
        assert_eq!(hl("#FFCC00").as_deref(), Some("ffcc00"));
        assert_eq!(hl("rgba(255,204,0,0.5)").as_deref(), Some("ffcc00"));
        assert_eq!(hl("yellow").as_deref(), Some("yellow"));
        assert_eq!(hl("orange"), None);
        assert_eq!(hl("rgba(0,0,0,0)"), None);
    }

    #[test]
    fn copy_as_rich_text_keeps_superscript() {
        let p = Paragraph {
            runs: vec![Run {
                text: "2".into(),
                vert_align: crate::document::VertAlign::Super,
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        };
        assert!(paragraphs_to_html(&[p]).contains("vertical-align:super"));
    }
}
