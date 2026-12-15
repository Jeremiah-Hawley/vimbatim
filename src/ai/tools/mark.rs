//! `mark_card`: underline, emphasise and highlight card text in one call, and
//! answer with only what a listener would hear, so the card body never has to
//! be read back.
use super::{str_arg, usize_arg, AiTool, EditPreview};
use crate::{
    ai::doc_text::{self, DocRef},
    document::Paragraph,
    document_ops::{apply_formatting, merge_adjacent_same_format_runs, FormatOp},
    state::AppState,
};
use serde_json::{json, Value};

/// Straightens quotes, dashes and non-breaking spaces, which models often
/// retype as ASCII. The second value maps each byte of the result (and its
/// end) back to a byte offset in `text`.
pub(crate) fn fold(text: &str) -> (String, Vec<usize>) {
    let (mut out, mut map) = (String::new(), Vec::new());
    for (i, c) in text.char_indices() {
        out.push(match c {
            '‘' | '’' => '\'',
            '“' | '”' => '"',
            '–' | '—' => '-',
            '\u{a0}' => ' ',
            _ => c,
        });
        map.resize(out.len(), i);
    }
    map.push(text.len());
    (out, map)
}

/// The first match of `want` at or after `from`, preferring whole words and
/// then text inside `within`, so "the" doesn't land in "there".
fn find(text: &str, want: &str, from: usize, within: &[(usize, usize)]) -> Option<(usize, usize)> {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text[from..]
        .match_indices(want)
        .map(|(i, _)| (from + i, from + i + want.len()))
        .min_by_key(|&(a, b)| {
            let partial = word(text[..a].chars().next_back()) && word(want.chars().next())
                || word(text[b..].chars().next()) && word(want.chars().next_back());
            let outside = !within.is_empty() && !within.iter().any(|&(s, e)| a >= s && b <= e);
            (partial, outside, a)
        })
}

/// Byte ranges of `wanted`, each found after the one before it. `a ... b`
/// spans from `a` through `b`, so a sentence needn't be retyped.
fn spans(
    text: &str,
    wanted: &[String],
    within: &[(usize, usize)],
    errors: &mut Vec<String>,
) -> Vec<(usize, usize)> {
    let (folded, map) = fold(text);
    // `within` is in original offsets; search happens in folded ones.
    let at = |o: usize| map.partition_point(|&m| m < o);
    let within: Vec<_> = within.iter().map(|&(a, b)| (at(a), at(b))).collect();
    let (mut from, mut out) = (0, Vec::new());
    for entry in wanted {
        let want = fold(&entry.replace('…', "...")).0;
        let exact = fold(entry).0;
        let hit = (!exact.is_empty())
            .then(|| find(&folded, &exact, from, &within))
            .flatten()
            .or_else(|| {
                let (first, last) = want.split_once("...")?;
                let (first, last) = (first.trim_end(), last.trim_start());
                if first.is_empty() || last.is_empty() {
                    return None;
                }
                let (start, end) = find(&folded, first, from, &within)?;
                Some((start, find(&folded, last, end, &[])?.1))
            });
        match hit {
            Some((a, b)) => {
                out.push((map[a], map[b]));
                from = b;
            }
            None => errors.push(format!("\"{entry}\"")),
        }
    }
    out
}

fn strings(v: &Value, name: &str) -> Result<Vec<String>, String> {
    let Some(v) = v.get(name).filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    v.as_array()
        .and_then(|a| a.iter().map(|x| x.as_str().map(str::to_owned)).collect())
        .ok_or_else(|| format!("{name} must be a list of strings"))
}

/// Byte ranges of the text already underlined.
fn underlined(p: &Paragraph) -> Vec<(usize, usize)> {
    let (mut at, mut out) = (0, Vec::<(usize, usize)>::new());
    for r in &p.runs {
        let end = at + r.text.len();
        if r.underline {
            match out.last_mut() {
                Some(last) if last.1 == at => last.1 = end,
                _ => out.push((at, end)),
            }
        }
        at = end;
    }
    out
}

