/// One text segment with the inline Markdown formatting to render.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}
/// A block-level Markdown element used in streamed assistant messages.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Vec<Span>),
    Heading(u8, Vec<Span>),
    Bullet(Vec<Span>),
    Code(String),
    /// Rows of cells; the first row is the header.
    Table(Vec<Vec<Vec<Span>>>),
}
fn flush(s: &mut String, out: &mut Vec<Span>, b: bool, i: bool, c: bool) {
    if !s.is_empty() {
        out.push(Span {
            text: std::mem::take(s),
            bold: b,
            italic: i,
            code: c,
        })
    }
}
fn inline(s: &str) -> Vec<Span> {
    let c: Vec<char> = s.chars().collect();
    let (mut out, mut text) = (Vec::new(), String::new());
    let (mut b, mut i, mut code) = (false, false, false);
    let mut n = 0;
    while n < c.len() {
        if c[n] == '`' {
            flush(&mut text, &mut out, b, i, code);
            code = !code;
            n += 1
        } else if c[n] == '*' && !code {
            flush(&mut text, &mut out, b, i, code);
            if c.get(n + 1) == Some(&'*') {
                b = !b;
                n += 2
            } else {
                i = !i;
                n += 1
            }
        } else {
            text.push(c[n]);
            n += 1
        }
    }
    flush(&mut text, &mut out, b, i, code);
    out
}
fn flush_para(p: &mut String, out: &mut Vec<Block>) {
    if !p.is_empty() {
        out.push(Block::Paragraph(inline(&std::mem::take(p))))
    }
}
/// The cells of a `| a | b |` table line.
fn cells(t: &str) -> Vec<String> {
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    t.split('|').map(|c| c.trim().to_string()).collect()
}
/// `|---|:--:|`: the line under a table's header.
fn separator(t: &str) -> bool {
    t.starts_with('|')
        && t.contains('-')
        && cells(t)
            .iter()
            .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
}
/// Parses the small Markdown subset used by the AI conversation view.
pub fn parse(src: &str) -> Vec<Block> {
    let (mut out, mut p, mut code) = (Vec::new(), String::new(), None::<String>);
    let lines: Vec<&str> = src.lines().collect();
    let mut table: Option<Vec<Vec<Vec<Span>>>> = None;
    for (n, line) in lines.iter().enumerate() {
        let t = line.trim();
        if let Some(rows) = table.as_mut() {
            if t.starts_with('|') {
                if !separator(t) {
                    rows.push(cells(t).iter().map(|c| inline(c)).collect());
                }
                continue;
            }
            out.push(Block::Table(table.take().unwrap_or_default()));
        }
        // ponytail: column alignment and `\|` inside cells are ignored.
        if code.is_none()
            && t.starts_with('|')
            && lines.get(n + 1).is_some_and(|next| separator(next.trim()))
        {
            flush_para(&mut p, &mut out);
            table = Some(vec![cells(t).iter().map(|c| inline(c)).collect()]);
            continue;
        }
        if let Some(buf) = code.as_mut() {
            if t.starts_with("```") {
                out.push(Block::Code(code.take().unwrap_or_default()))
            } else {
                if !buf.is_empty() {
                    buf.push('\n')
                }
                buf.push_str(line)
            }
            continue;
        }
        if t.starts_with("```") {
            flush_para(&mut p, &mut out);
            code = Some(String::new());
            continue;
        }
        if t.is_empty() {
            flush_para(&mut p, &mut out);
            continue;
        }
        let h = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&h) && t[h..].starts_with(' ') {
            flush_para(&mut p, &mut out);
            out.push(Block::Heading(h as u8, inline(t[h..].trim())));
            continue;
        }
        if t.split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        {
            flush_para(&mut p, &mut out);
            out.push(Block::Paragraph(inline(t)));
            continue;
        }
        if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            flush_para(&mut p, &mut out);
            out.push(Block::Bullet(inline(rest)));
            continue;
        }
        if !p.is_empty() {
            p.push(' ')
        }
        p.push_str(t)
    }
    if let Some(c) = code {
        out.push(Block::Code(c))
    }
    if let Some(rows) = table {
        out.push(Block::Table(rows))
    }
    flush_para(&mut p, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn text(cells: &[Vec<Span>]) -> Vec<String> {
        cells
            .iter()
            .map(|c| c.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }
    #[test]
    fn parses_tables_and_leaves_lone_pipe_lines_alone() {
        let b = parse("Intro\n| Card | Claim |\n|:---|---:|\n| Kellner | **speed** |\n|x|\nAfter");
        let [Block::Paragraph(_), Block::Table(rows), Block::Paragraph(after)] = &b[..] else {
            panic!("{b:?}")
        };
        assert_eq!(text(&rows[0]), ["Card", "Claim"]);
        assert_eq!(text(&rows[1]), ["Kellner", "speed"]);
        assert!(rows[1][1][0].bold);
        assert_eq!(text(&rows[2]), ["x"]);
        assert_eq!(after[0].text, "After");
        // No separator line: not a table.
        assert!(matches!(&parse("| a | b |")[..], [Block::Paragraph(_)]));
        // Still streaming: the header and separator alone already make one.
        assert!(matches!(&parse("| a |\n|---|")[..], [Block::Table(r)] if r.len() == 1));
    }
    #[test]
    fn parses_inline_blocks_lists_and_unclosed_code() {
        assert_eq!(
            parse("# Title\n\n- **bold** and *italic*\n```\nx"),
            vec![
                Block::Heading(
                    1,
                    vec![Span {
                        text: "Title".into(),
                        bold: false,
                        italic: false,
                        code: false
                    }]
                ),
                Block::Bullet(vec![
                    Span {
                        text: "bold".into(),
                        bold: true,
                        italic: false,
                        code: false
                    },
                    Span {
                        text: " and ".into(),
                        bold: false,
                        italic: false,
                        code: false
                    },
                    Span {
                        text: "italic".into(),
                        bold: false,
                        italic: true,
                        code: false
                    }
                ]),
                Block::Code("x".into()),
            ]
        );
    }

    fn plain(text: &str) -> Span {
        Span {
            text: text.into(),
            bold: false,
            italic: false,
            code: false,
        }
    }
    #[test]
    fn consecutive_lines_join_and_blank_lines_split() {
        assert_eq!(
            parse("one\ntwo\n\nthree"),
            vec![
                Block::Paragraph(vec![plain("one two")]),
                Block::Paragraph(vec![plain("three")])
            ]
        );
    }
    #[test]
    fn headings_keep_levels_and_hash_without_space_is_text() {
        assert_eq!(
            parse("# A\n### B\n#hashtag"),
            vec![
                Block::Heading(1, vec![plain("A")]),
                Block::Heading(3, vec![plain("B")]),
                Block::Paragraph(vec![plain("#hashtag")])
            ]
        );
    }
    #[test]
    fn dash_and_star_bullets_parse_separately() {
        assert_eq!(
            parse("- a\n* b"),
            vec![
                Block::Bullet(vec![plain("a")]),
                Block::Bullet(vec![plain("b")])
            ]
        );
    }
    #[test]
    fn numbered_items_remain_separate_lines() {
        assert_eq!(
            parse("1. first\n2. second"),
            vec![
                Block::Paragraph(vec![plain("1. first")]),
                Block::Paragraph(vec![plain("2. second")])
            ]
        );
    }
    #[test]
    fn inline_bold_italic_code_and_code_literals() {
        let v = parse("a **b** *c* `d` `x*y`");
        let Block::Paragraph(s) = &v[0] else { panic!() };
        assert!(s.iter().any(|x| x.bold && x.text == "b"));
        assert!(s.iter().any(|x| x.italic && x.text == "c"));
        assert!(s.iter().any(|x| x.code && x.text == "d"));
        assert!(s.iter().any(|x| x.code && x.text == "x*y"));
    }
    #[test]
    fn fenced_code_preserves_lines_and_ignores_markup() {
        assert_eq!(
            parse("before\n```rust\nlet a = **1**;\n\n- x\n```\nafter"),
            vec![
                Block::Paragraph(vec![plain("before")]),
                Block::Code("let a = **1**;\n\n- x".into()),
                Block::Paragraph(vec![plain("after")])
            ]
        );
    }
    #[test]
    fn empty_and_unclosed_streaming_content_is_preserved() {
        assert!(parse("").is_empty());
        assert!(parse("\n\n").is_empty());
        assert_eq!(parse("```\npartial"), vec![Block::Code("partial".into())]);
        let v = parse("**streaming");
        assert_eq!(
            v.iter()
                .flat_map(|b| match b {
                    Block::Paragraph(s) => s.as_slice(),
                    _ => &[],
                })
                .map(|s| s.text.as_str())
                .collect::<String>(),
            "streaming"
        );
    }
    #[test]
    fn non_ascii_text_survives_parsing() {
        assert_eq!(
            parse("naïve — “quoted”"),
            vec![Block::Paragraph(vec![plain("naïve — “quoted”")])]
        );
    }
}
