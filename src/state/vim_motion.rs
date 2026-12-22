use super::*;

pub(super) fn clamp_to_char_boundary(content: &str, byte: usize) -> usize {
    // Clamps to the content and to a char boundary at or before.
    let byte = byte.min(content.len());
    if content.is_char_boundary(byte) {
        byte
    } else {
        (0..byte)
            .rev()
            .find(|&i| content.is_char_boundary(i))
            .unwrap_or(0)
    }
}

pub(super) fn char_left(content: &str, cursor: usize) -> usize {
    if cursor == 0 {
        return 0;
    }
    content[..cursor]
        .char_indices()
        .last()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

pub(super) fn char_right(content: &str, cursor: usize) -> usize {
    if cursor >= content.len() {
        return content.len();
    }
    content[cursor..]
        .char_indices()
        .nth(1)
        .map(|(i, _)| cursor + i)
        .unwrap_or(content.len())
}

pub(super) fn line_down(content: &str, cursor: usize) -> usize {
    let start = line_start(content, cursor);
    let end = line_end(content, cursor);
    if end >= content.len() {
        return cursor;
    } // last line, nothing below
    let col = content[start..cursor].chars().count();
    let next_start = end + 1; // skip the '\n'
    let next_end = line_end(content, next_start);
    byte_offset_for_col(&content[next_start..next_end], col) + next_start
}

pub(super) fn line_up(content: &str, cursor: usize) -> usize {
    let start = line_start(content, cursor);
    if start == 0 {
        return cursor;
    } // first line, nothing above
    let col = content[start..cursor].chars().count();
    let prev_end = start - 1; // the '\n' ending the previous line
    let prev_start = line_start(content, prev_end);
    byte_offset_for_col(&content[prev_start..prev_end], col) + prev_start
}

pub(super) fn line_start(content: &str, pos: usize) -> usize {
    content[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0)
}

pub(super) fn line_end(content: &str, pos: usize) -> usize {
    content[pos..]
        .find('\n')
        .map(|i| pos + i)
        .unwrap_or(content.len())
}

pub(super) fn line_index_for(content: &str, pos: usize) -> usize {
    content[..line_start(content, pos)].matches('\n').count()
}

pub(super) fn first_nonblank(content: &str, pos: usize) -> usize {
    let start = line_start(content, pos);
    let end = line_end(content, pos);
    content[start..end]
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(i, _)| start + i)
        .unwrap_or(end)
}

pub(super) fn underscore_motion(content: &str, pos: usize, count: usize) -> usize {
    // `_`: first non-blank `count - 1` lines down.
    let mut start = line_start(content, pos);
    for _ in 0..count.saturating_sub(1) {
        let end = line_end(content, start);
        if end >= content.len() {
            break;
        }
        start = end + 1;
    }
    first_nonblank(content, start)
}

pub(super) fn operator_forces_linewise(operator: char) -> bool {
    // `>`/`<` are always linewise; `gu`/`gU` follow the motion.
    matches!(operator, '>' | '<')
}

pub(super) fn linewise_bounds_for_operator(
    operator: char,
    start: usize,
    end: usize,
    content: &str,
) -> (usize, usize) {
    // Linewise `c` keeps the trailing newline (empties the lines); others include it.
    if operator == 'c' {
        (start, end)
    } else if end < content.len() {
        (start, end + 1)
    } else {
        (start, end)
    }
}

pub(super) fn vim_operator_motion_range(
    operator: char,
    cursor: usize,
    target: usize,
    kind: MotionKind,
    content: &str,
) -> (usize, usize) {
    // `[start, end)` for a motion per its `MotionKind`; cursor and target may be in either order.
    let kind = if operator_forces_linewise(operator) {
        MotionKind::Linewise
    } else {
        kind
    };
    let (min, max) = if cursor <= target {
        (cursor, target)
    } else {
        (target, cursor)
    };
    match kind {
        MotionKind::ExclusiveChar => (min, max),
        MotionKind::InclusiveChar => (min, char_right(content, max)),
        MotionKind::Linewise => {
            let start = line_start(content, min);
            let end = line_end(content, max);
            linewise_bounds_for_operator(operator, start, end, content)
        }
    }
}

