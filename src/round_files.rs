use crate::document::{CardStyle, Paragraph, Run};
use crate::document_ops::{paragraphs_in_range, section_end};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static MARKER_TEXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^~ Marked \d{1,2}:\d{2} ~ ?$").unwrap());
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S+").unwrap());

/// A reading marker: red `~ Marked H:MM ~` text, the format both apps write.
pub fn is_marker(run: &Run) -> bool {
    run.color
        .as_deref()
        .is_some_and(|c| c.eq_ignore_ascii_case("FF0000"))
        && MARKER_TEXT.is_match(&run.text)
}

/// Drops analytics and undertag paragraphs: those whose non-empty runs are
/// all Analytic, or all Undertag.
pub fn send_doc(p: &[Paragraph]) -> Vec<Paragraph> {
    p.iter()
        .filter(|q| {
            if crate::docx_parser::is_undertag(q) {
                return false;
            }
            let mut live = q.runs.iter().filter(|r| !r.text.is_empty()).peekable();
            live.peek().is_none() || !live.all(|r| r.style == Some(CardStyle::Analytic))
        })
        .cloned()
        .collect()
}

/// The read-aloud view: keeps the runs invisibility mode would show.
pub fn read_doc(p: &[Paragraph], cite_size: u16) -> Vec<Paragraph> {
    p.iter()
        .filter_map(|q| {
            if q.table.is_some() {
                return Some(q.clone()); // saved as it was, so shown as it was
            }
            let runs: Vec<Run> = q
                .runs
                .iter()
                .filter(|r| {
                    !crate::editor::style::run_is_hidden(
                        true,
                        q.heading,
                        crate::editor::style::always_read(r),
                        r.bold,
                        r.size,
                        cite_size,
                    )
                })
                .cloned()
                .collect();
            if q.heading == 0 && runs.iter().all(|r| r.text.is_empty()) {
                return None;
            }
            let runs = if runs.is_empty() {
                vec![Run::default()]
            } else {
                runs
            };
            Some(Paragraph {
                runs: runs.into(),
                ..q.clone()
            })
        })
        .collect()
}

/// Every heading-4 card that contains a reading marker, in order.
pub fn marked_cards(p: &[Paragraph]) -> Vec<Paragraph> {
    let mut out = Vec::new();
    for i in (0..p.len()).filter(|&i| p[i].heading == 4) {
        let card = &p[i..section_end(p, i).unwrap_or(p.len())];
        if card.iter().any(|q| q.runs.iter().any(is_marker)) {
            out.extend_from_slice(card);
        }
    }
    out
}

/// `prefix` + the file name, in the source's folder.
pub fn copy_path(source: &Path, prefix: &str) -> PathBuf {
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    source.with_file_name(format!("{prefix}{name}"))
}

/// Byte range of the marker run that contains `offset` (inclusive at both ends).
pub fn marker_run_range(p: &[Paragraph], offset: usize) -> Option<(usize, usize)> {
    let mut base = 0;
    for para in p {
        for run in &para.runs {
            let end = base + run.text.len();
            if is_marker(run) && base <= offset && offset <= end {
                return Some((base, end));
            }
            base = end;
        }
        base += 1;
    }
    None
}

/// Removes marker runs from paragraphs `first..last_exclusive`; returns how many.
pub fn remove_markers(p: &mut [Paragraph], first: usize, last_exclusive: usize) -> usize {
    let mut removed = 0;
    for para in &mut p[first..last_exclusive] {
        let before = para.runs.len();
        para.runs.retain(|r| !is_marker(r));
        let n = before - para.runs.len();
        if n > 0 {
            removed += n;
            para.unsupported_xml = None;
            if para.runs.is_empty() {
                para.runs.push(Run::default());
            }
        }
    }
    removed
}

/// `Speech <info> M-D h<AM|PM>.docx`, with `/` and `\` removed from `info`.
pub fn speech_file_name(info: &str, now: &jiff::civil::DateTime) -> String {
    let info: String = info.chars().filter(|c| !matches!(c, '/' | '\\')).collect();
    let info = info.trim();
    let h = now.hour();
    let h12 = match h % 12 {
        0 => 12,
        x => x,
    };
    let ampm = if h < 12 { "AM" } else { "PM" };
    let when = format!("{}-{} {h12}{ampm}", now.month(), now.day());
    if info.is_empty() {
        format!("Speech {when}.docx")
    } else {
        format!("Speech {info} {when}.docx")
    }
}

