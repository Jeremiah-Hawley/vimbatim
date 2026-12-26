use crate::{
    document::{CardStyle, Paragraph, Run, TabId},
    state::AppState,
};
use std::path::{Path, PathBuf};

/// Joins a paragraph's formatted runs into its visible text.
pub fn plain(p: &Paragraph) -> String {
    p.runs.iter().map(|r| r.text.as_str()).collect()
}
fn style(s: CardStyle) -> &'static str {
    match s {
        CardStyle::Pocket => "pocket",
        CardStyle::Hat => "hat",
        CardStyle::Block => "block",
        CardStyle::Tag => "tag",
        CardStyle::Cite => "cite",
        CardStyle::Analytic => "analytic",
        CardStyle::Undertag => "undertag",
    }
}
fn marks(r: &Run) -> (bool, bool, bool) {
    (r.bold, r.underline, r.highlight)
}
fn marked(p: &Paragraph) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < p.runs.len() {
        let f = marks(&p.runs[i]);
        let mut t = String::new();
        while i < p.runs.len() && marks(&p.runs[i]) == f {
            t.push_str(&p.runs[i].text);
            i += 1
        }
        let (b, u, h) = f;
        if h {
            out.push_str("==")
        }
        if b {
            out.push_str("**")
        }
        if u {
            out.push_str("__")
        }
        out.push_str(&t);
        if u {
            out.push_str("__")
        }
        if b {
            out.push_str("**")
        }
        if h {
            out.push_str("==")
        }
    }
    out
}
/// Formats a one-based inclusive paragraph range for agent context.
pub fn format_paragraphs(p: &[Paragraph], first: usize, last: usize) -> String {
    let a = first.max(1);
    let b = last.min(p.len());
    if a > b {
        return String::new();
    }
    (a..=b)
        .map(|n| {
            let para = &p[n - 1];
            let card = para
                .runs
                .iter()
                .find(|r| !r.text.is_empty())
                .and_then(|r| r.style);
            let s = card
                .map(|s| format!("{n} [{}] {}", style(s), plain(para)))
                .unwrap_or_else(|| format!("{n} {}", marked(para)));
            s.trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
/// `format_paragraphs` as read aloud: headings and citations whole, body
/// paragraphs as their highlighted words only, unhighlighted ones left out.
pub fn format_highlights(p: &[Paragraph], first: usize, last: usize) -> String {
    (first.max(1)..=last.min(p.len()))
        .filter_map(|n| {
            let para = &p[n - 1];
            if para.heading != 0 || para.runs.iter().any(|r| r.style.is_some()) {
                return Some(format_paragraphs(p, n, n));
            }
            let heard: Vec<&str> = para
                .runs
                .split(|r| !r.highlight)
                .flat_map(|g| g.iter().map(|r| r.text.as_str()).collect::<Vec<_>>())
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect();
            (!heard.is_empty()).then(|| format!("{n} {}", heard.join(" ")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}
/// Index at the end of the section under the one pocket, hat, block or tag
/// whose text is `heading` (quotes, dashes and outer spaces ignored).
pub fn heading_end(p: &[Paragraph], heading: &str) -> Result<usize, String> {
    let fold = |t: &str| crate::ai::tools::mark::fold(t.trim()).0;
    let want = fold(heading);
    let hits: Vec<usize> = (0..p.len())
        .filter(|&i| (1..=4).contains(&p[i].heading) && fold(&plain(&p[i])) == want)
        .collect();
    match hits[..] {
        [i] => crate::document_ops::section_end(p, i).ok_or_else(|| "Not a heading".into()),
        [] => Err(format!(
            "No heading reads \"{heading}\". Call outline_document for the exact text."
        )),
        _ => Err(format!(
            "{} headings read \"{heading}\"; use after_paragraph instead.",
            hits.len()
        )),
    }
}
/// Resolves a document to its live tab or to a workspace file on disk.
#[derive(Clone, Debug, PartialEq)]
pub enum DocRef {
    Open(TabId),
    Closed(PathBuf),
}
/// Resolves names and paths without reading stale disk data for open tabs.
pub fn resolve(state: &AppState, document: &str) -> Result<DocRef, String> {
    let name = document.trim().strip_prefix('@').unwrap_or(document.trim());
    if name.is_empty() {
        return Err("Document name is empty".into());
    }
    let tabs = state.ai_tabs();
    if let Some(t) = tabs.iter().find(|t| t.title == name) {
        return Ok(DocRef::Open(t.id));
    }
    let root = state
        .workspace()
        .working_directory
        .canonicalize()
        .map_err(|e| format!("Workspace unavailable: {e}"))?;
    let raw = Path::new(name);
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root.join(raw)
    };
    if !candidate
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("docx"))
    {
        return Err("Only .docx documents are supported".into());
    }
    let path = candidate
        .canonicalize()
        .map_err(|_| format!("Document not found: {name}"))?;
    if let Some(id) = state.ai_tab_for_path(&path) {
        return Ok(DocRef::Open(id));
    }
    if !path.starts_with(&root) {
        return Err("Document is outside the workspace".into());
    }
    if !path.is_file() {
        return Err("Document is not a file".into());
    }
    Ok(DocRef::Closed(path))
}
/// Loads the latest in-memory paragraphs or parses a closed DOCX file.
pub fn load(state: &AppState, doc: &DocRef) -> Result<Vec<Paragraph>, String> {
    match doc {
        DocRef::Open(id) => state
            .ai_paragraphs(*id)
            .map(|p| p.to_vec())
            .ok_or_else(|| "Document tab is no longer open".into()),
        DocRef::Closed(p) => crate::docx_parser::parse_docx(p)
            .map(|(p, _)| p)
            .map_err(|e| format!("Could not read {}: {e}", p.display())),
    }
}
pub fn display_name(state: &AppState, doc: &DocRef) -> String {
    match doc {
        DocRef::Open(id) => state
            .ai_tabs()
            .into_iter()
            .find(|t| t.id == *id)
            .map(|t| t.title)
            .unwrap_or_else(|| "Closed document".into()),
        DocRef::Closed(p) => p
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
}
/// Lists visible DOCX paths relative to the workspace root.
pub fn workspace_documents(root: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|ty| ty.is_symlink()) {
                continue;
            }
            let Some(n) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if n.starts_with('.') || n.starts_with("~$") {
                continue;
            }
            if p.is_dir() {
                walk(root, &p, out)
            } else if p
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("docx"))
            {
                if let Ok(rel) = p.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"))
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats_ranges_and_ignores_hidden_and_temporary_files() {
        let p = vec![
            Paragraph {
                runs: vec![Run {
                    text: "one".into(),
                    bold: true,
                    ..Run::default()
                }]
                .into(),
                ..Paragraph::default()
            },
            Paragraph {
                runs: vec![Run {
                    text: "two".into(),
                    ..Run::default()
                }]
                .into(),
                ..Paragraph::default()
            },
        ];
        assert_eq!(format_paragraphs(&p, 1, 2), "1 **one**\n2 two");
        let root = std::env::temp_dir().join(format!("vimbatim-doc-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.docx"), b"").unwrap();
        std::fs::write(root.join("~$temp.docx"), b"").unwrap();
        assert_eq!(workspace_documents(&root), vec!["sub/a.docx"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn run(text: &str) -> Run {
        Run {
            text: text.into(),
            ..Run::default()
        }
    }
    fn para(runs: Vec<Run>) -> Paragraph {
        Paragraph {
            runs: runs.into(),
            ..Paragraph::default()
        }
    }
    fn workspace(tag: &str) -> (crate::state::AppState, PathBuf) {
        let dir = crate::ai::test_dir(tag).canonicalize().unwrap();
        let mut state = crate::state::AppState::ai_test_state(&["open tab text"]);
        state.ai_test_set_workdir(dir.clone());
        (state, dir)
    }

    #[test]
    fn ranges_keep_one_based_numbers_clamp_and_join_runs() {
        let doc: Vec<_> = (1..=5).map(|n| para(vec![run(&format!("p{n}"))])).collect();
        assert_eq!(plain(&para(vec![run("a"), run("b")])), "ab");
        assert_eq!(format_paragraphs(&doc, 2, 3), "2 p2\n3 p3");
        assert_eq!(format_paragraphs(&doc, 4, 99), "4 p4\n5 p5");
        assert_eq!(format_paragraphs(&doc, 0, 1), "1 p1");
        assert_eq!(format_paragraphs(&doc, 9, 12), "");
    }

    #[test]
    fn empty_lines_and_card_styles_have_stable_text_formatting() {
        let empty = para(vec![run("")]);
        let tag = para(vec![Run {
            text: "Warming".into(),
            bold: true,
            style: Some(CardStyle::Tag),
            ..Run::default()
        }]);
        let cite = para(vec![Run {
            text: "Smith 24".into(),
            bold: true,
            style: Some(CardStyle::Cite),
            ..Run::default()
        }]);
        assert_eq!(
            format_paragraphs(
                &[para(vec![run("first")]), empty, para(vec![run("third")])],
                1,
                3
            ),
            "1 first\n2\n3 third"
        );
        assert_eq!(
            format_paragraphs(&[tag, cite], 1, 2),
            "1 [tag] Warming\n2 [cite] Smith 24"
        );
    }

    #[test]
    fn body_format_markers_merge_adjacent_runs() {
        let p = para(vec![
            run("The "),
            Run {
                text: "under".into(),
                bold: true,
                underline: true,
                ..Run::default()
            },
            Run {
                text: "lined".into(),
                bold: true,
                underline: true,
                ..Run::default()
            },
            run(" plain "),
            Run {
                text: "warm".into(),
                highlight: true,
                ..Run::default()
            },
        ]);
        assert_eq!(
            format_paragraphs(&[p], 1, 1),
            "1 The **__underlined__** plain ==warm=="
        );
    }

    #[test]
    fn resolves_open_tabs_by_title_or_at_title() {
        let (state, _) = workspace("doc-title");
        let tab = state.ai_tabs()[0].id;
        let title = state.ai_tabs()[0].title.clone();
        assert_eq!(resolve(&state, &title), Ok(DocRef::Open(tab)));
        assert_eq!(resolve(&state, &format!("@{title}")), Ok(DocRef::Open(tab)));
    }

    #[test]
    fn resolves_closed_relative_and_absolute_workspace_files() {
        let (state, dir) = workspace("doc-path");
        std::fs::create_dir_all(dir.join("Aff")).unwrap();
        let file = dir.join("Aff/1AC.docx");
        std::fs::write(&file, b"not parsed here").unwrap();
        assert_eq!(
            resolve(&state, "Aff/1AC.docx"),
            Ok(DocRef::Closed(file.clone()))
        );
        assert_eq!(
            resolve(&state, file.to_str().unwrap()),
            Ok(DocRef::Closed(file))
        );
    }

    #[test]
    fn open_tab_path_wins_and_may_be_outside_workspace() {
        let (mut state, dir) = workspace("doc-open-path");
        let file = dir.join("Open.docx");
        std::fs::write(&file, b"x").unwrap();
        let id = state.ai_tabs()[0].id;
        state.ai_test_set_path(id, file.clone());
        assert_eq!(resolve(&state, "Open.docx"), Ok(DocRef::Open(id)));
        let outside = crate::ai::test_dir("doc-outside-tab")
            .canonicalize()
            .unwrap()
            .join("Outside.docx");
        std::fs::write(&outside, b"x").unwrap();
        state.ai_test_set_path(id, outside.clone());
        assert_eq!(
            resolve(&state, outside.to_str().unwrap()),
            Ok(DocRef::Open(id))
        );
    }

    #[cfg(unix)]
    #[test]
    fn canonical_paths_resolve_to_the_existing_open_tab() {
        let (mut state, dir) = workspace("doc-canonical-open");
        let real = dir.join("real.docx");
        let link = dir.join("sub/link.docx");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::write(&real, b"x").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let id = state.ai_tabs()[0].id;
        state.ai_test_set_path(id, link);
        assert_eq!(
            resolve(&state, real.to_str().unwrap()),
            Ok(DocRef::Open(id))
        );
    }

    #[test]
    fn display_names_use_tab_titles_and_closed_file_names() {
        let (state, dir) = workspace("doc-display");
        let id = state.ai_tabs()[0].id;
        assert_eq!(
            display_name(&state, &DocRef::Open(id)),
            state.ai_tabs()[0].title
        );
        let file = dir.join("Aff.docx");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(display_name(&state, &DocRef::Closed(file)), "Aff.docx");
    }

    #[test]
    fn rejects_workspace_escape_bad_extension_missing_and_empty_names() {
        let (state, dir) = workspace("doc-reject");
        let outside = crate::ai::test_dir("doc-reject-outside")
            .canonicalize()
            .unwrap()
            .join("secret.docx");
        std::fs::write(&outside, b"x").unwrap();
        assert!(resolve(&state, outside.to_str().unwrap())
            .unwrap_err()
            .contains("outside"));
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        assert!(resolve(&state, "notes.txt")
            .unwrap_err()
            .contains("Only .docx"));
        assert!(resolve(&state, "missing.docx").is_err());
        assert!(resolve(&state, "  ").is_err());
        assert!(resolve(&state, "@").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinks_that_escape_the_workspace() {
        let (state, dir) = workspace("doc-symlink");
        let outside = crate::ai::test_dir("doc-symlink-outside")
            .canonicalize()
            .unwrap()
            .join("secret.docx");
        std::fs::write(&outside, b"x").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link.docx")).unwrap();
        assert!(resolve(&state, "link.docx")
            .unwrap_err()
            .contains("outside"));
    }

    #[test]
    fn workspace_listing_is_relative_sorted_and_skips_hidden_and_word_lock_files() {
        let dir = crate::ai::test_dir("doc-list");
        for name in [
            "b.docx",
            "a.DOCX",
            "notes.txt",
            "Neg/1NC.docx",
            ".git/x.docx",
            "~$lock.docx",
        ] {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"").unwrap();
        }
        assert_eq!(
            workspace_documents(&dir),
            vec!["Neg/1NC.docx", "a.DOCX", "b.docx"]
        );
        assert!(workspace_documents(&dir.join("missing")).is_empty());
    }

    #[test]
    fn load_uses_open_tab_memory_and_reports_bad_docx() {
        let (state, dir) = workspace("doc-load");
        let id = state.ai_tabs()[0].id;
        assert_eq!(
            plain(&load(&state, &DocRef::Open(id)).unwrap()[0]),
            "open tab text"
        );
        let junk = dir.join("junk.docx");
        std::fs::write(&junk, b"not a zip").unwrap();
        assert!(load(&state, &DocRef::Closed(junk)).is_err());
    }
}
