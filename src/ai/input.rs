/// Prompt text and keyboard-completion state for the AI sidebar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PromptInput {
    pub text: String,
    pub popup_index: usize,
    /// Byte offset into `text`, always on a character boundary.
    pub cursor: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Mention,
    Skill,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub kind: CompletionKind,
    pub query: String,
}
/// Drawn at the cursor; it sits inside the displayed text, so click offsets
/// past it are shifted back by `PromptInput::index_from_display`.
pub const CARET: &str = "▏";
impl PromptInput {
    pub fn insert(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
        self.popup_index = 0
    }
    pub fn backspace(&mut self) {
        if let Some(c) = self.text[..self.cursor].chars().next_back() {
            self.cursor -= c.len_utf8();
            self.text.remove(self.cursor);
        }
        self.popup_index = 0
    }
    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
        self.popup_index = 0
    }
    pub fn take(&mut self) -> String {
        self.popup_index = 0;
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }
    /// Moves the cursor to `index`, snapped back onto a character boundary.
    pub fn set_cursor(&mut self, index: usize) {
        let mut i = index.min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        self.cursor = i;
        self.popup_index = 0
    }
    pub fn left(&mut self) {
        if let Some(c) = self.text[..self.cursor].chars().next_back() {
            self.set_cursor(self.cursor - c.len_utf8())
        }
    }
    pub fn right(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.set_cursor(self.cursor + c.len_utf8())
        }
    }
    fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }
    fn line_end(&self, at: usize) -> usize {
        self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |i| at + i)
    }
    pub fn home(&mut self) {
        self.set_cursor(self.line_start(self.cursor))
    }
    pub fn end(&mut self) {
        self.set_cursor(self.line_end(self.cursor))
    }
    // ponytail: up/down step between typed lines (Shift+Enter), not the
    // visual rows of a wrapped line; map through the text layout if that
    // matters.
    fn column_in(&self, start: usize, column: usize) -> usize {
        let end = self.line_end(start);
        self.text[start..end]
            .char_indices()
            .nth(column)
            .map_or(end, |(i, _)| start + i)
    }
    pub fn up(&mut self) {
        let start = self.line_start(self.cursor);
        if start == 0 {
            return self.set_cursor(0);
        }
        let column = self.text[start..self.cursor].chars().count();
        self.set_cursor(self.column_in(self.line_start(start - 1), column))
    }
    pub fn down(&mut self) {
        let end = self.line_end(self.cursor);
        if end == self.text.len() {
            return self.set_cursor(end);
        }
        let column = self.text[self.line_start(self.cursor)..self.cursor]
            .chars()
            .count();
        self.set_cursor(self.column_in(end + 1, column))
    }
    /// The prompt as drawn while focused: the text with the caret in it.
    pub fn display(&self) -> String {
        format!(
            "{}{CARET}{}",
            &self.text[..self.cursor],
            &self.text[self.cursor..]
        )
    }
    /// Converts a byte offset in `display()` back to one in `text`.
    pub fn index_from_display(&self, index: usize) -> usize {
        if index > self.cursor {
            index.saturating_sub(CARET.len()).max(self.cursor)
        } else {
            index
        }
    }
    /// Start of the token being completed and where it ends. A mention is
    /// the word before the cursor; a `/` command is the whole prompt.
    fn start(&self) -> Option<(usize, usize, CompletionKind)> {
        if self.text.starts_with('/') && !self.text.contains(char::is_whitespace) {
            return Some((0, self.text.len(), CompletionKind::Skill));
        }
        let before = &self.text[..self.cursor];
        let s = before
            .rfind(char::is_whitespace)
            .map(|i| i + before[i..].chars().next().map_or(1, char::len_utf8))
            .unwrap_or(0);
        before[s..]
            .starts_with('@')
            .then_some((s, self.cursor, CompletionKind::Mention))
    }
    pub fn completion(&self) -> Option<Completion> {
        let (s, e, k) = self.start()?;
        Some(Completion {
            kind: k,
            query: self.text[s + 1..e].into(),
        })
    }
    pub fn accept(&mut self, v: &str) {
        if let Some((s, e, _)) = self.start() {
            self.text.replace_range(s + 1..e, &format!("{v} "));
            self.cursor = s + 1 + v.len() + 1;
            self.popup_index = 0
        }
    }
}
/// Returns at most eight case-insensitive completion matches.
pub fn filter(items: &[String], query: &str) -> Vec<String> {
    let q = query.to_lowercase();
    items
        .iter()
        .filter(|s| s.to_lowercase().contains(&q))
        .take(8)
        .cloned()
        .collect()
}
/// Applies a printable key to a prompt/settings value; returns false if unhandled.
pub fn apply_key(text: &mut String, k: &gpui::Keystroke, multiline: bool) -> bool {
    if k.modifiers.control || k.modifiers.platform {
        return false;
    }
    match k.key.as_str() {
        "backspace" => {
            text.pop();
            true
        }
        "enter" if multiline => {
            text.push('\n');
            true
        }
        "enter" | "escape" | "tab" | "up" | "down" | "left" | "right" => false,
        "space" => {
            text.push(' ');
            true
        }
        _ => {
            if let Some(s) = k.key_char.as_deref().filter(|s| !s.is_empty()) {
                text.push_str(s);
                true
            } else {
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completion_replacement_and_filter_are_bounded() {
        let mut input = PromptInput {
            text: "explain @Card".into(),
            popup_index: 0,
            cursor: 13,
        };
        assert_eq!(
            input.completion().unwrap(),
            Completion {
                kind: CompletionKind::Mention,
                query: "Card".into()
            }
        );
        input.accept("Card.docx");
        assert_eq!(input.text, "explain @Card.docx ");
        input.backspace();
        assert_eq!(
            filter(
                &["Card.docx".into(), "card2".into(), "Other".into()],
                "card"
            ),
            vec!["Card.docx", "card2"]
        );
    }

    fn input(text: &str) -> PromptInput {
        PromptInput {
            text: text.into(),
            popup_index: 0,
            cursor: text.len(),
        }
    }
    #[test]
    fn backspace_removes_one_unicode_scalar_and_is_safe_on_empty() {
        let mut i = input("café—");
        i.backspace();
        assert_eq!(i.text, "café");
        i.backspace();
        assert_eq!(i.text, "caf");
        let mut e = input("");
        e.backspace();
        assert_eq!(e.text, "");
    }
    #[test]
    fn take_clears_text_and_popup_index() {
        let mut i = input("hello");
        i.popup_index = 3;
        assert_eq!(i.take(), "hello");
        assert_eq!(i.text, "");
        assert_eq!(i.popup_index, 0);
    }
    #[test]
    fn slash_and_at_completions_only_apply_to_trailing_tokens() {
        assert_eq!(
            input("/cu").completion(),
            Some(Completion {
                kind: CompletionKind::Skill,
                query: "cu".into()
            })
        );
        assert_eq!(input("/cut now").completion(), None);
        assert_eq!(input("say /cut").completion(), None);
        assert_eq!(
            input("compare @Aff").completion(),
            Some(Completion {
                kind: CompletionKind::Mention,
                query: "Aff".into()
            })
        );
        assert_eq!(
            input("@").completion(),
            Some(Completion {
                kind: CompletionKind::Mention,
                query: String::new()
            })
        );
        assert_eq!(input("compare @Aff ").completion(), None);
        assert_eq!(input("mail a@b").completion(), None);
    }
    #[test]
    fn accept_replaces_only_the_completion_token() {
        let mut i = input("compare @Af");
        i.popup_index = 2;
        i.accept("Aff/1AC.docx");
        assert_eq!(i.text, "compare @Aff/1AC.docx ");
        assert_eq!(i.popup_index, 0);
        let mut s = input("/cu");
        s.accept("cut-card");
        assert_eq!(s.text, "/cut-card ");
    }
    #[test]
    fn accept_without_completion_changes_nothing() {
        let mut i = input("plain text");
        i.accept("x");
        assert_eq!(i.text, "plain text");
    }
    #[test]
    fn filter_caps_eight_case_insensitive_matches() {
        let files: Vec<String> = (0..20).map(|n| format!("File{n}.docx")).collect();
        assert_eq!(filter(&files, "").len(), 8);
        assert_eq!(filter(&files, "file1").len(), 8);
        assert!(filter(&files, "zzz").is_empty());
    }
    #[test]
    fn cursor_moves_and_edits_inside_multibyte_multiline_text() {
        let mut i = input("café\nab");
        i.up();
        assert_eq!(i.cursor, 2);
        i.insert("é");
        assert_eq!((i.text.as_str(), i.cursor), ("caéfé\nab", 4));
        i.end();
        i.right();
        i.right();
        i.delete();
        assert_eq!(i.text, "caéfé\na");
        i.home();
        i.left();
        i.backspace();
        assert_eq!((i.text.as_str(), i.cursor), ("caéf\na", 5));
        i.down();
        assert_eq!(i.cursor, i.text.len());
        i.set_cursor(3);
        assert_eq!(i.cursor, 2);
        i.up();
        assert_eq!(i.cursor, 0);
    }
    #[test]
    fn clicks_in_the_drawn_text_map_past_the_caret() {
        let mut i = input("hello");
        i.set_cursor(2);
        assert_eq!(i.display(), "he▏llo");
        assert_eq!(i.index_from_display(1), 1);
        assert_eq!(i.index_from_display(3), 2);
        assert_eq!(i.index_from_display(2 + CARET.len() + 2), 4);
    }
    #[test]
    fn mention_completes_at_the_cursor_and_keeps_the_text_after_it() {
        let mut i = input("see @Af please");
        i.set_cursor(7);
        assert_eq!(i.completion().unwrap().query, "Af");
        i.accept("Aff.docx");
        assert_eq!(i.text, "see @Aff.docx  please");
        assert_eq!(i.cursor, 14);
    }
}
