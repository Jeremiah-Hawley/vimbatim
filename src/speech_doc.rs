use crate::document::{Run, TabId};

pub const MARKER_COLOR: &str = "FF0000";
pub const MARKER_SIZE: u16 = 32;

pub fn marker_text(time: &str) -> String {
    format!("~ Marked {time} ~ ")
}

pub fn marker_run(time: &str) -> Run {
    Run {
        text: marker_text(time),
        color: Some(MARKER_COLOR.into()),
        size: MARKER_SIZE,
        ..Run::default()
    }
}

pub fn pick_speech_tab(tabs: &[(TabId, &str)], marked: Option<TabId>) -> Option<TabId> {
    marked
        .filter(|m| tabs.iter().any(|(id, _)| id == m))
        .or_else(|| {
            tabs.iter()
                .filter(|(_, title)| title.to_ascii_lowercase().contains("speech"))
                .map(|(id, _)| *id)
                .max()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_text_is_verbatims_exact_string() {
        assert_eq!(marker_text("07:32"), "~ Marked 07:32 ~ ");
        let r = marker_run("07:32");
        assert_eq!((r.color.as_deref(), r.size), (Some("FF0000"), 32));
    }

    #[test]
    fn pick_speech_tab_prefers_the_mark_then_the_newest_speech_title() {
        let tabs = [
            (TabId(0), "notes"),
            (TabId(1), "Speech 1AC"),
            (TabId(2), "speech 2AC"),
        ];
        assert_eq!(pick_speech_tab(&tabs, None), Some(TabId(2)));
        assert_eq!(pick_speech_tab(&tabs, Some(TabId(1))), Some(TabId(1)));
        assert_eq!(pick_speech_tab(&tabs, Some(TabId(9))), Some(TabId(2))); // closed mark ignored
        assert_eq!(pick_speech_tab(&tabs[..1], None), None);
    }
}
