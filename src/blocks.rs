//! Insert Block: finds the files in the user's block groups and turns a typed `group/file/block`
//! path into palette rows.

use crate::command_palette::fuzzy_score;
use crate::file_safety::{disk_stamp, DiskStamp};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One line of the group list: a `.docx` file or a folder of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub group: Option<String>,
    /// The name to show instead of the file's own. Never set on a folder.
    pub alias: Option<String>,
    pub path: PathBuf,
}

/// Lines are `group = path`, `group/alias = path`, `/alias = path`, or a bare path.
pub fn parse_entries(text: &str, home: Option<&Path>) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        // Otherwise the `=` is part of a path.
        let is_name = |n: &str| {
            !n.contains('\\') && !n.trim().starts_with('~') && n.matches('/').count() <= 1
        };
        let (name, path) = match line.split_once('=') {
            Some((n, p)) if is_name(n) && !p.trim().is_empty() => (n, p.trim()),
            _ => ("", line),
        };
        let (group, alias) = split_name(name);
        let known = out.iter().filter_map(|e| e.group.as_ref());
        let group = group.map(|g| {
            let mut same = known.filter(|k| same_name(k, &g));
            same.next().cloned().unwrap_or(g)
        });
        let path = match (path.strip_prefix("~/").or(path.strip_prefix("~\\")), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(path),
        };
        match out.iter_mut().find(|e| e.group == group && e.path == path) {
            Some(same) => same.alias = same.alias.take().or(alias),
            None => out.push(Entry { group, alias, path }),
        }
    }
    out
}

/// Also true of a folder that has gone missing.
pub fn is_folder(path: &Path) -> bool {
    let docx = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("docx"));
    path.is_dir() || !docx
}

/// `group`, `group/alias` or `/alias`.
fn split_name(name: &str) -> (Option<String>, Option<String>) {
    let (group, alias) = name.split_once('/').unwrap_or((name, ""));
    let part = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    (part(group), part(alias))
}

/// The entry for `path` under a typed `group` or `group/alias`, or why there can't be one.
pub fn named_entry(name: &str, path: &Path) -> Result<Entry, String> {
    let (group, alias) = split_name(name);
    let bad = name.contains(['\\', '=', ';']) || name.matches('/').count() > 1;
    if bad || name.trim().starts_with('~') {
        return Err(
            "Type a group, or group/name. Names can't contain / \\ = ; or start with ~".into(),
        );
    }
    if group.is_none() && alias.is_none() {
        return Err("Type a group, or group/name".into());
    }
    if alias.is_some() && is_folder(path) {
        return Err("A folder's files keep their own names; type only a group".into());
    }
    // Entries are saved on one line, split by `;`.
    if path.to_string_lossy().contains([';', '\n']) {
        return Err("That path contains a ; and can't be saved in a group".into());
    }
    let own_name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    Ok(Entry {
        group,
        alias: alias.filter(|a| Some(a) != own_name.as_ref()),
        path: path.to_path_buf(),
    })
}

