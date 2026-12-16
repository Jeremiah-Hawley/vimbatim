use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub type DiskStamp = (SystemTime, u64);

pub fn disk_stamp(path: &Path) -> Option<DiskStamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

pub fn is_conflict(opened: Option<DiskStamp>, now: Option<DiskStamp>) -> bool {
    matches!((opened, now), (Some(a), Some(b)) if a != b)
}

pub fn conflict_copy_path(path: &Path, date: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let dir = path.parent().unwrap_or(Path::new(""));
    let mut n = 1;
    loop {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" {n}")
        };
        let p = dir.join(format!("{stem} (conflicted copy {date}{suffix}).docx"));
        if !exists(&p) {
            return p;
        }
        n += 1;
    }
}

pub fn needs_autosave(
    has_path: bool,
    modified: bool,
    saving: bool,
    last_edit: Option<Instant>,
    now: Instant,
    every: Duration,
) -> bool {
    if every.is_zero() || !has_path || !modified || saving {
        return false;
    }
    last_edit.is_some_and(|t| now.saturating_duration_since(t) >= every)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    })
}

pub fn versions_dir(root: &Path, path: &Path) -> PathBuf {
    root.join(format!(
        "{:016x}",
        fnv1a(path.as_os_str().as_encoded_bytes())
    ))
}

pub fn snapshot_version(root: &Path, path: &Path, stamp: &str) -> std::io::Result<()> {
    if path.exists() {
        let dir = versions_dir(root, path);
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(path, dir.join(format!("{stamp}.docx")))?;
    }
    Ok(())
}

pub fn prune_versions(root: &Path, dir: &Path, keep: usize) -> std::io::Result<()> {
    if !dir.starts_with(root) {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "docx"))
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    for p in files.into_iter().skip(keep) {
        std::fs::remove_file(p)?;
    }
    Ok(())
}

pub fn list_versions(root: &Path, path: &Path) -> Vec<(PathBuf, SystemTime)> {
    let Ok(entries) = std::fs::read_dir(versions_dir(root, path)) else {
        return vec![];
    };
    let mut out: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "docx"))
        .filter_map(|p| {
            let t = std::fs::metadata(&p).ok()?.modified().ok()?;
            Some((p, t))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

pub fn version_title(original_title: &str, stamp: &str) -> String {
    let base = original_title
        .strip_suffix(".docx")
        .unwrap_or(original_title);
    format!("{base} (version {})", version_when(stamp))
}

/// `20261215-140300` -> `2026-12-15 14:03`; anything else is returned as is.
pub fn version_when(stamp: &str) -> String {
    let well_formed = stamp.len() == 15
        && stamp.bytes().enumerate().all(|(i, c)| {
            if i == 8 {
                c == b'-'
            } else {
                c.is_ascii_digit()
            }
        });
    if well_formed {
        format!(
            "{}-{}-{} {}:{}",
            &stamp[0..4],
            &stamp[4..6],
            &stamp[6..8],
            &stamp[9..11],
            &stamp[11..13]
        )
    } else {
        stamp.to_string()
    }
}

// ponytail: paths containing a newline would break the line format; none in practice.
pub fn write_session(paths: &[PathBuf], active: usize) -> String {
    let mut out = format!("active={active}");
    for p in paths {
        out.push('\n');
        out.push_str(&p.to_string_lossy());
    }
    out
}

pub fn read_session(s: &str) -> (Vec<PathBuf>, usize) {
    let mut lines = s.lines();
    let active = match lines
        .next()
        .and_then(|l| l.strip_prefix("active="))
        .and_then(|n| n.trim().parse::<usize>().ok())
    {
        Some(n) => n,
        None => return (vec![], 0),
    };
    let paths: Vec<PathBuf> = lines
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .collect();
    let active = active.min(paths.len().saturating_sub(1));
    (paths, active)
}

pub fn salvage_text(raw_zip: &[u8]) -> Option<Vec<String>> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(raw_zip)).ok()?;
    let mut bytes = Vec::new();
    zip.by_name("word/document.xml")
        .ok()?
        .read_to_end(&mut bytes)
        .ok()?;
    let xml = String::from_utf8_lossy(&bytes);
    let re = regex::Regex::new(r"<w:t(?: [^>]*)?>([^<]*)</w:t>").ok()?;
    let mut paras: Vec<String> = xml
        .split("</w:p>")
        .map(|p| {
            re.captures_iter(p)
                .map(|c| {
                    c[1].replace("&lt;", "<")
                        .replace("&gt;", ">")
                        .replace("&quot;", "\"")
                        .replace("&apos;", "'")
                        .replace("&amp;", "&")
                })
                .collect::<String>()
        })
        .collect();
    // Only the unterminated tail piece is dropped; a real empty paragraph before it stays.
    if paras.last().is_some_and(|p| p.is_empty()) {
        paras.pop();
    }
    Some(paras)
}

