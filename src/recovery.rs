use crate::document::TabId;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `~/.vimbatim`, or `%APPDATA%\vimbatim` on Windows.
pub fn app_data_dir() -> PathBuf {
    // Unit tests get a throwaway folder: they save settings, sessions and versions.
    #[cfg(test)]
    {
        let dir = std::env::temp_dir().join(format!("vimbatim-test-data-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
    #[cfg(not(test))]
    real_app_data_dir()
}

/// `app_data_dir` outside tests.
pub(crate) fn real_app_data_dir() -> PathBuf {
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("vimbatim"))
    } else {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".vimbatim"))
    };
    base.unwrap_or_else(std::env::temp_dir)
}

/// Where crash snapshots of unsaved tabs live, one `.docx`/`.meta` pair per
/// dirty tab.
pub fn recovery_dir() -> PathBuf {
    app_data_dir().join("recovery")
}

/// Pids recycle, so pid plus launch time identifies a run.
fn launch_secs() -> u64 {
    static LAUNCH_SECS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *LAUNCH_SECS.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    })
}

/// `<pid>-<launch_secs>-<tab_id>`
fn stem_for(pid: u32, launch_secs: u64, tab_id: impl Into<TabId>) -> String {
    let tab_id = tab_id.into();
    format!("{pid}-{launch_secs}-{}", tab_id.0)
}

/// Pid and launch time from a stem; also parses in-flight temp files.
fn parse_stem(stem: &str) -> Option<(u32, u64)> {
    let mut parts = stem.split('-');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// `<pid>-<launch_secs>.lock`, locked for as long as that process runs.
fn lock_path(dir: &Path, pid: u32, launch: u64) -> PathBuf {
    dir.join(format!("{pid}-{launch}.lock"))
}

/// Marks this process's snapshots as in use; the OS drops the lock however the process ends.
fn hold_lock(dir: &Path) {
    static LOCK: std::sync::OnceLock<Option<std::fs::File>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| {
        let file = std::fs::File::create(lock_path(dir, std::process::id(), launch_secs())).ok()?;
        file.lock().ok()?;
        Some(file)
    });
}

fn stem_is_live(dir: &Path, stem: &str) -> bool {
    let Some((pid, launch)) = parse_stem(stem) else {
        return false;
    };
    if pid == std::process::id() {
        // Our own pid may be inherited; only a matching launch stamp makes it ours.
        return launch == launch_secs();
    }
    if let Ok(file) = std::fs::File::open(lock_path(dir, pid, launch)) {
        match file.try_lock() {
            Ok(()) => return false,
            Err(std::fs::TryLockError::WouldBlock) => return true,
            Err(std::fs::TryLockError::Error(_)) => {} // no locking on this filesystem
        }
    }
    // No usable lock file: an older version, or a filesystem without locks.
    cfg!(target_os = "linux") && Path::new("/proc").join(pid.to_string()).exists()
}

/// The `.docx` and `.meta` pair for one tab, as
/// `<recovery_dir>/<pid>-<launch_secs>-<tab_id>.{docx,meta}`.
pub fn snapshot_paths(tab_id: impl Into<TabId>) -> (PathBuf, PathBuf) {
    let tab_id = tab_id.into();
    let dir = recovery_dir();
    let stem = stem_for(std::process::id(), launch_secs(), tab_id);
    (
        dir.join(format!("{stem}.docx")),
        dir.join(format!("{stem}.meta")),
    )
}

/// One recoverable document found in `recovery_dir()` at launch.
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryEntry {
    pub snapshot: PathBuf,
    pub meta: PathBuf,
    /// `None` for a never-saved tab.
    pub original_path: Option<PathBuf>,
    pub title: String,
    /// Unix seconds, only for sorting.
    pub saved_at: u64,
}

/// `original_path` is omitted when absent, unlike empty.
pub fn format_meta(original_path: Option<&Path>, title: &str, saved_at: u64) -> String {
    let mut out = String::new();
    if let Some(path) = original_path {
        out.push_str(&format!("original_path={}\n", path.display()));
    }
    out.push_str(&format!("title={title}\n"));
    out.push_str(&format!("saved_at={saved_at}\n"));
    out
}

