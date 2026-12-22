use crate::document::{FootnoteRef, NoteKind, VertAlign};
use crate::document::{ListItem, ListKind, Paragraph};
use crate::docx_parser::{Alignment, CardStyle, Run, LIST_KIND_TABLE};

/// Per copied paragraph; runs alone can't express these.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ParagraphAttrs {
    pub heading: u8,
    pub alignment: Alignment,
    /// The outer `None` means the source didn't say (HTML, older metadata).
    pub list: Option<Option<ListItem>>,
}

impl From<&Paragraph> for ParagraphAttrs {
    fn from(p: &Paragraph) -> Self {
        ParagraphAttrs {
            heading: p.heading,
            alignment: p.alignment,
            list: Some(p.list),
        }
    }
}

/// Separate byte so older metadata without paragraph attributes still decodes.
const SECTION_SEP: char = '\x1d';

/// Clipboard metadata beside the plain text: paragraph records, `\x1d`, then run records. Runs
/// store byte lengths into the text to avoid escaping.
pub fn encode_with_lengths(runs: &[Run], paragraphs: &[ParagraphAttrs]) -> String {
    let paras = paragraphs
        .iter()
        .map(|p| {
            let base = format!("{}\x1f{}", p.heading, encode_alignment(p.alignment));
            match p.list {
                Some(list) => format!("{base}\x1f{}", encode_list(list)),
                None => base,
            }
        })
        .collect::<Vec<_>>()
        .join("\x1e");
    let runs = runs
        .iter()
        .map(|r| {
            // vert_align and the note ref trail the length, so a 15-field
            // record from an older build still decodes.
            let (kind, id) = match &r.footnote {
                Some(n) if n.kind == NoteKind::Footnote => ("f", n.id.as_str()),
                Some(n) => ("e", n.id.as_str()),
                None => ("", ""),
            };
            let va = r.vert_align.docx_val().unwrap_or("");
            format!(
                "{}\x1f{}\x1f{va}\x1f{kind}\x1f{id}\x1f{}",
                encode_fields(r),
                r.text.len(),
                r.comments.join(",")
            )
        })
        .collect::<Vec<_>>()
        .join("\x1e");
    format!("{paras}{SECTION_SEP}{runs}")
}

/// `kind,level,marker`, kinds by their place in `LIST_KIND_TABLE`; empty when not in a list.
fn encode_list(list: Option<ListItem>) -> String {
    let index = |k: ListKind| LIST_KIND_TABLE.iter().position(|row| row.0 == k);
    let number = |k| index(k).map_or(String::new(), |i| i.to_string());
    list.map_or(String::new(), |l| {
        let marker = l.marker.map_or(String::new(), number);
        format!("{},{},{marker}", number(l.kind), l.level)
    })
}

/// The outer `None` is malformed.
fn decode_list(s: &str) -> Option<Option<ListItem>> {
    if s.is_empty() {
        return Some(None);
    }
    let kind = |n: &str| Some(LIST_KIND_TABLE.get(n.parse::<usize>().ok()?)?.0);
    let mut parts = s.split(',');
    Some(Some(ListItem {
        kind: kind(parts.next()?)?,
        level: parts.next()?.parse().ok().filter(|l| *l <= 8)?,
        marker: match parts.next()? {
            "" => None,
            n => Some(kind(n)?),
        },
    }))
}

fn encode_alignment(a: Alignment) -> u8 {
    match a {
        Alignment::Left => 0,
        Alignment::Center => 1,
        Alignment::Right => 2,
        Alignment::Justify => 3,
    }
}

fn decode_alignment(v: u8) -> Option<Alignment> {
    match v {
        0 => Some(Alignment::Left),
        1 => Some(Alignment::Center),
        2 => Some(Alignment::Right),
        3 => Some(Alignment::Justify),
        _ => None,
    }
}

fn encode_fields(r: &Run) -> String {
    format!(
        "{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}",
        r.bold,
        r.italic,
        r.underline,
        r.double_underline,
        r.strikethrough,
        r.highlight,
        r.highlight_color,
        r.size,
        r.font.as_deref().unwrap_or(""),
        r.color.as_deref().unwrap_or(""),
        r.box_format,
        // Carried so a copied Cite or Analytic is still one after pasting —
        // the marker is what every command identifying them reads.
        r.style.map(|s| s.style_id()).unwrap_or(""),
        // Appended last so older payloads fail the field count and paste as plain text.
        r.emphasis,
        r.emphasis_boxed,
    )
}