/// The paragraphs `a` names with their marking replaced, or every problem at
/// once so one retry can fix them all.
fn marked(s: &AppState, all: &[Paragraph], a: &Value) -> Result<Vec<(usize, Paragraph)>, String> {
    let entries = a
        .get("paragraphs")
        .and_then(Value::as_array)
        .filter(|e| !e.is_empty())
        .ok_or("Missing paragraphs array")?;
    let pref = s.preferences();
    let color = if pref.highlight_color.is_empty() {
        "yellow".to_string()
    } else {
        pref.highlight_color.clone()
    };
    let (mut out, mut problems) = (Vec::<(usize, Paragraph)>::new(), Vec::new());
    for entry in entries {
        let n = usize_arg(entry, "paragraph")?;
        let mut p = n
            .checked_sub(1)
            .and_then(|i| all.get(i))
            .ok_or_else(|| format!("Paragraph {n} is out of range"))?
            .clone();
        if p.heading != 0 || p.runs.iter().any(|r| r.style.is_some()) {
            return Err(format!(
                "Paragraph {n} is a heading or citation; mark only card body text."
            ));
        }
        if out.iter().any(|(m, _)| *m == n) {
            return Err(format!("Paragraph {n} is listed twice"));
        }
        // A list that is left out keeps that marking; an empty one clears it.
        let given = |k: &str| entry.get(k).is_some_and(|v| !v.is_null());
        let (set_under, set_boxed, set_high) =
            (given("underline"), given("emphasis"), given("highlight"));
        for r in &mut p.runs {
            if set_boxed && r.emphasis {
                (r.bold, r.emphasis, r.emphasis_boxed) = (false, false, false);
                if pref.emphasis_change_size && r.size == pref.emphasis_size_half_points {
                    r.size = 0;
                }
            }
            r.underline &= !set_under;
            if set_high {
                r.highlight = false;
                r.highlight_color.clear();
            }
        }
        p.unsupported_xml = None;
        merge_adjacent_same_format_runs(&mut p.runs);

        let text = doc_text::plain(&p);
        let mut errors = Vec::new();
        let under = spans(&text, &strings(entry, "underline")?, &[], &mut errors);
        let within = if set_under {
            under.clone()
        } else {
            underlined(&p)
        };
        let boxed = spans(&text, &strings(entry, "emphasis")?, &within, &mut errors);
        let high = spans(&text, &strings(entry, "highlight")?, &within, &mut errors);
        if !errors.is_empty() {
            problems.push(format!("paragraph {n}: {}", errors.join(", ")));
        }
        let one = std::slice::from_mut(&mut p);
        for (a, b) in under {
            apply_formatting(one, a, b, FormatOp::Underline(true));
        }
        for (a, b) in boxed {
            // The same attributes the Emphasis button applies.
            let mut ops = vec![FormatOp::Emphasis(true)];
            if pref.emphasis_bold {
                ops.push(FormatOp::Bold(true));
            }
            if pref.emphasis_underline {
                ops.push(FormatOp::Underline(true));
            }
            if pref.emphasis_box {
                ops.push(FormatOp::EmphasisBox(true));
            }
            if pref.emphasis_change_size {
                ops.push(FormatOp::FontSize(pref.emphasis_size_half_points));
            }
            for op in ops {
                apply_formatting(one, a, b, op);
            }
        }
        for (a, b) in high {
            apply_formatting(one, a, b, FormatOp::Highlight(Some(color.clone())));
        }
        out.push((n, p));
    }
    if !problems.is_empty() {
        return Err(format!(
            "Nothing was changed. Not found after the previous entry of the same list (copy the text exactly, in reading order): {}",
            problems.join("; ")
        ));
    }
    Ok(out)
}

/// What a listener hears, what is boxed, and word counts.
fn report(n: usize, p: &Paragraph) -> String {
    // Adjacent runs that differ only in other formatting are one phrase.
    let pieces = |keep: fn(&crate::document::Run) -> bool| {
        p.runs
            .split(|r| !keep(r))
            .filter(|g| !g.is_empty())
            .map(|g| g.iter().map(|r| r.text.as_str()).collect::<String>())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
    };
    let words = |v: &[String]| {
        v.iter()
            .map(|t| t.split_whitespace().count())
            .sum::<usize>()
    };
    let heard = pieces(|r| r.highlight);
    let mut out = format!(
        "{n}: heard: {}",
        if heard.is_empty() {
            "(nothing)".into()
        } else {
            heard.join(" ")
        }
    );
    let boxed = pieces(|r| r.emphasis);
    if !boxed.is_empty() {
        out.push_str(&format!("\n  boxed: {}", boxed.join(" / ")));
    }
    out.push_str(&format!(
        "\n  words: {} underlined, {} highlighted",
        words(&pieces(|r| r.underline)),
        words(&heard)
    ));
    out
}