/// `None` for bodies of 50 words or fewer; else cite plus first and last 15 words.
pub fn cite_request(card_body: &[Paragraph]) -> Option<Vec<Paragraph>> {
    let cite_at = card_body
        .iter()
        .position(|q| q.runs.iter().any(|r| r.style == Some(CardStyle::Cite)));
    let rest: Vec<Paragraph> = card_body
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != cite_at)
        .map(|(_, q)| q.clone())
        .collect();
    let text: String = rest
        .iter()
        .map(|q| q.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    let words: Vec<_> = WORD.find_iter(&text).collect();
    if words.len() <= 50 {
        return None;
    }
    let first = paragraphs_in_range(&rest, 0, words[14].end());
    let last = paragraphs_in_range(&rest, words[words.len() - 15].start(), text.len());
    let and = Paragraph {
        runs: vec![Run {
            text: "AND".into(),
            ..Run::default()
        }]
        .into(),
        ..Paragraph::default()
    };
    let mut out: Vec<Paragraph> = cite_at.map(|i| card_body[i].clone()).into_iter().collect();
    out.extend(first);
    out.push(and);
    out.extend(last);
    for q in &mut out {
        for r in &mut q.runs {
            r.highlight = false;
            r.highlight_color = String::new();
        }
    }
    Some(out)
}