/// What `parse_entries` reads back.
pub fn entries_text(entries: &[Entry], home: Option<&Path>) -> String {
    let lines = entries.iter().map(|e| {
        let path = match home.and_then(|h| e.path.strip_prefix(h).ok()) {
            Some(rest) => format!("~/{}", rest.display()),
            None => e.path.display().to_string(),
        };
        let group = e.group.as_deref().unwrap_or_default();
        match &e.alias {
            Some(alias) => format!("{group}/{alias} = {path}"),
            None if group.is_empty() => path,
            None => format!("{group} = {path}"),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

impl Entry {
    /// What the user edits to rename or move it; `named_entry` reads it back.
    pub fn name(&self) -> String {
        let group = self.group.as_deref().unwrap_or_default();
        if is_folder(&self.path) {
            return group.to_string();
        }
        let own_name = self.path.file_stem().unwrap_or_default().to_string_lossy();
        format!("{group}/{}", self.alias.as_deref().unwrap_or(&own_name))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outline {
    Reading,
    /// Listed, but nothing can be inserted from it.
    Problem(&'static str),
    /// `(paragraph index, level 1-4, text)`
    Ready(Arc<Vec<(usize, u8, String)>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockFile {
    pub group: Option<String>,
    /// Unique within its group, and never contains `/`.
    pub name: String,
    pub path: PathBuf,
    pub stamp: Option<DiskStamp>,
    pub outline: Outline,
}

/// Lists every file the entries name. Reads folders, so keep it off the UI thread.
pub fn find_files(entries: &[Entry]) -> Vec<BlockFile> {
    let mut out: Vec<BlockFile> = Vec::new();
    for entry in entries {
        let mut paths = Vec::new();
        let mut problem = None;
        if entry.path.is_dir() {
            docx_under(&entry.path, &mut paths);
            if paths.is_empty() {
                problem = Some("no .docx files here");
            }
        } else if !entry.path.is_file() {
            problem = Some("not found");
        }
        if paths.is_empty() {
            paths.push(entry.path.clone());
        }
        for path in paths {
            if !out.iter().any(|f| f.group == entry.group && f.path == path) {
                out.push(BlockFile {
                    group: entry.group.clone(),
                    name: String::new(),
                    stamp: disk_stamp(&path),
                    path,
                    outline: problem.map_or(Outline::Reading, Outline::Problem),
                });
            }
        }
    }
    // A file can't share a name with a group: `name/` would be ambiguous.
    let groups = entries.iter().filter_map(|e| e.group.as_deref());
    let mut taken: HashSet<_> = groups.map(|g| (None, g.to_lowercase())).collect();
    let mut name = |f: &mut BlockFile, wanted: &str| {
        let parent = f.path.parent().and_then(Path::file_name);
        let parent = parent.unwrap_or_default().to_string_lossy();
        let more = (2..).map(|n| format!("{wanted} ({parent} {n})"));
        let names = [wanted.to_string(), format!("{wanted} ({parent})")];
        f.name = names
            .into_iter()
            .chain(more)
            .map(|n| n.replace('/', "-"))
            .find(|n| taken.insert((f.group.clone(), n.to_lowercase())))
            .expect("the names never run out");
    };
    // The names the user chose come first. One can be for a file that a folder brought in.
    for entry in entries {
        let mut files = out.iter_mut();
        let file = files.find(|f| f.group == entry.group && f.path == entry.path);
        if let (Some(f), Some(alias)) = (file, &entry.alias) {
            name(f, alias);
        }
    }
    for f in out.iter_mut().filter(|f| f.name.is_empty()) {
        let stem = f.path.file_stem().unwrap_or_default().to_string_lossy();
        let stem = stem.into_owned();
        name(f, &stem);
    }
    out
}

/// Skips hidden files and Word's `~$` lock files, and doesn't follow links to folders (loops).
fn docx_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.starts_with('.') || name.starts_with("~$") {
            continue;
        }
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            docx_under(&path, out);
        } else if name.ends_with(".docx") && path.is_file() {
            out.push(path);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    /// The query becomes this.
    Complete(String),
    /// `heading` is the paragraph index and text of the block; `None` is the entire file.
    Insert {
        path: PathBuf,
        heading: Option<(usize, String)>,
    },
    /// Only tells the user something.
    Nothing,
}

/// What renaming or removing a row acts on.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Group(String),
    File {
        group: Option<String>,
        name: String,
        path: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub pick: Pick,
    /// Set on group and file rows.
    pub target: Option<Target>,
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// How much of the path is settled, and what's typed after it.
enum Level<'a> {
    Top,
    Group(&'a str),
    File(&'a BlockFile),
}

fn level<'a, 'q>(files: &'a [BlockFile], query: &'q str) -> (Level<'a>, &'q str) {
    let file_in = |group: Option<&str>, q: &'q str| {
        let (name, rest) = q.split_once('/')?;
        let mut files = files.iter();
        let f = files.find(|f| f.group.as_deref() == group && same_name(&f.name, name))?;
        Some((Level::File(f), rest))
    };
    if let Some((name, rest)) = query.split_once('/') {
        let mut groups = files.iter().filter_map(|f| f.group.as_deref());
        if let Some(group) = groups.find(|g| same_name(g, name)) {
            return file_in(Some(group), rest).unwrap_or((Level::Group(group), rest));
        }
    }
    file_in(None, query).unwrap_or((Level::Top, query))
}

fn file_path(f: &BlockFile) -> String {
    match &f.group {
        Some(g) => format!("{g}/{}", f.name),
        None => f.name.clone(),
    }
}

/// Every word has to match one of `parts`; `None` when one doesn't.
fn score(words: &[&str], parts: &[&str]) -> Option<i32> {
    let best = |w: &&str| parts.iter().filter_map(|p| fuzzy_score(w, p)).max();
    words.iter().map(best).sum()
}

const KINDS: [&str; 4] = ["Pocket", "Hat", "Block", "Tag"];

/// Best match first; equal matches keep group, file, then block order, and document order.
pub fn rows(files: &[BlockFile], query: &str) -> Vec<Row> {
    let (level, rest) = level(files, query);
    let words: Vec<&str> = rest
        .split(|c: char| c.is_whitespace() || c == '/')
        .filter(|w| !w.is_empty())
        .collect();
    if let Level::File(f) = level {
        return file_rows(f, &words, rest);
    }
    let group = match level {
        Level::Group(g) => Some(g),
        _ => None,
    };
    // (score, 0 group / 1 file / 2 block, row)
    let mut hits: Vec<(i32, u8, Row)> = Vec::new();
    let mut seen = HashSet::new();
    for f in files {
        if group.is_some() && f.group.as_deref() != group {
            continue;
        }
        if let (None, Some(g)) = (group, &f.group) {
            if seen.insert(g.as_str()) {
                let n = files.iter().filter(|f| f.group.as_ref() == Some(g)).count();
                if let Some(s) = score(&words, &[g]) {
                    let row = Row {
                        label: format!("{g}/"),
                        detail: format!("{n} file{}", if n == 1 { "" } else { "s" }),
                        pick: Pick::Complete(format!("{g}/")),
                        target: Some(Target::Group(g.clone())),
                    };
                    hits.push((s, 0, row));
                }
            }
            if words.is_empty() {
                continue;
            }
        }
        let path = file_path(f);
        let in_group = f.group.as_deref().filter(|_| group.is_none());
        let mut parts = vec![f.name.as_str()];
        parts.extend(in_group);
        if let Some(s) = score(&words, &parts) {
            let detail = match &f.outline {
                Outline::Reading => "Reading\u{2026}".to_string(),
                Outline::Problem(why) => why.to_string(),
                Outline::Ready(_) => in_group.unwrap_or("File").to_string(),
            };
            let pick = match f.outline {
                Outline::Problem(_) => Pick::Nothing,
                _ => Pick::Complete(format!("{path}/")),
            };
            let label = format!("{}/", f.name);
            hits.push((
                s,
                1,
                Row {
                    label,
                    detail,
                    pick,
                    target: Some(Target::File {
                        group: f.group.clone(),
                        name: f.name.clone(),
                        path: f.path.clone(),
                    }),
                },
            ));
        }
        let Outline::Ready(headings) = &f.outline else {
            continue;
        };
        if words.is_empty() {
            continue;
        }
        for (i, _, text) in headings.iter() {
            parts.push(text);
            let hit = score(&words, &parts);
            parts.pop();
            if let (Some(s), false) = (hit, text.trim().is_empty()) {
                hits.push((s, 2, block_row(f, *i, text, path.clone(), 0)));
            }
        }
    }
    hits.sort_by_key(|(s, kind, _)| (std::cmp::Reverse(*s), *kind));
    hits.into_iter().map(|(_, _, row)| row).collect()
}

fn block_row(f: &BlockFile, index: usize, text: &str, detail: String, indent: usize) -> Row {
    Row {
        label: format!("{}{}", "    ".repeat(indent), text.trim()),
        detail,
        pick: Pick::Insert {
            path: f.path.clone(),
            heading: Some((index, text.to_string())),
        },
        target: None,
    }
}

fn note(label: &str) -> Row {
    Row {
        label: label.to_string(),
        detail: String::new(),
        pick: Pick::Nothing,
        target: None,
    }
}

fn file_rows(f: &BlockFile, words: &[&str], rest: &str) -> Vec<Row> {
    let headings = match &f.outline {
        Outline::Reading => return vec![note("Reading\u{2026}")],
        Outline::Problem(why) => return vec![note(why)],
        Outline::Ready(headings) => headings,
    };
    let mut hits: Vec<(i32, Row)> = Vec::new();
    for (i, lvl, text) in headings.iter().filter(|(_, _, t)| !t.trim().is_empty()) {
        if let Some(s) = score(words, &[text]) {
            let kind = usize::from(*lvl).clamp(1, 4) - 1;
            // The outline only reads as one while it is complete.
            let indent = if words.is_empty() { kind } else { 0 };
            hits.push((s, block_row(f, *i, text, KINDS[kind].into(), indent)));
        }
    }
    hits.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let mut out: Vec<Row> = hits.into_iter().map(|(_, row)| row).collect();
    // Never the first row unless its name is typed: Enter would dump the whole file.
    let typed = rest.trim().to_lowercase();
    if out.is_empty() && typed.is_empty() {
        out.push(note("No headings in this file"));
    }
    if "entire file".starts_with(&typed) {
        out.push(Row {
            label: "Entire file".into(),
            detail: String::new(),
            pick: Pick::Insert {
                path: f.path.clone(),
                heading: None,
            },
            target: None,
        });
    }
    out
}

/// What typing `/` turns the query into: the best group or file for this level. `None` when the
/// slash is part of the search: after one letter (`A/T`), or anywhere inside a file.
pub fn accept_slash(files: &[BlockFile], query: &str) -> Option<String> {
    let (_, rest) = level(files, query);
    if rest.chars().count() < 2 {
        return None;
    }
    rows(files, query).into_iter().find_map(|r| match r.pick {
        Pick::Complete(q) => Some(q),
        _ => None,
    })
}

/// Backspace: one character, or a whole level right after its `/`.
pub fn step_back(files: &[BlockFile], query: &str) -> String {
    let (level, rest) = level(files, query);
    if !rest.is_empty() || matches!(level, Level::Top) {
        let mut q = query.to_string();
        q.pop();
        return q;
    }
    match level {
        Level::File(f) => f.group.as_ref().map_or(String::new(), |g| format!("{g}/")),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(group: Option<&str>, name: &str, headings: &[(u8, &str)]) -> BlockFile {
        let headings = headings.iter().enumerate();
        BlockFile {
            group: group.map(Into::into),
            name: name.into(),
            path: format!("/d/{name}.docx").into(),
            stamp: None,
            outline: Outline::Ready(Arc::new(
                headings.map(|(i, (l, t))| (i, *l, t.to_string())).collect(),
            )),
        }
    }

    fn files() -> Vec<BlockFile> {
        let condo = [
            (2, "Condo bad"),
            (3, "No infinite prep"),
            (3, "A/T Research tradeoff"),
        ];
        vec![
            file(Some("Theory"), "Condo", &condo),
            file(Some("Theory"), "ASPEC", &[(3, "No infringement")]),
            file(Some("1AR"), "Case", &[(3, "Extend")]),
            file(None, "Old", &[(3, "Loose")]),
        ]
    }

    fn labels(query: &str) -> Vec<String> {
        let rows = rows(&files(), query);
        rows.into_iter().map(|r| r.label).collect()
    }

    fn complete(query: &str) -> Pick {
        rows(&files(), query).remove(0).pick
    }

    #[test]
    fn entries_read_groups_bare_paths_home_and_windows_paths() {
        let text = "theory = ~/a.docx\nTHEORY= /b\n\n/old/x=y.docx\n1ar = C:\\D\\c.docx\nC:\\e=f.docx\ntheory = ~/a.docx";
        let entry = |g: Option<&str>, p: &str| Entry {
            group: g.map(Into::into),
            alias: None,
            path: p.into(),
        };
        assert_eq!(
            parse_entries(text, Some(Path::new("/home/me"))),
            [
                entry(Some("theory"), "/home/me/a.docx"),
                entry(Some("theory"), "/b"),
                entry(None, "/old/x=y.docx"),
                entry(Some("1ar"), "C:\\D\\c.docx"),
                entry(None, "C:\\e=f.docx"),
            ]
        );
    }

    #[test]
    fn names_are_checked_and_read_back_as_the_same_entry() {
        let home = Some(Path::new("/home/me"));
        let named = |name: &str, path: &str| named_entry(name, Path::new(path));
        let entries = [
            named(" 1ar ", "/home/me/Drop box/1AR").unwrap(),
            named("theory/condo", "/home/me/Condo FINAL v2.docx").unwrap(),
            named("/loose", "/x/y.docx").unwrap(),
        ];
        let text = entries_text(&entries, home);
        assert_eq!(
            text,
            "1ar = ~/Drop box/1AR\ntheory/condo = ~/Condo FINAL v2.docx\n/loose = /x/y.docx"
        );
        assert_eq!(parse_entries(&text, home), entries);
        assert_eq!(entries[1].name(), "theory/condo");
        // A file's own name isn't an alias.
        assert_eq!(named("g/Condo", "/Condo.docx").unwrap().alias, None);
        for bad in ["", " / ", "a/b/c", "a=b", "a;b", "~a"] {
            assert!(named(bad, "/x").is_err(), "{bad}");
        }
        assert!(named("a", "/x;y").is_err());
        assert!(named("a/b", "/gone/1AR").is_err(), "a folder has no alias");
    }

    #[test]
    fn an_alias_replaces_the_file_name_even_inside_a_group_folder() {
        let dir = std::env::temp_dir().join(format!("vimbatim_alias_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["A.docx", "B v3 FINAL.docx"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let d = dir.display();
        let list = format!("g = {d}\ng/a = {d}/B v3 FINAL.docx");
        let found = find_files(&parse_entries(&list, None));
        let names: Vec<_> = found.iter().map(|f| f.name.as_str()).collect();
        let folder = dir.file_name().unwrap().to_string_lossy();
        assert_eq!(names, [format!("A ({folder})").as_str(), "a"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folders_expand_and_every_file_gets_its_own_name() {
        let dir = std::env::temp_dir().join(format!("vimbatim_blocks_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Aff/sub")).unwrap();
        std::fs::create_dir_all(dir.join("Neg")).unwrap();
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        for f in ["Aff/sub/Condo.docx", "Neg/condo.DOCX", "Neg/g.docx"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        for f in ["Aff/~$Condo.docx", "Aff/.x.docx", "Aff/a.txt"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let d = dir.display();
        let list =
            format!("g = {d}/Aff\ng = {d}/Neg\ng = {d}/gone.docx\ng = {d}/empty\n{d}/Neg/g.docx");
        let found = find_files(&parse_entries(&list, None));
        let names: Vec<_> = found.iter().map(|f| f.name.as_str()).collect();
        // The last one is ungrouped and would otherwise read as the group `g`.
        assert_eq!(
            names,
            ["Condo", "condo (Neg)", "g", "gone", "empty", "g (Neg)"]
        );
        assert_eq!(found[3].outline, Outline::Problem("not found"));
        assert_eq!(found[4].outline, Outline::Problem("no .docx files here"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_level_completes_into_the_next() {
        assert_eq!(labels(""), ["Theory/", "1AR/", "Old/"]);
        assert_eq!(complete("the"), Pick::Complete("Theory/".into()));
        assert_eq!(labels("theory/"), ["Condo/", "ASPEC/"]);
        assert_eq!(
            complete("theory/con"),
            Pick::Complete("Theory/Condo/".into())
        );
        let Pick::Insert { path, heading } = complete("theory/condo/no inf") else {
            panic!()
        };
        assert_eq!(path, Path::new("/d/Condo.docx"));
        assert_eq!(heading, Some((1, "No infinite prep".into())));
    }

    #[test]
    fn levels_can_be_skipped() {
        assert_eq!(labels("condo no inf"), ["No infinite prep"]);
        assert_eq!(labels("condo")[0], "Condo/");
        assert_eq!(labels("1ar ext"), ["Extend"]);
        assert_eq!(labels("a/t research"), ["A/T Research tradeoff"]);
    }

    #[test]
    fn a_file_lists_its_outline_with_the_entire_file_last() {
        let all = [
            "    Condo bad",
            "        No infinite prep",
            "        A/T Research tradeoff",
            "Entire file",
        ];
        assert_eq!(labels("theory/condo/"), all);
        assert_eq!(labels("theory/condo/a/t"), ["A/T Research tradeoff"]);
        assert_eq!(labels("theory/condo/zzz"), [""; 0]);
        // A file with no headings doesn't offer the whole file first either.
        let empty = [file(None, "E", &[])];
        assert_eq!(rows(&empty, "e/")[0].pick, Pick::Nothing);
    }

    #[test]
    fn problem_files_are_listed_but_cannot_be_picked() {
        let mut gone = file(Some("g"), "Gone", &[]);
        gone.outline = Outline::Problem("not found");
        let row = rows(&[gone], "g/").remove(0);
        assert_eq!(
            (row.detail.as_str(), row.pick),
            ("not found", Pick::Nothing)
        );
    }

    #[test]
    fn slash_accepts_the_best_match_and_backspace_undoes_it() {
        let f = files();
        assert_eq!(accept_slash(&f, "the").as_deref(), Some("Theory/"));
        assert_eq!(
            accept_slash(&f, "Theory/co").as_deref(),
            Some("Theory/Condo/")
        );
        assert_eq!(accept_slash(&f, "Theory/Condo/a"), None);
        assert_eq!(accept_slash(&f, "zzz"), None);
        assert_eq!(accept_slash(&f, "a"), None); // on the way to "a/t"
        assert_eq!(step_back(&f, "Theory/Condo/a"), "Theory/Condo/");
        assert_eq!(step_back(&f, "Theory/Condo/"), "Theory/");
        assert_eq!(step_back(&f, "Theory/"), "");
        assert_eq!(step_back(&f, "Old/"), "");
        assert_eq!(step_back(&f, "zz"), "z");
    }
}
