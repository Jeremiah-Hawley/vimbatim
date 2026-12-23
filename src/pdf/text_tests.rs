use super::*;

/// One glyph per char, each 0.5 em wide, laid out from `x` at size 10.
fn word(text: &str, x: f32, baseline: f32) -> Vec<Glyph> {
    text.chars()
        .enumerate()
        .map(|(i, c)| Glyph {
            text: c.to_string(),
            x0: x + i as f32 * 5.0,
            x1: x + (i + 1) as f32 * 5.0,
            baseline,
            size: 10.0,
        })
        .collect()
}

/// A line of `text` from `x0` to `x1`, 10pt tall.
fn line(text: &str, x0: f32, x1: f32, y0: f32) -> Line {
    let n = text.chars().count();
    Line {
        text: text.to_string(),
        edges: (0..=n)
            .map(|i| x0 + (x1 - x0) * i as f32 / n.max(1) as f32)
            .collect(),
        y0,
        y1: y0 + 10.0,
        confidence: 1.0,
    }
}

fn page(lines: Vec<Line>) -> Option<Arc<PageText>> {
    Some(Arc::new(PageText {
        lines,
        source: Source::Embedded,
    }))
}

/// All text of consecutive 12pt-pitch lines sharing a left edge.
fn joined(lines: &[&str]) -> String {
    let lines: Vec<Line> = lines
        .iter()
        .enumerate()
        .map(|(i, t)| line(t, 0.0, 200.0, i as f32 * 12.0))
        .collect();
    everything(&[page(lines)])
}

fn everything(pages: &[Option<Arc<PageText>>]) -> String {
    let last = pages.len() - 1;
    let end = pages[last].as_ref().map_or((0, 0), |p| {
        let l = p.lines.len() - 1;
        (l, p.lines[l].text.chars().count())
    });
    selected_text(
        pages,
        Pos {
            page: 0,
            line: 0,
            col: 0,
        },
        Pos {
            page: last,
            line: end.0,
            col: end.1,
        },
    )
}

fn texts(lines: Vec<Line>) -> Vec<String> {
    lines.into_iter().map(|l| l.text).collect()
}

#[test]
fn spaces_are_rebuilt_from_gaps() {
    let gap = |g: f32| {
        let mut glyphs = word("a", 0.0, 100.0);
        glyphs.extend(word("b", 5.0 + g, 100.0));
        lines_from_glyphs(&glyphs)[0].text.clone()
    };
    assert_eq!(gap(2.0), "a b");
    assert_eq!(gap(1.0), "ab");
    let mut real = word("a ", 0.0, 100.0);
    real.extend(word("b", 13.0, 100.0));
    assert_eq!(lines_from_glyphs(&real)[0].text, "a b");
}

#[test]
fn baseline_change_starts_a_line() {
    let mut glyphs = word("one two", 0.0, 100.0);
    glyphs.extend(word("three", 0.0, 112.0));
    glyphs.push(Glyph {
        text: "ffi".into(),
        x0: 25.0,
        x1: 34.0,
        baseline: 112.0,
        size: 10.0,
    });
    let lines = lines_from_glyphs(&glyphs);
    assert_eq!(texts(lines.clone()), ["one two", "threeffi"]);
    for l in &lines {
        assert_eq!(l.edges.len(), l.text.chars().count() + 1);
        assert!(l.edges.windows(2).all(|w| w[0] <= w[1]), "{:?}", l.edges);
    }
}

#[test]
fn a_raised_footnote_mark_stays_on_its_line() {
    let mut glyphs = word("word", 0.0, 100.0);
    glyphs.push(Glyph {
        text: "1".into(),
        x0: 20.0,
        x1: 23.0,
        baseline: 96.0,
        size: 6.0,
    });
    glyphs.extend(word("next", 26.0, 100.0));
    assert_eq!(texts(lines_from_glyphs(&glyphs)), ["word1 next"]);
}

#[test]
fn the_next_column_on_the_same_baseline_is_its_own_line() {
    let mut glyphs = word("right", 300.0, 100.0);
    glyphs.extend(word("left", 0.0, 100.0));
    assert_eq!(texts(lines_from_glyphs(&glyphs)), ["right", "left"]);
}

#[test]
fn two_columns_read_left_then_right() {
    let lines = vec![
        line("title", 50.0, 550.0, 10.0),
        line("R1", 310.0, 550.0, 41.0),
        line("L1", 50.0, 290.0, 40.0),
        line("L2", 50.0, 280.0, 52.0),
        line("R2", 310.0, 545.0, 52.0),
        line("footer", 50.0, 550.0, 700.0),
    ];
    assert_eq!(
        texts(column_order(lines)),
        ["title", "L1", "L2", "R1", "R2", "footer"]
    );
}

#[test]
fn three_columns_read_in_turn() {
    let mut lines = Vec::new();
    for row in 0..3 {
        for (c, x) in [("a", 0.0), ("b", 200.0), ("c", 400.0)] {
            lines.push(line(&format!("{c}{row}"), x, x + 180.0, row as f32 * 12.0));
        }
    }
    assert_eq!(
        texts(column_order(lines)),
        ["a0", "a1", "a2", "b0", "b1", "b2", "c0", "c1", "c2"]
    );
}

