use std::path::{Path, PathBuf};
/// Returns the per-user AI skills directory.
pub fn skills_dir() -> PathBuf {
    crate::recovery::app_data_dir().join("ai/skills")
}
fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
/// Lists valid skill names in the specified directory.
pub fn list(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut v: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_owned))
        .filter(|n| valid(n))
        .collect();
    v.sort();
    v
}
/// Replaces a leading `/skill` command with its Markdown contents.
pub fn expand(dir: &Path, prompt: &str) -> String {
    let Some(r) = prompt.strip_prefix('/') else {
        return prompt.into();
    };
    let n = r.find(char::is_whitespace).unwrap_or(r.len());
    let (name, tail) = r.split_at(n);
    if !valid(name) {
        return prompt.into();
    }
    let Ok(skill) = std::fs::read_to_string(dir.join(format!("{name}.md"))) else {
        return prompt.into();
    };
    let tail = tail.trim();
    if tail.is_empty() {
        skill.trim_end().into()
    } else {
        format!("{}\n\n{tail}", skill.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expands_only_valid_skill_names_and_preserves_tail() {
        let dir = std::env::temp_dir().join(format!("vimbatim-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("outline.md"), "Make an outline.\n").unwrap();
        assert_eq!(list(&dir), vec!["outline"]);
        assert_eq!(
            expand(&dir, "/outline  for two cases"),
            "Make an outline.\n\nfor two cases"
        );
        assert_eq!(expand(&dir, "/../secrets"), "/../secrets");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_valid_markdown_names_sorted_and_missing_dir_is_empty() {
        let dir = crate::ai::test_dir("skills-list-more");
        for (name, text) in [
            ("cut-card.md", "x"),
            ("Block_2.md", "x"),
            ("notes.txt", "x"),
            ("bad name.md", "x"),
            (".hidden.md", "x"),
        ] {
            std::fs::write(dir.join(name), text).unwrap();
        }
        assert_eq!(list(&dir), vec!["Block_2", "cut-card"]);
        assert!(list(&dir.join("missing")).is_empty());
    }

    #[test]
    fn expands_skill_without_tail_and_leaves_unknown_prompts_alone() {
        let dir = crate::ai::test_dir("skills-expand-more");
        std::fs::write(dir.join("cut.md"), "Cut this card.\n").unwrap();
        assert_eq!(expand(&dir, "/cut"), "Cut this card.");
        assert_eq!(expand(&dir, "/cut\nmore"), "Cut this card.\n\nmore");
        for prompt in ["/unknown thing", "not /cut", "/", "/../cut", "plain", ""] {
            assert_eq!(expand(&dir, prompt), prompt);
        }
    }
}
