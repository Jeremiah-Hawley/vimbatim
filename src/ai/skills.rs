use std::path::{Path, PathBuf};
/// Returns the per-user AI skills directory.
pub fn skills_dir() -> PathBuf {
    crate::recovery::app_data_dir().join("ai/skills")
}
/// `file://` URL of `skills_dir()`, created first so the file manager can open it.
pub fn skills_folder_url() -> String {
    let dir = skills_dir();
    let _ = std::fs::create_dir_all(&dir);
    format!("file://{}", dir.display())
}
fn valid(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
/// Skills compiled into the app from `skills/`. A user file with the same
/// name in `skills_dir()` replaces one, so a shipped skill can be tailored.
const BUNDLED: &[(&str, &str)] = &[
    ("cite", include_str!("../../skills/cite.md")),
    ("cut", include_str!("../../skills/cut.md")),
    ("cut-style", include_str!("../../skills/cut-style.md")),
    (
        "repair-formatting",
        include_str!("../../skills/repair-formatting.md"),
    ),
    ("repair-text", include_str!("../../skills/repair-text.md")),
    ("translate", include_str!("../../skills/translate.md")),
    (
        "underline-card",
        include_str!("../../skills/underline-card.md"),
    ),
];
/// Lists valid skill names: the user's files in `dir` plus the bundled ones.
pub fn list(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = BUNDLED.iter().map(|(n, _)| n.to_string()).collect();
    let entries = std::fs::read_dir(dir).into_iter().flatten();
    v.extend(
        entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .filter_map(|p| p.file_stem()?.to_str().map(str::to_owned))
            .filter(|n| valid(n)),
    );
    v.sort();
    v.dedup();
    v
}
/// A skill's text: the user's file in `dir`, else the bundled one.
pub fn load(dir: &Path, name: &str) -> Option<String> {
    if !valid(name) {
        return None;
    }
    std::fs::read_to_string(dir.join(format!("{name}.md")))
        .ok()
        .or_else(|| {
            BUNDLED
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, text)| text.to_string())
        })
}
/// Replaces a leading `/skill` command with its Markdown contents.
pub fn expand(dir: &Path, prompt: &str) -> String {
    let Some(r) = prompt.strip_prefix('/') else {
        return prompt.into();
    };
    let n = r.find(char::is_whitespace).unwrap_or(r.len());
    let (name, tail) = r.split_at(n);
    let Some(skill) = load(dir, name) else {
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
    const BUNDLED_NAMES: [&str; 7] = [
        "cite",
        "cut",
        "cut-style",
        "repair-formatting",
        "repair-text",
        "translate",
        "underline-card",
    ];

    #[test]
    fn the_five_ai_command_skills_are_bundled_and_name_their_tools() {
        let dir = crate::ai::test_dir("skills-new5");
        for (name, tool) in [
            ("repair-text", "replace_text"),
            ("repair-formatting", "mark_card"),
            ("translate", "insert_paragraphs"),
            ("cite", "apply_style"),
            ("underline-card", "read_skill"),
        ] {
            let text = load(&dir, name).unwrap_or_else(|| panic!("{name} is not bundled"));
            assert!(text.contains(tool), "{name} should name {tool}");
        }
        assert_eq!(list(&dir.join("missing")), BUNDLED_NAMES);
    }

    #[test]
    fn user_skill_overrides_bundled_translate() {
        let dir = crate::ai::test_dir("skills-translate-override");
        std::fs::write(dir.join("translate.md"), "My translation rules.").unwrap();
        assert_eq!(
            load(&dir, "translate").as_deref(),
            Some("My translation rules.")
        );
        assert_eq!(
            expand(&dir, "/translate to French"),
            "My translation rules.\n\nto French"
        );
    }

    #[test]
    fn expands_only_valid_skill_names_and_preserves_tail() {
        let dir = std::env::temp_dir().join(format!("vimbatim-skills-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("outline.md"), "Make an outline.\n").unwrap();
        assert_eq!(
            list(&dir),
            vec![
                "cite",
                "cut",
                "cut-style",
                "outline",
                "repair-formatting",
                "repair-text",
                "translate",
                "underline-card"
            ]
        );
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
        assert_eq!(
            list(&dir),
            vec![
                "Block_2",
                "cite",
                "cut",
                "cut-card",
                "cut-style",
                "repair-formatting",
                "repair-text",
                "translate",
                "underline-card"
            ]
        );
        assert_eq!(list(&dir.join("missing")), BUNDLED_NAMES);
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
    #[test]
    fn bundled_skills_ship_and_a_user_file_overrides_them() {
        let dir = crate::ai::test_dir("skills-bundled");
        let shipped = expand(&dir, "/cut Smith article");
        assert!(shipped.starts_with("Cut a debate card"));
        assert!(shipped.ends_with("\n\nSmith article"));
        std::fs::write(dir.join("cut.md"), "My own cutting rules.").unwrap();
        assert_eq!(expand(&dir, "/cut"), "My own cutting rules.");
        assert_eq!(list(&dir), BUNDLED_NAMES);
    }

    #[test]
    fn a_user_skill_with_a_new_name_is_listed_and_runnable() {
        let dir = crate::ai::test_dir("skills-user-new");
        std::fs::write(dir.join("rebuttal.md"), "Write a rebuttal.").unwrap();
        assert!(list(&dir).contains(&"rebuttal".to_string()));
        assert_eq!(expand(&dir, "/rebuttal"), "Write a rebuttal.");
    }

    #[test]
    fn skills_folder_url_points_at_the_skills_dir() {
        let url = skills_folder_url();
        assert!(url.starts_with("file://") && url.contains("ai"), "{url}");
    }
}