/// `cite_request` applied to every heading-4 card; everything else is copied as is.
pub fn cite_request_doc(p: &[Paragraph]) -> Vec<Paragraph> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < p.len() {
        if p[i].heading != 4 {
            out.push(p[i].clone());
            i += 1;
            continue;
        }
        let end = section_end(p, i).unwrap_or(p.len());
        out.push(p[i].clone());
        let body = &p[i + 1..end];
        match cite_request(body) {
            Some(cut) => out.extend(cut),
            None => out.extend_from_slice(body),
        }
        i = end;
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CopyKind {
    Send,
    Read,
    Marked,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn para(text: &str) -> Paragraph {
        Paragraph {
            runs: vec![Run {
                text: text.into(),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        }
    }
    fn hp(text: &str, heading: u8) -> Paragraph {
        Paragraph {
            heading,
            ..para(text)
        }
    }
    fn styled(text: &str, style: CardStyle) -> Paragraph {
        Paragraph {
            runs: vec![Run {
                text: text.into(),
                style: Some(style),
                ..Run::default()
            }]
            .into(),
            ..Paragraph::default()
        }
    }
    fn marker(time: &str) -> Run {
        Run {
            text: format!("~ Marked {time} ~ "),
            color: Some("FF0000".into()),
            size: 32,
            ..Run::default()
        }
    }

    #[test]
    fn is_marker_accepts_both_apps_markers_only() {
        assert!(is_marker(&marker("10:05")));
        let mut no_space = marker("9:05");
        no_space.text = "~ Marked 9:05 ~".into();
        assert!(is_marker(&no_space));
        let mut plain = marker("10:05");
        plain.color = None;
        assert!(!is_marker(&plain));
        assert!(!is_marker(&Run {
            text: "~ Marked soon ~".into(),
            color: Some("FF0000".into()),
            ..Run::default()
        }));
    }

    #[test]
    fn send_doc_now_drops_undertags_too() {
        let u = styled("note", CardStyle::Undertag);
        let out = send_doc(&[hp("T", 4), u, para("body")]);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn send_doc_drops_analytics_and_keeps_cards() {
        let p = vec![
            hp("Tag", 4),
            para("body"),
            styled("my analytic", CardStyle::Analytic),
            para(""),
        ];
        let out = send_doc(&p);
        assert_eq!(out.len(), 3);
        assert!(out
            .iter()
            .all(|x| x.runs.iter().all(|r| r.style != Some(CardStyle::Analytic))));
    }

    #[test]
    fn read_doc_keeps_tags_cites_and_highlighted_words_only() {
        let hl = |t: &str, on: bool| Run {
            text: t.into(),
            highlight: on,
            highlight_color: "yellow".into(),
            ..Run::default()
        };
        let mut body = para("");
        body.runs = vec![hl("a", true), hl("b", false)].into();
        let out = read_doc(&[hp("Tag", 4), body, para("only plain")], 26);
        assert_eq!(out.len(), 2); // the plain body paragraph is dropped
        assert_eq!(out[1].runs.len(), 1);
        assert_eq!(out[1].runs[0].text, "a");

        // A run marked as a cite stays even when it doesn't match the cite size.
        let mut cite = para("Smith 24");
        cite.runs[0].style = Some(CardStyle::Cite);
        assert_eq!(read_doc(&[cite], 26).len(), 1);
    }

    #[test]
    fn marked_cards_keeps_only_cards_with_a_marker() {
        let mut marked = para("");
        marked.runs = vec![
            Run {
                text: "read ".into(),
                ..Run::default()
            },
            marker("10:05"),
        ]
        .into();
        let p = vec![
            hp("T1", 4),
            para("x"),
            hp("T2", 4),
            marked,
            hp("T3", 4),
            para("y"),
        ];
        let out = marked_cards(&p);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].runs[0].text, "T2");
        assert!(marked_cards(&[hp("T", 4), para("no marker")]).is_empty());
    }

    #[test]
    fn copy_path_prefixes_the_file_name_in_the_same_folder() {
        assert_eq!(
            copy_path(Path::new("/r/1AC.docx"), "SEND_"),
            Path::new("/r/SEND_1AC.docx")
        );
    }

    #[test]
    fn speech_file_name_follows_verbatims_format() {
        let at = |h: i8| jiff::civil::date(2026, 3, 14).at(h, 2, 0, 0);
        assert_eq!(
            speech_file_name("2AC R3 vs Hogwarts", &at(15)),
            "Speech 2AC R3 vs Hogwarts 3-14 3PM.docx"
        );
        assert_eq!(speech_file_name("x", &at(0)), "Speech x 3-14 12AM.docx");
        assert_eq!(speech_file_name("x", &at(12)), "Speech x 3-14 12PM.docx");
        assert_eq!(
            speech_file_name("a/b\\c", &at(9)),
            "Speech abc 3-14 9AM.docx"
        );
        assert_eq!(speech_file_name("", &at(9)), "Speech 3-14 9AM.docx");
    }

    #[test]
    fn marker_run_range_includes_both_edges() {
        let mut p = para("");
        p.runs = vec![
            Run {
                text: "ab".into(),
                ..Run::default()
            },
            marker("10:05"),
        ]
        .into();
        let end = 2 + "~ Marked 10:05 ~ ".len();
        assert_eq!(marker_run_range(&[p.clone()], 2), Some((2, end)));
        assert_eq!(marker_run_range(&[p.clone()], end), Some((2, end)));
        assert_eq!(marker_run_range(&[p], 1), None);
    }

    #[test]
    fn remove_markers_leaves_a_run_behind() {
        let mut only = para("");
        only.runs = vec![marker("10:05")].into();
        let mut p = vec![only];
        assert_eq!(remove_markers(&mut p, 0, 1), 1);
        assert_eq!(p[0].runs.len(), 1);
        assert_eq!(p[0].runs[0].text, "");
    }

    fn words(n: usize) -> String {
        (1..=n)
            .map(|i| format!("w{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn cite_request_keeps_first_and_last_fifteen_words() {
        let mut body = para(&words(60));
        body.runs[0].highlight = true;
        body.runs[0].highlight_color = "yellow".into();
        let out = cite_request(&[body]).unwrap();
        let texts: Vec<String> = out
            .iter()
            .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect())
            .collect();
        assert_eq!(texts.len(), 3);
        assert!(texts[0].starts_with("w1 ") && texts[0].ends_with("w15"));
        assert_eq!(texts[1], "AND");
        assert!(texts[2].starts_with("w46 ") && texts[2].ends_with("w60"));
        assert!(out.iter().all(|p| p.runs.iter().all(|r| !r.highlight)));
    }

    #[test]
    fn cite_request_fifty_words_is_left_alone_fifty_one_is_cut() {
        assert!(cite_request(&[para(&words(50))]).is_none());
        assert!(cite_request(&[para(&words(51))]).is_some());
    }

    #[test]
    fn cite_request_keeps_the_cite_paragraph_whole() {
        let mut cite = para("");
        cite.runs = vec![Run {
            text: "Smith 19".into(),
            style: Some(CardStyle::Cite),
            ..Run::default()
        }]
        .into();
        let out = cite_request(&[cite.clone(), para(&words(60))]).unwrap();
        assert_eq!(out[0], cite);
        assert_eq!(out.len(), 4);
    }
}