pub(super) fn vim_operator_doubled_range(
    operator: char,
    cursor: usize,
    count: usize,
    content: &str,
) -> (usize, usize) {
    // `dd`-style range over `count` lines.
    let start = line_start(content, cursor);
    let mut end_pos = cursor;
    for _ in 0..count.saturating_sub(1) {
        let line_end_pos = line_end(content, end_pos);
        if line_end_pos >= content.len() {
            break;
        }
        end_pos = line_end_pos + 1;
    }
    let end = line_end(content, end_pos);
    linewise_bounds_for_operator(operator, start, end, content)
}

pub(super) fn line_offset(content: &str, line_idx: usize) -> usize {
    let mut offset = 0;
    for _ in 0..line_idx {
        let end = line_end(content, offset);
        if end >= content.len() {
            break;
        } // no more lines; clamp here
        offset = end + 1;
    }
    offset
}

pub(super) fn byte_offset_for_line_col(content: &str, line: usize, col: usize) -> usize {
    let start = line_offset(content, line);
    let end = line_end(content, start);
    byte_offset_for_col(&content[start..end], col) + start
}

pub(super) fn byte_offset_for_col(line: &str, col: usize) -> usize {
    line.char_indices()
        .nth(col)
        .map(|(i, _)| i)
        .unwrap_or(line.len())
}

pub(super) fn split_vim_command_buf(buf: &str) -> (Option<usize>, Option<char>) {
    // `[digits]*[trigger]?`: a trigger is always last.
    let trigger = buf.chars().last().filter(|c| !c.is_ascii_digit());
    let digit_part = match trigger {
        Some(t) => &buf[..buf.len() - t.len_utf8()],
        None => buf,
    };
    let count = if digit_part.is_empty() {
        None
    } else {
        digit_part.parse::<usize>().ok()
    };
    (count, trigger)
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub(super) enum CharClass {
    Word,
    Punct,
    Space,
}

pub(super) fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

pub(super) fn big_word_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Word
    }
}

pub(super) fn skip_whitespace(content: &str, from: usize) -> usize {
    content[from..]
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(i, _)| from + i)
        .unwrap_or(content.len())
}

pub(super) fn word_forward(content: &str, pos: usize) -> usize {
    // vim `w`.
    word_forward_classified(content, pos, char_class)
}

pub(super) fn word_forward_big(content: &str, pos: usize) -> usize {
    // vim `W`.
    word_forward_classified(content, pos, big_word_class)
}

pub(super) fn word_forward_classified(
    content: &str,
    pos: usize,
    classify: fn(char) -> CharClass,
) -> usize {
    if pos >= content.len() {
        return pos;
    }
    let start_class = classify(content[pos..].chars().next().unwrap());
    // Find where the current char-class run ends; if it runs to the end of
    // the document without changing class, idx stays at content.len().
    let mut idx = content.len();
    for (i, c) in content[pos..].char_indices() {
        if classify(c) != start_class {
            idx = pos + i;
            break;
        }
    }
    // Ended on whitespace: skip to the next word.
    if idx < content.len() && classify(content[idx..].chars().next().unwrap()) != CharClass::Space {
        return idx;
    }
    skip_whitespace(content, idx)
}

pub(super) fn word_end(content: &str, pos: usize) -> usize {
    // vim `e`.
    word_end_classified(content, pos, char_class)
}

pub(super) fn word_end_big(content: &str, pos: usize) -> usize {
    // vim `E`.
    word_end_classified(content, pos, big_word_class)
}