/// Tags `metadata` with the document it was copied from (third section).
pub fn with_source(metadata: String, source: &str) -> String {
    format!("{metadata}{SECTION_SEP}{source}")
}

/// The document `metadata` was copied from, if it was tagged.
pub fn source(metadata: &str) -> Option<&str> {
    metadata.splitn(3, SECTION_SEP).nth(2)
}

/// `None` for malformed or foreign metadata, so the caller pastes plain.
pub fn decode(metadata: &str, plain_text: &str) -> Option<(Vec<Run>, Vec<ParagraphAttrs>)> {
    let mut sections = metadata.splitn(3, SECTION_SEP);
    let (para_section, run_section) = match (sections.next(), sections.next()) {
        (Some(paras), Some(runs)) => (paras, runs),
        _ => ("", metadata),
    };

    let mut paragraphs = Vec::new();
    if !para_section.is_empty() {
        for record in para_section.split('\x1e') {
            let mut fields = record.split('\x1f');
            paragraphs.push(ParagraphAttrs {
                heading: fields.next()?.parse().ok()?,
                alignment: decode_alignment(fields.next()?.parse().ok()?)?,
                // Older metadata has no list field.
                list: match fields.next() {
                    Some(list) => Some(decode_list(list)?),
                    None => None,
                },
            });
        }
    }

    let mut runs = Vec::new();
    let mut offset = 0usize;
    for record in run_section.split('\x1e') {
        let fields: Vec<&str> = record.split('\x1f').collect();
        if !matches!(fields.len(), 15 | 18 | 19) {
            return None;
        }
        let field = |i: usize| fields.get(i).copied().unwrap_or("");
        let footnote = match field(16) {
            "f" => Some(NoteKind::Footnote),
            "e" => Some(NoteKind::Endnote),
            _ => None,
        }
        .map(|kind| FootnoteRef {
            kind,
            id: field(17).to_string(),
        });
        let len: usize = fields[14].parse().ok()?;
        if offset + len > plain_text.len()
            || !plain_text.is_char_boundary(offset)
            || !plain_text.is_char_boundary(offset + len)
        {
            return None;
        }
        runs.push(Run {
            comments: field(18)
                .split(',')
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect(),
            text: plain_text[offset..offset + len].to_string(),
            bold: fields[0].parse().ok()?,
            italic: fields[1].parse().ok()?,
            underline: fields[2].parse().ok()?,
            double_underline: fields[3].parse().ok()?,
            strikethrough: fields[4].parse().ok()?,
            highlight: fields[5].parse().ok()?,
            highlight_color: fields[6].to_string(),
            size: fields[7].parse().ok()?,
            font: (!fields[8].is_empty()).then(|| fields[8].to_string()),
            color: (!fields[9].is_empty()).then(|| fields[9].to_string()),
            box_format: fields[10].parse().ok()?,
            whitespace_preserve: false,
            style: CardStyle::from_style_id(fields[11]),
            emphasis: fields[12].parse().ok()?,
            emphasis_boxed: fields[13].parse().ok()?,
            // Pictures don't travel through the clipboard: a copied one pastes
            // as a bare `OBJECT_CHAR`, which saving drops.
            drawing: None,
            vert_align: VertAlign::from_docx_val(field(15)),
            footnote,
        });
        offset += len;
    }
    (offset == plain_text.len()).then_some((runs, paragraphs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_single_run() {
        let run = Run {
            text: "hello".into(),
            bold: true,
            size: 24,
            ..Run::default()
        };
        let encoded = encode_with_lengths(std::slice::from_ref(&run), &[ParagraphAttrs::default()]);
        let (decoded, paras) = decode(&encoded, "hello").unwrap();
        assert_eq!(decoded, vec![run]);
        assert_eq!(paras, vec![ParagraphAttrs::default()]);
    }

    #[test]
    fn round_trips_multiple_runs_with_multibyte_text() {
        let runs = vec![
            Run {
                text: "héllo ".into(),
                bold: true,
                ..Run::default()
            },
            Run {
                text: "world".into(),
                italic: true,
                ..Run::default()
            },
        ];
        let encoded = encode_with_lengths(&runs, &[ParagraphAttrs::default()]);
        let plain = "héllo world";
        let (decoded, _) = decode(&encoded, plain).unwrap();
        assert_eq!(decoded, runs);
    }

    #[test]
    fn rejects_malformed_metadata() {
        assert_eq!(decode("garbage", "hello"), None);
    }

    #[test]
    fn round_trips_emphasis_markers() {
        let run = Run {
            text: "hi".into(),
            emphasis: true,
            emphasis_boxed: true,
            ..Run::default()
        };
        let encoded = encode_with_lengths(std::slice::from_ref(&run), &[]);
        let (decoded, _) = decode(&encoded, "hi").unwrap();
        assert_eq!(decoded, vec![run]);
    }

    #[test]
    fn rejects_pre_emphasis_field_run_record() {
        let legacy_fields = [
            "true", "false", "false", "false", "false", "false", "", "0", "", "", "false", "",
        ];
        let legacy = format!("{}\x1f{}", legacy_fields.join("\x1f"), 2);
        assert_eq!(decode(&legacy, "hi"), None);
    }

    #[test]
    fn decodes_legacy_metadata_with_no_paragraph_section() {
        let run = Run {
            text: "hello".into(),
            bold: true,
            ..Run::default()
        };
        let legacy = format!("{}\x1f{}", encode_fields(&run), run.text.len());
        let (runs, paras) = decode(&legacy, "hello").unwrap();
        assert_eq!(runs, vec![run]);
        assert!(paras.is_empty());
    }

    #[test]
    fn round_trips_paragraph_attrs_for_every_alignment() {
        let run = Run {
            text: "x".into(),
            ..Run::default()
        };
        let attrs = [
            (1, Alignment::Center),
            (2, Alignment::Right),
            (3, Alignment::Justify),
            (0, Alignment::Left),
        ]
        .map(|(heading, alignment)| ParagraphAttrs {
            heading,
            alignment,
            list: None,
        });
        let encoded = encode_with_lengths(&[run], &attrs);
        let (_, decoded) = decode(&encoded, "x").unwrap();
        assert_eq!(decoded, attrs);
    }

    #[test]
    fn round_trips_every_list_style_and_no_list() {
        let item = |kind, level, marker| ListItem {
            kind,
            level,
            marker,
        };
        let kinds = LIST_KIND_TABLE.map(|row| Some(Some(item(row.0, 0, None))));
        let nested = item(ListKind::BulletSolid, 8, Some(ListKind::NumberLowerRoman));
        let mut lists = kinds.to_vec();
        lists.extend([Some(Some(nested)), Some(None), None]);
        let attrs: Vec<_> = lists
            .into_iter()
            .map(|list| ParagraphAttrs {
                list,
                ..Default::default()
            })
            .collect();
        let run = Run {
            text: "x".into(),
            ..Run::default()
        };
        let encoded = encode_with_lengths(&[run], &attrs);
        assert_eq!(decode(&encoded, "x").unwrap().1, attrs);
        for bad in ["99,0,", "0,9,", "0", "0,0,99", "x,0,"] {
            assert_eq!(decode_list(bad), None, "{bad}");
        }
    }

    #[test]
    fn rejects_metadata_whose_lengths_dont_match_the_text() {
        // Only total length is checked, not content.
        let run = Run {
            text: "hello".into(),
            ..Run::default()
        };
        let encoded = encode_with_lengths(&[run], &[ParagraphAttrs::default()]);
        assert_eq!(decode(&encoded, "hi"), None);
    }

    #[test]
    fn round_trips_vert_align_and_note_ref() {
        let run = Run {
            text: "\u{FFFC}".into(),
            vert_align: crate::document::VertAlign::Super,
            footnote: Some(crate::document::FootnoteRef {
                kind: crate::document::NoteKind::Endnote,
                id: "4".into(),
            }),
            comments: vec!["1".into(), "7".into()],
            ..Run::default()
        };
        let encoded = encode_with_lengths(std::slice::from_ref(&run), &[]);
        let (decoded, _) = decode(&encoded, "\u{FFFC}").unwrap();
        assert_eq!(decoded, vec![run]);
    }

    /// A 15-field record (before vert_align and note refs) still decodes.
    #[test]
    fn decodes_a_pre_vert_align_run_record() {
        let fields = [
            "true", "false", "false", "false", "false", "false", "", "0", "", "", "false", "",
            "false", "false", "2",
        ];
        let (runs, _) = decode(&fields.join("\x1f"), "hi").unwrap();
        assert!(runs[0].bold);
        assert_eq!(runs[0].vert_align, crate::document::VertAlign::Baseline);
    }
}