/// Snapshots `path` before it is overwritten and prunes to `keep`. Best-effort:
/// a failed snapshot is logged and never blocks the save.
pub fn snapshot_before_save(root: &Path, path: &Path, keep: usize) {
    // Unchanged since the newest version (e.g. a retried save): keep history as is.
    let newest = list_versions(root, path).into_iter().next();
    if newest.is_some_and(|(v, _)| std::fs::read(v).ok() == std::fs::read(path).ok()) {
        return;
    }
    let stamp = jiff::Zoned::now().strftime("%Y%m%d-%H%M%S").to_string();
    let r = snapshot_version(root, path, &stamp)
        .and_then(|()| prune_versions(root, &versions_dir(root, path), keep));
    if let Err(e) = r {
        crate::state::log_line(&format!("[versions] {e}"));
    }
}

/// `.docx` files directly in `dir` (not recursive) that are not in `seen` and
/// whose names do not start with `~$` (Word lock files), sorted by name. A
/// missing or unreadable `dir` gives an empty list.
pub fn new_docx_files(dir: &Path, seen: &HashSet<PathBuf>) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("docx"))
        })
        .filter(|p| !seen.contains(p))
        .filter(|p| {
            !p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("~$"))
        })
        .collect();
    out.sort();
    out
}

/// `.docx` files directly in `dir`, skipping Word lock files, sorted by name.
pub fn docx_files_in(dir: &Path) -> Vec<PathBuf> {
    new_docx_files(dir, &HashSet::new())
}