pub(super) fn word_end_classified(
    content: &str,
    pos: usize,
    classify: fn(char) -> CharClass,
) -> usize {
    if pos >= content.len() {
        return pos;
    }
    let cur_char = content[pos..].chars().next().unwrap();
    let cur_class = classify(cur_char);
    let next_idx = pos + cur_char.len_utf8();
    let next_class =
        (next_idx < content.len()).then(|| classify(content[next_idx..].chars().next().unwrap()));
    let at_word_end =
        cur_class == CharClass::Space || next_class.map(|c| c != cur_class).unwrap_or(true);

    let i = if at_word_end {
        let skip_from = if cur_class == CharClass::Space {
            pos
        } else {
            next_idx
        };
        skip_whitespace(content, skip_from)
    } else {
        next_idx
    };
    if i >= content.len() {
        return content.len();
    }

    // Walk forward through the run starting at `i`, tracking the byte
    // offset of its last character (not the byte just past it).
    let run_class = classify(content[i..].chars().next().unwrap());
    let mut last = i;
    for (off, c) in content[i..].char_indices() {
        if classify(c) != run_class {
            break;
        }
        last = i + off;
    }
    last
}

pub(super) fn word_backward(content: &str, pos: usize) -> usize {
    // vim `b`.
    word_backward_classified(content, pos, char_class)
}

pub(super) fn word_backward_big(content: &str, pos: usize) -> usize {
    // vim `B`.
    word_backward_classified(content, pos, big_word_class)
}

pub(super) fn word_backward_classified(
    content: &str,
    pos: usize,
    classify: fn(char) -> CharClass,
) -> usize {
    if pos == 0 {
        return 0;
    }
    // `b` looks before the cursor even at a word start.
    let mut i = content[..pos]
        .char_indices()
        .last()
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    // Skip backward over any whitespace between the cursor and the
    // preceding word.
    loop {
        let c = content[i..].chars().next().unwrap();
        if !c.is_whitespace() {
            break;
        }
        if i == 0 {
            return 0;
        }
        i = content[..i]
            .char_indices()
            .last()
            .map(|(idx, _)| idx)
            .unwrap_or(0);
    }
    // Walk backward while the previous char shares this run's class, to
    // find the start of the run `i` landed in.
    let class = classify(content[i..].chars().next().unwrap());
    loop {
        if i == 0 {
            break;
        }
        let prev = content[..i]
            .char_indices()
            .last()
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        if classify(content[prev..].chars().next().unwrap()) != class {
            break;
        }
        i = prev;
    }
    i
}

pub(super) fn is_blank_line(content: &str, line_start_pos: usize) -> bool {
    line_start_pos == line_end(content, line_start_pos)
}

pub(super) fn paragraph_forward(content: &str, pos: usize) -> usize {
    // Next blank line strictly after the current line.
    let mut end = line_end(content, pos);
    loop {
        if end >= content.len() {
            return content.len();
        }
        let next_start = end + 1; // skip the '\n'
        if is_blank_line(content, next_start) {
            return next_start;
        }
        end = line_end(content, next_start);
    }
}

pub(super) fn paragraph_backward(content: &str, pos: usize) -> usize {
    // Previous blank line strictly before.
    let mut start = line_start(content, pos);
    loop {
        if start == 0 {
            return 0;
        }
        let prev_end = start - 1; // the '\n' ending the previous line
        let prev_start = line_start(content, prev_end);
        if is_blank_line(content, prev_start) {
            return prev_start;
        }
        start = prev_start;
    }
}

// ── Text objects: iw/aw, is/as, ip/ap, i"/a", i'/a', brackets ────────

pub(super) fn resolve_vim_text_object(
    content: &str,
    cursor: usize,
    object_char: char,
    inner: bool,
) -> Option<(usize, usize)> {
    match object_char {
        'w' => Some(text_object_word(content, cursor, inner)),
        's' => text_object_sentence(content, cursor, inner),
        'p' => text_object_paragraph(content, cursor, inner),
        '"' => text_object_quote(content, cursor, '"', inner),
        '\'' => text_object_quote(content, cursor, '\'', inner),
        '(' | ')' => text_object_bracket(content, cursor, '(', ')', inner),
        '[' | ']' => text_object_bracket(content, cursor, '[', ']', inner),
        '{' | '}' => text_object_bracket(content, cursor, '{', '}', inner),
        _ => None,
    }
}

pub(super) fn char_class_run_start(content: &str, cursor: usize, class: CharClass) -> usize {
    let mut start = cursor;
    for (i, c) in content[..cursor].char_indices().rev() {
        if char_class(c) != class {
            break;
        }
        start = i;
    }
    start
}

