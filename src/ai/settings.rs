use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditMode {
    #[default]
    Ask,
    Apply,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerEntry {
    pub name: String,
    pub enabled: bool,
    pub target: String,
    pub extra: String,
}
impl Default for McpServerEntry {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            target: String::new(),
            extra: String::new(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    pub enabled: bool,
    pub provider: String,
    pub cli_path: Option<PathBuf>,
    /// Pi's path override; `cli_path` is Claude Code's.
    pub pi_cli_path: Option<PathBuf>,
    pub model: Option<String>,
    pub allow_edits: bool,
    pub edit_mode: EditMode,
    pub web_access: bool,
    pub include_selection: bool,
    pub custom_instructions: String,
    pub env: String,
    pub inherit_cli_mcp: bool,
    pub mcp_servers: Vec<McpServerEntry>,
    pub sidebar_width: f32,
}
impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "claude-code".into(),
            cli_path: None,
            pi_cli_path: None,
            model: None,
            allow_edits: true,
            edit_mode: EditMode::Ask,
            web_access: true,
            include_selection: true,
            custom_instructions: String::new(),
            env: String::new(),
            inherit_cli_mcp: true,
            mcp_servers: Vec::new(),
            sidebar_width: 360.0,
        }
    }
}
pub fn settings_path() -> PathBuf {
    crate::recovery::app_data_dir().join("ai.json")
}
impl AiSettings {
    /// The path override for the selected CLI.
    pub fn cli_override(&self) -> Option<&Path> {
        if self.provider == crate::ai::pi::ID {
            self.pi_cli_path.as_deref()
        } else {
            self.cli_path.as_deref()
        }
    }
    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str(&text) {
            Ok(s) => s,
            Err(e) => {
                crate::state::log_line(&format!("[ai] ai.json unreadable: {e}"));
                let _ = std::fs::rename(path, path.with_extension("json.bad"));
                Self::default()
            }
        }
    }
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }
}
pub fn parse_kv_lines(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (k, v) = line.split_once('=')?;
            let k = k.trim();
            (!k.is_empty()).then(|| (k.to_string(), v.trim().to_string()))
        })
        .collect()
}
pub fn clamp_sidebar_width(width: f32) -> f32 {
    width.clamp(260.0, 720.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_missing_file_default_off() {
        let dir = crate::ai::test_dir("settings");
        let path = dir.join("ai.json");
        assert!(!AiSettings::load_from(&path).enabled);
        let settings = AiSettings {
            enabled: true,
            edit_mode: EditMode::Apply,
            custom_instructions: "café".into(),
            ..AiSettings::default()
        };
        settings.save_to(&path).unwrap();
        assert_eq!(AiSettings::load_from(&path), settings);
    }

    #[test]
    fn round_trips_every_setting_and_defaults_missing_fields() {
        let dir = crate::ai::test_dir("settings-all");
        let path = dir.join("ai.json");
        let settings = AiSettings {
            enabled: true,
            cli_path: Some("/opt/claude".into()),
            model: Some("opus".into()),
            allow_edits: false,
            edit_mode: EditMode::Apply,
            web_access: false,
            include_selection: false,
            custom_instructions: "Be brief — always.".into(),
            env: "A=1\nB=two".into(),
            inherit_cli_mcp: false,
            mcp_servers: vec![McpServerEntry {
                name: "search".into(),
                enabled: true,
                target: "npx -y server".into(),
                extra: "KEY=abc".into(),
            }],
            sidebar_width: 400.0,
            ..AiSettings::default()
        };
        settings.save_to(&path).unwrap();
        assert_eq!(AiSettings::load_from(&path), settings);
        std::fs::write(&path, r#"{"enabled":true,"future_key":7}"#).unwrap();
        let partial = AiSettings::load_from(&path);
        assert!(partial.enabled && partial.web_access);
    }

    #[test]
    fn corrupt_settings_are_preserved_as_a_bad_file() {
        let dir = crate::ai::test_dir("settings-corrupt");
        let path = dir.join("ai.json");
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(AiSettings::load_from(&path), AiSettings::default());
        assert!(!path.exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("ai.json.bad")).unwrap(),
            "{not json"
        );
    }

    #[test]
    fn malformed_kv_lines_are_ignored_and_width_is_clamped() {
        assert_eq!(
            parse_kv_lines("A=1\n# comment\nnope\n B = two words "),
            vec![("A".into(), "1".into()), ("B".into(), "two words".into())]
        );
        assert_eq!(clamp_sidebar_width(1.0), 260.0);
        assert_eq!(clamp_sidebar_width(1000.0), 720.0);
    }
}
