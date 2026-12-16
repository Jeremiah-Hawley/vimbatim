use std::fs;
use std::path::{Path, PathBuf};

/// At least one `key=value` line, and every non-blank line that is not a
/// `[section]` or `# comment` contains `=`.
pub fn settings_text_is_valid(text: &str) -> bool {
    let mut has_pair = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('[') || line.starts_with('#') {
            continue;
        }
        if !line.contains('=') {
            return false;
        }
        has_pair = true;
    }
    has_pair
}

/// Replaces `dest` with the settings file at `src`, keeping the old `dest` as
/// `<dest>.bak`. `dest` is untouched unless `src` reads and parses.
pub fn import_settings(src: &Path, dest: &Path) -> Result<(), String> {
    let text =
        fs::read_to_string(src).map_err(|e| format!("Could not read {}: {e}", src.display()))?;
    if !settings_text_is_valid(&text) {
        return Err(format!("{} is not a valid settings file", src.display()));
    }
    if dest.exists() {
        let mut bak = dest.as_os_str().to_owned();
        bak.push(".bak");
        fs::copy(dest, PathBuf::from(bak))
            .map_err(|e| format!("Could not back up settings: {e}"))?;
    }
    fs::write(dest, text).map_err(|e| format!("Could not write {}: {e}", dest.display()))
}

pub fn export_settings(src: &Path, dest: &Path) -> Result<(), String> {
    fs::copy(src, dest)
        .map(|_| ())
        .map_err(|e| format!("Could not export settings: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("vimbatim_sio_{}_{tag}", std::process::id()));
        fs::remove_dir_all(&d).ok();
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn import_rejects_unparseable_files_and_leaves_the_old_settings() {
        let d = fresh("import_bad");
        let (src, dest) = (d.join("in.conf"), d.join("settings.conf"));
        fs::write(&dest, "vim=true\n").unwrap();
        fs::write(&src, "this is not a settings file\n").unwrap();
        assert!(import_settings(&src, &dest).is_err());
        assert_eq!(fs::read_to_string(&dest).unwrap(), "vim=true\n");
        assert!(!d.join("settings.conf.bak").exists());
    }

    #[test]
    fn import_replaces_and_keeps_a_backup() {
        let d = fresh("import_ok");
        let (src, dest) = (d.join("in.conf"), d.join("settings.conf"));
        fs::write(&dest, "vim=true\n").unwrap();
        fs::write(&src, "[KEYBINDS]\nvim=false\nspellcheck=true\n").unwrap();
        import_settings(&src, &dest).unwrap();
        assert!(fs::read_to_string(&dest)
            .unwrap()
            .contains("spellcheck=true"));
        assert_eq!(
            fs::read_to_string(d.join("settings.conf.bak")).unwrap(),
            "vim=true\n"
        );
    }

    #[test]
    fn settings_text_validity_rules() {
        assert!(settings_text_is_valid("a=b\n\n# note\n[SECTION]\nc=d"));
        assert!(!settings_text_is_valid(""));
        assert!(!settings_text_is_valid("a=b\nnot a pair"));
    }
}