/// Unknown keys are ignored; `None` means a corrupt entry.
pub fn parse_meta(contents: &str) -> Option<(Option<PathBuf>, String, u64)> {
    let mut original_path = None;
    let mut title = None;
    let mut saved_at = None;
    for line in contents.lines() {
        // split_once splits on the FIRST '=', so a path containing '=' survives.
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "original_path" => original_path = Some(PathBuf::from(value.trim())),
            "title" => title = Some(value.trim().to_string()),
            "saved_at" => saved_at = value.trim().parse::<u64>().ok(),
            _ => {}
        }
    }
    Some((original_path, title?, saved_at?))
}

/// Snapshots may use at most 1/20 (5%) of wall time.
const SNAPSHOT_TIME_BUDGET: u32 = 20;
/// Never snapshot more often than this, however cheap the write is — below
/// a few seconds the writes stop buying meaningfully less data loss.
pub const MIN_SNAPSHOT_INTERVAL: Duration = Duration::from_secs(3);
/// Caps loss from kill -9 or power loss.
pub const MAX_SNAPSHOT_INTERVAL: Duration = Duration::from_secs(60);

/// Interval derived from the last snapshot's cost.
pub fn snapshot_interval(last_cost: Option<Duration>) -> Duration {
    match last_cost {
        // Nothing measured yet: assume cheap. One write corrects it.
        None => MIN_SNAPSHOT_INTERVAL,
        Some(cost) => {
            (cost * SNAPSHOT_TIME_BUDGET).clamp(MIN_SNAPSHOT_INTERVAL, MAX_SNAPSHOT_INTERVAL)
        }
    }
}

/// Due when modified, newer than disk, and idle for `interval`.
pub fn needs_snapshot(
    is_modified: bool,
    content_version: u64,
    last_snapshot_version: u64,
    last_edit_at: Option<Instant>,
    now: Instant,
    interval: Duration,
) -> bool {
    if !is_modified || content_version == last_snapshot_version {
        return false;
    }
    // `last_edit_at` is `None` after undo/redo, which must still count as due.
    last_edit_at
        .map(|t| now.duration_since(t) >= interval)
        .unwrap_or(true)
}

/// Recoverable entries, newest first. Skips live processes' snapshots (the prompt would delete
/// them); deletes orphaned, corrupt and `.tmp` files.
pub fn scan_recovery_dir(dir: &Path) -> Vec<RecoveryEntry> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new(); // no recovery dir yet — nothing to recover
    };

    let mut stems: Vec<String> = Vec::new();
    let mut stale_locks = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let extension = path.extension().and_then(|e| e.to_str());
        if !matches!(extension, Some("docx" | "meta" | "tmp" | "lock")) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem_is_live(dir, stem) {
            continue; // another instance is using this — hands off
        }
        if extension == Some("lock") {
            stale_locks.push(path); // still needed to judge its other files
            continue;
        }
        if extension == Some("tmp") {
            // Abandoned temp file.
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if !stems.iter().any(|s| s == stem) {
            stems.push(stem.to_string());
        }
    }

    for lock in stale_locks {
        let _ = std::fs::remove_file(lock);
    }

    let mut entries = Vec::new();
    for stem in stems {
        let snapshot = dir.join(format!("{stem}.docx"));
        let meta = dir.join(format!("{stem}.meta"));

        let parsed = std::fs::read_to_string(&meta)
            .ok()
            .and_then(|c| parse_meta(&c));
        match parsed {
            Some((original_path, title, saved_at)) if snapshot.exists() => {
                entries.push(RecoveryEntry {
                    snapshot,
                    meta,
                    original_path,
                    title,
                    saved_at,
                });
            }
            // Orphan or corrupt: clean it up so it never reappears.
            _ => {
                let _ = std::fs::remove_file(&snapshot);
                let _ = std::fs::remove_file(&meta);
            }
        }
    }

    entries.sort_by_key(|entry| std::cmp::Reverse(entry.saved_at));
    entries
}