pub(super) fn char_class_run_end(content: &str, cursor: usize, class: CharClass) -> usize {
    let mut end = cursor;
    for (i, c) in content[cursor..].char_indices() {
        if char_class(c) != class {
            break;
        }
        end = cursor + i + c.len_utf8();
    }
    end
}

pub(super) fn text_object_word(content: &str, cursor: usize, inner: bool) -> (usize, usize) {
    // `aw` adds trailing whitespace, else leading.
    let Some(ch) = content[cursor.min(content.len())..].chars().next() else {
        return (cursor, cursor);
    };
    let class = char_class(ch);
    let start = char_class_run_start(content, cursor, class);
    let end = char_class_run_end(content, cursor, class);
    if inner || class == CharClass::Space {
        // aw on whitespace itself just behaves like iw — there's no
        // "adjacent whitespace" to additionally swallow.
        return (start, end);
    }
    if end < content.len() && char_class(content[end..].chars().next().unwrap()) == CharClass::Space
    {
        (start, char_class_run_end(content, end, CharClass::Space))
    } else if start > 0
        && char_class(content[..start].chars().next_back().unwrap()) == CharClass::Space
    {
        (
            char_class_run_start(content, start - 1, CharClass::Space),
            end,
        )
    } else {
        (start, end)
    }
}

pub(super) fn is_sentence_end_punct(c: char) -> bool {
    matches!(c, '.' | '!' | '?')
}

pub(super) fn text_object_sentence(
    content: &str,
    cursor: usize,
    inner: bool,
) -> Option<(usize, usize)> {
    // Sentence ends at `.!?` plus whitespace; abbreviations and quotes aren't handled.
    if content.is_empty() {
        return None;
    }
    let cursor = cursor.min(content.len());

    let mut end = None;
    for (i, c) in content[cursor..].char_indices() {
        if is_sentence_end_punct(c) {
            let after = cursor + i + c.len_utf8();
            let boundary = after >= content.len()
                || content[after..]
                    .chars()
                    .next()
                    .map(|c| c.is_whitespace())
                    .unwrap_or(true);
            if boundary {
                end = Some(after);
                break;
            }
        }
    }
    let end = end.unwrap_or(content.len());

    let mut start = 0;
    for (i, c) in content[..cursor].char_indices().rev() {
        if is_sentence_end_punct(c) {
            let after = i + c.len_utf8();
            let boundary = after >= content.len()
                || content[after..]
                    .chars()
                    .next()
                    .map(|c| c.is_whitespace())
                    .unwrap_or(true);
            if boundary && after <= cursor {
                start = skip_whitespace(content, after);
                break;
            }
        }
    }

    if inner {
        return Some((start, end));
    }
    Some((start, skip_whitespace(content, end)))
}

pub(super) fn paragraph_block_start(
    content: &str,
    from_line_start: usize,
    want_blank: bool,
) -> usize {
    let mut start = from_line_start;
    while start > 0 {
        let prev_end = start - 1;
        let prev_start = line_start(content, prev_end);
        if is_blank_line(content, prev_start) != want_blank {
            break;
        }
        start = prev_start;
    }
    start
}

pub(super) fn paragraph_block_end(content: &str, from_line_end: usize, want_blank: bool) -> usize {
    let mut end = from_line_end;
    while end < content.len() {
        let next_start = end + 1;
        if is_blank_line(content, next_start) != want_blank {
            break;
        }
        end = line_end(content, next_start);
    }
    end
}

pub(super) fn text_object_paragraph(
    content: &str,
    cursor: usize,
    inner: bool,
) -> Option<(usize, usize)> {
    // A blank-line-delimited block; `ap` adds the adjacent opposite block.
    if content.is_empty() {
        return None;
    }
    let cur_line_start = line_start(content, cursor);
    let blank = is_blank_line(content, cur_line_start);

    let mut start = paragraph_block_start(content, cur_line_start, blank);
    let block_end = paragraph_block_end(content, line_end(content, cur_line_start), blank);
    let mut end = if block_end < content.len() {
        block_end + 1
    } else {
        block_end
    };

    if !inner {
        if end < content.len() {
            let trail_end = paragraph_block_end(content, line_end(content, end), !blank);
            end = if trail_end < content.len() {
                trail_end + 1
            } else {
                trail_end
            };
        } else if start > 0 {
            start = paragraph_block_start(content, start, !blank);
        }
    }
    Some((start, end))
}

