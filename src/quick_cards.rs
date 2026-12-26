use crate::document::{NewDocStyle, Paragraph};
use crate::document_ops::{resolve_position, sync_delete_range};
use crate::docx_parser::{create_new_docx, parse_docx};
use std::path::{Path, PathBuf};

/// Quick card and profile names become file and folder names, so they must be safe as paths.
pub fn valid_name(name: &str) -> bool {
    let t = name.trim();
    !t.is_empty()
        && t.chars().count() <= 80
        && t != "."
        && t != ".."
        && !t
            .chars()
            .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
}

pub fn dir(root: &Path, profile: &str) -> PathBuf {
    root.join(profile)
}

pub fn save(
    root: &Path,
    profile: &str,
    name: &str,
    p: &[Paragraph],
    style: NewDocStyle,
) -> Result<(), String> {
    if !valid_name(profile) || !valid_name(name) {
        return Err(format!("Invalid Quick Card name: {name}"));
    }
    let d = dir(root, profile);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    create_new_docx(p, &d.join(format!("{name}.docx")), style).map_err(|e| e.to_string())
}

pub fn list(root: &Path, profile: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir(root, profile)) else {
        return vec![];
    };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "docx"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    names.sort();
    names
}

pub fn load(root: &Path, profile: &str, name: &str) -> Option<Vec<Paragraph>> {
    if !valid_name(profile) || !valid_name(name) {
        return None;
    }
    parse_docx(&dir(root, profile).join(format!("{name}.docx")))
        .ok()
        .map(|(p, _)| p)
}

/// The non-whitespace run ending at the cursor, as (byte start, word).
pub fn word_before(text_before_cursor: &str) -> Option<(usize, &str)> {
    if text_before_cursor
        .chars()
        .last()
        .is_none_or(char::is_whitespace)
    {
        return None;
    }
    let start = text_before_cursor
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    Some((start, &text_before_cursor[start..]))
}

/// Replaces the word at [word_start, word_end) with the card. Returns the new
/// paragraphs and the flat byte offset of the end of the card's last paragraph.
pub fn expand_into(
    p: &[Paragraph],
    word_start: usize,
    word_end: usize,
    card: &[Paragraph],
) -> (Vec<Paragraph>, usize) {
    let mut out = p.to_vec();
    sync_delete_range(&mut out, word_start, word_end);
    let idx = resolve_position(p, word_start).0;
    let blank = !card.is_empty() && out[idx].runs.iter().all(|r| r.text.is_empty());
    let last = if blank {
        out.splice(idx..=idx, card.iter().cloned());
        idx + card.len() - 1
    } else {
        out.splice(idx + 1..idx + 1, card.iter().cloned());
        idx + card.len()
    };
    let end = out[..last]
        .iter()
        .map(|q| q.runs.iter().map(|r| r.text.len()).sum::<usize>() + 1)
        .sum::<usize>()
        + out[last].runs.iter().map(|r| r.text.len()).sum::<usize>();
    (out, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vimbatim_qc_{}_{tag}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn para(text: &str, heading: u8) -> Paragraph {
        Paragraph {
            runs: vec![crate::document::Run {
                text: text.into(),
                ..Default::default()
            }]
            .into(),
            heading,
            ..Default::default()
        }
    }

    fn style() -> NewDocStyle {
        NewDocStyle::default()
    }

    #[test]
    fn valid_name_rejects_path_characters() {
        assert!(valid_name("Econ overview"));
        for bad in [
            "a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "", "  ", ".", "..",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn save_list_load_round_trips_a_tag_and_underlined_body() {
        let root = fresh("qc_round");
        let mut body = para("body", 0);
        body.runs[0].underline = true;
        save(
            &root,
            "Default",
            "overview",
            &[para("Tag", 4), body],
            style(),
        )
        .unwrap();
        assert_eq!(list(&root, "Default"), ["overview"]);
        let back = load(&root, "Default", "overview").unwrap();
        assert_eq!(back[0].heading, 4);
        assert!(back[1].runs[0].underline);
    }

    #[test]
    fn profiles_are_separate_folders_and_bad_names_are_refused() {
        let root = fresh("qc_profiles");
        save(&root, "Aff", "x", &[para("a", 0)], style()).unwrap();
        assert!(list(&root, "Neg").is_empty());
        assert!(save(&root, "Aff", "../evil", &[para("a", 0)], style()).is_err());
        assert!(load(&root, "Aff", "../evil").is_none());
    }

    #[test]
    fn word_before_takes_the_run_ending_at_the_cursor() {
        assert_eq!(word_before("see overview"), Some((4, "overview")));
        assert_eq!(word_before("see "), None);
        assert_eq!(word_before(""), None);
    }

    #[test]
    fn expand_into_replaces_a_blank_line_or_inserts_after_a_text_line() {
        let card = [para("Tag", 4), para("body", 0)];
        let (p, end) = expand_into(&[para("overview", 0)], 0, 8, &card);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].heading, 4);
        assert_eq!(end, "Tag\nbody".len());
        let (p, _) = expand_into(&[para("see overview", 0)], 4, 12, &card);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].runs[0].text, "see ");
    }
}
