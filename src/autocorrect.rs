/// Which quote to insert for a typed `'` or `"`. `prev` is the character before
/// it, `None` at the start of a line. Opens after a line start, whitespace,
/// `([{`, a dash, or another opening quote; closes otherwise.
pub fn quote_for(prev: Option<char>, typed: char) -> char {
    let opens = match prev {
        None => true,
        Some(c) => c.is_whitespace() || "([{-–—‘“".contains(c),
    };
    match (typed == '"', opens) {
        (true, true) => '“',
        (true, false) => '”',
        (false, true) => '‘',
        (false, false) => '’',
    }
}

/// True when a digit follows an opening `‘`, so the caller turns it into `’`
/// (`'24` becomes `’24`).
pub fn year_apostrophe(prev: char, typed: char) -> bool {
    prev == '‘' && typed.is_ascii_digit()
}

/// The dash inserted for a `custom_dash` setting, or `None` when off.
pub fn dash_for(setting: &str) -> Option<&'static str> {
    match setting {
        "em" => Some("—"),
        "en" => Some("–"),
        "em_spaced" => Some(" — "),
        "en_spaced" => Some(" – "),
        _ => None,
    }
}

/// Parses `from -> to` lines. Blank lines, lines without `->`, and lines with
/// an empty side are skipped.
pub fn parse_autocorrect(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.split_once("->"))
        .map(|(from, to)| (from.trim().to_string(), to.trim().to_string()))
        .filter(|(from, to)| !from.is_empty() && !to.is_empty())
        .collect()
}

/// Applies the case the user typed to the replacement: all-caps (2+ letters)
/// becomes uppercase, first-letter capital becomes a capitalized replacement,
/// anything else is left as written.
pub fn adapt_case(typed: &str, replacement: &str) -> String {
    let letters: Vec<char> = typed.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() >= 2 && letters.iter().all(|c| c.is_uppercase()) {
        return replacement.to_uppercase();
    }
    let first_upper = letters.first().is_some_and(|c| c.is_uppercase());
    if first_upper && letters.iter().skip(1).all(|c| c.is_lowercase()) {
        let mut chars = replacement.chars();
        return match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => String::new(),
        };
    }
    replacement.to_string()
}

/// The word ending at the cursor: the run after the last whitespace or
/// punctuation in `.,;:!?()`. `None` when empty.
pub fn word_before(text_before_cursor: &str) -> Option<&str> {
    text_before_cursor
        .rsplit(|c: char| c.is_whitespace() || ".,;:!?()".contains(c))
        .next()
        .filter(|word| !word.is_empty())
}

/// The replacement for `word` from the autocorrect list (case-insensitive
/// match), with the typed case applied.
pub fn lookup(list: &[(String, String)], word: &str) -> Option<String> {
    list.iter()
        .find(|(from, _)| from.to_lowercase() == word.to_lowercase())
        .map(|(_, to)| adapt_case(word, to))
}

/// True when the text ends in `---`, the trigger for a custom dash.
pub fn is_triple_dash(before_cursor_including_typed: &str) -> bool {
    before_cursor_including_typed.ends_with("---")
}

/// Byte index of the letter to capitalize, given the paragraph text up to the
/// cursor ending in the trigger char just typed. `None` when no capital is
/// wanted.
pub fn capitalize_target(text_before_cursor: &str) -> Option<usize> {
    let mut chars = text_before_cursor.chars();
    chars.next_back();
    let text = chars.as_str();

    let word = text.rsplit(char::is_whitespace).next()?;
    let start = text.len() - word.len();
    if !word.starts_with(char::is_lowercase) {
        return None;
    }
    if word == "i" {
        return Some(start);
    }
    let prefix = &text[..start];
    if prefix.trim().is_empty() {
        return Some(start);
    }

    let before = prefix.trim_end();
    if !before.ends_with(['.', '!', '?']) {
        return None;
    }
    let token = before.rsplit(char::is_whitespace).next().unwrap_or("");
    let abbreviation = ["etc.", "vs.", "e.g.", "i.e.", "pp.", "cf.", "al."]
        .iter()
        .any(|a| token.eq_ignore_ascii_case(a));
    let initial = token.len() == 2
        && token.starts_with(|c: char| c.is_ascii_uppercase())
        && token.ends_with('.');
    if abbreviation || initial || token.ends_with("...") {
        return None;
    }
    Some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_open_after_space_bracket_dash_and_line_start() {
        for prev in [None, Some(' '), Some('('), Some('—'), Some('“')] {
            assert_eq!(quote_for(prev, '"'), '“');
            assert_eq!(quote_for(prev, '\''), '‘');
        }
        assert_eq!(quote_for(Some('n'), '\''), '’'); // don't
        assert_eq!(quote_for(Some('i'), '"'), '”');
    }

    #[test]
    fn digit_after_an_opening_single_quote_makes_an_apostrophe() {
        assert!(year_apostrophe('‘', '2'));
        assert!(!year_apostrophe('‘', 'a'));
        assert!(!year_apostrophe('’', '2'));
    }

    #[test]
    fn dash_settings_map_to_their_characters() {
        assert_eq!(dash_for("em"), Some("—"));
        assert_eq!(dash_for("en_spaced"), Some(" – "));
        assert_eq!(dash_for("off"), None);
        assert_eq!(dash_for("nonsense"), None);
    }

    #[test]
    fn replacement_case_follows_what_was_typed() {
        assert_eq!(adapt_case("fwk", "framework"), "framework");
        assert_eq!(adapt_case("Fwk", "framework"), "Framework");
        assert_eq!(adapt_case("FWK", "framework"), "FRAMEWORK");
    }

    #[test]
    fn parse_autocorrect_skips_blank_and_malformed_lines() {
        let v = parse_autocorrect("fwk -> framework\n\nbad line\n(c) -> ©\n -> x");
        assert_eq!(
            v,
            [
                ("fwk".to_string(), "framework".to_string()),
                ("(c)".to_string(), "©".to_string())
            ]
        );
    }

    #[test]
    fn word_before_stops_at_whitespace_and_punctuation() {
        assert_eq!(word_before("the fwk"), Some("fwk"));
        assert_eq!(word_before("(fwk"), Some("fwk"));
        assert_eq!(word_before("the "), None);
    }

    #[test]
    fn lookup_ignores_case_and_adapts_it() {
        let list = parse_autocorrect("fwk -> framework");
        assert_eq!(lookup(&list, "Fwk").as_deref(), Some("Framework"));
        assert_eq!(lookup(&list, "xyz"), None);
    }

    #[test]
    fn capitalize_target_finds_sentence_starts_only() {
        assert_eq!(capitalize_target("the "), Some(0));
        assert_eq!(capitalize_target("Warming bad. it "), Some(13));
        assert_eq!(capitalize_target("so i "), Some(3));
        assert_eq!(capitalize_target("see etc. more "), None);
        assert_eq!(capitalize_target("J. smith "), None);
        assert_eq!(capitalize_target("wait... then "), None);
        assert_eq!(capitalize_target("(i) first "), None); // enumeration marker
        assert_eq!(capitalize_target("Already "), None);
        assert_eq!(capitalize_target("mid sentence "), None);
    }
}