pub(super) fn text_object_quote(
    content: &str,
    cursor: usize,
    quote: char,
    inner: bool,
) -> Option<(usize, usize)> {
    // Quote objects stay on the current line.
    let line_s = line_start(content, cursor);
    let line_e = line_end(content, cursor);
    let positions: Vec<usize> = content[line_s..line_e]
        .char_indices()
        .filter(|&(_, c)| c == quote)
        .map(|(i, _)| line_s + i)
        .collect();
    let mut i = 0;
    while i + 1 < positions.len() {
        let (open, close) = (positions[i], positions[i + 1]);
        if cursor <= close {
            return Some(if inner {
                (char_right(content, open), close)
            } else {
                (open, char_right(content, close))
            });
        }
        i += 2;
    }
    None
}

pub(super) fn text_object_bracket(
    content: &str,
    cursor: usize,
    open: char,
    close: char,
    inner: bool,
) -> Option<(usize, usize)> {
    // Bracket objects search the whole document, nesting-aware; smallest enclosing pair wins.
    let mut stack: Vec<usize> = Vec::new();
    let mut best: Option<(usize, usize)> = None;
    for (i, c) in content.char_indices() {
        if c == open {
            stack.push(i);
        } else if c == close {
            if let Some(open_i) = stack.pop() {
                if open_i <= cursor && cursor <= i {
                    best = match best {
                        Some((bs, be)) if (be - bs) <= (i - open_i) => Some((bs, be)),
                        _ => Some((open_i, i)),
                    };
                }
            }
        }
    }
    let (open_pos, close_pos) = best?;
    Some(if inner {
        (char_right(content, open_pos), close_pos)
    } else {
        (open_pos, char_right(content, close_pos))
    })
}

pub(super) fn find_char_forward(content: &str, pos: usize, target: char) -> Option<usize> {
    let end = line_end(content, pos);
    if pos >= end {
        return None;
    }
    let search_from = char_right(content, pos);
    content[search_from..end]
        .char_indices()
        .find(|(_, c)| *c == target)
        .map(|(i, _)| search_from + i)
}

pub(super) fn find_char_backward(content: &str, pos: usize, target: char) -> Option<usize> {
    let start = line_start(content, pos);
    content[start..pos]
        .char_indices()
        .rev()
        .find(|(_, c)| *c == target)
        .map(|(i, _)| start + i)
}

pub(super) fn till_char_forward(content: &str, pos: usize, target: char) -> Option<usize> {
    // `t` never lands before its start.
    find_char_forward(content, pos, target).map(|found| char_left(content, found))
}

pub(super) fn till_char_backward(content: &str, pos: usize, target: char) -> Option<usize> {
    find_char_backward(content, pos, target).map(|found| char_right(content, found))
}

pub(super) fn resolve_find(content: &str, pos: usize, kind: char, target: char) -> Option<usize> {
    match kind {
        'f' => find_char_forward(content, pos, target),
        'F' => find_char_backward(content, pos, target),
        't' => till_char_forward(content, pos, target),
        'T' => till_char_backward(content, pos, target),
        _ => None,
    }
}

pub(super) fn resolve_find_with_nudge(
    content: &str,
    cursor: usize,
    kind: char,
    target: char,
    nudge: bool,
) -> Option<usize> {
    // `;`/`,` of `t`/`T` must skip the adjacent match or it wouldn't move.
    let search_from = if nudge && (kind == 't' || kind == 'T') {
        match kind {
            't' => char_right(content, cursor),
            'T' => char_left(content, cursor),
            _ => cursor,
        }
    } else {
        cursor
    };
    resolve_find(content, search_from, kind, target)
}

