// User-defined vim Normal-mode sequences bound to `KeybindAction`s. Case is significant; only the
// first key must avoid vim's own keys.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::keybinds::KeybindAction;
use crate::state::is_vim_reserved_normal_key;

/// Result of matching a candidate sequence (built up one keystroke at a
/// time) against the bound table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimLookup {
    /// The sequence exactly matches a bound action.
    Exact(KeybindAction),
    /// Not a complete match yet, but a valid prefix of at least one bound
    /// sequence — keep buffering.
    Prefix,
    /// Not a prefix of anything bound.
    None,
}

/// Keyed by sequence, since uniqueness and prefixes are what get checked.
#[derive(Clone, Debug, Default)]
pub struct VimKeybinds {
    bindings: HashMap<String, KeybindAction>,
}

/// Handled natively by the view (needs scroll geometry), but reserved here against capture.
pub const NATIVE_VIM_SEQUENCES: &[&str] = &["zz", "zt", "zb"];

impl VimKeybinds {
    /// Defaults live under `z`; Undo/Redo are left to vim's `u` and Ctrl+r.
    pub fn defaults() -> VimKeybinds {
        use KeybindAction::*;
        let table: &[(KeybindAction, &str)] = &[
            (NewTab, "zn"),
            (CloseTab, "zq"),
            (ReopenClosedTab, "zo"),
            (Save, "zs"),
            (SaveAs, "zS"),
            (Find, "zf"),
            (FindReplace, "zr"),
            (ToggleSidebar, "ze"),
            (ZoomIn, "z="),
            (ZoomOut, "z-"),
            (ZoomReset, "z0"),
            (NextTab, "zl"),
            (PrevTab, "zh"),
            (Copy, "zy"),
            (Cut, "zd"),
            (Paste, "zp"),
            (PasteWithoutFormatting, "zP"),
            (SelectAll, "za"),
            (Bold, "zB"),
            (Underline, "zu"),
            (ClearFormatting, "zc"),
            (Highlight, "zH"),
            (DeleteTags, "zD"),
            (NextHeading, "]]"),
            (PrevHeading, "[["),
            (StartTimer, "zT"),
            (OpenStats, "zi"),
            (Wikifi, "zw"),
            // "m" for menu — `zp`/`zP` are already Paste/PasteWithoutFormatting.
            (CommandPalette, "zm"),
            (InsertBlock, "zI"),
        ];
        let bindings = table
            .iter()
            .map(|(action, seq)| (seq.to_string(), *action))
            .collect();
        VimKeybinds { bindings }
    }

    /// Sorted for stable output.
    pub fn get_all(&self, action: KeybindAction) -> Vec<String> {
        let mut seqs: Vec<String> = self
            .bindings
            .iter()
            .filter(|(_, a)| **a == action)
            .map(|(seq, _)| seq.clone())
            .collect();
        seqs.sort();
        seqs
    }

    pub fn add(&mut self, action: KeybindAction, sequence: String) {
        self.bindings.insert(sequence, action);
    }

    pub fn remove(&mut self, sequence: &str) {
        self.bindings.remove(sequence);
    }

    /// The runtime entry point: does `sequence` (accumulated so far) match,
    /// or could still match, something bound?
    pub fn lookup(&self, sequence: &str) -> VimLookup {
        if let Some(action) = self.bindings.get(sequence) {
            return VimLookup::Exact(*action);
        }
        if self
            .bindings
            .keys()
            .any(|bound| bound.starts_with(sequence))
        {
            return VimLookup::Prefix;
        }
        VimLookup::None
    }

    /// Duplicate or prefix overlap either way makes one sequence unreachable.
    pub fn find_overlap_conflict(
        &self,
        candidate: &str,
        exclude: Option<&str>,
    ) -> Option<(KeybindAction, String)> {
        for (existing, action) in &self.bindings {
            if Some(existing.as_str()) == exclude {
                continue;
            }
            if existing == candidate
                || (!candidate.starts_with(':')
                    && (existing.starts_with(candidate)
                        || candidate.starts_with(existing.as_str())))
            {
                return Some((*action, existing.clone()));
            }
        }
        None
    }