/// Where a bulk-cleaned copy of `file` goes: `dir/cleaned/<file name>`.
pub fn cleaned_path(dir: &Path, file: &Path) -> PathBuf {
    dir.join("cleaned")
        .join(file.file_name().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn conflict_copy_path_uses_dropboxs_pattern_and_counts_up() {
        let none = |_: &Path| false;
        assert_eq!(
            conflict_copy_path(Path::new("/d/Aff.docx"), "2026-12-15", none),
            Path::new("/d/Aff (conflicted copy 2026-12-15).docx")
        );
        let first_taken = |p: &Path| p.to_string_lossy().ends_with("2026-12-15).docx");
        assert_eq!(
            conflict_copy_path(Path::new("/d/Aff.docx"), "2026-12-15", first_taken),
            Path::new("/d/Aff (conflicted copy 2026-12-15 2).docx")
        );
    }

    #[test]
    fn is_conflict_compares_time_and_length_and_ignores_missing_files() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let a = Some((t, 10));
        assert!(!is_conflict(a, a));
        assert!(is_conflict(a, Some((t + Duration::from_secs(5), 10))));
        assert!(is_conflict(a, Some((t, 11)))); // same time, new length
        assert!(!is_conflict(a, None)); // deleted: recreate, no conflict
        assert!(!is_conflict(None, a)); // never stamped
    }

    #[test]
    fn disk_stamp_reads_a_real_file_and_none_for_a_missing_one() {
        let p = std::env::temp_dir().join(format!("vimbatim-stamp-{}.txt", std::process::id()));
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(disk_stamp(&p).unwrap().1, 3);
        std::fs::remove_file(&p).unwrap();
        assert!(disk_stamp(&p).is_none());
    }

    #[test]
    fn needs_autosave_waits_for_idle_time() {
        let now = Instant::now();
        let every = Duration::from_secs(30);
        let edited = |s: u64| Some(now - Duration::from_secs(s));
        assert!(!needs_autosave(true, true, false, edited(10), now, every));
        assert!(needs_autosave(true, true, false, edited(31), now, every));
        assert!(!needs_autosave(false, true, false, edited(99), now, every)); // no path
        assert!(!needs_autosave(true, false, false, edited(99), now, every)); // unmodified
        assert!(!needs_autosave(true, true, true, edited(99), now, every)); // mid-save
        assert!(!needs_autosave(
            true,
            true,
            false,
            edited(99),
            now,
            Duration::ZERO
        )); // off
        assert!(!needs_autosave(true, true, false, None, now, every));
    }

    fn fresh(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vimbatim-{}-{tag}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn versions_dir_is_stable_per_path_and_differs_between_paths() {
        let root = Path::new("/v");
        let a = versions_dir(root, Path::new("/d/Aff.docx"));
        assert_eq!(a, versions_dir(root, Path::new("/d/Aff.docx")));
        assert_ne!(a, versions_dir(root, Path::new("/d/Neg.docx")));
        assert_eq!(a.file_name().unwrap().len(), 16);
    }

    #[test]
    fn snapshot_copies_an_existing_file_and_skips_a_missing_one() {
        let root = fresh("versions_snap");
        let file = root.join("Aff.docx");
        snapshot_version(&root, &file, "20261215-140000").unwrap(); // first save: nothing yet
        assert!(list_versions(&root, &file).is_empty());
        std::fs::write(&file, b"one").unwrap();
        snapshot_version(&root, &file, "20261215-140001").unwrap();
        snapshot_version(&root, &file, "20261215-140002").unwrap();
        let v = list_versions(&root, &file);
        assert_eq!(v.len(), 2);
        assert!(v[0].0.to_string_lossy().contains("140002")); // newest first
    }

    #[test]
    fn prune_keeps_the_newest_and_refuses_outside_the_root() {
        let root = fresh("versions_prune");
        let file = root.join("Aff.docx");
        std::fs::write(&file, b"x").unwrap();
        for s in ["20261215-140001", "20261215-140002", "20261215-140003"] {
            snapshot_version(&root, &file, s).unwrap();
        }
        let dir = versions_dir(&root, &file);
        prune_versions(&root, &dir, 2).unwrap();
        let names: Vec<String> = list_versions(&root, &file)
            .iter()
            .map(|(p, _)| p.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["20261215-140003", "20261215-140002"]);
        assert!(prune_versions(&root, &std::env::temp_dir(), 0).is_err());
    }

    #[test]
    fn version_title_formats_the_stamp() {
        assert_eq!(
            version_title("Aff.docx", "20261215-140300"),
            "Aff (version 2026-12-15 14:03)"
        );
        assert_eq!(version_title("Aff", "junk"), "Aff (version junk)");
    }

    #[test]
    fn session_round_trips_and_garbage_gives_empty() {
        let paths = vec![PathBuf::from("/a/one.docx"), PathBuf::from("/b/two.docx")];
        let text = write_session(&paths, 1);
        assert_eq!(text, "active=1\n/a/one.docx\n/b/two.docx");
        assert_eq!(read_session(&text), (paths, 1));
        assert_eq!(read_session("garbage"), (vec![], 0));
        assert_eq!(read_session("active=9\n/a/x.docx").1, 0); // clamped
    }

    fn zip_with_document_xml(xml: &str) -> Vec<u8> {
        use std::io::Write;
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            w.start_file(
                "word/document.xml",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            w.write_all(xml.as_bytes()).unwrap();
            w.finish().unwrap();
        }
        buf
    }

    #[test]
    fn salvage_text_survives_a_document_cut_off_mid_tag() {
        let xml = "<w:document><w:body><w:p><w:r><w:t>Hello &amp; bye</w:t></w:r></w:p>\
                   <w:p><w:r><w:t xml:space=\"preserve\">Second </w:t></w:r><w:r><w:t>one</w:t></w:r></w:p>\
                   <w:p></w:p><w:p><w:r><w:t>Cut o";
        assert_eq!(
            salvage_text(&zip_with_document_xml(xml)).unwrap(),
            ["Hello & bye", "Second one", ""]
        );
    }

    #[test]
    fn salvage_text_is_none_for_a_non_zip() {
        assert!(salvage_text(b"not a zip at all").is_none());
    }

    #[test]
    fn new_docx_files_skips_seen_lock_files_and_other_extensions() {
        let d = fresh("m7_new");
        for n in ["a.docx", "b.DOCX", "~$lock.docx", "notes.txt"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let seen: HashSet<PathBuf> = [d.join("a.docx")].into_iter().collect();
        assert_eq!(new_docx_files(&d, &seen), [d.join("b.DOCX")]);
        assert!(new_docx_files(&d.join("missing"), &seen).is_empty());
    }
}