pub(super) fn resolve_vim_visual_operator_key(
    key: &str,
    shift: bool,
    key_char: Option<&str>,
) -> Option<char> {
    if (key == "d" || key == "x") && !shift {
        return Some('d');
    }
    if key == "y" && !shift {
        return Some('y');
    }
    if key == "c" && !shift {
        return Some('c');
    }
    if matches_shifted_symbol(key, shift, key_char, ".", ">") {
        return Some('>');
    }
    if matches_shifted_symbol(key, shift, key_char, ",", "<") {
        return Some('<');
    }
    if matches_shifted_symbol(key, shift, key_char, "`", "~") {
        return Some('~');
    }
    None
}

pub(crate) fn matches_shifted_symbol(
    key: &str,
    shift: bool,
    key_char: Option<&str>,
    unshifted_key: &str,
    symbol: &str,
) -> bool {
    // GPUI reports shifted symbols as `key`, `key_char` or base key plus shift depending on
    // backend.
    key == symbol || key_char == Some(symbol) || (key == unshifted_key && shift)
}

/// Keys vim already uses, which a custom sequence must not start with. Hand-maintained;
/// `test_every_non_reserved_letter_or_digit_is_a_true_vim_noop` catches drift. H/M/L and `@` are
/// handled by the view.
pub(crate) fn is_vim_reserved_normal_key(key: &str, shift: bool, key_char: Option<&str>) -> bool {
    // Digits are always reserved (count-prefix accumulation; '0' doubles as
    // the "start of line" motion).
    if key.len() == 1 && key.chars().next().unwrap().is_ascii_digit() {
        return true;
    }
    match key {
        // Both cases meaningful.
        "h" | "l" | "w" | "b" | "e" | "g" | "f" | "t" | "i" | "a" | "o" | "v" | "p" | "x" | "s"
        | "j" | "r" | "n" => true,
        // One case meaningful today (see doc comment above for what's
        // deliberately left unclaimed): lowercase only.
        "d" | "y" | "c" | "u" | "q" | "_" => !shift,
        // "m"/"k" are the odd ones out: lowercase free (marks/keyword-lookup
        // never implemented), uppercase reserved (H/M/L visual jump).
        "m" | "k" => shift,
        _ => {
            matches_shifted_symbol(key, shift, key_char, ";", ":")
                || matches_shifted_symbol(key, shift, key_char, ".", ">")
                || matches_shifted_symbol(key, shift, key_char, ",", "<")
                || matches_shifted_symbol(key, shift, key_char, "`", "~")
                || matches_shifted_symbol(key, shift, key_char, "8", "*")
                || matches_shifted_symbol(key, shift, key_char, "3", "#")
                || matches_shifted_symbol(key, shift, key_char, "[", "{")
                || matches_shifted_symbol(key, shift, key_char, "]", "}")
                || matches_shifted_symbol(key, shift, key_char, "4", "$")
                || matches_shifted_symbol(key, shift, key_char, "6", "^")
                || matches_shifted_symbol(key, shift, key_char, "'", "\"")
                || (key == ";" && !shift)
                || (key == "," && !shift)
                || (key == "/" || key_char == Some("/"))
                || key == "@"
        }
    }
}

pub(super) fn find_kind_to_motion_kind(kind: char) -> MotionKind {
    // `f`/`F` are inclusive, `t`/`T` exclusive.
    match kind {
        'f' | 'F' => MotionKind::InclusiveChar,
        _ => MotionKind::ExclusiveChar,
    }
}

pub(crate) fn vim_find_target_char(key: &str, shift: bool, key_char: Option<&str>) -> Option<char> {
    // The literal character for a keystroke; `None` for named keys except "space".
    if let Some(kc) = key_char.and_then(|s| s.chars().next()) {
        return Some(kc);
    }
    if key == "space" {
        return Some(' ');
    }
    if key == "'" {
        return Some(if shift { '"' } else { '\'' });
    }
    let mut chars = key.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(if shift && c.is_alphabetic() {
        c.to_ascii_uppercase()
    } else {
        c
    })
}