/// Missing files are fine.
pub fn delete_snapshot(tab_id: impl Into<TabId>) {
    let tab_id = tab_id.into();
    let (docx, meta) = snapshot_paths(tab_id);
    let _ = std::fs::remove_file(docx);
    let _ = std::fs::remove_file(meta);
}

/// `delete_snapshot` for an entry read back off disk, whose filename stem
/// belongs to a previous process and so cannot be rebuilt from a tab id.
pub fn delete_entry(entry: &RecoveryEntry) {
    let _ = std::fs::remove_file(&entry.snapshot);
    let _ = std::fs::remove_file(&entry.meta);
}

/// Returns the whole write's duration, fed back into `snapshot_interval`.
pub fn write_snapshot(
    tab_id: impl Into<TabId>,
    paragraphs: &[crate::docx_parser::Paragraph],
    origin: Option<&crate::docx_parser::DocxOrigin>,
    original_path: Option<&Path>,
    title: &str,
    // Used only without an origin.
    doc_style: crate::docx_parser::NewDocStyle,
) -> std::io::Result<Duration> {
    let started = Instant::now();
    let (docx, meta) = snapshot_paths(tab_id);
    std::fs::create_dir_all(recovery_dir())?;
    hold_lock(&recovery_dir());

    let written = match origin {
        Some(origin) => origin.save_snapshot(paragraphs, &docx),
        // No origin: the tab was never a real docx, so build a minimal one
        // from scratch — the same branch `AppState::save_tab` takes.
        None => crate::docx_parser::create_new_docx(paragraphs, &docx, doc_style),
    };
    if let Err(e) = written {
        return Err(std::io::Error::other(e.to_string()));
    }

    let saved_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Meta last: a crash leaves an orphan .docx, never a .meta without content.
    std::fs::write(&meta, format_meta(original_path, title, saved_at))?;

    Ok(started.elapsed())
}

/// ponytail: a global copy of dirty tabs for the panic hook, which is installed before GPUI exists.
pub static PANIC_SNAPSHOT: std::sync::OnceLock<
    std::sync::Arc<std::sync::Mutex<Vec<crate::state::TabSnapshot>>>,
> = std::sync::OnceLock::new();