    /// Same rule against the native sequences.
    pub fn find_native_vim_conflict(candidate: &str) -> Option<&'static str> {
        NATIVE_VIM_SEQUENCES
            .iter()
            .find(|&&native| {
                native == candidate
                    || native.starts_with(candidate)
                    || candidate.starts_with(native)
            })
            .copied()
    }

    /// Only the first key must avoid vim's own.
    pub fn is_reserved_first_key(candidate: &str) -> bool {
        if let Some(check) = candidate.strip_prefix(':') {
            // Simple Ex aliases: an ASCII letter followed by letters/digits/_ .
            if !check.starts_with(|c: char| c.is_ascii_alphabetic())
                || !check.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return true;
            }
            return matches!(
                check,
                "w" | "wa"
                    | "q"
                    | "q!"
                    | "wq"
                    | "x"
                    | "tabnew"
                    | "set vim"
                    | "set novim"
                    | "noh"
                    | "nohl"
                    | "nohlsearch"
            ) || check.starts_with("e ")
                || check.starts_with("%s");
        }
        let Some(c) = candidate.chars().next() else {
            return true;
        };
        let (key, shift) = char_to_key_and_shift(c);
        is_vim_reserved_normal_key(&key, shift, None)
    }

    /// A missing key keeps the default; an empty one means cleared.
    pub fn load(path: &Path) -> VimKeybinds {
        let mut vim_keybinds = VimKeybinds::defaults();
        let Ok(content) = fs::read_to_string(path) else {
            return vim_keybinds;
        };

        let mut values: HashMap<&str, Vec<String>> = HashMap::new();
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                values
                    .entry(key.trim())
                    .or_default()
                    .push(value.trim().to_string());
            }
        }

        for action in KeybindAction::all() {
            let conf_key = format!("vim_{}", action.conf_key());
            let Some(raws) = values.get(conf_key.as_str()) else {
                continue;
            };
            vim_keybinds.bindings.retain(|_, a| a != action);
            for raw in raws {
                // Drop saved sequences now shadowed by native zz/zt/zb.
                if !raw.is_empty()
                    && !VimKeybinds::is_reserved_first_key(raw)
                    && VimKeybinds::find_native_vim_conflict(raw).is_none()
                {
                    vim_keybinds.bindings.insert(raw.clone(), *action);
                }
            }
        }
        vim_keybinds
    }

    /// Rewrites only `[VIM_KEYBINDS]`. Keys are prefixed `vim_` because `Keybinds::load` ignores
    /// section headers.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let existing = fs::read_to_string(path).unwrap_or_default();
        let preserved = extract_non_vim_keybind_sections(&existing);

        let mut out = preserved;
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str("[VIM_KEYBINDS]\n");
        for action in KeybindAction::all() {
            let seqs = self.get_all(*action);
            if seqs.is_empty() {
                // Written even when empty, to mean "cleared".
                out.push_str(&format!("vim_{}=\n", action.conf_key()));
            } else {
                for seq in seqs {
                    out.push_str(&format!("vim_{}={}\n", action.conf_key(), seq));
                }
            }
        }
        fs::write(path, out)
    }
}

/// Uppercase means shift+lowercase.
fn char_to_key_and_shift(c: char) -> (String, bool) {
    if c.is_ascii_uppercase() {
        (c.to_ascii_lowercase().to_string(), true)
    } else {
        (c.to_string(), false)
    }
}

