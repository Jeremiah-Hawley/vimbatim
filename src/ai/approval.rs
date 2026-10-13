use crate::ai::{settings::EditMode, tools::EditPreview};
use serde_json::Value;
use std::sync::mpsc::Sender;
pub const DECLINED: &str =
    "The user declined this edit. Do not retry it unchanged; ask what they want instead.";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Run,
    Ask,
}
pub fn decide(edit: bool, mode: EditMode, accept_all: bool) -> Decision {
    if edit && mode == EditMode::Ask && !accept_all {
        Decision::Ask
    } else {
        Decision::Run
    }
}
pub struct PendingEdit {
    pub id: u64,
    pub tool: String,
    pub args: Value,
    pub preview: EditPreview,
    reply: Sender<Result<String, String>>,
}
impl PendingEdit {
    pub fn new(
        id: u64,
        tool: String,
        args: Value,
        preview: EditPreview,
        reply: Sender<Result<String, String>>,
    ) -> Self {
        Self {
            id,
            tool,
            args,
            preview,
            reply,
        }
    }
    pub fn resolve(self, result: Result<String, String>) {
        let _ = self.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_policy_only_prompts_for_edits_in_ask_mode() {
        assert_eq!(decide(true, EditMode::Ask, false), Decision::Ask);
        assert_eq!(decide(true, EditMode::Ask, true), Decision::Run);
        assert_eq!(decide(true, EditMode::Apply, false), Decision::Run);
        assert_eq!(decide(false, EditMode::Ask, false), Decision::Run);
    }
    #[test]
    fn resolve_returns_reply_without_panicking_if_receiver_is_gone() {
        let (tx, rx) = std::sync::mpsc::channel();
        let edit = PendingEdit::new(
            1,
            "x".into(),
            serde_json::json!({}),
            EditPreview {
                document: "A".into(),
                before: String::new(),
                after: String::new(),
                tab: None,
            },
            tx,
        );
        edit.resolve(Err(DECLINED.into()));
        assert_eq!(rx.recv().unwrap(), Err(DECLINED.into()));
        let (tx, rx) = std::sync::mpsc::channel();
        drop(rx);
        PendingEdit::new(
            2,
            "x".into(),
            serde_json::json!({}),
            EditPreview {
                document: "A".into(),
                before: String::new(),
                after: String::new(),
                tab: None,
            },
            tx,
        )
        .resolve(Ok("ok".into()));
    }
}
