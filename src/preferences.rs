use crate::theme::{ThemeColorMode, ThemeKind, ThemeMode};
use std::{collections::HashMap, io, path::Path};

#[derive(Clone, Debug, PartialEq)]
pub struct Preferences {
    pub paragraph_integrity: bool,
    pub pilcrows: bool,
    pub theme: ThemeKind,
    pub theme_mode: ThemeMode,
    pub theme_color_mode: ThemeColorMode,
    pub highlight_color: String,
    pub analytic_color: String,
    pub spellcheck_enabled: bool,
    /// No scrollbar fade animation.
    pub reduce_motion: bool,
    /// Text column width cap in px; 0 = off.
    pub max_text_width_px: u32,
    /// Folder polled for new .docx files to open; empty = off.
    pub auto_open_folder: String,
    /// Display-only card numbers in the gutter and nav; never saved.
    pub card_numbers: bool,
    /// Wrap Extract Undertag's text in curly quotes.
    pub extract_undertag_quotes: bool,
    /// Idle seconds before a modified file-backed tab is saved; 0 = off.
    pub autosave_seconds: u32,
    /// Previous versions kept per file in the app data folder.
    pub keep_versions: u32,
    pub reopen_last_session: bool,
    /// Write a page header with `debater_name` and `school` into saved files.
    pub print_header: bool,
    pub debater_name: String,
    pub school: String,
    pub speech_folder: String,
    /// Quick Card profile folder.
    pub quick_card_profile: String,
    /// Virtual tub: one file path per line (saved with `;` for newlines).
    pub tub_files: String,
    /// Whether Insert Block lists Pockets, Hats, Blocks and Tags.
    pub insert_block_levels: [bool; 4],
    pub send_prefix: String,
    pub read_prefix: String,
    pub marked_prefix: String,
    /// Acronym rules, `phrase = LETTERS` per line (saved with `;` for newlines).
    pub acronym_rules: String,
    /// How Condense treats headings in the selection: `strict`, `respect` or `demolish`.
    pub condense_heading_mode: String,
    /// F9 applies the Emphasis style instead of Underline.
    pub f9_applies_emphasis: bool,
    pub page_keys_jump_headings: bool,
    pub spellcheck_underline_color: String,
    pub smart_quotes: bool,
    pub curl_year_apostrophe: bool,
    pub custom_dash: String,
    pub auto_capitalize_tags: bool,
    pub line_spacing: f32,
    pub spreading_wpm: u32,
    pub speech_time_minutes: u16,
    pub speech_time_2_minutes: u16,
    pub speech_time_3_minutes: u16,
    pub prep_time_minutes: u16,
    pub prep_remaining_team_1_seconds: u64,
    pub prep_remaining_team_2_seconds: u64,
    /// Countdown alerts, seconds remaining, comma-separated.
    pub timer_alerts: String,
    /// Timer profiles, `Name=speech1,speech2,speech3,prep` separated by `;`.
    pub timer_profiles: String,
    /// The selected profile's name, or empty.
    pub timer_profile: String,
    /// Readers, `Name=wpm[/fast_wpm]` separated by `;`.
    pub readers: String,
    pub normal_text_size_half_points: u16,
    pub small_size_half_points: u16,
    pub pocket_size_half_points: u16,
    pub hat_size_half_points: u16,
    pub block_size_half_points: u16,
    pub tag_size_half_points: u16,
    pub cite_size_half_points: u16,
    pub emphasis_size_half_points: u16,
    pub emphasis_bold: bool,
    pub emphasis_underline: bool,
    pub emphasis_box: bool,
    pub emphasis_change_size: bool,
    pub paste_condense: bool,
    pub paste_condense_pilcrow: bool,
    pub standardize_highlight_exception: String,
    pub custom_font_colors: Vec<u32>,
    pub custom_highlight_colors: Vec<u32>,
    pub nav_fold_buttons: bool,
    pub timer_panel_enabled: bool,
    pub search_from_list_enabled: bool,
    pub search_list_whole_words: bool,
    pub command_palette_enabled: bool,
    pub working_directory: Option<std::path::PathBuf>,
    pub expanded_dirs: Vec<std::path::PathBuf>,
    /// Labels of SPEECH ribbon buttons the user hid in Settings -> Speech Docs.
    pub hidden_ribbon_buttons: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            paragraph_integrity: false,
            pilcrows: false,
            theme: ThemeKind::WorkbenchDark,
            theme_mode: ThemeMode::Dark,
            theme_color_mode: ThemeColorMode::Minimal,
            highlight_color: "yellow".into(),
            analytic_color: "0000ff".into(),
            spellcheck_enabled: true,
            reduce_motion: false,
            max_text_width_px: 0,
            auto_open_folder: String::new(),
            card_numbers: false,
            extract_undertag_quotes: false,
            autosave_seconds: 0,
            keep_versions: 20,
            reopen_last_session: true,
            print_header: false,
            debater_name: String::new(),
            school: String::new(),
            speech_folder: String::new(),
            quick_card_profile: "Default".into(),
            tub_files: String::new(),
            insert_block_levels: [true; 4],
            send_prefix: "SEND_".into(),
            read_prefix: "READ_".into(),
            marked_prefix: "MARKED_".into(),
            acronym_rules: String::new(),
            condense_heading_mode: "respect".into(),
            f9_applies_emphasis: false,
            page_keys_jump_headings: false,
            spellcheck_underline_color: "red".into(),
            smart_quotes: true,
            curl_year_apostrophe: true,
            custom_dash: "off".into(),
            auto_capitalize_tags: false,
            line_spacing: 1.0,
            spreading_wpm: 300,
            speech_time_minutes: 9,
            speech_time_2_minutes: 3,
            speech_time_3_minutes: 6,
            prep_time_minutes: 5,
            timer_alerts: "60,30".into(),
            timer_profiles: "College=9,3,6,10;HS=8,3,5,8".into(),
            timer_profile: String::new(),
            readers: "Me=250".into(),
            prep_remaining_team_1_seconds: 300,
            prep_remaining_team_2_seconds: 300,
            normal_text_size_half_points: 22,
            small_size_half_points: 12,
            pocket_size_half_points: 52,
            hat_size_half_points: 44,
            block_size_half_points: 32,
            tag_size_half_points: 26,
            cite_size_half_points: 26,
            emphasis_size_half_points: 24,
            emphasis_bold: true,
            emphasis_underline: false,
            emphasis_box: false,
            emphasis_change_size: false,
            paste_condense: false,
            paste_condense_pilcrow: false,
            standardize_highlight_exception: String::new(),
            custom_font_colors: Vec::new(),
            custom_highlight_colors: Vec::new(),
            nav_fold_buttons: false,
            timer_panel_enabled: false,
            search_from_list_enabled: false,
            search_list_whole_words: true,
            command_palette_enabled: false,
            working_directory: None,
            expanded_dirs: Vec::new(),
            hidden_ribbon_buttons: Vec::new(),
        }
    }
}

