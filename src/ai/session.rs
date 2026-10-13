use crate::ai::provider::AgentEvent;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ChatItem {
    User {
        text: String,
    },
    Assistant {
        text: String,
    },
    Tool {
        id: String,
        name: String,
        summary: String,
        status: ToolStatus,
    },
    Error {
        text: String,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub created_at: u64,
    pub provider_id: String,
    pub provider_session_id: Option<String>,
    pub items: Vec<ChatItem>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub created_at: u64,
}
impl Conversation {
    pub fn new(provider: &str) -> Self {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            id: n.as_millis().to_string(),
            title: String::new(),
            created_at: n.as_secs(),
            provider_id: provider.into(),
            provider_session_id: None,
            items: vec![],
        }
    }
    pub fn push_user(&mut self, s: &str) {
        if self.title.is_empty() {
            self.title = s.lines().next().unwrap_or("").chars().take(60).collect()
        }
        self.items.push(ChatItem::User { text: s.into() })
    }
    pub fn apply(&mut self, e: &AgentEvent) {
        match e {
            AgentEvent::SessionStarted(s) => self.provider_session_id = Some(s.clone()),
            AgentEvent::TextDelta(s) => {
                if let Some(ChatItem::Assistant { text }) = self.items.last_mut() {
                    text.push_str(s)
                } else {
                    self.items.push(ChatItem::Assistant { text: s.clone() })
                }
            }
            AgentEvent::ToolStarted { id, name, summary } => self.items.push(ChatItem::Tool {
                id: id.clone(),
                name: name.clone(),
                summary: summary.clone(),
                status: ToolStatus::Running,
            }),
            AgentEvent::ToolFinished { id, is_error } => {
                if let Some(ChatItem::Tool { status, .. }) = self
                    .items
                    .iter_mut()
                    .rev()
                    .find(|i| matches!(i,ChatItem::Tool{id:tid,..}if tid==id))
                {
                    *status = if *is_error {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Done
                    }
                }
            }
            AgentEvent::Error(s) => self.items.push(ChatItem::Error { text: s.clone() }),
            AgentEvent::Done => (),
        }
    }
    pub fn forget_session_if_turn_failed(&mut self) {
        let n = self.items.len();
        if n >= 2
            && matches!(self.items[n - 1], ChatItem::Error { .. })
            && matches!(self.items[n - 2], ChatItem::User { .. })
        {
            self.provider_session_id = None;
        }
    }
    pub fn end_turn(&mut self) {
        for i in &mut self.items {
            if let ChatItem::Tool { status, .. } = i {
                if *status == ToolStatus::Running {
                    *status = ToolStatus::Failed
                }
            }
        }
    }
}
pub fn sessions_dir() -> PathBuf {
    crate::recovery::app_data_dir().join("ai/sessions")
}
fn valid(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
pub fn save(dir: &Path, c: &Conversation) -> std::io::Result<()> {
    if c.items.is_empty() || !valid(&c.id) {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(
        dir.join(format!("{}.json", c.id)),
        serde_json::to_vec(c).map_err(std::io::Error::other)?,
    )
}
pub fn load(dir: &Path, id: &str) -> Option<Conversation> {
    if !valid(id) {
        return None;
    }
    serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.json"))).ok()?).ok()
}
pub fn list(dir: &Path) -> Vec<SessionSummary> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut v: Vec<_> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_slice::<Conversation>(&std::fs::read(e.path()).ok()?).ok())
        .map(|c| SessionSummary {
            id: c.id,
            title: c.title,
            created_at: c.created_at,
        })
        .collect();
    v.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_first_reply_clears_stale_provider_session_only_when_no_assistant_text_arrived() {
        let mut c = Conversation::new("claude-code");
        c.provider_session_id = Some("stale".into());
        c.push_user("prompt");
        c.apply(&AgentEvent::Error("resume failed".into()));
        c.forget_session_if_turn_failed();
        assert_eq!(c.provider_session_id, None);
        c.provider_session_id = Some("valid".into());
        c.push_user("again");
        c.apply(&AgentEvent::TextDelta("partial".into()));
        c.apply(&AgentEvent::Error("stopped".into()));
        c.forget_session_if_turn_failed();
        assert_eq!(c.provider_session_id.as_deref(), Some("valid"));
    }

    #[test]
    fn first_prompt_sets_a_character_bounded_title_once() {
        let mut c = Conversation::new("claude-code");
        c.push_user(&"é".repeat(100));
        assert_eq!(c.title.chars().count(), 60);
        c.push_user("second prompt");
        assert_eq!(c.title.chars().count(), 60);
        assert_eq!(c.items.len(), 2);
    }
    #[test]
    fn title_uses_only_the_first_line() {
        let mut c = Conversation::new("claude-code");
        c.push_user("line one\nline two");
        assert_eq!(c.title, "line one");
    }
    #[test]
    fn text_deltas_accumulate_in_one_assistant_item() {
        let mut c = Conversation::new("claude-code");
        c.push_user("hi");
        c.apply(&AgentEvent::TextDelta("Hel".into()));
        c.apply(&AgentEvent::TextDelta("lo".into()));
        assert_eq!(
            c.items.last(),
            Some(&ChatItem::Assistant {
                text: "Hello".into()
            })
        );
    }
    #[test]
    fn text_after_tool_creates_a_new_assistant_item() {
        let mut c = Conversation::new("claude-code");
        c.apply(&AgentEvent::TextDelta("Looking".into()));
        c.apply(&AgentEvent::ToolStarted {
            id: "t".into(),
            name: "read".into(),
            summary: "a".into(),
        });
        c.apply(&AgentEvent::ToolFinished {
            id: "t".into(),
            is_error: false,
        });
        c.apply(&AgentEvent::TextDelta("Found".into()));
        assert!(matches!(&c.items[0],ChatItem::Assistant{text} if text=="Looking"));
        assert!(matches!(
            &c.items[1],
            ChatItem::Tool {
                status: ToolStatus::Done,
                ..
            }
        ));
        assert!(matches!(&c.items[2],ChatItem::Assistant{text} if text=="Found"));
    }
    #[test]
    fn unknown_tool_results_are_ignored_and_errors_mark_matching_tool() {
        let mut c = Conversation::new("x");
        c.apply(&AgentEvent::ToolStarted {
            id: "t".into(),
            name: "read".into(),
            summary: String::new(),
        });
        c.apply(&AgentEvent::ToolFinished {
            id: "missing".into(),
            is_error: true,
        });
        c.apply(&AgentEvent::ToolFinished {
            id: "t".into(),
            is_error: true,
        });
        assert_eq!(c.items.len(), 1);
        assert!(matches!(
            &c.items[0],
            ChatItem::Tool {
                status: ToolStatus::Failed,
                ..
            }
        ));
    }
    #[test]
    fn session_id_and_errors_are_saved_as_events() {
        let mut c = Conversation::new("x");
        c.apply(&AgentEvent::SessionStarted("s1".into()));
        c.apply(&AgentEvent::Error("failed".into()));
        assert_eq!(c.provider_session_id.as_deref(), Some("s1"));
        assert_eq!(
            c.items,
            vec![ChatItem::Error {
                text: "failed".into()
            }]
        );
    }
    #[test]
    fn end_turn_fails_any_tool_still_running() {
        let mut c = Conversation::new("x");
        c.apply(&AgentEvent::ToolStarted {
            id: "t".into(),
            name: "read".into(),
            summary: String::new(),
        });
        c.end_turn();
        assert!(matches!(
            &c.items[0],
            ChatItem::Tool {
                status: ToolStatus::Failed,
                ..
            }
        ));
    }
    #[test]
    fn sessions_round_trip_and_list_newest_first() {
        let dir = crate::ai::test_dir("sessions-order");
        let mut old = Conversation::new("x");
        old.id = "100".into();
        old.created_at = 100;
        old.push_user("older");
        let mut new = Conversation::new("x");
        new.id = "200".into();
        new.created_at = 200;
        new.push_user("newer");
        new.apply(&AgentEvent::TextDelta("reply".into()));
        save(&dir, &old).unwrap();
        save(&dir, &new).unwrap();
        assert_eq!(load(&dir, "200"), Some(new));
        assert_eq!(
            list(&dir)
                .iter()
                .map(|s| s.title.as_str())
                .collect::<Vec<_>>(),
            vec!["newer", "older"]
        );
    }
    #[test]
    fn listing_skips_corrupt_foreign_and_missing_files() {
        let dir = crate::ai::test_dir("sessions-junk");
        std::fs::write(dir.join("bad.json"), "{nope").unwrap();
        std::fs::write(dir.join("notes.txt"), "hi").unwrap();
        assert!(list(&dir).is_empty());
        assert!(list(&dir.join("missing")).is_empty());
        assert_eq!(load(&dir, "bad"), None);
    }
    #[test]
    fn session_loading_rejects_path_traversal_and_empty_ids() {
        let dir = crate::ai::test_dir("sessions-path");
        assert_eq!(load(&dir, "../secret"), None);
        assert_eq!(load(&dir, ""), None);
    }
    #[test]
    fn empty_conversations_are_not_written() {
        let dir = crate::ai::test_dir("sessions-empty");
        save(&dir, &Conversation::new("x")).unwrap();
        assert!(list(&dir).is_empty());
    }
}