/// Strips only `[VIM_KEYBINDS]`.
fn extract_non_vim_keybind_sections(content: &str) -> String {
    let mut out = String::new();
    let mut in_vim_keybinds_section = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_vim_keybinds_section = trimmed.eq_ignore_ascii_case("[VIM_KEYBINDS]");
            if in_vim_keybinds_section {
                continue;
            }
        }
        if in_vim_keybinds_section {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_has_no_duplicate_sequences() {
        // Duplicate defaults would silently overwrite each other.
        let defaults = VimKeybinds::defaults();
        let action_count = KeybindAction::all()
            .iter()
            .filter(|a| !defaults.get_all(**a).is_empty())
            .count();
        assert_eq!(
            defaults.bindings.len(),
            action_count,
            "a default sequence was silently overwritten by another"
        );
    }

    /// `zz`/`zt`/`zb` must stay free for native scrolling.
    #[test]
    fn defaults_no_longer_claim_native_vim_sequences() {
        let defaults = VimKeybinds::defaults();
        for native in NATIVE_VIM_SEQUENCES {
            assert!(
                !defaults.bindings.contains_key(*native),
                "{native} must be free for vim's native zz/zt/zb, not a default binding"
            );
        }
        // DeleteTags/ToggleSidebar didn't just lose their binding outright —
        // they moved to a different default sequence.
        assert!(!defaults.get_all(KeybindAction::DeleteTags).is_empty());
        assert!(!defaults.get_all(KeybindAction::ToggleSidebar).is_empty());
    }

    #[test]
    fn find_native_vim_conflict_catches_exact_and_either_prefix_direction() {
        assert_eq!(VimKeybinds::find_native_vim_conflict("zt"), Some("zt"));
        // A shorter candidate that would swallow every native sequence.
        assert!(VimKeybinds::find_native_vim_conflict("z")
            .is_some_and(|n| NATIVE_VIM_SEQUENCES.contains(&n)));
        // A longer candidate a native sequence would swallow instead.
        assert!(VimKeybinds::find_native_vim_conflict("ztx").is_some());
        // Unrelated sequence: no conflict.
        assert_eq!(VimKeybinds::find_native_vim_conflict("zs"), None);
    }

    #[test]
    fn defaults_never_collide_or_prefix_each_other() {
        let defaults = VimKeybinds::defaults();
        let all: Vec<&String> = defaults.bindings.keys().collect();
        for a in &all {
            for b in &all {
                if a == b {
                    continue;
                }
                assert!(!a.starts_with(b.as_str()), "{a} is prefixed by {b}");
            }
        }
    }

    #[test]
    fn defaults_first_keys_are_all_unreserved() {
        for seq in VimKeybinds::defaults().bindings.keys() {
            assert!(
                !VimKeybinds::is_reserved_first_key(seq),
                "default {seq} starts with a reserved key"
            );
        }
    }

    #[test]
    fn defaults_exclude_undo_and_redo() {
        let defaults = VimKeybinds::defaults();
        assert!(defaults.get_all(KeybindAction::Undo).is_empty());
        assert!(defaults.get_all(KeybindAction::Redo).is_empty());
    }

    #[test]
    fn lookup_finds_exact_and_prefix_matches() {
        let mut vk = VimKeybinds::default();
        vk.add(KeybindAction::Save, "zs".to_string());
        assert_eq!(vk.lookup("z"), VimLookup::Prefix);
        assert_eq!(vk.lookup("zs"), VimLookup::Exact(KeybindAction::Save));
        assert_eq!(vk.lookup("zx"), VimLookup::None);
    }

    #[test]
    fn overlap_conflict_catches_exact_duplicate() {
        let mut vk = VimKeybinds::default();
        vk.add(KeybindAction::Save, "zs".to_string());
        assert_eq!(
            vk.find_overlap_conflict("zs", None),
            Some((KeybindAction::Save, "zs".to_string()))
        );
    }

    #[test]
    fn overlap_conflict_catches_either_prefix_direction() {
        let mut vk = VimKeybinds::default();
        vk.add(KeybindAction::Save, "zs".to_string());
        // A shorter candidate that would swallow the existing binding.
        assert!(vk.find_overlap_conflict("z", None).is_some());
        // A longer candidate the existing binding would swallow instead.
        assert!(vk.find_overlap_conflict("zsx", None).is_some());
    }

    #[test]
    fn overlap_conflict_ignores_the_excluded_sequence() {
        let mut vk = VimKeybinds::default();
        vk.add(KeybindAction::Save, "zs".to_string());
        assert_eq!(vk.find_overlap_conflict("zs", Some("zs")), None);
    }

    #[test]
    fn reserved_first_key_matches_state_rs_registry() {
        assert!(VimKeybinds::is_reserved_first_key("d"));
        assert!(VimKeybinds::is_reserved_first_key("dx"));
        assert!(!VimKeybinds::is_reserved_first_key("z"));
        assert!(!VimKeybinds::is_reserved_first_key("zs"));
        // "M" is reserved (H/M/L), "m" is free.
        assert!(VimKeybinds::is_reserved_first_key("M"));
        assert!(!VimKeybinds::is_reserved_first_key("m"));
    }

    #[test]
    fn load_drops_a_saved_sequence_that_now_collides_with_a_native_vim_sequence() {
        let dir = std::env::temp_dir().join(format!(
            "vimbatim_vim_keybinds_native_conflict_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("settings.conf");
        fs::write(&path, "[VIM_KEYBINDS]\nvim_sidebar=zb\n").unwrap();

        let loaded = VimKeybinds::load(&path);
        assert!(
            loaded.get_all(KeybindAction::ToggleSidebar).is_empty(),
            "a pre-reservation zb binding must not survive load as a dead, unreachable entry"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trips_through_settings_conf_without_corrupting_keybinds() {
        let dir =
            std::env::temp_dir().join(format!("vimbatim_vim_keybinds_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("settings.conf");

        // Seed a real [KEYBINDS] section the way `Keybinds::save_to` would,
        // so this test can prove `VimKeybinds::save_to` doesn't corrupt it.
        fs::write(&path, "[KEYBINDS]\nsave=CTRL s\n\n").unwrap();

        let mut vk = VimKeybinds::default();
        vk.add(KeybindAction::Save, "zs".to_string());
        vk.save_to(&path).unwrap();

        let reloaded = VimKeybinds::load(&path);
        assert_eq!(
            reloaded.get_all(KeybindAction::Save),
            vec!["zs".to_string()]
        );

        let keybinds = crate::keybinds::Keybinds::load(&path);
        assert_eq!(
            keybinds.get(KeybindAction::Save).to_conf_string(),
            "CTRL s",
            "VimKeybinds::save_to must not corrupt Keybinds::load's own [KEYBINDS] section"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_then_load_preserves_an_explicitly_emptied_action() {
        let dir = std::env::temp_dir().join(format!(
            "vimbatim_vim_keybinds_empty_test_{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("settings.conf");

        let mut vk = VimKeybinds::defaults();
        // Deliberately clear a default — presence of the (empty) key on
        // disk must mean "stays cleared", not "predates this feature".
        for seq in vk.get_all(KeybindAction::Save) {
            vk.remove(&seq);
        }
        vk.save_to(&path).unwrap();

        let reloaded = VimKeybinds::load(&path);
        assert!(reloaded.get_all(KeybindAction::Save).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