pub struct MarkCard;
impl AiTool for MarkCard {
    fn name(&self) -> &'static str {
        "mark_card"
    }
    fn description(&self) -> &'static str {
        "Underline, emphasise and highlight card body paragraphs in one call. Each list given replaces that marking in the paragraph; a list left out keeps it, and [] clears it. List strings in reading order, copied exactly; an underline entry may be 'first words ... last words'. Returns the highlighted words as heard; no need to re-read."
    }
    fn input_schema(&self) -> Value {
        let list = json!({"type": "array", "items": {"type": "string"}});
        json!({
            "type": "object",
            "properties": {
                "document": {"type": "string"},
                "paragraphs": {"type": "array", "minItems": 1, "items": {
                    "type": "object",
                    "properties": {
                        "paragraph": {"type": "integer", "minimum": 1},
                        "underline": list,
                        "emphasis": list,
                        "highlight": list
                    },
                    "required": ["paragraph"]
                }}
            },
            "required": ["document", "paragraphs"]
        })
    }
    fn is_edit(&self) -> bool {
        true
    }
    fn preview(&self, s: &AppState, a: &Value) -> Result<EditPreview, String> {
        let d = doc_text::resolve(s, str_arg(a, "document")?)?;
        let tab = match d {
            DocRef::Open(id) => s.ai_content_version(id).map(|v| (id, v)),
            DocRef::Closed(_) => None,
        };
        let all = doc_text::load(s, &d)?;
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for (n, p) in marked(s, &all, a)? {
            before.push(doc_text::format_paragraphs(&all, n, n));
            after.push(format!(
                "{n}{}",
                &doc_text::format_paragraphs(&[p], 1, 1)[1..]
            ));
        }
        Ok(EditPreview {
            document: doc_text::display_name(s, &d),
            before: before.join("\n"),
            after: after.join("\n"),
            tab,
        })
    }
    fn run(&self, s: &mut AppState, a: &Value) -> Result<String, String> {
        let id = super::edit::open(s, a)?;
        let all = s
            .ai_paragraphs(id)
            .ok_or("Document tab is no longer open")?;
        let new = marked(s, all, a)?;
        let out: Vec<_> = new.iter().map(|(n, p)| report(*n, p)).collect();
        s.ai_set_paragraphs(id, new)?;
        Ok(out.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str =
        "Some say there is doubt. The planet’s warming will cause extinction of the species.";

    #[test]
    fn marks_in_reading_order_replaces_and_reports_what_is_heard() {
        let mut s = AppState::ai_test_state(&[TEXT]);
        // Straight apostrophe, `...` for the sentence, and "the" must land in
        // the underlined sentence, not in "there".
        let args = json!({"document": "test", "paragraphs": [{
            "paragraph": 1,
            "underline": ["The planet's ... the species."],
            "emphasis": ["extinction"],
            "highlight": ["warm", "cause extinction", "the", "species"]
        }]});
        let shown = MarkCard.preview(&s, &args).unwrap().after;
        assert!(shown.starts_with("1 Some say") && shown.contains("=="));
        let out = MarkCard.run(&mut s, &args).unwrap();
        assert!(
            out.starts_with("1: heard: warm cause extinction the species\n  boxed: extinction"),
            "{out}"
        );
        assert!(out.ends_with("5 highlighted"), "{out}");
        let again = json!({"document": "test", "paragraphs": [
            {"paragraph": 1, "highlight": ["doubt"]}
        ]});
        assert!(MarkCard
            .run(&mut s, &again)
            .unwrap()
            .starts_with("1: heard: doubt\n  boxed: extinction\n  words: 9 underlined"));
        s.undo();
        let p = &s.ai_paragraphs(s.ai_tabs()[0].id).unwrap()[0];
        assert!(report(1, p).contains("warm cause extinction"));
    }

    #[test]
    fn one_bad_entry_changes_nothing_and_every_miss_is_named() {
        let mut s = AppState::ai_test_state(&[TEXT, "Title"]);
        let id = s.ai_tabs()[0].id;
        let args = json!({"document": "test", "paragraphs": [{
            "paragraph": 1,
            "underline": ["The planet's"],
            // "Some" is before "doubt": out of reading order.
            "highlight": ["doubt", "Some", "absent"]
        }]});
        let err = MarkCard.run(&mut s, &args).unwrap_err();
        assert!(err.contains("\"Some\", \"absent\""), "{err}");
        assert_eq!(s.ai_paragraphs(id).unwrap()[0].runs.len(), 1);
        s.ai_apply_style(id, 2, crate::state::AiStyle::Tag, None)
            .unwrap();
        let heading = json!({"document": "test", "paragraphs": [{"paragraph": 2}]});
        assert!(MarkCard.preview(&s, &heading).is_err());
    }
}