#[test]
fn one_column_stays_in_order() {
    let lines = vec![
        line("4", 50.0, 120.0, 46.0),
        line("1", 50.0, 550.0, 10.0),
        line("2", 50.0, 200.0, 22.0),
        line("3", 50.0, 540.0, 34.0),
        line("5", 50.0, 550.0, 58.0),
    ];
    assert_eq!(texts(column_order(lines)), ["1", "2", "3", "4", "5"]);
}

#[test]
fn pieces_of_one_row_read_left_to_right() {
    // A tilted scan: the right half of the row starts a little higher.
    let lines = vec![
        line("right", 300.0, 400.0, 9.0),
        line("left", 50.0, 150.0, 10.0),
        line("below", 50.0, 400.0, 24.0),
    ];
    assert_eq!(texts(column_order(lines)), ["left", "right", "below"]);
}

#[test]
fn hit_test_picks_the_nearest_line_and_edge() {
    let p = PageText {
        lines: vec![line("abcd", 0.0, 40.0, 0.0), line("efgh", 0.0, 40.0, 20.0)],
        source: Source::Embedded,
    };
    assert_eq!(hit_test(&p, 11.0, 5.0), Some((0, 1)));
    assert_eq!(hit_test(&p, 500.0, 24.0), Some((1, 4)));
    assert_eq!(hit_test(&p, -5.0, 900.0), Some((1, 0)));
    let none = PageText {
        lines: vec![],
        source: Source::Embedded,
    };
    assert_eq!(hit_test(&none, 0.0, 0.0), None);
}

#[test]
fn word_at_finds_the_word_around_a_column() {
    let l = line("one twö three", 0.0, 100.0, 0.0);
    assert_eq!(word_at(&l, 5), 4..7);
    assert_eq!(word_at(&l, 13), 8..13);
    assert_eq!(word_at(&line("", 0.0, 0.0, 0.0), 0), 0..0);
}

#[test]
fn selection_cleans_text() {
    assert_eq!(
        joined(&["We learn-", "ing the difﬁcult", "part."]),
        "We learning the difficult part."
    );
}

#[test]
fn compound_hyphen_is_kept() {
    assert_eq!(joined(&["state-", "of-the-art"]), "state-of-the-art");
    assert_eq!(joined(&["Anglo-", "Saxon law"]), "Anglo-Saxon law");
    // Not a word when joined.
    assert_eq!(joined(&["a well-", "funded plan"]), "a well-funded plan");
    // A dash, not a hyphen.
    assert_eq!(joined(&["one -", "two"]), "one - two");
}

#[test]
fn number_ranges_keep_their_hyphen_without_a_space() {
    assert_eq!(joined(&["from 1995-", "2003 on"]), "from 1995-2003 on");
    assert_eq!(joined(&["a 20-", "year plan"]), "a 20-year plan");
    assert_eq!(joined(&["COVID-", "19 cases"]), "COVID-19 cases");
}

#[test]
fn soft_hyphen_always_joins() {
    assert_eq!(joined(&["evi\u{ad}", "dence"]), "evidence");
}

#[test]
fn paragraph_gap_becomes_newline() {
    let at = |rows: &[(&str, f32, f32)]| {
        everything(&[page(
            rows.iter()
                .map(|&(t, x, y)| line(t, x, x + 200.0, y))
                .collect(),
        )])
    };
    assert_eq!(
        at(&[
            ("a", 0.0, 0.0),
            ("b.", 0.0, 12.0),
            ("c", 0.0, 24.0),
            ("d", 0.0, 48.0)
        ]),
        "a b. c\nd"
    );
    assert_eq!(
        at(&[
            ("a", 0.0, 0.0),
            ("b.", 0.0, 12.0),
            ("c", 15.0, 24.0),
            ("d", 0.0, 36.0)
        ]),
        "a b.\nc d"
    );
    // An indent mid-sentence is not a paragraph.
    assert_eq!(
        at(&[
            ("a", 0.0, 0.0),
            ("b", 0.0, 12.0),
            ("c", 15.0, 24.0),
            ("d", 0.0, 36.0)
        ]),
        "a b c d"
    );
    // The top of the next column is not a paragraph.
    assert_eq!(
        at(&[
            ("a", 0.0, 0.0),
            ("b", 0.0, 12.0),
            ("c", 300.0, 0.0),
            ("d", 300.0, 12.0)
        ]),
        "a b c d"
    );
}

#[test]
fn selection_runs_backwards_and_across_pages() {
    let pages = [
        page(vec![line("first page", 0.0, 100.0, 700.0)]),
        None,
        page(vec![line("third page", 0.0, 100.0, 50.0)]),
    ];
    let a = Pos {
        page: 0,
        line: 0,
        col: 6,
    };
    let b = Pos {
        page: 2,
        line: 0,
        col: 5,
    };
    assert_eq!(selected_text(&pages, a, b), "page third");
    assert_eq!(selected_text(&pages, b, a), "page third");
    assert_eq!(selected_text(&pages, a, a), "");
}

#[test]
fn stale_positions_do_not_panic() {
    // Re-reading a page with OCR can leave a selection pointing past its new lines.
    let pages = [page(vec![line("ab", 0.0, 10.0, 0.0)])];
    let a = Pos {
        page: 0,
        line: 0,
        col: 1,
    };
    let b = Pos {
        page: 9,
        line: 40,
        col: 99,
    };
    assert_eq!(selected_text(&pages, a, b), "b");
    let late = Pos {
        page: 0,
        line: 7,
        col: 3,
    };
    assert_eq!(selected_text(&pages, late, b), "");
}