/// Snapshot everything now; failures are ignored since we're panicking.
pub fn write_all_snapshots(tabs: &[crate::state::TabSnapshot]) {
    for tab in tabs {
        let _ = write_snapshot(
            tab.id,
            &tab.paragraphs,
            tab.origin.as_deref(),
            tab.file_path.as_deref(),
            &tab.title,
            tab.doc_style,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Above Linux's pid ceiling, so test stems count as dead.
    const DEAD_PID: u32 = u32::MAX;

    #[test]
    fn recovery_dir_sits_under_app_data_dir() {
        assert_eq!(recovery_dir().parent().unwrap(), app_data_dir());
        assert_eq!(recovery_dir().file_name().unwrap(), "recovery");
    }

    #[test]
    fn snapshot_paths_pair_shares_a_stem_and_differs_only_by_extension() {
        let (docx, meta) = snapshot_paths(7);
        assert_eq!(docx.file_stem(), meta.file_stem());
        assert_eq!(docx.extension().unwrap(), "docx");
        assert_eq!(meta.extension().unwrap(), "meta");
        assert_eq!(docx.parent().unwrap(), recovery_dir());
    }

    #[test]
    fn snapshot_paths_include_the_pid_and_launch_time_so_two_runs_do_not_collide() {
        let (docx, _) = snapshot_paths(7);
        let stem = docx.file_stem().unwrap().to_str().unwrap();
        assert_eq!(stem, stem_for(std::process::id(), launch_secs(), 7));
        assert_eq!(parse_stem(stem), Some((std::process::id(), launch_secs())));
        assert!(stem.ends_with("-7"));
    }

    #[test]
    fn two_launches_of_one_pid_and_tab_get_different_stems() {
        // The whole point of the launch stamp: a relaunch handed a dead
        // instance's pid must not write to that instance's snapshot path.
        assert_ne!(
            stem_for(4211, 1_750_000_000, 0),
            stem_for(4211, 1_750_086_400, 0)
        );
    }

    #[test]
    fn scan_returns_an_entry_whose_process_is_dead() {
        // Counterpart to the live-owner test: the liveness check must not be
        // so broad that real crash leftovers stop being offered.
        let dir = temp_dir("dead-owner");
        write_pair(
            &dir,
            &stem_for(DEAD_PID, 1_750_000_000, 0),
            None,
            "crashed",
            1,
        );

        let entries = scan_recovery_dir(&dir);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "crashed");
    }

    #[test]
    fn scan_returns_an_entry_left_by_a_dead_predecessor_that_shared_our_pid() {
        // Same pid as us, different launch: the pid was recycled. Treating it
        // as live would hide the crashed document forever.
        let dir = temp_dir("recycled-pid");
        write_pair(
            &dir,
            &stem_for(std::process::id(), 1, 0),
            None,
            "predecessor",
            1,
        );

        let entries = scan_recovery_dir(&dir);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "predecessor");
    }

    #[test]
    fn different_tab_ids_get_different_snapshot_paths() {
        assert_ne!(snapshot_paths(1).0, snapshot_paths(2).0);
    }

    #[test]
    fn meta_round_trips_a_tab_with_a_file_path() {
        let text = format_meta(
            Some(Path::new("/home/j/case.docx")),
            "case.docx",
            1750000000,
        );
        let (path, title, saved_at) = parse_meta(&text).unwrap();
        assert_eq!(path, Some(PathBuf::from("/home/j/case.docx")));
        assert_eq!(title, "case.docx");
        assert_eq!(saved_at, 1750000000);
    }

    #[test]
    fn meta_round_trips_a_never_saved_tab_with_no_path() {
        let text = format_meta(None, "New Tab", 42);
        let (path, title, saved_at) = parse_meta(&text).unwrap();
        assert_eq!(path, None);
        assert_eq!(title, "New Tab");
        assert_eq!(saved_at, 42);
    }

    #[test]
    fn meta_preserves_a_path_containing_an_equals_sign() {
        // split_once('=') must split on the FIRST '=' only, or this path is truncated.
        let weird = Path::new("/home/j/a=b/case.docx");
        let text = format_meta(Some(weird), "case.docx", 1);
        let (path, _, _) = parse_meta(&text).unwrap();
        assert_eq!(path, Some(weird.to_path_buf()));
    }

    #[test]
    fn parse_meta_returns_none_when_title_is_missing() {
        assert!(parse_meta("saved_at=5\n").is_none());
    }

    #[test]
    fn parse_meta_returns_none_when_saved_at_is_missing_or_unparseable() {
        assert!(parse_meta("title=x\n").is_none());
        assert!(parse_meta("title=x\nsaved_at=not-a-number\n").is_none());
    }

    #[test]
    fn parse_meta_ignores_blank_and_unknown_lines() {
        let text = "\ntitle=x\nfuture_key=whatever\n\nsaved_at=9\n";
        let (path, title, saved_at) = parse_meta(text).unwrap();
        assert_eq!(path, None);
        assert_eq!(title, "x");
        assert_eq!(saved_at, 9);
    }

    #[test]
    fn snapshot_interval_uses_the_floor_when_nothing_has_been_measured_yet() {
        assert_eq!(snapshot_interval(None), MIN_SNAPSHOT_INTERVAL);
    }

    #[test]
    fn snapshot_interval_clamps_a_cheap_write_up_to_the_floor() {
        // 10ms * 20 = 200ms, well below the 3s floor.
        assert_eq!(
            snapshot_interval(Some(Duration::from_millis(10))),
            MIN_SNAPSHOT_INTERVAL
        );
    }

    #[test]
    fn snapshot_interval_scales_linearly_between_the_floor_and_the_cap() {
        // 400ms * 20 = 8s, inside [3s, 60s].
        assert_eq!(
            snapshot_interval(Some(Duration::from_millis(400))),
            Duration::from_secs(8)
        );
    }

    #[test]
    fn snapshot_interval_clamps_an_expensive_write_down_to_the_cap() {
        // 3s * 20 = 60s exactly; 10s * 20 = 200s, both cap at 60s.
        assert_eq!(
            snapshot_interval(Some(Duration::from_secs(3))),
            MAX_SNAPSHOT_INTERVAL
        );
        assert_eq!(
            snapshot_interval(Some(Duration::from_secs(10))),
            MAX_SNAPSHOT_INTERVAL
        );
    }

    #[test]
    fn needs_snapshot_is_false_for_a_clean_tab() {
        let now = Instant::now();
        let idle = now - Duration::from_secs(30);
        assert!(!needs_snapshot(
            false,
            5,
            0,
            Some(idle),
            now,
            MIN_SNAPSHOT_INTERVAL
        ));
    }

    #[test]
    fn needs_snapshot_is_false_while_the_user_is_still_typing() {
        let now = Instant::now();
        let just_typed = now - Duration::from_millis(200);
        assert!(!needs_snapshot(
            true,
            5,
            0,
            Some(just_typed),
            now,
            MIN_SNAPSHOT_INTERVAL
        ));
    }

    #[test]
    fn needs_snapshot_is_true_for_a_dirty_tab_that_has_gone_idle() {
        let now = Instant::now();
        let idle = now - Duration::from_secs(5);
        assert!(needs_snapshot(
            true,
            5,
            0,
            Some(idle),
            now,
            MIN_SNAPSHOT_INTERVAL
        ));
    }

    #[test]
    fn needs_snapshot_is_false_when_this_version_was_already_written() {
        let now = Instant::now();
        let idle = now - Duration::from_secs(30);
        assert!(!needs_snapshot(
            true,
            5,
            5,
            Some(idle),
            now,
            MIN_SNAPSHOT_INTERVAL
        ));
    }

    #[test]
    fn needs_snapshot_is_false_when_no_edit_has_ever_happened() {
        let now = Instant::now();
        assert!(!needs_snapshot(
            false,
            0,
            0,
            None,
            now,
            MIN_SNAPSHOT_INTERVAL
        ));
    }

    #[test]
    fn needs_snapshot_is_true_for_a_tab_whose_last_edit_was_an_undo() {
        // undo/redo clear `last_edit_at` but the tab is still due.
        let now = Instant::now();
        assert!(needs_snapshot(true, 2, 0, None, now, MIN_SNAPSHOT_INTERVAL));
    }

    #[test]
    fn a_recovery_entry_from_a_dead_predecessor_with_our_pid_is_not_overwritten() {
        // A relaunch can reuse a crashed instance's pid.
        let predecessor = format!("{}-0.docx", std::process::id());
        assert_ne!(
            snapshot_paths(0).0.file_name().unwrap().to_str().unwrap(),
            predecessor,
        );
    }

    #[test]
    fn scan_skips_and_keeps_an_entry_owned_by_a_live_process() {
        let dir = temp_dir("live-owner");
        let stem = snapshot_paths(0)
            .0
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        write_pair(&dir, &stem, None, "live", 1);

        assert!(
            scan_recovery_dir(&dir).is_empty(),
            "a live instance's snapshot must not be offered"
        );
        assert!(
            dir.join(format!("{stem}.docx")).exists(),
            "and must not be deleted"
        );
        assert!(dir.join(format!("{stem}.meta")).exists());
    }

    #[test]
    fn a_held_lock_file_protects_another_instances_snapshots() {
        let dir = temp_dir("lock");
        let stem = format!("{DEAD_PID}-7-0");
        write_pair(&dir, &stem, None, "other", 1);
        let lock = lock_path(&dir, DEAD_PID, 7);
        let held = std::fs::File::create(&lock).unwrap();
        held.lock().unwrap();
        assert!(scan_recovery_dir(&dir).is_empty());
        assert!(lock.exists() && dir.join(format!("{stem}.docx")).exists());

        drop(held); // that instance crashed
        assert_eq!(scan_recovery_dir(&dir).len(), 1);
        assert!(!lock.exists());
    }

    #[test]
    fn scan_sweeps_a_dead_processes_leftover_tmp_file() {
        let dir = temp_dir("stale-tmp");
        let stale = dir.join(format!("{DEAD_PID}-0.docx.tmp"));
        std::fs::write(&stale, b"half a zip").unwrap();

        assert!(scan_recovery_dir(&dir).is_empty());
        assert!(
            !stale.exists(),
            "a dead process's .tmp leftover should be swept"
        );
    }

    #[test]
    fn scan_keeps_a_live_processes_tmp_file() {
        let dir = temp_dir("live-tmp");
        let stem = snapshot_paths(0)
            .0
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let in_flight = dir.join(format!("{stem}.docx.tmp"));
        std::fs::write(&in_flight, b"half a zip").unwrap();

        let _ = scan_recovery_dir(&dir);
        assert!(
            in_flight.exists(),
            "must not delete a running instance's in-progress write"
        );
    }

    #[test]
    fn needs_snapshot_respects_a_longer_interval_for_an_expensive_document() {
        let now = Instant::now();
        let idle = now - Duration::from_secs(10);
        // Idle 10s: due under the 3s floor, not yet due under a 30s interval.
        assert!(needs_snapshot(
            true,
            5,
            0,
            Some(idle),
            now,
            MIN_SNAPSHOT_INTERVAL
        ));
        assert!(!needs_snapshot(
            true,
            5,
            0,
            Some(idle),
            now,
            Duration::from_secs(30)
        ));
    }

    /// Prints snapshot cost; not pass/fail.
    #[test]
    fn bench_diagnostic_snapshot_cost() {
        use crate::docx_parser::{create_new_docx, parse_docx, Paragraph, Run};

        for para_count in [100usize, 1_000, 5_000] {
            let dir = temp_dir(&format!("bench-{para_count}"));
            let source = dir.join("source.docx");

            let paragraphs: Vec<Paragraph> = (0..para_count)
                .map(|i| {
                    let mut p = Paragraph::default();
                    p.runs.push(Run {
                        text: format!(
                            "Paragraph {i}: the quick brown fox jumps over the lazy dog. "
                        ),
                        ..Run::default()
                    });
                    p
                })
                .collect();
            create_new_docx(&paragraphs, &source, Default::default()).unwrap();
            let (paragraphs, origin) = parse_docx(&source).unwrap();

            // Warm once so the timing is not dominated by first-touch page faults.
            let _ = write_snapshot(
                9999,
                &paragraphs,
                Some(&origin),
                Some(&source),
                "bench.docx",
                Default::default(),
            );
            let cost = write_snapshot(
                9999,
                &paragraphs,
                Some(&origin),
                Some(&source),
                "bench.docx",
                Default::default(),
            )
            .unwrap();

            let bytes = std::fs::metadata(snapshot_paths(9999).0)
                .map(|m| m.len())
                .unwrap_or(0);
            println!(
                "{para_count:>5} paragraphs: snapshot {:>7.1}ms, {:>8} bytes, interval {:?}",
                cost.as_secs_f64() * 1000.0,
                bytes,
                snapshot_interval(Some(cost)),
            );

            delete_snapshot(9999);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("vimbatim-rec-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_pair(dir: &Path, stem: &str, original: Option<&str>, title: &str, saved_at: u64) {
        std::fs::write(dir.join(format!("{stem}.docx")), b"not-a-real-zip").unwrap();
        std::fs::write(
            dir.join(format!("{stem}.meta")),
            format_meta(original.map(Path::new), title, saved_at),
        )
        .unwrap();
    }

    #[test]
    fn scan_returns_a_well_formed_pair() {
        let dir = temp_dir("well-formed");
        write_pair(
            &dir,
            &format!("{DEAD_PID}-0"),
            Some("/home/j/case.docx"),
            "case.docx",
            100,
        );

        let entries = scan_recovery_dir(&dir);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "case.docx");
        assert_eq!(
            entries[0].original_path,
            Some(PathBuf::from("/home/j/case.docx"))
        );
        assert_eq!(entries[0].saved_at, 100);
        assert_eq!(entries[0].snapshot, dir.join(format!("{DEAD_PID}-0.docx")));
        assert_eq!(entries[0].meta, dir.join(format!("{DEAD_PID}-0.meta")));
    }

    #[test]
    fn scan_sorts_newest_first() {
        let dir = temp_dir("sorted");
        write_pair(&dir, &format!("{DEAD_PID}-0"), None, "older", 100);
        write_pair(&dir, &format!("{DEAD_PID}-1"), None, "newer", 200);

        let titles: Vec<_> = scan_recovery_dir(&dir)
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert_eq!(titles, vec!["newer", "older"]);
    }

    #[test]
    fn scan_deletes_and_skips_a_docx_with_no_meta() {
        let dir = temp_dir("orphan-docx");
        std::fs::write(dir.join(format!("{DEAD_PID}-0.docx")), b"x").unwrap();

        assert!(scan_recovery_dir(&dir).is_empty());
        assert!(
            !dir.join(format!("{DEAD_PID}-0.docx")).exists(),
            "orphaned .docx should be cleaned up"
        );
    }

    #[test]
    fn scan_deletes_and_skips_a_meta_with_no_docx() {
        let dir = temp_dir("orphan-meta");
        std::fs::write(
            dir.join(format!("{DEAD_PID}-0.meta")),
            format_meta(None, "x", 1),
        )
        .unwrap();

        assert!(scan_recovery_dir(&dir).is_empty());
        assert!(
            !dir.join(format!("{DEAD_PID}-0.meta")).exists(),
            "orphaned .meta should be cleaned up"
        );
    }

    #[test]
    fn scan_deletes_and_skips_a_pair_whose_meta_is_corrupt() {
        let dir = temp_dir("corrupt-meta");
        std::fs::write(dir.join(format!("{DEAD_PID}-0.docx")), b"x").unwrap();
        std::fs::write(
            dir.join(format!("{DEAD_PID}-0.meta")),
            "this is not key=value data at all",
        )
        .unwrap();

        assert!(scan_recovery_dir(&dir).is_empty());
        assert!(!dir.join(format!("{DEAD_PID}-0.docx")).exists());
        assert!(!dir.join(format!("{DEAD_PID}-0.meta")).exists());
    }

    #[test]
    fn scan_ignores_unrelated_files() {
        let dir = temp_dir("unrelated");
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        write_pair(&dir, &format!("{DEAD_PID}-0"), None, "real", 1);

        let entries = scan_recovery_dir(&dir);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "real");
        assert!(
            dir.join("notes.txt").exists(),
            "unrelated files must not be deleted"
        );
    }

    #[test]
    fn scan_of_a_missing_directory_is_empty_not_a_panic() {
        let dir = std::env::temp_dir().join("vimbatim-rec-test-does-not-exist");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(scan_recovery_dir(&dir).is_empty());
    }

    #[test]
    fn delete_entry_removes_both_files_and_tolerates_a_missing_one() {
        let dir = temp_dir("delete");
        write_pair(&dir, &format!("{DEAD_PID}-0"), None, "x", 1);
        let entry = scan_recovery_dir(&dir).pop().unwrap();

        delete_entry(&entry);
        assert!(!entry.snapshot.exists());
        assert!(!entry.meta.exists());

        delete_entry(&entry); // second call must not panic
    }

    #[test]
    fn write_all_snapshots_writes_a_pair_per_tab() {
        use crate::docx_parser::{Paragraph, Run};

        let mut para = Paragraph::default();
        para.runs.push(Run {
            text: "panic content".into(),
            ..Default::default()
        });
        let mirror = vec![crate::state::TabSnapshot {
            doc_style: Default::default(),
            id: TabId(4242),
            paragraphs: vec![para],
            origin: None,
            file_path: None,
            title: "New Tab".into(),
        }];
        delete_snapshot(4242);

        write_all_snapshots(&mirror);

        let (docx, meta) = snapshot_paths(4242);
        assert!(docx.exists());
        assert!(meta.exists());
        let (path, title, _) = parse_meta(&std::fs::read_to_string(&meta).unwrap()).unwrap();
        assert_eq!(path, None);
        assert_eq!(title, "New Tab");

        delete_snapshot(4242);
    }
}