impl Preferences {
    /// The shown levels by name, as saved.
    pub fn insert_block_levels_line(&self) -> String {
        let kinds = crate::blocks::KINDS.iter().zip(self.insert_block_levels);
        let shown = kinds.filter(|(_, on)| *on).map(|(k, _)| k.to_lowercase());
        shown.collect::<Vec<_>>().join(",")
    }

    pub fn load(path: &Path) -> Result<Self, io::Error> {
        let contents = std::fs::read_to_string(path)?;
        let values: HashMap<_, _> = contents
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.trim(), value.trim()))
            .collect();
        let mut p = Self::default();
        let bool = |key, default| values.get(key).map_or(default, |v| *v == "true");
        let string = |key: &str, default: &str| {
            values
                .get(key)
                .filter(|v| !v.is_empty())
                .unwrap_or(&default)
                .to_string()
        };
        p.paragraph_integrity = bool("paragraph_integrity", p.paragraph_integrity);
        p.pilcrows = bool("pilcrows", p.pilcrows);
        p.theme = values
            .get("theme")
            .map_or(p.theme, |v| ThemeKind::from_conf_value(v));
        p.theme_mode = values
            .get("theme_mode")
            .map_or(p.theme_mode, |v| ThemeMode::from_conf_value(v));
        p.theme_color_mode = values
            .get("theme_color_mode")
            .map_or(p.theme_color_mode, |v| ThemeColorMode::from_conf_value(v));
        p.highlight_color = string("highlight_color", &p.highlight_color);
        p.analytic_color = string("analytic_color", &p.analytic_color);
        p.spellcheck_enabled = bool("spellcheck", p.spellcheck_enabled);
        p.reduce_motion = bool("reduce_motion", p.reduce_motion);
        p.max_text_width_px = values
            .get("max_text_width_px")
            .and_then(|v| v.parse().ok())
            .unwrap_or(p.max_text_width_px);
        p.auto_open_folder = string("auto_open_folder", &p.auto_open_folder);
        p.card_numbers = bool("card_numbers", p.card_numbers);
        p.extract_undertag_quotes = bool("extract_undertag_quotes", p.extract_undertag_quotes);
        p.autosave_seconds = values
            .get("autosave_seconds")
            .and_then(|v| v.parse().ok())
            .unwrap_or(p.autosave_seconds);
        p.reopen_last_session = bool("reopen_last_session", p.reopen_last_session);
        p.print_header = bool("print_header", p.print_header);
        p.debater_name = string("debater_name", &p.debater_name);
        p.school = string("school", &p.school);
        p.keep_versions = values
            .get("keep_versions")
            .and_then(|v| v.parse().ok())
            .unwrap_or(p.keep_versions);
        p.speech_folder = values.get("speech_folder").unwrap_or(&"").to_string();
        p.quick_card_profile = string("quick_card_profile", &p.quick_card_profile);
        p.tub_files = values
            .get("tub_files")
            .map_or(String::new(), |v| v.replace(';', "\n"));
        if let Some(v) = values.get("insert_block_levels") {
            p.insert_block_levels = crate::blocks::KINDS
                .map(|kind| v.split(',').any(|l| l.trim().eq_ignore_ascii_case(kind)));
        }
        p.send_prefix = string("send_prefix", &p.send_prefix);
        p.read_prefix = string("read_prefix", &p.read_prefix);
        p.marked_prefix = string("marked_prefix", &p.marked_prefix);
        p.acronym_rules = values
            .get("acronym_rules")
            .map_or(String::new(), |v| v.replace(';', "\n"));
        p.condense_heading_mode = string("condense_heading_mode", &p.condense_heading_mode);
        p.f9_applies_emphasis = bool("f9_applies_emphasis", p.f9_applies_emphasis);
        p.page_keys_jump_headings = bool("page_keys_jump_headings", p.page_keys_jump_headings);
        p.spellcheck_underline_color =
            string("spellcheck_underline_color", &p.spellcheck_underline_color);
        p.smart_quotes = bool("smart_quotes", p.smart_quotes);
        p.curl_year_apostrophe = bool("curl_year_apostrophe", p.curl_year_apostrophe);
        p.custom_dash = string("custom_dash", &p.custom_dash);
        p.auto_capitalize_tags = bool("auto_capitalize_tags", p.auto_capitalize_tags);
        p.line_spacing = values
            .get("line_spacing")
            .and_then(|v| v.parse().ok())
            .filter(|v: &f32| v.is_finite())
            .map_or(1.0, |v| v.clamp(0.5, 3.0));
        p.spreading_wpm = values
            .get("spreading_wpm")
            .and_then(|v| v.parse().ok())
            .map_or(300, |v: u32| v.clamp(50, 1000));
        let minutes = |key: &str, default: u16| {
            values
                .get(key)
                .and_then(|v| v.parse().ok())
                .map_or(default, |v: u16| v.clamp(1, 120))
        };
        p.speech_time_minutes = minutes("speech_time_minutes", p.speech_time_minutes);
        p.speech_time_2_minutes = minutes("speech_time_2_minutes", p.speech_time_2_minutes);
        p.speech_time_3_minutes = minutes("speech_time_3_minutes", p.speech_time_3_minutes);
        p.prep_time_minutes = minutes("prep_time_minutes", p.prep_time_minutes);
        p.timer_alerts = string("timer_alerts", &p.timer_alerts);
        p.timer_profiles = string("timer_profiles", &p.timer_profiles);
        p.timer_profile = string("timer_profile", "");
        p.readers = string("readers", &p.readers);
        p.prep_remaining_team_1_seconds = values
            .get("prep_remaining_team_1_seconds")
            .and_then(|v| v.parse().ok())
            .unwrap_or(300);
        p.prep_remaining_team_2_seconds = values
            .get("prep_remaining_team_2_seconds")
            .and_then(|v| v.parse().ok())
            .unwrap_or(300);
        let size = |key, default| {
            values
                .get(key)
                .and_then(|v| v.parse::<u16>().ok())
                .map_or(default, |v| v.clamp(4, 48) * 2)
        };
        p.normal_text_size_half_points = size("normal_text_size", 22);
        p.small_size_half_points = size("small_size", 12);
        p.pocket_size_half_points = size("pocket_size", 52);
        p.hat_size_half_points = size("hat_size", 44);
        p.block_size_half_points = size("block_size", 32);
        p.tag_size_half_points = size("tag_size", 26);
        p.cite_size_half_points = size("cite_size", 26);
        p.emphasis_size_half_points = size("emphasis_size", 24);
        p.emphasis_bold = bool("emphasis_bold", p.emphasis_bold);
        p.emphasis_underline = bool("emphasis_underline", p.emphasis_underline);
        p.emphasis_box = bool("emphasis_box", p.emphasis_box);
        p.emphasis_change_size = bool("emphasis_change_size", p.emphasis_change_size);
        p.paste_condense = bool("paste_condense", p.paste_condense);
        p.paste_condense_pilcrow = bool("paste_condense_pilcrow", p.paste_condense_pilcrow);
        p.standardize_highlight_exception = string("standardize_highlight_exception", "");
        let colors = |key: &str| {
            values
                .get(key)
                .map(|v| {
                    v.split('|')
                        .map(str::trim)
                        .filter(|c| c.len() == 6)
                        .filter_map(|c| u32::from_str_radix(c, 16).ok())
                        .collect()
                })
                .unwrap_or_default()
        };
        p.custom_font_colors = colors("custom_font_colors");
        p.custom_highlight_colors = colors("custom_highlight_colors");
        p.nav_fold_buttons = bool("nav_fold_buttons", p.nav_fold_buttons);
        p.timer_panel_enabled = bool("timer_panel_enabled", p.timer_panel_enabled);
        p.search_from_list_enabled = bool("search_from_list", p.search_from_list_enabled);
        p.search_list_whole_words = bool("search_list_whole_words", p.search_list_whole_words);
        // Once saved as `command_palette`, which is the shortcut's name too.
        let old_palette_flag = contents.lines().any(|l| l.trim() == "command_palette=true");
        p.command_palette_enabled = bool("command_palette_enabled", old_palette_flag);
        p.working_directory = values
            .get("working_directory")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from);
        p.expanded_dirs = values
            .get("expanded_dirs")
            .map(|v| {
                v.split('|')
                    .filter(|v| !v.is_empty())
                    .map(std::path::PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        p.hidden_ribbon_buttons = values
            .get("hidden_ribbon_buttons")
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();
        Ok(p)
    }

    pub fn update(path: &Path, key: &str, value: &str) -> io::Result<()> {
        crate::theme::save_setting_line(path, key, value)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        for (key, value) in [
            ("paragraph_integrity", self.paragraph_integrity.to_string()),
            ("pilcrows", self.pilcrows.to_string()),
            ("theme", self.theme.conf_value().into()),
            ("theme_mode", self.theme_mode.conf_value().into()),
            (
                "theme_color_mode",
                self.theme_color_mode.conf_value().into(),
            ),
            ("highlight_color", self.highlight_color.clone()),
            ("analytic_color", self.analytic_color.clone()),
            ("spellcheck", self.spellcheck_enabled.to_string()),
            ("reduce_motion", self.reduce_motion.to_string()),
            ("max_text_width_px", self.max_text_width_px.to_string()),
            ("auto_open_folder", self.auto_open_folder.clone()),
            ("card_numbers", self.card_numbers.to_string()),
            (
                "extract_undertag_quotes",
                self.extract_undertag_quotes.to_string(),
            ),
            ("autosave_seconds", self.autosave_seconds.to_string()),
            ("keep_versions", self.keep_versions.to_string()),
            ("reopen_last_session", self.reopen_last_session.to_string()),
            ("print_header", self.print_header.to_string()),
            ("debater_name", self.debater_name.clone()),
            ("school", self.school.clone()),
            ("speech_folder", self.speech_folder.clone()),
            ("quick_card_profile", self.quick_card_profile.clone()),
            ("tub_files", self.tub_files.replace('\n', ";")),
            ("insert_block_levels", self.insert_block_levels_line()),
            ("send_prefix", self.send_prefix.clone()),
            ("read_prefix", self.read_prefix.clone()),
            ("marked_prefix", self.marked_prefix.clone()),
            ("acronym_rules", self.acronym_rules.replace('\n', ";")),
            ("condense_heading_mode", self.condense_heading_mode.clone()),
            ("f9_applies_emphasis", self.f9_applies_emphasis.to_string()),
            (
                "page_keys_jump_headings",
                self.page_keys_jump_headings.to_string(),
            ),
            (
                "spellcheck_underline_color",
                self.spellcheck_underline_color.clone(),
            ),
            ("smart_quotes", self.smart_quotes.to_string()),
            (
                "curl_year_apostrophe",
                self.curl_year_apostrophe.to_string(),
            ),
            ("custom_dash", self.custom_dash.clone()),
            (
                "auto_capitalize_tags",
                self.auto_capitalize_tags.to_string(),
            ),
            ("line_spacing", self.line_spacing.to_string()),
            ("spreading_wpm", self.spreading_wpm.to_string()),
            ("speech_time_minutes", self.speech_time_minutes.to_string()),
            (
                "speech_time_2_minutes",
                self.speech_time_2_minutes.to_string(),
            ),
            (
                "speech_time_3_minutes",
                self.speech_time_3_minutes.to_string(),
            ),
            ("prep_time_minutes", self.prep_time_minutes.to_string()),
            ("timer_alerts", self.timer_alerts.clone()),
            ("timer_profiles", self.timer_profiles.clone()),
            ("timer_profile", self.timer_profile.clone()),
            ("readers", self.readers.clone()),
            (
                "prep_remaining_team_1_seconds",
                self.prep_remaining_team_1_seconds.to_string(),
            ),
            (
                "prep_remaining_team_2_seconds",
                self.prep_remaining_team_2_seconds.to_string(),
            ),
            (
                "hidden_ribbon_buttons",
                self.hidden_ribbon_buttons.join(","),
            ),
        ] {
            Self::update(path, key, &value)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_undertag_quotes_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-extract_undertag_quotes.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(!p.extract_undertag_quotes);
        p.extract_undertag_quotes = true;
        p.save(&path).unwrap();
        assert!(Preferences::load(&path).unwrap().extract_undertag_quotes);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn hidden_ribbon_buttons_default_empty_and_round_trip() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-hidden_ribbon_buttons.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(p.hidden_ribbon_buttons.is_empty());
        p.hidden_ribbon_buttons = vec!["Send to End".into(), "Cite Request".into()];
        p.save(&path).unwrap();
        assert_eq!(
            Preferences::load(&path).unwrap().hidden_ribbon_buttons,
            ["Send to End", "Cite Request"]
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn card_numbers_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-card_numbers.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(!p.card_numbers);
        p.card_numbers = true;
        p.save(&path).unwrap();
        assert!(Preferences::load(&path).unwrap().card_numbers);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn tub_files_default_empty_and_round_trip_as_lines() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-tub_files.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(p.tub_files, "");
        p.tub_files = "/a.docx\n/b.docx".into();
        p.save(&path).unwrap();
        assert_eq!(
            Preferences::load(&path).unwrap().tub_files,
            "/a.docx\n/b.docx"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn quick_card_profile_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-quick_card_profile.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(p.quick_card_profile, "Default");
        p.quick_card_profile = "Aff".into();
        p.save(&path).unwrap();
        assert_eq!(Preferences::load(&path).unwrap().quick_card_profile, "Aff");
        std::fs::remove_file(&path).ok();
    }
    #[test]
    fn shipped_defaults_are_loaded() {
        let p = Preferences::load(Path::new("default_settings.conf")).unwrap();
        assert!(p.paragraph_integrity);
        assert!(!p.pilcrows);
        assert_eq!(p.line_spacing, 1.0);
        assert_eq!(p.normal_text_size_half_points, 22);
        assert_eq!(p.pocket_size_half_points, 52);
        assert_eq!(p.highlight_color, "yellow");
        assert!(p.spellcheck_enabled);
        assert!(p.emphasis_bold);
        assert!(!p.paste_condense);
        assert!(p.custom_font_colors.is_empty());
        assert!(p.search_list_whole_words);
    }

    #[test]
    fn typing_prefs_default_and_round_trip() {
        let path =
            std::env::temp_dir().join(format!("vimbatim-pref-{}-typing.conf", std::process::id()));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(p.smart_quotes && p.curl_year_apostrophe);
        assert_eq!(p.custom_dash, "off");
        assert!(!p.auto_capitalize_tags);
        p.smart_quotes = false;
        p.curl_year_apostrophe = false;
        p.custom_dash = "em".into();
        p.auto_capitalize_tags = true;
        p.save(&path).unwrap();
        let q = Preferences::load(&path).unwrap();
        assert!(!q.smart_quotes && !q.curl_year_apostrophe && q.auto_capitalize_tags);
        assert_eq!(q.custom_dash, "em");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn auto_open_folder_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-auto_open_folder.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(p.auto_open_folder, "");
        p.auto_open_folder = "/tmp/drop".into();
        p.save(&path).unwrap();
        assert_eq!(
            Preferences::load(&path).unwrap().auto_open_folder,
            "/tmp/drop"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn reduce_motion_and_max_text_width_default_and_round_trip() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-accessibility.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(!p.reduce_motion);
        assert_eq!(p.max_text_width_px, 0);
        p.reduce_motion = true;
        p.max_text_width_px = 720;
        p.save(&path).unwrap();
        let back = Preferences::load(&path).unwrap();
        assert!(back.reduce_motion);
        assert_eq!(back.max_text_width_px, 720);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn copy_prefixes_default_and_round_trip() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-copy_prefixes.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(
            (
                p.send_prefix.as_str(),
                p.read_prefix.as_str(),
                p.marked_prefix.as_str()
            ),
            ("SEND_", "READ_", "MARKED_")
        );
        p.send_prefix = "X_".into();
        p.save(&path).unwrap();
        let q = Preferences::load(&path).unwrap();
        assert_eq!(
            (q.send_prefix.as_str(), q.read_prefix.as_str()),
            ("X_", "READ_")
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn timer_and_reader_prefs_default_and_round_trip() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-timer_prefs.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(
            (
                p.timer_alerts.as_str(),
                p.timer_profiles.as_str(),
                p.timer_profile.as_str(),
                p.readers.as_str()
            ),
            ("60,30", "College=9,3,6,10;HS=8,3,5,8", "", "Me=250")
        );
        p.timer_alerts = "10".into();
        p.timer_profiles = "X=1,2,3,4".into();
        p.timer_profile = "X".into();
        p.readers = "Me=250/300;Amy=200".into();
        p.save(&path).unwrap();
        let q = Preferences::load(&path).unwrap();
        assert_eq!(
            (
                q.timer_alerts.as_str(),
                q.timer_profiles.as_str(),
                q.timer_profile.as_str(),
                q.readers.as_str()
            ),
            ("10", "X=1,2,3,4", "X", "Me=250/300;Amy=200")
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn page_keys_jump_headings_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-page_keys_jump_headings.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(!p.page_keys_jump_headings);
        p.page_keys_jump_headings = true;
        p.save(&path).unwrap();
        assert!(Preferences::load(&path).unwrap().page_keys_jump_headings);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn condense_heading_mode_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-condense_heading_mode.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(p.condense_heading_mode, "respect");
        p.condense_heading_mode = "strict".into();
        p.save(&path).unwrap();
        assert_eq!(
            Preferences::load(&path).unwrap().condense_heading_mode,
            "strict"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn acronym_rules_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-acronym_rules.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(p.acronym_rules, "");
        p.acronym_rules = "a b = AB".into();
        p.save(&path).unwrap();
        assert_eq!(Preferences::load(&path).unwrap().acronym_rules, "a b = AB");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn f9_applies_emphasis_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-f9_applies_emphasis.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(!p.f9_applies_emphasis);
        p.f9_applies_emphasis = true;
        p.save(&path).unwrap();
        assert!(Preferences::load(&path).unwrap().f9_applies_emphasis);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn autosave_seconds_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-autosave_seconds.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(p.autosave_seconds, 0);
        p.autosave_seconds = 30;
        p.save(&path).unwrap();
        assert_eq!(Preferences::load(&path).unwrap().autosave_seconds, 30);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn keep_versions_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-keep_versions.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert_eq!(p.keep_versions, 20);
        p.keep_versions = 5;
        p.save(&path).unwrap();
        assert_eq!(Preferences::load(&path).unwrap().keep_versions, 5);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn reopen_last_session_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-reopen_last_session.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(p.reopen_last_session);
        p.reopen_last_session = false;
        p.save(&path).unwrap();
        assert!(!Preferences::load(&path).unwrap().reopen_last_session);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn print_header_defaults_and_round_trips() {
        let path = std::env::temp_dir().join(format!(
            "vimbatim-pref-{}-print_header.conf",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        let mut p = Preferences::load(&path).unwrap();
        assert!(!p.print_header);
        assert_eq!((p.debater_name.as_str(), p.school.as_str()), ("", ""));
        p.print_header = true;
        p.debater_name = "Jane Doe".into();
        p.school = "Hogwarts".into();
        p.save(&path).unwrap();
        let back = Preferences::load(&path).unwrap();
        assert!(back.print_header);
        assert_eq!(
            (back.debater_name.as_str(), back.school.as_str()),
            ("Jane Doe", "Hogwarts")
        );
        std::fs::remove_file(&path).ok();
    }
}
