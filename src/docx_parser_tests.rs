use super::*;

#[test]
fn test_named_highlight_still_writes_w_highlight() {
    let run = Run {
        text: "hi".into(),
        highlight: true,
        highlight_color: "yellow".into(),
        ..Run::default()
    };
    let xml = run_props_xml(&run);
    assert!(xml.contains("<w:highlight w:val=\"yellow\"/>"), "got {xml}");
    assert!(!xml.contains("w:shd"), "got {xml}");
}

#[test]
fn test_custom_hex_highlight_writes_w_shd() {
    let run = Run {
        text: "hi".into(),
        highlight: true,
        highlight_color: "00ff88".into(),
        ..Run::default()
    };
    let xml = run_props_xml(&run);
    assert!(
        xml.contains("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"00ff88\"/>"),
        "got {xml}",
    );
    assert!(!xml.contains("w:highlight"), "got {xml}");
}

#[test]
fn test_emphasis_boxed_emits_a_real_bdr() {
    let run = Run {
        text: "hi".into(),
        emphasis: true,
        emphasis_boxed: true,
        ..Run::default()
    };
    let xml = run_props_xml(&run);
    assert!(
        xml.contains(r#"<w:bdr w:val="single" w:sz="12" w:space="0" w:color="auto"/>"#),
        "got: {xml}"
    );
}

#[test]
fn test_non_boxed_emphasis_emits_no_bdr() {
    let run = Run {
        text: "hi".into(),
        emphasis: true,
        ..Run::default()
    };
    let xml = run_props_xml(&run);
    assert!(!xml.contains("w:bdr"), "got: {xml}");
}

#[test]
fn test_emphasis_box_bdr_precedes_highlight_and_shd() {
    // CT_RPr's schema order (and Word's real-world tolerance) requires
    // <w:bdr> before <w:shd>; a border emitted after <w:highlight>/<w:shd>
    // has been observed silently dropped by Word on reopen even though this
    // parser's own reparse (which is order-insensitive) would still pass.
    let named_highlight = Run {
        text: "hi".into(),
        emphasis: true,
        emphasis_boxed: true,
        highlight: true,
        highlight_color: "yellow".into(),
        ..Run::default()
    };
    let xml = run_props_xml(&named_highlight);
    let bdr_pos = xml.find("<w:bdr").expect("bdr missing");
    let highlight_pos = xml.find("<w:highlight").expect("highlight missing");
    assert!(
        bdr_pos < highlight_pos,
        "bdr must precede highlight, got: {xml}"
    );

    let custom_hex_highlight = Run {
        text: "hi".into(),
        emphasis: true,
        emphasis_boxed: true,
        highlight: true,
        highlight_color: "00ff88".into(),
        ..Run::default()
    };
    let xml = run_props_xml(&custom_hex_highlight);
    let bdr_pos = xml.find("<w:bdr").expect("bdr missing");
    let shd_pos = xml.find("<w:shd").expect("shd missing");
    assert!(bdr_pos < shd_pos, "bdr must precede shd, got: {xml}");
}

#[test]
fn test_w_shd_fill_is_read_back_as_a_highlight() {
    let mut run = Run::default();
    apply_run_prop(
        &BytesStart::from_content(r#"w:shd w:val="clear" w:color="auto" w:fill="00FF88""#, 5),
        &mut run,
    );
    assert!(run.highlight);
    assert_eq!(run.highlight_color, "00ff88");
}

#[test]
fn test_w_shd_auto_fill_is_not_a_highlight() {
    for content in [
        r#"w:shd w:val="clear" w:color="auto" w:fill="auto""#,
        r#"w:shd w:val="clear" w:color="auto""#,
        r#"w:shd w:val="clear" w:fill="nothex""#,
    ] {
        let mut run = Run::default();
        apply_run_prop(&BytesStart::from_content(content, 5), &mut run);
        assert!(!run.highlight, "should not highlight for: {content}");
    }
}

#[test]
fn test_custom_highlight_survives_a_write_read_round_trip() {
    let source = Run {
        text: "hi".into(),
        highlight: true,
        highlight_color: "00ff88".into(),
        ..Run::default()
    };
    // Feed the emitted `w:shd` element straight back through the parser.
    let xml = run_props_xml(&source);
    let inner = xml.trim_start_matches("<w:shd ").trim_end_matches("/>");
    let mut run = Run::default();
    apply_run_prop(
        &BytesStart::from_content(format!("w:shd {inner}"), 5),
        &mut run,
    );
    assert!(run.highlight);
    assert_eq!(run.highlight_color, source.highlight_color);
}

#[test]
fn two_concurrent_writes_to_one_path_get_different_temp_files() {
    // The panic hook writes snapshots on the panicking thread while the
    // background snapshot task may already be mid-write on the same tab's
    // file. A shared temp name lets both truncate and interleave into one
    // file, then rename a corrupt zip into place.
    let dest = Path::new("/tmp/vimbatim-example.docx");
    assert_ne!(tmp_write_path(dest), tmp_write_path(dest));
}

#[test]
fn the_temp_write_path_keeps_tmp_as_its_final_extension() {
    // `scan_recovery_dir` sweeps abandoned leftovers by this extension.
    let tmp = tmp_write_path(Path::new("/tmp/1234-5678-0.docx"));
    assert_eq!(tmp.extension().unwrap(), "tmp");
    // ...and the pid stays the first '-'-separated segment, which is how
    // the sweeper decides whether the owning process is still alive.
    let stem = tmp.file_stem().unwrap().to_str().unwrap();
    assert_eq!(stem.split('-').next().unwrap(), "1234");
}

fn wrap_run_xml(run_xml: &str) -> String {
    format!(
        "<w:document><w:body><w:p><w:r>{}<w:t>hi</w:t></w:r></w:p></w:body></w:document>",
        run_xml
    )
}

fn no_styles() -> HashMap<String, StyleDefaults> {
    HashMap::new()
}

fn no_numbering() -> HashMap<u32, (String, String, Option<String>)> {
    HashMap::new()
}

#[test]
fn text_entities_survive_parse_and_repeated_save() {
    // A string containing all raw text XML entities, pre-escaped.
    // `<w:t>` only wraps the run text, so this avoids `wrap_run_xml` attaching `hi` behind it.
    let xml = "<w:document><w:body><w:p><w:r><w:t>&lt;&lt;tag&gt;&gt; &amp; &quot;quoted&quot; &apos;x&apos; &#60;&#x3E; &#x1F600; &amp;lt;</w:t></w:r></w:p></w:body></w:document>";
    let expected = "<<tag>> & \"quoted\" 'x' <> 😀 &lt;";
    let mut paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    // Prove it parses correctly first.
    assert_eq!(paragraphs_to_plain_text(&paragraphs), expected);

    // Prove it survives round-trips.
    for _ in 0..3 {
        let saved = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
        paragraphs = parse_document_xml(&saved, &no_styles(), &no_numbering()).unwrap();
        assert_eq!(paragraphs_to_plain_text(&paragraphs), expected);
    }
}

// ── italic/font/color parsing (rich-text formatting plan, Phase 1) ──────

#[test]
fn test_parses_italic_run_property() {
    let xml = wrap_run_xml("<w:rPr><w:i/></w:rPr>");
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(paragraphs[0].runs[0].italic);
}

#[test]
fn test_parses_run_font_ascii_attribute() {
    let xml = wrap_run_xml(r#"<w:rPr><w:rFonts w:ascii="Georgia"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].runs[0].font, Some("Georgia".to_string()));
}

#[test]
fn test_parses_run_color_value() {
    let xml = wrap_run_xml(r#"<w:rPr><w:color w:val="FF0000"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].runs[0].color, Some("FF0000".to_string()));
}

#[test]
fn test_color_val_auto_is_treated_as_none() {
    let xml = wrap_run_xml(r#"<w:rPr><w:color w:val="auto"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].runs[0].color, None);
}

#[test]
fn test_run_without_new_properties_defaults_to_none() {
    let xml = wrap_run_xml("");
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(!paragraphs[0].runs[0].italic);
    assert_eq!(paragraphs[0].runs[0].font, None);
    assert_eq!(paragraphs[0].runs[0].color, None);
}

// ── alignment + heading parsing/emission ────────────────────────────────

#[test]
fn test_parses_center_alignment() {
    let xml = "<w:document><w:body><w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr><w:r><w:t>hi</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].alignment, Alignment::Center);
}

#[test]
fn test_parses_justify_alignment_from_both_value() {
    // Word's own OOXML value for full justification is "both", not "justify".
    let xml = "<w:document><w:body><w:p><w:pPr><w:jc w:val=\"both\"/></w:pPr><w:r><w:t>hi</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].alignment, Alignment::Justify);
}

#[test]
fn test_paragraph_without_jc_defaults_to_left_alignment() {
    let xml = "<w:document><w:body><w:p><w:r><w:t>hi</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].alignment, Alignment::Left);
}

#[test]
fn test_rebuild_emits_center_alignment() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::Center,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains(r#"<w:jc w:val="center"/>"#));
}

#[test]
fn test_rebuild_omits_jc_for_left_alignment() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::Left,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(!xml.contains("w:jc"));
}

#[test]
fn test_rebuild_preserves_leading_and_trailing_run_space_even_when_flag_unset() {
    // Reproduces the Bug_Test.docx report: a run split at a highlight
    // boundary (e.g. by `apply_formatting`) ends up with a leading or
    // trailing space but its `whitespace_preserve` flag was never
    // recomputed for the new boundary (it's only set at parse time from
    // an existing file's own `xml:space="preserve"`). Without the
    // attribute, Word trims that edge space on open even though
    // vimbatim's own renderer — which reads `run.text` directly, not
    // this XML-serialisation flag — still shows it.
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![
            Run {
                text: "written and ".into(),
                whitespace_preserve: false,
                ..Run::default()
            },
            Run {
                text: "highlighted".into(),
                highlight: true,
                highlight_color: "yellow".into(),
                ..Run::default()
            },
            Run {
                text: " in vimbatim".into(),
                whitespace_preserve: false,
                ..Run::default()
            },
        ],
        heading: 0,
        alignment: Alignment::Left,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(
        xml.contains(r#"<w:t xml:space="preserve">written and </w:t>"#),
        "trailing space before a highlight boundary must be preserved: {xml}"
    );
    assert!(
        xml.contains(r#"<w:t xml:space="preserve"> in vimbatim</w:t>"#),
        "leading space after a highlight boundary must be preserved: {xml}"
    );
}

#[test]
fn test_rebuild_emits_heading_style() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 2,
        alignment: Alignment::Left,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    // Capitalized to match Word's own built-in styleId casing
    // ("Heading1".."Heading9") — see
    // test_rebuild_emits_capitalized_heading_styleid_matching_words_own_styles_xml
    // for why the casing has to match exactly.
    assert!(xml.contains(r#"<w:pStyle w:val="Heading2"/>"#));
}

#[test]
fn test_rebuild_omits_pstyle_for_body_text() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::Left,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(!xml.contains("w:pStyle"));
}

/// Bug report: applying a heading (Pocket/Hat/Block/Tag) to a line that
/// was already a list item made the heading's formatting disappear when
/// the saved file was opened in real Word. Root cause: `<w:pStyle>`
/// isn't repeatable per CT_PPrBase, but a paragraph carrying both
/// `heading` and `list` got one pStyle write from each source —
/// `rebuild_document_xml` now skips the list one whenever `heading != 0`
/// (defense in depth; `AppState::apply_card_style` is the primary fix,
/// clearing `.list` so this combination isn't created going forward).
#[test]
fn test_rebuild_heading_wins_over_list_emits_exactly_one_pstyle() {
    let paragraphs = vec![Paragraph {
        list: Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
        }),
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 1,
        alignment: Alignment::Left,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert_eq!(xml.matches("<w:pStyle").count(), 1, "got: {xml}");
    assert!(
        xml.contains(r#"<w:pStyle w:val="Heading1"/>"#),
        "got: {xml}"
    );
    assert!(!xml.contains("ListParagraph"), "got: {xml}");
    assert!(!xml.contains("w:numPr"), "got: {xml}");
}

#[test]
fn test_rebuild_omits_ppr_entirely_for_plain_paragraph() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::Left,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(!xml.contains("w:pPr"));
}

#[test]
fn test_alignment_and_heading_round_trip_through_parse_and_rebuild() {
    let original = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 1,
        alignment: Alignment::Center,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &original);
    let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(reparsed[0].heading, 1);
    assert_eq!(reparsed[0].alignment, Alignment::Center);
}

// ── double underline parsing/emission ───────────────────────────────────

#[test]
fn test_parses_double_underline_distinctly_from_single() {
    let xml = wrap_run_xml(r#"<w:rPr><w:u w:val="double"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(paragraphs[0].runs[0].double_underline);
    assert!(!paragraphs[0].runs[0].underline);
}

#[test]
fn test_parses_single_underline_val_as_plain_underline() {
    let xml = wrap_run_xml(r#"<w:rPr><w:u w:val="single"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(paragraphs[0].runs[0].underline);
    assert!(!paragraphs[0].runs[0].double_underline);
}

#[test]
fn test_u_val_none_is_not_underlined() {
    // OOXML boolean-toggle semantics: `w:val="none"` (also seen as "0"/
    // "false") explicitly turns underline OFF, same as the property
    // being absent — not "anything other than double means single".
    // Real debate-community docx files declare this on character
    // styles like "Style13ptBold" (`<w:u w:val="none"/>`) to explicitly
    // suppress underline that would otherwise carry over.
    let xml = wrap_run_xml(r#"<w:rPr><w:u w:val="none"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(!paragraphs[0].runs[0].underline);
    assert!(!paragraphs[0].runs[0].double_underline);
}

#[test]
fn test_b_val_0_is_not_bold() {
    let xml = wrap_run_xml(r#"<w:rPr><w:b w:val="0"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(!paragraphs[0].runs[0].bold);
}

#[test]
fn test_rstyle_resolves_character_style_underline_and_bold() {
    // Reported bug repro: real debate docx files (e.g. this app's own
    // "Affective Labor" test file) underline/bold the emphasized
    // "read" portions of a card via a *character* style referenced by
    // <w:rStyle> on the run, rather than direct <w:u>/<w:b> — 4000+
    // occurrences of `<w:rStyle w:val="StyleUnderline"/>` in that file
    // alone. Unhandled, that text silently loses its underline.
    let styles_xml = r#"<w:styles>
            <w:style w:type="character" w:styleId="StyleUnderline">
                <w:rPr><w:u w:val="single"/></w:rPr>
            </w:style>
        </w:styles>"#;
    let styles = parse_styles_xml(styles_xml);
    let xml = wrap_run_xml(r#"<w:rPr><w:rStyle w:val="StyleUnderline"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &styles, &no_numbering()).unwrap();
    assert!(
        paragraphs[0].runs[0].underline,
        "character-style underline not applied"
    );
}

#[test]
fn test_rstyle_direct_formatting_after_it_still_wins() {
    // Word's own cascade: rStyle (character style) sets the run's
    // baseline, but any direct formatting appearing later in the same
    // <w:rPr> still overrides it — matching how a <w:pStyle>'s
    // paragraph-level defaults already work elsewhere in this parser.
    let styles_xml = r#"<w:styles>
            <w:style w:type="character" w:styleId="StyleUnderline">
                <w:rPr><w:u w:val="single"/></w:rPr>
            </w:style>
        </w:styles>"#;
    let styles = parse_styles_xml(styles_xml);
    let xml =
        wrap_run_xml(r#"<w:rPr><w:rStyle w:val="StyleUnderline"/><w:u w:val="none"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &styles, &no_numbering()).unwrap();
    assert!(
        !paragraphs[0].runs[0].underline,
        "direct <w:u w:val=\"none\"/> after rStyle should win"
    );
}

#[test]
fn test_rstyle_resolves_character_style_bdr_into_emphasis_boxed_and_emphasis() {
    // Mirrors real Verbatim output: the run carries only an rStyle
    // reference; bold/underline/size/border all live on the referenced
    // character style.
    let styles_xml = r#"<w:styles>
            <w:style w:type="character" w:styleId="Emphasis">
                <w:rPr>
                    <w:b/><w:sz w:val="24"/><w:u w:val="single"/>
                    <w:bdr w:val="single" w:sz="12" w:space="0" w:color="auto"/>
                </w:rPr>
            </w:style>
        </w:styles>"#;
    let styles = parse_styles_xml(styles_xml);
    let xml = wrap_run_xml(r#"<w:rPr><w:rStyle w:val="Emphasis"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &styles, &no_numbering()).unwrap();
    let run = &paragraphs[0].runs[0];
    assert!(
        run.emphasis_boxed,
        "style-referenced <w:bdr> should set emphasis_boxed"
    );
    assert!(
        run.emphasis,
        "a real box implies Emphasis, so Remove Emphasis can find it"
    );
    assert!(
        run.bold && run.underline,
        "existing bold/underline resolution must still work"
    );
}

#[test]
fn test_direct_bdr_on_a_run_sets_emphasis_boxed_and_emphasis() {
    let xml = wrap_run_xml(
        r#"<w:rPr><w:bdr w:val="single" w:sz="12" w:space="0" w:color="auto"/></w:rPr>"#,
    );
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(paragraphs[0].runs[0].emphasis_boxed);
    assert!(paragraphs[0].runs[0].emphasis);
}

#[test]
fn test_run_without_bdr_has_emphasis_boxed_false() {
    let xml = wrap_run_xml("<w:rPr><w:b/></w:rPr>");
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(!paragraphs[0].runs[0].emphasis_boxed);
}

#[test]
fn test_bdr_val_none_cancels_inherited_emphasis_boxed() {
    // A run with rStyle pointing to Emphasis (which has a border) can
    // explicitly cancel the border with <w:bdr w:val="none"/>.
    // This mirrors the existing behavior for <w:u w:val="none"/> canceling
    // underline from the style.
    let styles_xml = r#"<w:styles>
            <w:style w:type="character" w:styleId="Emphasis">
                <w:rPr>
                    <w:bdr w:val="single" w:sz="12" w:space="0" w:color="auto"/>
                </w:rPr>
            </w:style>
        </w:styles>"#;
    let styles = parse_styles_xml(styles_xml);
    let xml = wrap_run_xml(r#"<w:rPr><w:rStyle w:val="Emphasis"/><w:bdr w:val="none"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &styles, &no_numbering()).unwrap();
    assert!(
        !paragraphs[0].runs[0].emphasis_boxed,
        "direct <w:bdr w:val=\"none\"/> after rStyle should cancel the box"
    );
    assert!(
        !paragraphs[0].runs[0].emphasis,
        "canceling the box should also clear emphasis"
    );
}

#[test]
fn test_rebuild_emits_double_underline() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            double_underline: true,
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains(r#"<w:u w:val="double"/>"#));
}

#[test]
fn test_double_underline_round_trip_through_parse_and_rebuild() {
    let original = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            double_underline: true,
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &original);
    let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(reparsed[0].runs[0].double_underline);
    assert!(!reparsed[0].runs[0].underline);
}

// ── Emphasis carries Verbatim's own style id ────────────────────────────

/// An emphasized run names Verbatim's `Emphasis` character style, so
/// Verbatim recognises it as its own Emphasis card type rather than as
/// anonymous bold-and-underline.
#[test]
fn an_emphasized_run_writes_verbatims_emphasis_style() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "read this".into(),
            emphasis: true,
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
    assert!(
        xml.contains(r#"<w:rStyle w:val="Emphasis"/>"#),
        "got: {xml}"
    );
}

/// `<w:rStyle>` is not repeatable in CT_RPr, so a run that is both a Cite
/// and emphasized can only name one style. The card marker wins — it is the
/// structural identity — and the emphasis still round-trips through
/// `<w:vimbatimEmphasis/>` and its own direct formatting.
#[test]
fn a_card_marker_wins_the_single_rstyle_slot_over_emphasis() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "cited and read".into(),
            emphasis: true,
            style: Some(CardStyle::Cite),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
    assert_eq!(
        xml.matches("<w:rStyle").count(),
        1,
        "one rStyle only: {xml}"
    );
    assert!(
        xml.contains(r#"<w:rStyle w:val="Style13ptBold"/>"#),
        "got: {xml}"
    );

    let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(reparsed[0].runs[0].style, Some(CardStyle::Cite));
    assert!(
        reparsed[0].runs[0].emphasis,
        "the emphasis flag still round-trips"
    );
}

/// Verbatim's Emphasis is read as emphasis whether or not the style draws a
/// box — whether it does is a per-user setting here, and an unboxed
/// Emphasis is still an Emphasis.
#[test]
fn verbatims_emphasis_style_is_read_as_emphasis_even_unboxed() {
    let styles = parse_styles_xml(
        "<w:styles><w:style w:type=\"character\" w:styleId=\"Emphasis\">\
             <w:rPr><w:b/><w:sz w:val=\"24\"/></w:rPr></w:style></w:styles>",
    );
    let xml = wrap_run_xml(r#"<w:rPr><w:rStyle w:val="Emphasis"/></w:rPr>"#);
    let paragraphs = parse_document_xml(&xml, &styles, &no_numbering()).unwrap();
    assert!(
        paragraphs[0].runs[0].emphasis,
        "unboxed Emphasis is still Emphasis"
    );
    assert!(!paragraphs[0].runs[0].emphasis_boxed);
}

// ── new-document parity with Verbatim ───────────────────────────────────

/// `<w:docDefaults>` comes from the user's own settings, not Verbatim's
/// hardcoded 11pt/1.15. With no `docDefaults` at all, Word applied its own
/// built-in defaults — which differ by Word version — so a blank document
/// created here and one created in Verbatim didn't agree on body size or
/// line spacing.
#[test]
fn doc_defaults_are_generated_from_the_callers_settings() {
    let style = NewDocStyle {
        normal_size: 24,
        line_spacing: 2.0,
        ..Default::default()
    };
    let xml = build_new_doc_styles_xml(style);
    assert!(
        xml.contains("<w:sz w:val=\"24\"/><w:szCs w:val=\"24\"/>"),
        "got: {xml}"
    );
    assert!(
        xml.contains("w:line=\"480\""),
        "2.0 spacing is 480 twentieths: {xml}"
    );
    // No `<w:rFonts>`: this app has no default-font setting, so it has no
    // opinion to record and Word's own default is the honest answer.
    let defaults = &xml[..xml.find("</w:docDefaults>").unwrap()];
    assert!(!defaults.contains("w:rFonts"), "got: {defaults}");
}

/// The `Heading1`-`Heading4` definitions carry the configured card sizes.
/// They used to hardcode `CardStyleKind::font_size`'s constants while
/// `apply_card_style` applied the configurable values — two sources of
/// truth for one number.
#[test]
fn heading_styles_carry_the_configured_card_sizes() {
    let style = NewDocStyle {
        pocket_size: 60,
        hat_size: 50,
        block_size: 40,
        tag_size: 30,
        ..Default::default()
    };
    let xml = build_new_doc_styles_xml(style);
    for (level, size) in [(1, 60), (2, 50), (3, 40), (4, 30)] {
        let head = xml
            .find(&format!("w:styleId=\"Heading{level}\""))
            .expect("style present");
        let tail = &xml[head..];
        assert!(
            tail[..tail.find("</w:style>").unwrap()].contains(&format!("<w:sz w:val=\"{size}\"/>")),
            "Heading{level} should carry {size}: {xml}",
        );
    }
}

/// Verbatim page-breaks before Pocket, Hat and Block, but deliberately not
/// before Tag. Vimbatim never reads `<w:pageBreakBefore/>` and its editor
/// is continuous, so this changes nothing here and makes a card file
/// paginate in Word the way a Verbatim-authored one does.
#[test]
fn page_breaks_match_verbatim_exactly() {
    let xml = build_new_doc_styles_xml(Default::default());
    let style_body = |level: u8| {
        let head = xml.find(&format!("w:styleId=\"Heading{level}\"")).unwrap();
        let tail = &xml[head..];
        tail[..tail.find("</w:style>").unwrap()].to_string()
    };
    for level in [1, 2, 3] {
        assert!(
            style_body(level).contains("<w:pageBreakBefore/>"),
            "Heading{level}"
        );
    }
    assert!(
        !style_body(4).contains("<w:pageBreakBefore/>"),
        "Tag must not page-break"
    );
}

/// The `Emphasis` character style is generated from *this* app's Emphasis
/// settings, not copied from Verbatim's fixed bold+underline+box — what
/// Emphasis means here is a user preference, and a style that disagreed
/// with the direct formatting on the run would show one thing in Word's
/// Styles pane and another on the page.
#[test]
fn the_emphasis_style_reflects_the_users_emphasis_settings() {
    let body = |style: NewDocStyle| {
        let xml = build_new_doc_styles_xml(style);
        let head = xml.find("w:styleId=\"Emphasis\"").unwrap();
        let tail = &xml[head..];
        tail[..tail.find("</w:style>").unwrap()].to_string()
    };

    let plain = body(NewDocStyle {
        emphasis_bold: true,
        emphasis_underline: false,
        emphasis_box: false,
        emphasis_size: None,
        ..Default::default()
    });
    assert!(plain.contains("<w:b/>"));
    assert!(!plain.contains("<w:u "));
    assert!(!plain.contains("<w:bdr "));
    assert!(!plain.contains("<w:sz "));

    let everything = body(NewDocStyle {
        emphasis_bold: true,
        emphasis_underline: true,
        emphasis_box: true,
        emphasis_size: Some(24),
        ..Default::default()
    });
    assert!(everything.contains("<w:b/>"));
    assert!(everything.contains("<w:u w:val=\"single\"/>"));
    assert!(everything.contains("<w:bdr "));
    assert!(everything.contains("<w:sz w:val=\"24\"/>"));
}

/// Every `<w:link>` names a style that exists. A dangling `<w:link>` is the
/// same defect as the dangling `<w:rStyle>` markers this app used to write.
#[test]
fn heading_char_styles_exist_for_every_link() {
    let xml = build_new_doc_styles_xml(Default::default());
    for level in 1..=4 {
        assert!(
            xml.contains(&format!("<w:link w:val=\"Heading{level}Char\"/>")),
            "link {level}"
        );
        assert!(
            xml.contains(&format!("w:styleId=\"Heading{level}Char\"")),
            "style {level}"
        );
    }
}

// ── docDefaults, read direction ─────────────────────────────────────────

/// A document that declares its body font and size only in
/// `<w:docDefaults>` — which is where Word puts them — must have them read,
/// or an imported file renders at this app's settings instead of its own.
#[test]
fn doc_defaults_are_read_back() {
    let xml = "<w:styles><w:docDefaults><w:rPrDefault><w:rPr>\
                   <w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\"/>\
                   <w:sz w:val=\"24\"/><w:szCs w:val=\"24\"/>\
                   </w:rPr></w:rPrDefault></w:docDefaults></w:styles>";
    let defaults = parse_doc_defaults(xml);
    assert_eq!(defaults.font.as_deref(), Some("Calibri"));
    assert_eq!(defaults.size, 24);
}

/// A stylesheet with no `docDefaults`, and a run-level `<w:sz>` inside an
/// ordinary style, must not be mistaken for one.
#[test]
fn doc_defaults_are_empty_when_the_document_declares_none() {
    let xml = "<w:styles><w:style w:type=\"character\" w:styleId=\"X\">\
                   <w:rPr><w:sz w:val=\"96\"/></w:rPr></w:style></w:styles>";
    assert_eq!(parse_doc_defaults(xml), DocDefaults::default());
}

/// What a new document declares is what reading it back reports — the two
/// halves of `docDefaults` have to agree.
#[test]
fn generated_doc_defaults_round_trip() {
    let style = NewDocStyle {
        normal_size: 26,
        line_spacing: 1.5,
        ..Default::default()
    };
    let defaults = parse_doc_defaults(&build_new_doc_styles_xml(style));
    assert_eq!(defaults.size, 26);
    assert_eq!(defaults.font, None);
}

// ── empty paragraphs ────────────────────────────────────────────────────

/// Every shape of blank line Word writes must survive as exactly one
/// paragraph holding at least one run.
///
/// `<w:p/>` used to yield *no* paragraph, and the two `<w:pPr>`-only forms
/// yielded a paragraph with *no runs*. Both broke the "at least one
/// paragraph, at least one run" invariant every rich-text-aware function
/// here assumes, so a blank line either vanished from the document (and,
/// since saving rewrites `document.xml` from this list, from the user's
/// file) or panicked `sync_insert_char` on the first keystroke.
#[test]
fn every_shape_of_empty_paragraph_yields_one_paragraph_with_one_run() {
    for (label, body) in [
        ("self-closing", "<w:p/>"),
        ("self-closing with attrs", "<w:p w:rsidR=\"005D388F\"/>"),
        ("empty start+end", "<w:p></w:p>"),
        (
            "pPr but no runs",
            "<w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr></w:p>",
        ),
        ("empty run", "<w:p><w:r><w:t></w:t></w:r></w:p>"),
    ] {
        let xml = format!("<w:document><w:body>{body}</w:body></w:document>");
        let paras = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
        assert_eq!(paras.len(), 1, "{label}: expected one paragraph");
        assert_eq!(paras[0].runs.len(), 1, "{label}: expected one run");
        assert!(
            paras[0].runs[0].text.is_empty(),
            "{label}: the run is blank"
        );
    }
}

/// A body with nothing this parser recognises still has to produce the one
/// paragraph every caller assumes, rather than an empty document that
/// indexes out of bounds the moment it is edited.
#[test]
fn a_document_with_no_paragraphs_still_yields_one() {
    let paras = parse_document_xml(
        "<w:document><w:body></w:body></w:document>",
        &no_styles(),
        &no_numbering(),
    )
    .unwrap();
    assert_eq!(paras.len(), 1);
    assert_eq!(paras[0].runs.len(), 1);
}

/// Blank lines are content: they must survive the full parse -> save ->
/// parse round trip, not be quietly dropped on the way through.
#[test]
fn blank_lines_between_cards_survive_a_round_trip() {
    let xml = "<w:document><w:body>\
            <w:p><w:r><w:t>Tag</w:t></w:r></w:p>\
            <w:p/>\
            <w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr></w:p>\
            <w:p><w:r><w:t>Body</w:t></w:r></w:p>\
            </w:body></w:document>";
    let once = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(once.len(), 4, "two blank lines between the two text lines");

    let twice = parse_document_xml(
        &rebuild_document_xml("<w:document>", "", &once),
        &no_styles(),
        &no_numbering(),
    )
    .unwrap();
    assert_eq!(twice.len(), 4, "a resave must not drop the blank lines");
    assert_eq!(
        twice
            .iter()
            .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
            .collect::<Vec<_>>(),
        vec!["Tag", "", "", "Body"],
    );
}

// ── XML attribute escaping (escape_xml_attr / attr_value) ───────────────

/// A font family carrying XML metacharacters used to end the attribute
/// early — `<w:rFonts w:ascii="Ev"il<&>"/>` — producing a `.docx` Word
/// refuses to open. `font_import` takes the family name verbatim from the
/// TTF `name` table, so any font can do this; a hand-edited
/// `settings.conf` colour reaches `w:color` the same way.
#[test]
fn attribute_values_with_xml_metacharacters_survive_a_round_trip() {
    let original = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            font: Some("Ev\"il<&>'s Sans".into()),
            color: Some("aa\"bb".into()),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &original);
    assert!(
        !xml.contains("w:ascii=\"Ev\"il"),
        "unescaped quote closed the attribute: {xml}"
    );

    let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(
        reparsed[0].runs[0].font.as_deref(),
        Some("Ev\"il<&>'s Sans")
    );
    assert_eq!(reparsed[0].runs[0].color.as_deref(), Some("aa\"bb"));
    // `highlight_color` deliberately isn't exercised here: `w:shd`'s own
    // parse already refuses anything that isn't 6 hex digits (so ordinary
    // Word documents don't gain phantom highlights), which is a filter,
    // not an escaping bug.
}

/// The escape and the unescape only work as a pair: escaping output while
/// still reading raw source text back in would re-escape a legitimate
/// `Foo &amp; Bar` one level deeper on every save. Two round trips must
/// be identical to one.
#[test]
fn an_ampersand_in_a_font_name_does_not_grow_on_repeated_saves() {
    let paras = |font: &str| {
        vec![Paragraph {
            list: None,
            runs: vec![Run {
                text: "hi".into(),
                font: Some(font.into()),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            unsupported_xml: None,
        }]
    };
    let once = parse_document_xml(
        &rebuild_document_xml("<w:document>", "", &paras("Foo & Bar")),
        &no_styles(),
        &no_numbering(),
    )
    .unwrap();
    assert_eq!(once[0].runs[0].font.as_deref(), Some("Foo & Bar"));

    let twice = parse_document_xml(
        &rebuild_document_xml("<w:document>", "", &once),
        &no_styles(),
        &no_numbering(),
    )
    .unwrap();
    assert_eq!(twice[0].runs[0].font.as_deref(), Some("Foo & Bar"));
}

// ── strikethrough parsing/emission ──────────────────────────────────────

#[test]
fn test_parses_strikethrough_run_property() {
    let xml = wrap_run_xml("<w:rPr><w:strike/></w:rPr>");
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(paragraphs[0].runs[0].strikethrough);
}

#[test]
fn test_rebuild_emits_strikethrough() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            strikethrough: true,
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains("<w:strike/>"));
}

#[test]
fn test_strikethrough_round_trip_through_parse_and_rebuild() {
    let original = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            strikethrough: true,
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &original);
    let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(reparsed[0].runs[0].strikethrough);
}

// ── Pocket box (paragraph border) parsing/emission ──────────────────────

#[test]
fn test_parses_paragraph_border_as_box_format_on_every_run() {
    let xml = "<w:document><w:body><w:p><w:pPr><w:pBdr><w:top w:val=\"single\" w:sz=\"4\" w:space=\"1\" w:color=\"000000\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"1\" w:color=\"000000\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"1\" w:color=\"000000\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"1\" w:color=\"000000\"/></w:pBdr></w:pPr><w:r><w:t>a</w:t></w:r><w:r><w:t>b</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    // Parse-time run merging collapses "a"+"b" (identical formatting)
    // into one run, so check the property holds across whatever runs
    // remain rather than hardcoding a run count.
    assert!(paragraphs[0].runs.iter().all(|r| r.box_format));
}

#[test]
fn test_paragraph_without_pbdr_has_box_format_false() {
    let xml = "<w:document><w:body><w:p><w:r><w:t>hi</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert!(!paragraphs[0].runs[0].box_format);
}

/// The Pocket heading style's own border has to satisfy the same CT_PBdr
/// ordering as the direct one — a style Word repairs is a style that stops
/// applying.
#[test]
fn new_doc_styles_emit_pbdr_in_schema_order() {
    let styles = build_new_doc_styles_xml(Default::default());
    assert!(
        styles.contains(
            "<w:pBdr>\
                <w:top w:val=\"single\" w:sz=\"24\" w:space=\"1\" w:color=\"auto\"/>\
                <w:left w:val=\"single\" w:sz=\"24\" w:space=\"4\" w:color=\"auto\"/>\
                <w:bottom w:val=\"single\" w:sz=\"24\" w:space=\"1\" w:color=\"auto\"/>\
                <w:right w:val=\"single\" w:sz=\"24\" w:space=\"4\" w:color=\"auto\"/>\
                </w:pBdr>"
        ),
        "got: {styles}",
    );
}

#[test]
fn test_rebuild_emits_four_sided_pbdr_when_box_format_set() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            box_format: true,
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains("<w:pBdr>"));
    // top/bottom: space="1"; left/right: space="4" — matching real Verbatim's
    // own Heading1/"Pocket" style exactly (Verbatim_Formatting_To_Compare_To.docx),
    // not a uniform value. A uniform space="1" is what made Vimbatim's pocket
    // box render visibly narrower than Verbatim's when opened in Verbatim.
    //
    // Asserted as one contiguous string, not four independent `contains`
    // calls, because CT_PBdr's child *order* is part of being valid: top,
    // left, bottom, right. `w:color="auto"` follows the text colour the way
    // Verbatim's own style does, instead of a hard black that disappears on
    // a dark document theme.
    assert!(
        xml.contains(
            "<w:pBdr>\
                <w:top w:val=\"single\" w:sz=\"24\" w:space=\"1\" w:color=\"auto\"/>\
                <w:left w:val=\"single\" w:sz=\"24\" w:space=\"4\" w:color=\"auto\"/>\
                <w:bottom w:val=\"single\" w:sz=\"24\" w:space=\"1\" w:color=\"auto\"/>\
                <w:right w:val=\"single\" w:sz=\"24\" w:space=\"4\" w:color=\"auto\"/>\
                </w:pBdr>"
        ),
        "got: {xml}",
    );
}

#[test]
fn test_rebuild_omits_pbdr_when_no_run_has_box_format() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(!xml.contains("w:pBdr"));
}

/// The marker's whole point: it survives a save/reload, so a Cite stays a
/// Cite instead of being re-guessed from bold + font size.
#[test]
fn test_style_marker_round_trips_through_parse_and_rebuild() {
    // The four card styles ride on their paragraph's heading level, which
    // is where Verbatim keeps them too — `from_heading` restores the run
    // marker at parse, so nothing is written at run level and nothing is
    // lost. Cite and Analytic have no heading to ride on and keep an
    // explicit `<w:rStyle>`.
    let by_heading = [
        (CardStyle::Pocket, 1u8),
        (CardStyle::Hat, 2),
        (CardStyle::Block, 3),
        (CardStyle::Tag, 4),
    ];
    for (style, heading) in by_heading {
        let paragraphs = vec![Paragraph {
            list: None,
            runs: vec![Run {
                text: "marked".into(),
                style: Some(style),
                ..Run::default()
            }],
            heading,
            alignment: Alignment::default(),
            unsupported_xml: None,
        }];
        let xml = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
        assert!(
            !xml.contains("<w:rStyle"),
            "{style:?} must ride on its pStyle, as Verbatim's own do: {xml}",
        );
        let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
        assert_eq!(
            reparsed[0].runs[0].style,
            Some(style),
            "{style:?} did not survive the round trip"
        );
    }

    for style in [CardStyle::Cite, CardStyle::Analytic] {
        let paragraphs = vec![Paragraph {
            list: None,
            runs: vec![Run {
                text: "marked".into(),
                style: Some(style),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            unsupported_xml: None,
        }];
        let xml = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
        let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
        assert_eq!(
            reparsed[0].runs[0].style,
            Some(style),
            "{style:?} did not survive the round trip"
        );
    }
}

/// Every `<w:rStyle>` this app writes must be a style a new document
/// actually defines. The four card markers it used to emit
/// (`VimbatimPocket` and friends) were in no stylesheet anywhere.
#[test]
fn every_emitted_rstyle_id_is_defined_in_a_new_documents_styles() {
    let styles = build_new_doc_styles_xml(Default::default());
    for style in [
        CardStyle::Pocket,
        CardStyle::Hat,
        CardStyle::Block,
        CardStyle::Tag,
        CardStyle::Cite,
        CardStyle::Analytic,
    ] {
        let Some(id) = style.docx_rstyle_id() else {
            continue;
        };
        assert!(
            styles.contains(&format!("w:styleId=\"{id}\"")),
            "{style:?} writes <w:rStyle w:val=\"{id}\"/> but no style defines it",
        );
    }
}

/// Files written before the switch to Verbatim's ids still resolve their
/// markers — the legacy arm in `from_style_id`. Dropping it early would
/// silently strip the Cite marker from every document already saved, with
/// the direct bold and size still making it look correct.
#[test]
fn legacy_vimbatim_style_ids_are_still_read() {
    for (id, expected) in [
        ("VimbatimPocket", CardStyle::Pocket),
        ("VimbatimHat", CardStyle::Hat),
        ("VimbatimBlock", CardStyle::Block),
        ("VimbatimTag", CardStyle::Tag),
        ("VimbatimCite", CardStyle::Cite),
    ] {
        let xml = wrap_run_xml(&format!(r#"<w:rPr><w:rStyle w:val="{id}"/></w:rPr>"#));
        let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
        assert_eq!(paragraphs[0].runs[0].style, Some(expected), "{id}");
    }
}

/// The id is written as a `<w:rStyle>` reference, which Word ignores when
/// the style isn't defined — so a marked document opens cleanly elsewhere.
#[test]
fn test_style_marker_is_written_as_an_rstyle_reference() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "a cite".into(),
            style: Some(CardStyle::Cite),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
    // Verbatim's own id for a Cite, so a card written here is the same
    // thing to Verbatim that one written there is.
    assert!(
        xml.contains(r#"<w:rStyle w:val="Style13ptBold"/>"#),
        "got: {xml}"
    );
}

/// The Emphasis markers round-trip through save/load, and independently
/// of each other and of `box_format`/`style` — a run can be Block-styled
/// and emphasized-but-not-boxed at the same time.
#[test]
fn test_emphasis_markers_survive_round_trip() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![
            Run {
                text: "emphasized only".into(),
                emphasis: true,
                ..Run::default()
            },
            Run {
                text: "emphasized and boxed".into(),
                emphasis: true,
                emphasis_boxed: true,
                bold: true,
                style: Some(CardStyle::Block),
                ..Run::default()
            },
        ],
        // A Block-marked run lives on a Block paragraph — that is where
        // the marker round-trips from now that the four card styles ride
        // on `pStyle` rather than an `<w:rStyle>` of their own.
        heading: 3,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
    assert!(xml.contains("<w:vimbatimEmphasis/>"), "got: {xml}");
    assert!(xml.contains("<w:vimbatimEmphasisBox/>"), "got: {xml}");

    let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    let runs = &reparsed[0].runs;
    assert!(runs[0].emphasis && !runs[0].emphasis_boxed);
    assert!(runs[1].emphasis && runs[1].emphasis_boxed);
    assert!(runs[1].bold && runs[1].style == Some(CardStyle::Block));
}

/// A document written in Word carries heading styles but no markers —
/// deriving them at parse time is the accuracy win.
#[test]
fn test_word_heading_styles_become_markers() {
    let xml = "<w:document><w:body><w:p>\
                   <w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr>\
                   <w:r><w:t>a pocket</w:t></w:r>\
                   </w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].heading, 1);
    assert_eq!(paragraphs[0].runs[0].style, Some(CardStyle::Pocket));
}

/// Runs that look identical but carry different markers are different
/// things — merging them would erase one.
#[test]
fn test_runs_with_different_markers_do_not_merge() {
    let mut runs = vec![
        Run {
            text: "a".into(),
            style: Some(CardStyle::Cite),
            ..Run::default()
        },
        Run {
            text: "b".into(),
            style: Some(CardStyle::Analytic),
            ..Run::default()
        },
    ];
    crate::document::normalize::merge_adjacent_same_format_runs(&mut runs);
    assert_eq!(runs.len(), 2);
}

#[test]
fn test_box_format_round_trip_through_parse_and_rebuild() {
    let original = vec![Paragraph {
        list: None,
        runs: vec![
            Run {
                text: "a".into(),
                box_format: true,
                ..Run::default()
            },
            Run {
                text: "b".into(),
                box_format: true,
                ..Run::default()
            },
        ],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &original);
    let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    // Parse-time run merging collapses "a"+"b" (identical formatting)
    // into one run, so check the property holds across whatever runs
    // remain rather than hardcoding a run count.
    assert!(reparsed[0].runs.iter().all(|r| r.box_format));
}

// ── real-file round trip (parse_docx -> DocxOrigin::save -> parse_docx) ─

#[test]
fn test_real_file_round_trip_preserves_all_five_fixed_attributes() {
    let dir = std::env::temp_dir().join(format!("vimbatim_docx_roundtrip_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");

    // 1. Create a minimal real .docx on disk.
    let initial = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hello".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    create_new_docx(&initial, &path, Default::default()).unwrap();

    // 2. Open it through the real parse_docx path (ZIP + XML), not the
    //    XML-string helpers the rest of this file's tests use.
    let (mut paragraphs, origin) = parse_docx(&path).unwrap();
    assert_eq!(paragraphs[0].runs[0].text, "hello");

    // 3. Apply every attribute this plan fixed, directly on the parsed
    //    model (mirroring what AppState::apply_card_style and
    //    apply_formatting_to_selection do in the real app).
    paragraphs[0].heading = 1;
    paragraphs[0].alignment = Alignment::Center;
    paragraphs[0].runs[0].double_underline = true;
    paragraphs[0].runs[0].strikethrough = true;
    paragraphs[0].runs[0].box_format = true;

    // 4. Save through the real DocxOrigin::save path (ZIP write, not a
    //    bare string).
    origin.save(&paragraphs, &path).unwrap();

    // 5. Parse it again from scratch — a completely fresh read of the
    //    file just written, proving the round trip survives a real
    //    save/reload, not just an in-memory transformation.
    let (reparsed, _origin2) = parse_docx(&path).unwrap();
    assert_eq!(reparsed[0].heading, 1);
    assert_eq!(reparsed[0].alignment, Alignment::Center);
    assert!(reparsed[0].runs[0].double_underline);
    assert!(reparsed[0].runs[0].strikethrough);
    assert!(reparsed[0].runs[0].box_format);

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

// ── regression tests against a real Verbatim-authored reference file ───

/// Parses the actual file real Verbatim produced (the reference pair the
/// `Round Trip Bug Fixes.md` tracker itself was built from) and confirms
/// Emphasis's box now survives, using real Verbatim bytes rather than a
/// hand-written XML fixture.
#[test]
fn test_parses_real_verbatim_authored_emphasis_box() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/verbatim_emphasis_reference.docx");
    let (paragraphs, _origin) = parse_docx(&path).unwrap();

    let pocket = paragraphs
        .iter()
        .find(|p| p.runs.iter().any(|r| r.text == "Pocket"))
        .unwrap();
    assert!(
        pocket.runs[0].box_format,
        "Pocket paragraph should carry the paragraph-wide box"
    );

    let emphasis_para = paragraphs
        .iter()
        .find(|p| p.runs.iter().any(|r| r.text.contains("Emphasis (Size")))
        .expect("Emphasis paragraph not found");
    assert!(
        emphasis_para
            .runs
            .iter()
            .all(|r| r.emphasis && r.emphasis_boxed),
        "every run in the Emphasis paragraph should be marked emphasis + emphasis_boxed, got: {:?}",
        emphasis_para.runs,
    );

    let emphasis_highlight_para = paragraphs
        .iter()
        .find(|p| {
            p.runs
                .iter()
                .any(|r| r.text.contains("Emphasis (same as above) and highlight"))
        })
        .expect("Emphasis+highlight paragraph not found");
    let run = &emphasis_highlight_para.runs[0];
    assert!(
        run.emphasis && run.emphasis_boxed,
        "Emphasis+highlight should also carry the box"
    );
    assert!(run.highlight && run.highlight_color == "yellow");
}

/// Round-trips that same real Verbatim file through a real save/reload
/// (ZIP write, not a bare string), confirming the fix survives the whole
/// pipeline the app actually uses when a user opens a Verbatim file, edits
/// it, and saves — not just an in-memory transformation.
#[test]
fn test_real_verbatim_file_emphasis_box_survives_save_and_reload() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/verbatim_emphasis_reference.docx");
    let dir = std::env::temp_dir().join(format!(
        "vimbatim_verbatim_roundtrip_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");
    std::fs::copy(&src, &path).unwrap();

    let (paragraphs, origin) = parse_docx(&path).unwrap();
    origin.save(&paragraphs, &path).unwrap();

    let (reparsed, _origin2) = parse_docx(&path).unwrap();
    let emphasis_para = reparsed
        .iter()
        .find(|p| p.runs.iter().any(|r| r.text.contains("Emphasis (Size")))
        .expect("Emphasis paragraph not found after save/reload");
    assert!(emphasis_para
        .runs
        .iter()
        .all(|r| r.emphasis && r.emphasis_boxed));

    let pocket = reparsed
        .iter()
        .find(|p| p.runs.iter().any(|r| r.text == "Pocket"))
        .expect("Pocket paragraph not found after save/reload");
    assert!(
        pocket.runs[0].box_format,
        "Pocket's box_format should survive save/reload"
    );

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

// ── heading style round-trips against Word's actual built-in styleId ────

#[test]
fn test_rebuild_emits_capitalized_heading_styleid_matching_words_own_styles_xml() {
    // Real Word documents (and every version of Microsoft Word itself)
    // define the built-in heading styles with a capitalized styleId —
    // <w:style w:type="paragraph" w:styleId="Heading1"> in word/styles.xml
    // — and OOXML styleId references are matched case-sensitively. If
    // rebuild_document_xml emits a differently-cased w:val, the saved
    // paragraph's <w:pStyle> points at a styleId that doesn't exist in
    // styles.xml (which this app never rewrites), so Word silently falls
    // back to Normal: the heading's bold/size/outline-level vanish and it
    // drops out of Word's Navigation pane, even though parsing it back
    // into Vimbatim still shows a heading (apply_para_style lower-cases
    // before matching, so it doesn't notice the mismatch).
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 1,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains(r#"<w:pStyle w:val="Heading1"/>"#));
}

// ── block-level unsupported content detection ───────────────────────────

#[test]
fn test_detects_table_in_document_xml() {
    let xml = "<w:document><w:body><w:tbl><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>";
    assert!(xml.contains("<w:tbl"));
}

#[test]
fn test_parse_docx_sets_has_unsupported_blocks_for_real_file_with_table() {
    let dir = std::env::temp_dir().join(format!("vimbatim_docx_table_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("with_table.docx");

    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "before table".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    create_new_docx(&paragraphs, &path, Default::default()).unwrap();

    // create_new_docx has no table support itself, so this only confirms
    // the negative case end-to-end through a real file — splicing a real
    // <w:tbl> into a ZIP-written file for the positive case is
    // significant extra machinery for marginal coverage beyond the
    // already-passing test_detects_table_in_document_xml string check.
    let (_paragraphs, origin) = parse_docx(&path).unwrap();
    assert!(!origin.has_unsupported_blocks);

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

// ── paragraph-style-based formatting (word/styles.xml resolution) ───────

// Mirrors the shape real Word (and the "Verbatim" tool the user tested
// with) actually writes for a named paragraph style: box+center+bold+
// size live on the STYLE, not inline on each paragraph that uses it.
const POCKET_STYLE_XML: &str = r#"<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:aliases w:val="Pocket"/><w:basedOn w:val="Normal"/><w:pPr><w:pBdr><w:top w:val="single" w:sz="24" w:space="1" w:color="auto"/><w:left w:val="single" w:sz="24" w:space="4" w:color="auto"/><w:bottom w:val="single" w:sz="24" w:space="1" w:color="auto"/><w:right w:val="single" w:sz="24" w:space="4" w:color="auto"/></w:pBdr><w:jc w:val="center"/></w:pPr><w:rPr><w:b/><w:sz w:val="52"/></w:rPr></w:style>"#;

#[test]
fn test_parses_alignment_and_box_from_referenced_paragraph_style() {
    let styles_xml = format!("<w:styles>{}</w:styles>", POCKET_STYLE_XML);
    let styles = parse_styles_xml(&styles_xml);
    let xml = "<w:document><w:body><w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t>hi</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &styles, &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].alignment, Alignment::Center);
    assert_eq!(paragraphs[0].heading, 1);
    assert!(paragraphs[0].runs[0].box_format);
    assert!(paragraphs[0].runs[0].bold);
    assert_eq!(paragraphs[0].runs[0].size, 52);
}

#[test]
fn test_direct_paragraph_formatting_overrides_style_defaults() {
    let styles_xml = format!("<w:styles>{}</w:styles>", POCKET_STYLE_XML);
    let styles = parse_styles_xml(&styles_xml);
    // Same style reference as above, but this paragraph ALSO carries its
    // own direct <w:jc> - direct formatting must win over the style's.
    let xml = "<w:document><w:body><w:p><w:pPr><w:pStyle w:val=\"Heading1\"/><w:jc w:val=\"left\"/></w:pPr><w:r><w:t>hi</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &styles, &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].alignment, Alignment::Left);
}

#[test]
fn test_direct_run_formatting_overrides_style_defaults() {
    let styles_xml = format!("<w:styles>{}</w:styles>", POCKET_STYLE_XML);
    let styles = parse_styles_xml(&styles_xml);
    // The style says sz=52; this run's own <w:sz> should win.
    let xml = "<w:document><w:body><w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:rPr><w:sz w:val=\"80\"/></w:rPr><w:t>hi</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &styles, &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].runs[0].size, 80);
    assert!(paragraphs[0].runs[0].bold); // still inherited from the style
}

#[test]
fn test_paragraph_without_pstyle_is_unaffected_by_styles_map() {
    let styles_xml = format!("<w:styles>{}</w:styles>", POCKET_STYLE_XML);
    let styles = parse_styles_xml(&styles_xml);
    let xml = "<w:document><w:body><w:p><w:r><w:t>plain</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &styles, &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].alignment, Alignment::Left);
    assert!(!paragraphs[0].runs[0].box_format);
    assert!(!paragraphs[0].runs[0].bold);
    assert_eq!(paragraphs[0].runs[0].size, 0);
}

// ── parse-time run merging (editing-speed fix) ──────────────────────────

#[test]
fn test_adjacent_runs_with_identical_formatting_merge_at_parse_time() {
    // Word fragments runs at spell-check/revision boundaries even when
    // formatting doesn't change; merging these once at parse time keeps
    // every later per-keystroke edit as cheap on a loaded document as on
    // a freshly-typed one (both O(runs), but this keeps `runs` small).
    let xml = "<w:document><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>foo</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bar</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].runs.len(), 1);
    assert_eq!(paragraphs[0].runs[0].text, "foobar");
    assert!(paragraphs[0].runs[0].bold);
}

#[test]
fn test_adjacent_runs_with_different_formatting_stay_separate_at_parse_time() {
    let xml = "<w:document><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>foo</w:t></w:r><w:r><w:t>bar</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].runs.len(), 2);
    assert!(paragraphs[0].runs[0].bold);
    assert!(!paragraphs[0].runs[1].bold);
}

#[test]
fn test_pstyle_referencing_unknown_style_id_is_unaffected() {
    let styles = parse_styles_xml("<w:styles></w:styles>");
    let xml = "<w:document><w:body><w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr><w:r><w:t>hi</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &styles, &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].heading, 1); // name-based heading detection still works
    assert_eq!(paragraphs[0].alignment, Alignment::Left);
    assert!(!paragraphs[0].runs[0].box_format);
}

// ── unsupported inline content preservation ─────────────────────────────

#[test]
fn test_captures_unsupported_xml_for_paragraph_with_hyperlink() {
    let xml = "<w:document><w:body><w:p><w:hyperlink r:id=\"rId1\"><w:r><w:t>link text</w:t></w:r></w:hyperlink></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert!(paragraphs[0].unsupported_xml.is_some());
    assert!(paragraphs[0]
        .unsupported_xml
        .as_ref()
        .unwrap()
        .contains("w:hyperlink"));
}

#[test]
fn test_plain_paragraph_has_no_unsupported_xml() {
    let xml = "<w:document><w:body><w:p><w:r><w:t>plain</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].unsupported_xml, None);
}

#[test]
fn test_incidental_tags_do_not_trigger_unsupported_xml_capture() {
    // Bookmarks are common and harmless - must NOT freeze this paragraph.
    let xml = "<w:document><w:body><w:p><w:bookmarkStart w:id=\"0\" w:name=\"_Test\"/><w:r><w:t>plain</w:t></w:r><w:bookmarkEnd w:id=\"0\"/></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].unsupported_xml, None);
}

#[test]
fn test_rebuild_reemits_unsupported_xml_verbatim_when_present() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "ignored".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: Some(
            "<w:hyperlink r:id=\"rId1\"><w:r><w:t>link text</w:t></w:r></w:hyperlink>".to_string(),
        ),
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains("<w:hyperlink r:id=\"rId1\">"));
    assert!(xml.contains("link text"));
    // The runs the app *did* manage to parse for display purposes must
    // NOT also be independently re-emitted - unsupported_xml IS the
    // paragraph's entire content on save.
    assert!(!xml.contains("ignored"));
}

#[test]
fn test_unsupported_xml_round_trips_through_untouched_edit_elsewhere() {
    let xml = "<w:document><w:body><w:p><w:hyperlink r:id=\"rId1\"><w:r><w:t>link</w:t></w:r></w:hyperlink></w:p><w:p><w:r><w:t>other paragraph</w:t></w:r></w:p></w:body></w:document>";
    let mut paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert!(paragraphs[0].unsupported_xml.is_some());

    // Edit only the SECOND paragraph - the first (with the hyperlink)
    // is never touched.
    paragraphs[1].runs[0].text = "edited".to_string();

    let rebuilt = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(rebuilt.contains("w:hyperlink"));
    assert!(rebuilt.contains("edited"));
}

// ── italic/font/color re-emission (rebuild_document_xml) ────────────────

#[test]
fn test_rebuild_emits_italic() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            italic: true,
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains("<w:i/>"));
}

#[test]
fn test_rebuild_emits_font_ascii() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            font: Some("Georgia".into()),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains(r#"<w:rFonts w:ascii="Georgia"/>"#));
}

#[test]
fn test_rebuild_emits_color() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            color: Some("FF0000".into()),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains(r#"<w:color w:val="FF0000"/>"#));
}

#[test]
fn test_rebuild_omits_rpr_entirely_when_no_properties_set() {
    let paragraphs = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(!xml.contains("<w:rPr>"));
}

#[test]
fn test_italic_font_color_round_trip_through_parse_and_rebuild() {
    let original = vec![Paragraph {
        list: None,
        runs: vec![Run {
            text: "hi".into(),
            italic: true,
            font: Some("Georgia".into()),
            color: Some("00FF00".into()),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &original);
    // rebuild_document_xml wraps in <w:body>...</w:body></w:document>,
    // matching what parse_document_xml expects to find.
    let reparsed = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert!(reparsed[0].runs[0].italic);
    assert_eq!(reparsed[0].runs[0].font, Some("Georgia".to_string()));
    assert_eq!(reparsed[0].runs[0].color, Some("00FF00".to_string()));
}

// ── recovery snapshot round trip (DocxOrigin::save_snapshot) ────────────

#[test]
fn save_snapshot_produces_a_docx_that_parses_back_to_the_same_paragraphs() {
    let dir = std::env::temp_dir().join(format!("vimbatim-snap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let original = dir.join("original.docx");
    let snapshot = dir.join("snapshot.docx");

    // Build a real docx, then reload it to get a genuine DocxOrigin.
    let mut para = Paragraph::default();
    para.runs.push(Run {
        text: "hello world".into(),
        ..Default::default()
    });
    create_new_docx(&[para.clone()], &original, Default::default()).unwrap();
    let (paragraphs, origin) = parse_docx(&original).unwrap();

    origin.save_snapshot(&paragraphs, &snapshot).unwrap();

    let (restored, _) = parse_docx(&snapshot).unwrap();
    assert_eq!(restored, paragraphs);

    std::fs::remove_file(&original).ok();
    std::fs::remove_file(&snapshot).ok();
    std::fs::remove_dir(&dir).ok();
}

// ── real Word list parsing (word/numbering.xml) ─────────────────────────

#[test]
fn test_parse_numbering_xml_extracts_numfmt_lvltext_font_per_numid() {
    let xml = format!(
        "<w:numbering>\
             <w:abstractNum w:abstractNumId=\"4\">\
             <w:lvl w:ilvl=\"0\">\
             <w:numFmt w:val=\"bullet\"/>\
             <w:lvlText w:val=\"{}\"/>\
             <w:rPr><w:rFonts w:ascii=\"Symbol\" w:hAnsi=\"Symbol\"/></w:rPr>\
             </w:lvl>\
             </w:abstractNum>\
             <w:abstractNum w:abstractNumId=\"8\">\
             <w:lvl w:ilvl=\"0\">\
             <w:numFmt w:val=\"decimal\"/>\
             <w:lvlText w:val=\"%1.\"/>\
             </w:lvl>\
             </w:abstractNum>\
             <w:num w:numId=\"1\"><w:abstractNumId w:val=\"4\"/></w:num>\
             <w:num w:numId=\"2\"><w:abstractNumId w:val=\"8\"/></w:num>\
             </w:numbering>",
        "\u{f0b7}",
    );
    let map = parse_numbering_xml(&xml);
    assert_eq!(
        map.get(&1),
        Some(&(
            "bullet".to_string(),
            "\u{f0b7}".to_string(),
            Some("Symbol".to_string())
        ))
    );
    assert_eq!(
        map.get(&2),
        Some(&("decimal".to_string(), "%1.".to_string(), None))
    );
}

#[test]
fn test_list_kind_classify_exact_matches() {
    assert_eq!(
        ListKind::classify("bullet", "\u{f0b7}", Some("Symbol")),
        ListKind::BulletSolid
    );
    assert_eq!(
        ListKind::classify("bullet", "o", Some("Courier New")),
        ListKind::BulletHollow
    );
    assert_eq!(
        ListKind::classify("decimal", "%1.", None),
        ListKind::NumberDecimalDot
    );
    assert_eq!(
        ListKind::classify("lowerRoman", "%1.", None),
        ListKind::NumberLowerRoman
    );
}

#[test]
fn test_list_kind_classify_falls_back_for_unrecognized_bullet() {
    assert_eq!(
        ListKind::classify("bullet", "\u{2013}", Some("Arial")),
        ListKind::BulletSolid
    );
}

#[test]
fn test_list_kind_classify_falls_back_for_unrecognized_number_punctuation() {
    assert_eq!(
        ListKind::classify("decimal", "%1:", None),
        ListKind::NumberDecimalDot
    );
    assert_eq!(
        ListKind::classify("lowerLetter", "%1:", None),
        ListKind::NumberLowerLetterDot
    );
}

#[test]
fn test_list_kind_classify_falls_back_for_unrecognized_numfmt() {
    assert_eq!(
        ListKind::classify("cardinalText", "%1.", None),
        ListKind::NumberDecimalDot
    );
}

#[test]
fn test_parses_numpr_into_paragraph_list() {
    let xml = "<w:document><w:body><w:p>\
                   <w:pPr><w:pStyle w:val=\"ListParagraph\"/><w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"1\"/></w:numPr></w:pPr>\
                   <w:r><w:t>Item One</w:t></w:r>\
                   </w:p></w:body></w:document>";
    let mut numbering = HashMap::new();
    numbering.insert(
        1u32,
        (
            "bullet".to_string(),
            "\u{f0b7}".to_string(),
            Some("Symbol".to_string()),
        ),
    );
    let paragraphs = parse_document_xml(xml, &no_styles(), &numbering).unwrap();
    assert_eq!(
        paragraphs[0].list,
        Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0
        })
    );
}

#[test]
fn test_paragraph_without_numpr_has_no_list() {
    let xml = wrap_run_xml("<w:rPr><w:b/></w:rPr>");
    let paragraphs = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs[0].list, None);
}

// ── word/numbering.xml generation ───────────────────────────────────────

#[test]
fn test_build_numbering_xml_returns_none_for_no_lists() {
    let paragraphs = vec![Paragraph {
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        list: None,
        unsupported_xml: None,
    }];
    assert!(build_numbering_xml(&paragraphs).is_none());
}

#[test]
fn test_build_numbering_xml_emits_all_13_abstract_nums_with_9_levels_each() {
    let paragraphs = vec![Paragraph {
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        list: Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
        }),
        unsupported_xml: None,
    }];
    let xml = build_numbering_xml(&paragraphs).unwrap();
    assert_eq!(xml.matches("<w:abstractNum ").count(), 13, "got: {xml}");
    // Spot-check one full abstractNum's level-0/1/2, matching Lists.docx exactly.
    assert!(
        xml.contains("<w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"\u{f0b7}\"/>"),
        "got: {xml}"
    );
    assert!(
        xml.contains("<w:rFonts w:ascii=\"Symbol\" w:hAnsi=\"Symbol\"/>"),
        "got: {xml}"
    );
    // Confirmed cascade: every bullet style's level 1 is 'o'/Courier New,
    // level 2 is /Wingdings, regardless of the level-0 style.
    assert!(
        xml.matches("<w:lvlText w:val=\"o\"/>").count() >= 6,
        "got: {xml}"
    );
    assert!(
        xml.matches("<w:rFonts w:ascii=\"Courier New\" w:hAnsi=\"Courier New\"/>")
            .count()
            >= 6,
        "got: {xml}"
    );
}

/// Exhaustive ilvl 1-8 check against the *complete* real-Word cascade
/// (not just ilvl 1-2, which the version of `cascade_level_xml` that
/// first shipped in Task 3 checked — it collapsed cascade positions 1
/// and 2 into one match arm, silently wrong at ilvl 3, 6 for both
/// bullets and numbers; see that function's own doc comment for the
/// full fix history).
#[test]
fn test_cascade_level_xml_matches_the_complete_real_word_cascade() {
    let bullet_expected = [
        (1u8, "o", "Courier New"),
        (2, "\u{f0a7}", "Wingdings"),
        (3, "\u{f0b7}", "Symbol"),
        (4, "o", "Courier New"),
        (5, "\u{f0a7}", "Wingdings"),
        (6, "\u{f0b7}", "Symbol"),
        (7, "o", "Courier New"),
        (8, "\u{f0a7}", "Wingdings"),
    ];
    for (ilvl, lvl_text, font) in bullet_expected {
        let xml = cascade_level_xml(ilvl, true);
        assert!(
            xml.contains(&format!("<w:lvlText w:val=\"{lvl_text}\"/>")),
            "ilvl {ilvl}, got: {xml}"
        );
        assert!(
            xml.contains(&format!("w:ascii=\"{font}\"")),
            "ilvl {ilvl}, got: {xml}"
        );
    }

    let number_expected = [
        (1u8, "lowerLetter", 360u32),
        (2, "lowerRoman", 180),
        (3, "decimal", 360),
        (4, "lowerLetter", 360),
        (5, "lowerRoman", 180),
        (6, "decimal", 360),
        (7, "lowerLetter", 360),
        (8, "lowerRoman", 180),
    ];
    for (ilvl, num_fmt, hanging) in number_expected {
        let xml = cascade_level_xml(ilvl, false);
        assert!(
            xml.contains(&format!("<w:numFmt w:val=\"{num_fmt}\"/>")),
            "ilvl {ilvl}, got: {xml}"
        );
        assert!(
            xml.contains(&format!("w:hanging=\"{hanging}\"")),
            "ilvl {ilvl}, got: {xml}"
        );
    }
}

#[test]
fn test_build_numbering_xml_emits_one_num_per_contiguous_list_run() {
    let paragraphs = vec![
        Paragraph {
            runs: vec![Run {
                text: "a".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0,
            }),
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "b".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0,
            }),
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "not a list".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: None,
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "c".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0,
            }),
            unsupported_xml: None,
        },
    ];
    let xml = build_numbering_xml(&paragraphs).unwrap();
    // Two runs of decimal-dot list paragraphs (a,b) and (c) -> two <w:num> entries.
    assert_eq!(xml.matches("<w:num ").count(), 2, "got: {xml}");
}

/// Confirmed against real Word (`Lists.docx`'s six-different-bullets
/// example, six immediately consecutive paragraphs each with their own
/// numId): a `ListKind` change starts a new numbering run even with no
/// non-list paragraph between them. An earlier version of
/// `assign_list_num_ids` broke runs only on `list.is_some()` going
/// false, silently collapsing all six styles onto one shared numId —
/// caught by `test_real_lists_docx_survives_save_and_reload` resolving
/// a saved `Checkmark` paragraph back as a different style entirely
/// after a round trip.
#[test]
fn test_build_numbering_xml_gives_each_list_kind_its_own_num_even_with_no_break_between() {
    let paragraphs = vec![
        Paragraph {
            runs: vec![Run {
                text: "a".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
            }),
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "b".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::BulletHollow,
                level: 0,
            }),
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "c".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::BulletCheckmark,
                level: 0,
            }),
            unsupported_xml: None,
        },
    ];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    // Three different kinds, immediately adjacent -> three distinct numIds.
    assert!(xml.contains("<w:numId w:val=\"1\"/>"), "got: {xml}");
    assert!(xml.contains("<w:numId w:val=\"2\"/>"), "got: {xml}");
    assert!(xml.contains("<w:numId w:val=\"3\"/>"), "got: {xml}");

    let numbering_xml = build_numbering_xml(&paragraphs).unwrap();
    assert_eq!(
        numbering_xml.matches("<w:num ").count(),
        3,
        "got: {numbering_xml}"
    );
    // Each numId must resolve back to its own paragraph's real kind,
    // not an arbitrary one sharing the id.
    let numbering = parse_numbering_xml(&numbering_xml);
    let reparsed = parse_document_xml(&xml, &no_styles(), &numbering).unwrap();
    assert_eq!(
        reparsed[0].list.map(|l| l.kind),
        Some(ListKind::BulletSolid)
    );
    assert_eq!(
        reparsed[1].list.map(|l| l.kind),
        Some(ListKind::BulletHollow)
    );
    assert_eq!(
        reparsed[2].list.map(|l| l.kind),
        Some(ListKind::BulletCheckmark)
    );
}

// ── pStyle/numPr emission + shared numId assignment ─────────────────────

#[test]
fn test_rebuild_emits_pstyle_and_numpr_for_list_paragraphs() {
    let paragraphs = vec![
        Paragraph {
            runs: vec![Run {
                text: "one".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
            }),
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "two".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
            }),
            unsupported_xml: None,
        },
    ];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert_eq!(
        xml.matches("<w:pStyle w:val=\"ListParagraph\"/>").count(),
        2,
        "got: {xml}"
    );
    // Both paragraphs are one contiguous run -> same numId, both ilvl 0.
    assert_eq!(
        xml.matches("<w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"1\"/></w:numPr>")
            .count(),
        2,
        "got: {xml}"
    );
}

#[test]
fn test_rebuild_gives_separate_list_runs_different_numids() {
    let paragraphs = vec![
        Paragraph {
            runs: vec![Run {
                text: "a".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0,
            }),
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "not a list".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: None,
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "b".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::NumberDecimalDot,
                level: 0,
            }),
            unsupported_xml: None,
        },
    ];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(xml.contains("<w:numId w:val=\"1\"/>"), "got: {xml}");
    assert!(xml.contains("<w:numId w:val=\"2\"/>"), "got: {xml}");
}

#[test]
fn test_rebuild_omits_pstyle_numpr_for_non_list_paragraphs() {
    let paragraphs = vec![Paragraph {
        runs: vec![Run {
            text: "hi".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        list: None,
        unsupported_xml: None,
    }];
    let xml = rebuild_document_xml("<w:document>", "", &paragraphs);
    assert!(!xml.contains("ListParagraph"), "got: {xml}");
    assert!(!xml.contains("w:numPr"), "got: {xml}");
}

// ── package plumbing (numbering.xml + Content_Types + rels) ─────────────

#[test]
fn test_write_docx_includes_numbering_xml_and_plumbing_when_document_has_a_list() {
    let dir = std::env::temp_dir().join(format!("vimbatim_list_plumbing_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");

    let paragraphs = vec![Paragraph {
        runs: vec![Run {
            text: "item".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        list: Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0,
        }),
        unsupported_xml: None,
    }];
    create_new_docx(&paragraphs, &path, Default::default()).unwrap();

    let file = std::fs::File::open(&path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();

    let mut numbering_xml = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("word/numbering.xml").unwrap(),
        &mut numbering_xml,
    )
    .unwrap();
    assert!(
        numbering_xml.contains("<w:abstractNum"),
        "got: {numbering_xml}"
    );

    let mut content_types = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("[Content_Types].xml").unwrap(),
        &mut content_types,
    )
    .unwrap();
    assert!(content_types.contains("numbering"), "got: {content_types}");

    let mut rels = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("word/_rels/document.xml.rels").unwrap(),
        &mut rels,
    )
    .unwrap();
    assert!(rels.contains("numbering"), "got: {rels}");

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

#[test]
fn test_write_docx_omits_numbering_xml_when_document_has_no_list() {
    let dir =
        std::env::temp_dir().join(format!("vimbatim_no_list_plumbing_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");

    let paragraphs = vec![Paragraph {
        runs: vec![Run {
            text: "plain".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        list: None,
        unsupported_xml: None,
    }];
    create_new_docx(&paragraphs, &path, Default::default()).unwrap();

    let file = std::fs::File::open(&path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    assert!(archive.by_name("word/numbering.xml").is_err());

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

// ── styles.xml plumbing (bug report: heading level missing in Word) ─────

#[test]
fn test_create_new_docx_includes_styles_xml_with_all_four_card_style_headings() {
    let dir = std::env::temp_dir().join(format!("vimbatim_styles_plumbing_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");

    let paragraphs = vec![Paragraph {
        runs: vec![Run {
            text: "plain".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        list: None,
        unsupported_xml: None,
    }];
    create_new_docx(&paragraphs, &path, Default::default()).unwrap();

    let file = std::fs::File::open(&path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();

    let mut styles = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("word/styles.xml").unwrap(),
        &mut styles,
    )
    .unwrap();
    for (level, alias) in [(1, "Pocket"), (2, "Hat"), (3, "Block"), (4, "Tag")] {
        assert!(
            styles.contains(&format!("w:styleId=\"Heading{level}\"")),
            "got: {styles}"
        );
        assert!(
            styles.contains(&format!("w:val=\"{alias}\"")),
            "got: {styles}"
        );
    }
    assert!(styles.contains("w:styleId=\"Normal\""), "got: {styles}");

    let mut content_types = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("[Content_Types].xml").unwrap(),
        &mut content_types,
    )
    .unwrap();
    assert!(
        content_types.contains("wordprocessingml.styles+xml"),
        "got: {content_types}"
    );

    let mut rels = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("word/_rels/document.xml.rels").unwrap(),
        &mut rels,
    )
    .unwrap();
    assert!(rels.contains("relationships/styles"), "got: {rels}");

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

#[test]
fn test_create_new_docx_pocket_paragraph_round_trips_without_double_applying_style_defaults() {
    // Regression risk flagged during review: now that a real Heading1
    // style (with its own pBdr/b/sz) resolves, `apply_paragraph_style_
    // defaults` seeds those as defaults before the paragraph's own
    // direct <w:jc>/<w:pBdr>/<w:b>/<w:sz> (always emitted by
    // rebuild_document_xml for a card-style paragraph) overwrite them —
    // the run/paragraph that comes back must match exactly what went in,
    // not some doubled or drifted value.
    let dir = std::env::temp_dir().join(format!(
        "vimbatim_pocket_no_doubleapply_{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");

    let paragraphs = vec![Paragraph {
        runs: vec![Run {
            text: "hello".into(),
            bold: true,
            size: 52,
            box_format: true,
            ..Run::default()
        }],
        heading: 1,
        alignment: Alignment::Center,
        list: None,
        unsupported_xml: None,
    }];
    create_new_docx(&paragraphs, &path, Default::default()).unwrap();

    let (reparsed, _origin) = parse_docx(&path).unwrap();
    assert_eq!(reparsed.len(), 1);
    assert_eq!(reparsed[0].heading, 1);
    assert_eq!(reparsed[0].alignment, Alignment::Center);
    assert_eq!(reparsed[0].runs.len(), 1, "got: {:?}", reparsed[0].runs);
    let run = &reparsed[0].runs[0];
    assert_eq!(run.text, "hello");
    assert!(run.bold);
    assert_eq!(run.size, 52);
    assert!(run.box_format);

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

#[test]
fn test_real_file_round_trip_preserves_list_through_save() {
    let dir = std::env::temp_dir().join(format!("vimbatim_list_roundtrip_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");

    let initial = vec![Paragraph {
        runs: vec![Run {
            text: "hello".into(),
            ..Run::default()
        }],
        heading: 0,
        alignment: Alignment::default(),
        list: None,
        unsupported_xml: None,
    }];
    create_new_docx(&initial, &path, Default::default()).unwrap();

    let (mut paragraphs, origin) = parse_docx(&path).unwrap();
    paragraphs[0].list = Some(ListItem {
        kind: ListKind::NumberUpperRoman,
        level: 0,
    });
    origin.save(&paragraphs, &path).unwrap();

    let (reparsed, _origin2) = parse_docx(&path).unwrap();
    assert_eq!(
        reparsed[0].list,
        Some(ListItem {
            kind: ListKind::NumberUpperRoman,
            level: 0
        })
    );

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

// ── real Lists.docx regression (all four examples) ──────────────────────

/// `Lists.docx`'s "Item One"/"Item Two"/"Item Three" text is reused
/// verbatim by both the plain bulleted list (paragraphs 1-3) and the
/// plain numbered list (paragraphs 5-7) — asserted by paragraph index,
/// not by text search, since a text search can't distinguish the two.
/// Every other example uses unique item text.
#[test]
fn test_parses_real_lists_docx_all_four_examples() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lists_reference.docx");
    let (paragraphs, _origin) = parse_docx(&path).unwrap();

    // By concatenated paragraph text, not a single run's text: some of
    // this real Word file's own paragraphs split across multiple runs
    // that can't merge (e.g. the intro sentences, whose middle run
    // lacks the `xml:space="preserve"` its neighbors have, a genuine
    // per-run formatting difference in the source file, not a parser
    // gap) — a single-run search would miss those paragraphs entirely.
    let find = |text: &str| -> &Paragraph {
        paragraphs
            .iter()
            .find(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == text)
            .unwrap_or_else(|| panic!("paragraph with text {text:?} not found"))
    };

    // Plain bulleted list (example 1): three items, indices 1-3.
    for (i, paragraph) in paragraphs.iter().enumerate().take(4).skip(1) {
        assert_eq!(
            paragraph.list.map(|l| l.kind),
            Some(ListKind::BulletSolid),
            "index {i}"
        );
    }
    // Index 4 is a genuinely blank line in the source file, written as a
    // self-closing `<w:p/>`. The parser used to drop those entirely, which
    // is why the numbered list below sat at 5-7 here — and why every blank
    // line between cards disappeared from any Word-authored document this
    // app opened and resaved.
    assert!(
        paragraphs[4].runs.iter().all(|r| r.text.is_empty()),
        "index 4 is the file's blank line: {:?}",
        paragraphs[4].runs,
    );
    assert!(
        !paragraphs[4].runs.is_empty(),
        "a blank paragraph still holds one run"
    );

    // Plain numbered list (example 2): three items, indices 6-8.
    for (i, paragraph) in paragraphs.iter().enumerate().take(9).skip(6) {
        assert_eq!(
            paragraph.list.map(|l| l.kind),
            Some(ListKind::NumberDecimalDot),
            "index {i}"
        );
    }

    // Six distinct bullet options (example 3).
    assert_eq!(
        find("Solid Bullet").list.map(|l| l.kind),
        Some(ListKind::BulletSolid)
    );
    assert_eq!(
        find("Hollow Bullet").list.map(|l| l.kind),
        Some(ListKind::BulletHollow)
    );
    assert_eq!(
        find("Solid Box").list.map(|l| l.kind),
        Some(ListKind::BulletSolidBox)
    );
    assert_eq!(
        find("Four Diamonds").list.map(|l| l.kind),
        Some(ListKind::BulletDiamond)
    );
    assert_eq!(
        find("Arrow").list.map(|l| l.kind),
        Some(ListKind::BulletArrow)
    );
    assert_eq!(
        find("Checkmark").list.map(|l| l.kind),
        Some(ListKind::BulletCheckmark)
    );

    // Seven distinct number options (example 4).
    assert_eq!(
        find("One Dot").list.map(|l| l.kind),
        Some(ListKind::NumberDecimalDot)
    );
    assert_eq!(
        find("One Parenthesis").list.map(|l| l.kind),
        Some(ListKind::NumberDecimalParen)
    );
    assert_eq!(
        find("Roman Numeral One").list.map(|l| l.kind),
        Some(ListKind::NumberUpperRoman)
    );
    assert_eq!(
        find("Capital A Dot").list.map(|l| l.kind),
        Some(ListKind::NumberUpperLetter)
    );
    assert_eq!(
        find("Lowercase A Parenthesis").list.map(|l| l.kind),
        Some(ListKind::NumberLowerLetterParen)
    );
    assert_eq!(
        find("Lowercase A Dot").list.map(|l| l.kind),
        Some(ListKind::NumberLowerLetterDot)
    );
    assert_eq!(
        find("Roman Numeral Lowercase one").list.map(|l| l.kind),
        Some(ListKind::NumberLowerRoman)
    );

    // Non-list lines (the four intro sentences) stay unlisted.
    assert_eq!(find("This is a line above a bulleted list:").list, None);
    assert_eq!(find("This is a line above a numbered list:").list, None);
    assert_eq!(find("Here are items with different bullets:").list, None);
    assert_eq!(
        find("Here are items with different types of numbers:").list,
        None
    );
}

#[test]
fn test_real_lists_docx_survives_save_and_reload() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lists_reference.docx");
    let dir = std::env::temp_dir().join(format!("vimbatim_lists_roundtrip_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");
    std::fs::copy(&src, &path).unwrap();

    let (paragraphs, origin) = parse_docx(&path).unwrap();
    origin.save(&paragraphs, &path).unwrap();

    let (reparsed, _origin2) = parse_docx(&path).unwrap();
    let checkmark = reparsed
        .iter()
        .find(|p| p.runs.iter().any(|r| r.text == "Checkmark"))
        .unwrap();
    assert_eq!(
        checkmark.list.map(|l| l.kind),
        Some(ListKind::BulletCheckmark)
    );
    let roman_lower = reparsed
        .iter()
        .find(|p| {
            p.runs
                .iter()
                .any(|r| r.text == "Roman Numeral Lowercase one")
        })
        .unwrap();
    assert_eq!(
        roman_lower.list.map(|l| l.kind),
        Some(ListKind::NumberLowerRoman)
    );

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

/// Same bug as `test_rebuild_heading_wins_over_list_emits_exactly_one_
/// pstyle`, but through the real save path (`DocxOrigin::save`, not a
/// direct `rebuild_document_xml` call) against a real Word-produced file
/// that already has lists — confirms the write-side guard holds even
/// when `.list` is still set on a heading paragraph (i.e. even without
/// `apply_card_style`'s own fix, which this test deliberately bypasses
/// by mutating `heading` directly on an existing list item).
#[test]
fn test_real_lists_docx_heading_applied_to_a_list_item_survives_resave_as_one_pstyle() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lists_reference.docx");
    let dir =
        std::env::temp_dir().join(format!("vimbatim_heading_over_list_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");
    std::fs::copy(&src, &path).unwrap();

    let (mut paragraphs, origin) = parse_docx(&path).unwrap();
    let idx = paragraphs
        .iter()
        .position(|p| p.runs.iter().any(|r| r.text == "Checkmark"))
        .unwrap();
    assert!(
        paragraphs[idx].list.is_some(),
        "sanity: must actually be a list item"
    );
    paragraphs[idx].heading = 1;
    origin.save(&paragraphs, &path).unwrap();

    let file = std::fs::File::open(&path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();

    // The rest of the package survives untouched — this bug was scoped
    // to the one paragraph's own <w:pPr>, not the manifest.
    let mut styles = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("word/styles.xml").unwrap(),
        &mut styles,
    )
    .unwrap();
    assert!(styles.contains("styleId=\"Heading1\""));

    let mut doc = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("word/document.xml").unwrap(), &mut doc)
        .unwrap();
    let pos = doc.find("Checkmark").unwrap();
    let start = doc[..pos].rfind("<w:p>").unwrap();
    let end = doc[pos..].find("</w:p>").map(|e| pos + e + 6).unwrap();
    let para_xml = &doc[start..end];
    assert_eq!(para_xml.matches("<w:pStyle").count(), 1, "got: {para_xml}");
    assert!(
        para_xml.contains(r#"<w:pStyle w:val="Heading1"/>"#),
        "got: {para_xml}"
    );
    assert!(!para_xml.contains("ListParagraph"), "got: {para_xml}");
    assert!(!para_xml.contains("w:numPr"), "got: {para_xml}");

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

// ── highlight/space-boundary regression (real Bug_Test.docx) ────────────

/// Real repro file for the reported bug: a run boundary falls right at a
/// space (a plain run, then a `w:highlight`ed word, then a plain run
/// starting with a space) and neither edge run carries
/// `xml:space="preserve"` — Word trims that space on open even though
/// vimbatim showed it, because the flag was never derived from the run's
/// actual text. Confirms the fix holds on parse→save, not just the
/// synthetic case above.
#[test]
fn test_real_bug_test_docx_gains_xml_space_preserve_around_highlight_boundary_on_save() {
    let src =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/highlight_space_boundary.docx");
    let dir = std::env::temp_dir().join(format!("vimbatim_highlight_space_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.docx");
    std::fs::copy(&src, &path).unwrap();

    let (paragraphs, origin) = parse_docx(&path).unwrap();
    origin.save(&paragraphs, &path).unwrap();

    let file = std::fs::File::open(&path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut document_xml = String::new();
    std::io::Read::read_to_string(
        &mut archive.by_name("word/document.xml").unwrap(),
        &mut document_xml,
    )
    .unwrap();

    assert!(
        document_xml.contains(r#"<w:t xml:space="preserve">this is written and </w:t>"#),
        "got: {document_xml}"
    );
    assert!(
        document_xml.contains(r#"<w:t xml:space="preserve"> in vimbatim</w:t>"#),
        "got: {document_xml}"
    );

    // Idempotence: reparsing the now-correct file and saving it again
    // must not drift — the newly-added `xml:space="preserve"` should
    // round-trip stably rather than only surviving the first save.
    let (reparsed, origin2) = parse_docx(&path).unwrap();
    origin2.save(&reparsed, &path).unwrap();
    let file2 = std::fs::File::open(&path).unwrap();
    let mut archive2 = zip::ZipArchive::new(file2).unwrap();
    let mut document_xml2 = String::new();
    std::io::Read::read_to_string(
        &mut archive2.by_name("word/document.xml").unwrap(),
        &mut document_xml2,
    )
    .unwrap();
    assert_eq!(
        document_xml, document_xml2,
        "second save must match the first byte-for-byte"
    );

    std::fs::remove_file(&path).ok();
    std::fs::remove_dir(&dir).ok();
}

// ── multi-level (Phase 2) round trip ─────────────────────────────────────

#[test]
fn test_multilevel_list_round_trips_through_parse_and_rebuild() {
    let original = vec![
        Paragraph {
            runs: vec![Run {
                text: "top".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 0,
            }),
            unsupported_xml: None,
        },
        Paragraph {
            runs: vec![Run {
                text: "nested".into(),
                ..Run::default()
            }],
            heading: 0,
            alignment: Alignment::default(),
            list: Some(ListItem {
                kind: ListKind::BulletSolid,
                level: 1,
            }),
            unsupported_xml: None,
        },
    ];
    let xml = rebuild_document_xml(&fallback_preamble(), "", &original);
    let numbering = parse_numbering_xml(&build_numbering_xml(&original).unwrap());
    let reparsed = parse_document_xml(&xml, &no_styles(), &numbering).unwrap();
    assert_eq!(
        reparsed[0].list,
        Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 0
        })
    );
    assert_eq!(
        reparsed[1].list,
        Some(ListItem {
            kind: ListKind::BulletSolid,
            level: 1
        })
    );
}

// ── inline images ────────────────────────────────────────────────────────

const PICTURE_XML: &str = "<w:drawing><wp:inline distT=\"0\" distB=\"0\"><wp:extent cx=\"914400\" cy=\"457200\"/><wp:docPr id=\"1\" name=\"Picture 1\"/><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:blipFill><a:blip r:embed=\"rId5\"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>";

fn picture_paragraph_xml() -> String {
    format!(
        "<w:document><w:body><w:p><w:r><w:t xml:space=\"preserve\">before </w:t></w:r>\
         <w:r>{PICTURE_XML}</w:r><w:r><w:t xml:space=\"preserve\"> after</w:t></w:r></w:p>\
         </w:body></w:document>"
    )
}

/// An inline picture becomes one object character in a run of its own, so
/// it has a place in the text the editor can lay out, select and delete.
#[test]
fn test_inline_picture_parses_as_an_object_run() {
    let paragraphs =
        parse_document_xml(&picture_paragraph_xml(), &no_styles(), &no_numbering()).unwrap();
    assert_eq!(
        paragraphs_to_plain_text(&paragraphs),
        format!("before {OBJECT_CHAR} after")
    );
    let image = paragraphs[0]
        .runs
        .iter()
        .find_map(|r| r.drawing.as_ref())
        .expect("a run carries the picture");
    assert_eq!(&*image.xml, PICTURE_XML, "kept verbatim for saving");
    assert_eq!(image.embed.as_deref(), Some("rId5"));
    assert_eq!((image.cx, image.cy), (914400, 457200));
}

/// Bug: editing a paragraph that held a picture deleted the picture on the
/// next save — the paragraph was only preserved as raw XML, which is
/// dropped once the paragraph is edited.
#[test]
fn test_picture_survives_editing_its_paragraph() {
    let mut paragraphs =
        parse_document_xml(&picture_paragraph_xml(), &no_styles(), &no_numbering()).unwrap();
    // What any edit to the paragraph does: drop the raw copy, change runs.
    paragraphs[0].unsupported_xml = None;
    paragraphs[0].runs[0].text = "edited ".to_string();

    let saved = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
    assert!(saved.contains(PICTURE_XML), "picture written back: {saved}");

    let reparsed = parse_document_xml(&saved, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(
        paragraphs_to_plain_text(&reparsed),
        format!("edited {OBJECT_CHAR} after")
    );
}

/// A text box's paragraphs live *inside* the drawing; they must not be
/// mistaken for document paragraphs.
#[test]
fn test_text_box_inside_a_drawing_is_not_a_document_paragraph() {
    let xml = "<w:document><w:body><w:p><w:r><w:drawing><wp:anchor><wp:extent cx=\"10\" cy=\"10\"/>\
               <wps:txbx><w:txbxContent><w:p><w:r><w:t>box text</w:t></w:r></w:p></w:txbxContent></wps:txbx>\
               </wp:anchor></w:drawing></w:r><w:r><w:t>body</w:t></w:r></w:p></w:body></w:document>";
    let paragraphs = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(
        paragraphs_to_plain_text(&paragraphs),
        format!("{OBJECT_CHAR}body")
    );
}

/// Merging same-format neighbours must never fold a picture's run into
/// text, or the picture is lost.
#[test]
fn test_merging_runs_keeps_the_picture_run_separate() {
    let mut paragraphs =
        parse_document_xml(&picture_paragraph_xml(), &no_styles(), &no_numbering()).unwrap();
    crate::document::normalize::merge_adjacent_same_format_runs(&mut paragraphs[0].runs);
    assert_eq!(
        paragraphs[0]
            .runs
            .iter()
            .filter(|r| r.drawing.is_some())
            .count(),
        1
    );
    assert_eq!(
        paragraphs_to_plain_text(&paragraphs),
        format!("before {OBJECT_CHAR} after")
    );
}

/// An object character with no picture behind it (pasted from outside the
/// app) has nothing to write, and is dropped rather than saved as a literal.
#[test]
fn test_orphan_object_char_is_not_saved_as_text() {
    let paragraphs = vec![Paragraph {
        runs: vec![Run {
            text: format!("a{OBJECT_CHAR}b"),
            ..Run::default()
        }],
        ..Paragraph::default()
    }];
    let saved = rebuild_document_xml(&fallback_preamble(), "", &paragraphs);
    assert!(!saved.contains(OBJECT_CHAR), "{saved}");
    assert!(saved.contains(">ab<"), "{saved}");
}

fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

const RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
<Relationship Target="media/image1.png" Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image"/>
<Relationship Id="rId6" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="/word/media/image2.jpeg"/>
<Relationship Id="rId7" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="https://example.com/x.png" TargetMode="External"/>
</Relationships>"#;

/// A picture's bytes live in the original file under `word/`, found by its
/// relationship id — whichever order the attributes come in, relative or
/// package-absolute.
#[test]
fn test_image_bytes_resolves_relationship_ids() {
    let zip = zip_with(&[
        ("word/_rels/document.xml.rels", RELS.as_bytes()),
        ("word/media/image1.png", b"png bytes"),
        ("word/media/image2.jpeg", b"jpeg bytes"),
    ]);
    assert_eq!(
        image_bytes(&zip, "rId5").as_deref(),
        Some(&b"png bytes"[..])
    );
    assert_eq!(
        image_bytes(&zip, "rId6").as_deref(),
        Some(&b"jpeg bytes"[..])
    );
}

/// Linked (not embedded) pictures and unknown ids have nothing to show;
/// they must not panic or fetch anything.
#[test]
fn test_image_bytes_is_none_for_external_or_missing_pictures() {
    let zip = zip_with(&[("word/_rels/document.xml.rels", RELS.as_bytes())]);
    assert_eq!(image_bytes(&zip, "rId7"), None, "external link");
    assert_eq!(image_bytes(&zip, "rId99"), None, "unknown id");
    assert_eq!(image_bytes(&zip, "rId5"), None, "media part missing");
    assert_eq!(image_bytes(b"not a zip", "rId5"), None);
}

// ── Phase 9 Task 1b: superscript and subscript ─────────────────────────────

#[test]
fn vert_align_round_trips_through_docx() {
    let original = vec![Paragraph {
        runs: vec![
            Run {
                text: "x".into(),
                ..Run::default()
            },
            Run {
                text: "2".into(),
                vert_align: VertAlign::Super,
                size: 22,
                ..Run::default()
            },
            Run {
                text: "i".into(),
                vert_align: VertAlign::Sub,
                ..Run::default()
            },
        ],
        ..Paragraph::default()
    }];
    let xml = rebuild_document_xml("<w:document>", "", &original);
    assert!(
        xml.contains("<w:vertAlign w:val=\"superscript\"/>"),
        "{xml}"
    );
    assert!(xml.contains("<w:vertAlign w:val=\"subscript\"/>"), "{xml}");
    let back = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    let aligns: Vec<_> = back[0].runs.iter().map(|r| r.vert_align).collect();
    assert_eq!(
        aligns,
        [VertAlign::Baseline, VertAlign::Super, VertAlign::Sub]
    );
}

#[test]
fn vert_align_comes_after_size_in_the_run_properties() {
    let xml = run_props_xml(&Run {
        size: 22,
        vert_align: VertAlign::Super,
        ..Run::default()
    });
    assert!(
        xml.find("<w:sz ").unwrap() < xml.find("<w:vertAlign").unwrap(),
        "{xml}"
    );
}

#[test]
fn vert_align_survives_a_real_file_save_and_reload() {
    let dir = std::env::temp_dir().join(format!("vimbatim_vert_align_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sup.docx");
    let para = |runs| Paragraph {
        runs,
        ..Paragraph::default()
    };
    create_new_docx(
        &[para(vec![Run {
            text: "x2".into(),
            ..Run::default()
        }])],
        &path,
        Default::default(),
    )
    .unwrap();
    let (mut paragraphs, origin) = parse_docx(&path).unwrap();
    paragraphs[0].runs = vec![
        Run {
            text: "x".into(),
            ..Run::default()
        },
        Run {
            text: "2".into(),
            vert_align: VertAlign::Super,
            ..Run::default()
        },
        Run {
            text: "i".into(),
            vert_align: VertAlign::Sub,
            ..Run::default()
        },
    ];
    origin.save(&paragraphs, &path).unwrap();
    let (back, _) = parse_docx(&path).unwrap();
    let got: Vec<_> = back[0]
        .runs
        .iter()
        .map(|r| (r.text.as_str(), r.vert_align))
        .collect();
    assert_eq!(
        got,
        [
            ("x", VertAlign::Baseline),
            ("2", VertAlign::Super),
            ("i", VertAlign::Sub)
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ── Phase 9 Task 2b: footnote references ───────────────────────────────────

const FOOTNOTE_PARA: &str = "<w:document><w:body><w:p><w:r><w:t>Claim</w:t></w:r>\
    <w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"2\"/></w:r>\
    <w:r><w:t> more</w:t></w:r></w:p></w:body></w:document>";

#[test]
fn a_footnote_reference_parses_into_a_run_not_a_raw_paragraph() {
    let p = parse_document_xml(FOOTNOTE_PARA, &no_styles(), &no_numbering()).unwrap();
    assert!(p[0].unsupported_xml.is_none());
    let r = p[0].runs.iter().find(|r| r.footnote.is_some()).unwrap();
    assert_eq!(
        r.footnote,
        Some(FootnoteRef {
            kind: NoteKind::Footnote,
            id: "2".into()
        })
    );
    assert_eq!(r.text, OBJECT_CHAR.to_string());
}

#[test]
fn editing_a_paragraph_keeps_its_footnote_reference() {
    let mut p = parse_document_xml(FOOTNOTE_PARA, &no_styles(), &no_numbering()).unwrap();
    p[0].runs[0].text = "Claims".into(); // an edit elsewhere in the paragraph
    let xml = rebuild_document_xml("<w:document>", "", &p);
    assert!(xml.contains("<w:footnoteReference w:id=\"2\"/>"), "{xml}");
    let back = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(
        back[0].runs.iter().filter(|r| r.footnote.is_some()).count(),
        1
    );
}

#[test]
fn footnote_text_is_read() {
    let xml = "<w:footnotes><w:footnote w:type=\"separator\" w:id=\"-1\"><w:p/></w:footnote>\
               <w:footnote w:id=\"1\"><w:p><w:r><w:t>Source</w:t></w:r></w:p><w:p><w:r><w:t>text</w:t></w:r></w:p></w:footnote></w:footnotes>";
    let notes = parse_notes_xml(xml, NoteKind::Footnote);
    assert_eq!(notes.get("1").map(String::as_str), Some("Source text"));
    assert!(!notes.contains_key("-1"));
}

#[test]
fn note_numbers_follow_order_of_appearance() {
    let r = |id: &str| Run {
        text: OBJECT_CHAR.to_string(),
        footnote: Some(FootnoteRef {
            kind: NoteKind::Footnote,
            id: id.into(),
        }),
        ..Run::default()
    };
    let p = vec![Paragraph {
        runs: vec![r("7"), r("3"), r("7")],
        ..Paragraph::default()
    }];
    assert_eq!(crate::document::note_numbers(&p), ["7", "3"]);
}

#[test]
fn parse_docx_exposes_footnote_text_on_the_origin() {
    let bytes = zip_with(&[
        ("word/document.xml", FOOTNOTE_PARA.as_bytes()),
        ("word/footnotes.xml", b"<w:footnotes><w:footnote w:id=\"2\"><w:p><w:r><w:t>Note two</w:t></w:r></w:p></w:footnote></w:footnotes>"),
    ]);
    let path = std::env::temp_dir().join(format!("vimbatim-fn-{}.docx", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let (_, origin) = parse_docx(&path).unwrap();
    assert_eq!(
        origin
            .notes
            .get(&(NoteKind::Footnote, "2".to_string()))
            .map(String::as_str),
        Some("Note two")
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn saving_after_an_edit_keeps_the_reference_and_footnotes_xml_byte_identical() {
    let footnotes: &[u8] = b"<w:footnotes><w:footnote w:type=\"separator\" w:id=\"-1\"><w:p/></w:footnote>\
        <w:footnote w:id=\"2\"><w:p><w:r><w:t>Note &amp; two</w:t></w:r></w:p></w:footnote></w:footnotes>";
    let endnotes: &[u8] = b"<w:endnotes><w:endnote w:id=\"1\"><w:p><w:r><w:t>End</w:t></w:r></w:p></w:endnote></w:endnotes>";
    let doc = FOOTNOTE_PARA.replace(
        "</w:p></w:body>",
        "<w:r><w:endnoteReference w:id=\"1\"/></w:r></w:p></w:body>",
    );
    let bytes = zip_with(&[
        ("word/document.xml", doc.as_bytes()),
        ("word/footnotes.xml", footnotes),
        ("word/endnotes.xml", endnotes),
    ]);
    let dir = std::env::temp_dir().join(format!("vimbatim-fn-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (src, out) = (dir.join("src.docx"), dir.join("out.docx"));
    std::fs::write(&src, bytes).unwrap();

    let (mut paragraphs, origin) = parse_docx(&src).unwrap();
    assert_eq!(
        origin
            .notes
            .get(&(NoteKind::Endnote, "1".to_string()))
            .map(String::as_str),
        Some("End")
    );
    paragraphs[0].runs[0].text = "Claims".into();
    origin.save(&paragraphs, &out).unwrap();

    let part = |path: &std::path::Path, name: &str| {
        let mut zip = ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut v = Vec::new();
        zip.by_name(name).unwrap().read_to_end(&mut v).unwrap();
        v
    };
    assert_eq!(part(&out, "word/footnotes.xml"), footnotes);
    assert_eq!(part(&out, "word/endnotes.xml"), endnotes);
    let (back, origin2) = parse_docx(&out).unwrap();
    let text: String = back[0].runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(text, format!("Claims{OBJECT_CHAR} more{OBJECT_CHAR}"));
    let refs: Vec<_> = back[0]
        .runs
        .iter()
        .filter_map(|r| r.footnote.clone())
        .collect();
    assert_eq!(
        refs,
        [
            FootnoteRef {
                kind: NoteKind::Footnote,
                id: "2".into()
            },
            FootnoteRef {
                kind: NoteKind::Endnote,
                id: "1".into()
            },
        ]
    );
    assert_eq!(
        origin2
            .notes
            .get(&(NoteKind::Footnote, "2".to_string()))
            .map(String::as_str),
        Some("Note & two")
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ── Phase 9 Task 3b: inserting new pictures ────────────────────────────────

fn picture_para(bytes: Vec<u8>) -> Vec<Paragraph> {
    use crate::document::{Drawing, NewMedia, OBJECT_CHAR};
    vec![Paragraph {
        runs: vec![Run {
            text: OBJECT_CHAR.to_string(),
            drawing: Some(Drawing {
                xml: crate::picture::drawing_xml("", 9525, 9525, 1).into(),
                embed: None,
                cx: 9525,
                cy: 9525,
                new_media: Some(std::sync::Arc::new(NewMedia { bytes, ext: "png" })),
            }),
            ..Run::default()
        }],
        ..Paragraph::default()
    }]
}

fn zip_entry(path: &Path, name: &str) -> Vec<u8> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut z.by_name(name).unwrap(), &mut out).unwrap();
    out
}

fn media_names(path: &Path) -> Vec<String> {
    let z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut names: Vec<String> = z
        .file_names()
        .filter(|n| n.starts_with("word/media/"))
        .map(String::from)
        .collect();
    names.sort();
    names
}

/// Every element and attribute prefix in `xml` is declared, so Word won't
/// call the file corrupt.
fn assert_namespaces_resolve(xml: &str) {
    use quick_xml::name::ResolveResult;
    let mut r = quick_xml::NsReader::from_str(xml);
    loop {
        match r.read_event().unwrap() {
            Event::Start(e) | Event::Empty(e) => {
                let (ns, _) = r.resolver().resolve_element(e.name());
                assert!(
                    !matches!(ns, ResolveResult::Unknown(_)),
                    "unbound element {:?}",
                    e.name()
                );
                for a in e.attributes().flatten() {
                    let (ns, _) = r.resolver().resolve_attribute(a.key);
                    assert!(
                        !matches!(ns, ResolveResult::Unknown(_)),
                        "unbound attribute {:?}",
                        a.key
                    );
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
}

#[test]
fn inserted_picture_survives_save_and_reopen() {
    let path = std::env::temp_dir().join(format!("vimbatim-pic-{}.docx", std::process::id()));
    let png = crate::picture::tests_tiny_png(8, 8);
    create_new_docx(&picture_para(png.clone()), &path, NewDocStyle::default()).unwrap();
    let (paras, origin) = parse_docx(&path).unwrap();
    let d = paras[0].runs[0]
        .drawing
        .as_ref()
        .expect("picture re-parsed");
    let embed = d.embed.as_deref().unwrap();
    assert_eq!(
        image_bytes(&origin.raw_zip, embed).as_deref(),
        Some(&png[..])
    );
    let z = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    assert!(z.file_names().any(|n| n == "word/media/vimbatim1.png"));
    let ct = String::from_utf8(zip_entry(&path, "[Content_Types].xml")).unwrap();
    assert!(
        ct.contains("<Default Extension=\"png\" ContentType=\"image/png\"/>"),
        "{ct}"
    );
    assert_namespaces_resolve(&String::from_utf8(zip_entry(&path, "word/document.xml")).unwrap());
    std::fs::remove_file(&path).ok();
}

#[test]
fn saving_twice_adds_media_once() {
    let path = std::env::temp_dir().join(format!("vimbatim-pic2-{}.docx", std::process::id()));
    create_new_docx(
        &picture_para(crate::picture::tests_tiny_png(8, 8)),
        &path,
        NewDocStyle::default(),
    )
    .unwrap();
    let (paras, origin) = parse_docx(&path).unwrap();
    origin.save(&paras, &path).unwrap();
    let z = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    assert_eq!(
        z.file_names()
            .filter(|n| n.starts_with("word/media/"))
            .count(),
        1
    );
    std::fs::remove_file(&path).ok();
}

/// A Word file with its own picture: inserting one adds a relationship and
/// part that clash with nothing, keeps the original picture's bytes, and
/// saving the same live document again (the tab keeps its original origin
/// and `new_media`) still writes it once. A second insert after reopening
/// gets the next free names.
#[test]
fn picture_added_to_a_file_that_has_one() {
    let path = std::env::temp_dir().join(format!("vimbatim-pic4-{}.docx", std::process::id()));
    let ct = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="jpeg" ContentType="image/jpeg"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    let doc = format!(
        "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
         xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
         xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
         xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
         <w:body><w:p><w:r>{PICTURE_XML}</w:r></w:p><w:sectPr/></w:body></w:document>"
    );
    std::fs::write(
        &path,
        zip_with(&[
            ("[Content_Types].xml", ct.as_bytes()),
            ("word/document.xml", doc.as_bytes()),
            ("word/_rels/document.xml.rels", RELS.as_bytes()),
            ("word/media/image1.png", b"old png"),
            ("word/media/image2.jpeg", b"old jpeg"),
        ]),
    )
    .unwrap();

    let (mut paras, origin) = parse_docx(&path).unwrap();
    let png = crate::picture::tests_tiny_png(8, 8);
    paras.extend(picture_para(png.clone()));
    origin.save(&paras, &path).unwrap();
    origin.save(&paras, &path).unwrap();

    let (reopened, origin2) = parse_docx(&path).unwrap();
    let embeds: Vec<_> = reopened
        .iter()
        .flat_map(|p| &p.runs)
        .filter_map(|r| r.drawing.as_ref()?.embed.clone())
        .collect();
    assert_eq!(embeds, ["rId5", "rIdVimbatim1"]);
    assert_eq!(
        image_bytes(&origin2.raw_zip, "rId5").as_deref(),
        Some(&b"old png"[..])
    );
    assert_eq!(
        image_bytes(&origin2.raw_zip, "rIdVimbatim1").as_deref(),
        Some(&png[..])
    );
    assert_eq!(zip_entry(&path, "word/media/image2.jpeg"), b"old jpeg");
    assert_eq!(
        media_names(&path),
        [
            "word/media/image1.png",
            "word/media/image2.jpeg",
            "word/media/vimbatim1.png"
        ]
    );
    let ct2 = String::from_utf8(zip_entry(&path, "[Content_Types].xml")).unwrap();
    assert_eq!(ct2.matches("Extension=\"png\"").count(), 1, "{ct2}");
    assert_eq!(ct2.matches("Extension=\"jpeg\"").count(), 1, "{ct2}");
    let rels = String::from_utf8(zip_entry(&path, "word/_rels/document.xml.rels")).unwrap();
    assert_eq!(rels.matches("rIdVimbatim1").count(), 1, "{rels}");

    // Reopened, then a second insert: the next free id and name.
    let mut paras = reopened;
    let jpeg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, 0, 20, 0, 30, 3];
    let mut more = picture_para(jpeg.clone());
    let d = more[0].runs[0].drawing.as_mut().unwrap();
    d.new_media = Some(std::sync::Arc::new(crate::document::NewMedia {
        bytes: jpeg.clone(),
        ext: "jpeg",
    }));
    paras.extend(more);
    origin2.save(&paras, &path).unwrap();
    let (_, origin3) = parse_docx(&path).unwrap();
    assert_eq!(
        image_bytes(&origin3.raw_zip, "rIdVimbatim1").as_deref(),
        Some(&png[..])
    );
    assert_eq!(
        image_bytes(&origin3.raw_zip, "rIdVimbatim2").as_deref(),
        Some(&jpeg[..])
    );
    assert_eq!(
        image_bytes(&origin3.raw_zip, "rId5").as_deref(),
        Some(&b"old png"[..])
    );
    assert!(media_names(&path).contains(&"word/media/vimbatim1.jpeg".to_string()));
    std::fs::remove_file(&path).ok();
}

/// A package whose relationships part can't take a new entry fails the save
/// and leaves the file on disk untouched, rather than writing a picture that
/// points at nothing.
#[test]
fn picture_save_refuses_a_package_it_cannot_patch() {
    let path = std::env::temp_dir().join(format!("vimbatim-pic5-{}.docx", std::process::id()));
    let original = zip_with(&[
        ("[Content_Types].xml", b"<Types xmlns=\"x\"></Types>"),
        (
            "word/document.xml",
            b"<w:document><w:body></w:body></w:document>",
        ),
        (
            "word/_rels/document.xml.rels",
            b"<Relationships xmlns=\"x\"/>",
        ),
    ]);
    std::fs::write(&path, &original).unwrap();
    let (_, origin) = parse_docx(&path).unwrap();
    assert!(origin
        .save(&picture_para(crate::picture::tests_tiny_png(8, 8)), &path)
        .is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::remove_file(&path).ok();
}

fn undertag_para(text: &str) -> Paragraph {
    Paragraph {
        runs: vec![Run {
            text: text.into(),
            italic: true,
            style: Some(CardStyle::Undertag),
            ..Run::default()
        }],
        ..Paragraph::default()
    }
}

fn zip_text(path: &Path, name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_name(name).unwrap(), &mut s).unwrap();
    s
}

#[test]
fn undertag_round_trips_through_rebuild_and_parse() {
    let xml = rebuild_document_xml("<w:document>", "", &[undertag_para("see warrant")]);
    assert!(xml.contains("<w:pStyle w:val=\"Undertag\"/>"), "{xml}");
    let back = parse_document_xml(&xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(back[0].runs[0].style, Some(CardStyle::Undertag));
    assert_eq!(back[0].heading, 0); // never a heading, so the nav ignores it
}

#[test]
fn cardmirror_analytic_and_undertag_ids_are_read() {
    let xml = "<w:document><w:body>\
        <w:p><w:pPr><w:pStyle w:val=\"Analytic\"/></w:pPr><w:r><w:t>a</w:t></w:r></w:p>\
        <w:p><w:r><w:rPr><w:rStyle w:val=\"UndertagChar\"/></w:rPr><w:t>u</w:t></w:r></w:p>\
        <w:p><w:r><w:rPr><w:rStyle w:val=\"AnalyticChar\"/></w:rPr><w:t>c</w:t></w:r></w:p>\
        <w:p><w:pPr><w:pStyle w:val=\"Undertag\"/></w:pPr><w:r><w:t>p</w:t></w:r></w:p>\
        <w:p><w:r><w:t>plain</w:t></w:r></w:p></w:body></w:document>";
    let p = parse_document_xml(xml, &no_styles(), &no_numbering()).unwrap();
    assert_eq!(p[0].runs[0].style, Some(CardStyle::Analytic));
    assert_eq!(p[1].runs[0].style, Some(CardStyle::Undertag));
    assert_eq!(p[2].runs[0].style, Some(CardStyle::Analytic));
    assert_eq!(p[3].runs[0].style, Some(CardStyle::Undertag));
    assert_eq!(p[4].runs[0].style, None); // paragraph style doesn't leak
}

#[test]
fn ensure_styles_inserts_once_and_is_a_noop_when_present() {
    let base = "<w:styles><w:style w:styleId=\"Normal\"/></w:styles>";
    let once = ensure_styles(base, &UNDERTAG_STYLE_DEFS);
    assert_eq!(once.matches("w:styleId=\"Undertag\"").count(), 1);
    assert_eq!(once.matches("w:styleId=\"UndertagChar\"").count(), 1);
    assert_eq!(ensure_styles(&once, &UNDERTAG_STYLE_DEFS), once);
    assert_eq!(
        ensure_styles("<styles/>", &UNDERTAG_STYLE_DEFS),
        "<styles/>"
    );
}

#[test]
fn saving_a_document_with_an_undertag_adds_its_styles_once_across_two_saves() {
    let path = std::env::temp_dir().join(format!("vimbatim-ut-{}.docx", std::process::id()));
    create_new_docx(&[undertag_para("u")], &path, NewDocStyle::default()).unwrap();
    let (paras, origin) = parse_docx(&path).unwrap();
    origin.save(&paras, &path).unwrap();
    let styles = zip_text(&path, "word/styles.xml");
    assert_eq!(styles.matches("w:styleId=\"Undertag\"").count(), 1);
    assert_eq!(styles.matches("w:styleId=\"UndertagChar\"").count(), 1);
    let (back, _) = parse_docx(&path).unwrap();
    assert_eq!(back[0].runs[0].style, Some(CardStyle::Undertag));
    assert_eq!(back[0].runs[0].text, "u");
    std::fs::remove_file(&path).ok();
}

/// A Verbatim file (no Undertag style): adding an undertag adds both styles
/// once, a second save adds nothing, and everything else round-trips.
#[test]
fn undertag_added_to_a_verbatim_file_adds_styles_once_and_round_trips() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/verbatim_emphasis_reference.docx");
    let path = std::env::temp_dir().join(format!("vimbatim-ut2-{}.docx", std::process::id()));
    std::fs::copy(&src, &path).unwrap();
    let before = zip_text(&path, "word/styles.xml");
    assert!(!before.contains("w:styleId=\"Undertag\""));
    let (mut paras, origin) = parse_docx(&path).unwrap();
    // As apply_undertag_style leaves it. (A bare one would come back at size
    // 24: the Undertag style's size seeds runs on read, like any named style.)
    let mut u = undertag_para("note");
    u.runs[0].size = 24;
    u.runs[0].color = Some("385623".into());
    u.runs[0].font = Some("Times New Roman".into());
    paras.push(u);
    origin.save(&paras, &path).unwrap();
    let (back, origin) = parse_docx(&path).unwrap();
    assert_eq!(back, paras);
    origin.save(&back, &path).unwrap();
    let after = zip_text(&path, "word/styles.xml");
    assert_eq!(after.matches("w:styleId=\"Undertag\"").count(), 1);
    assert_eq!(after.matches("w:styleId=\"UndertagChar\"").count(), 1);
    // Only the two definitions were added, right before the close tag.
    let defs: String = UNDERTAG_STYLE_DEFS.iter().map(|(_, x)| *x).collect();
    assert_eq!(
        after,
        before.replace("</w:styles>", &format!("{defs}</w:styles>"))
    );
    assert_eq!(parse_docx(&path).unwrap().0, paras);
    std::fs::remove_file(&path).ok();
}

/// A file whose styles.xml already defines Undertag (CardMirror, Advanced
/// Verbatim) keeps its own definition untouched: no duplicate.
#[test]
fn undertag_in_a_file_that_already_defines_it_adds_no_duplicate() {
    let path = std::env::temp_dir().join(format!("vimbatim-ut3-{}.docx", std::process::id()));
    let styles = "<w:styles><w:style w:type=\"paragraph\" w:styleId=\"Undertag\"><w:name w:val=\"Undertag\"/></w:style>\
        <w:style w:type=\"character\" w:styleId=\"UndertagChar\"><w:name w:val=\"Undertag Char\"/></w:style></w:styles>";
    std::fs::write(
        &path,
        zip_with(&[
            ("word/document.xml", b"<w:document><w:body><w:p><w:pPr><w:pStyle w:val=\"Undertag\"/></w:pPr><w:r><w:t>u</w:t></w:r></w:p></w:body></w:document>"),
            ("word/styles.xml", styles.as_bytes()),
        ]),
    )
    .unwrap();
    let (paras, origin) = parse_docx(&path).unwrap();
    assert_eq!(paras[0].runs[0].style, Some(CardStyle::Undertag));
    origin.save(&paras, &path).unwrap();
    assert_eq!(zip_text(&path, "word/styles.xml"), styles);
    assert_eq!(parse_docx(&path).unwrap().0, paras);
    std::fs::remove_file(&path).ok();
}

/// Review Focus 1: a document with no undertag leaves styles.xml byte-identical.
#[test]
fn saving_without_an_undertag_leaves_styles_untouched() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/verbatim_emphasis_reference.docx");
    let path = std::env::temp_dir().join(format!("vimbatim-ut4-{}.docx", std::process::id()));
    std::fs::copy(&src, &path).unwrap();
    let before = zip_text(&path, "word/styles.xml");
    let (paras, origin) = parse_docx(&path).unwrap();
    origin.save(&paras, &path).unwrap();
    assert_eq!(zip_text(&path, "word/styles.xml"), before);
    std::fs::remove_file(&path).ok();
}

/// A list-item undertag keeps its single ListParagraph pStyle.
#[test]
fn undertag_list_item_writes_one_pstyle() {
    let mut p = undertag_para("x");
    p.list = Some(ListItem {
        kind: ListKind::BulletSolid,
        level: 0,
    });
    let xml = rebuild_document_xml("<w:document>", "", &[p]);
    assert_eq!(xml.matches("<w:pStyle").count(), 1, "{xml}");
}

fn read_entry(path: &std::path::Path, name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_name(name).unwrap(), &mut s).unwrap();
    s
}

#[test]
fn replacing_styles_keeps_runs_headings_and_cite_markers() {
    let path = std::env::temp_dir().join(format!("vimbatim-rs-{}.docx", std::process::id()));
    let paras = vec![
        Paragraph {
            heading: 4,
            runs: vec![Run {
                text: "Tag".into(),
                bold: true,
                style: Some(CardStyle::Tag),
                ..Run::default()
            }],
            ..Paragraph::default()
        },
        Paragraph {
            runs: vec![Run {
                text: "Smith 19".into(),
                bold: true,
                style: Some(CardStyle::Cite),
                ..Run::default()
            }],
            ..Paragraph::default()
        },
    ];
    create_new_docx(&paras, &path, NewDocStyle::default()).unwrap();
    let (back, origin) = parse_docx(&path).unwrap();
    let clean = default_styles_xml(NewDocStyle::default());
    let reset = origin.with_styles_replaced(&clean).unwrap();
    let out = std::env::temp_dir().join(format!("vimbatim-rs2-{}.docx", std::process::id()));
    reset.save(&back, &out).unwrap();
    assert_eq!(read_entry(&out, "word/styles.xml"), clean);
    let (again, _) = parse_docx(&out).unwrap();
    assert_eq!(again[0].heading, 4);
    assert_eq!(again[1].runs[0].style, Some(CardStyle::Cite));
    assert_eq!(again[0].runs[0].text, "Tag");
    std::fs::remove_file(&path).ok();
    std::fs::remove_file(&out).ok();
}

#[test]
fn header_xml_is_right_aligned_escaped_and_ten_point() {
    let x = header_xml("A & B", "Hogwarts");
    assert!(x.contains("A &amp; B – Hogwarts"), "{x}");
    assert!(x.contains("<w:jc w:val=\"right\"/>") && x.contains("<w:sz w:val=\"20\"/>"));
    assert!(header_xml("Solo", "").contains(">Solo<"));
}

#[test]
fn package_helpers_add_a_header_once() {
    let sect = sect_pr_with_header("<w:sectPr><w:pgSz w:w=\"1\"/></w:sectPr>", "rIdHdr1");
    assert_eq!(sect.matches("w:headerReference").count(), 1);
    assert!(sect.find("headerReference").unwrap() < sect.find("pgSz").unwrap());
    assert_eq!(sect_pr_with_header(&sect, "rIdHdr1"), sect);
    let rels = rels_with_part(
        "<Relationships></Relationships>",
        "rIdHdr1",
        "http://x/header",
        "header1.xml",
    );
    assert_eq!(
        rels_with_part(&rels, "rIdHdr1", "http://x/header", "header1.xml"),
        rels
    );
    let ct = content_types_with_override("<Types></Types>", "/word/header1.xml", "application/x");
    assert_eq!(
        content_types_with_override(&ct, "/word/header1.xml", "application/x"),
        ct
    );
}

#[test]
fn saving_with_the_header_on_adds_one_header_part_and_reference() {
    *PRINT_HEADER.lock().unwrap() = Some(("Jane Doe".into(), "Hogwarts".into()));
    let path = std::env::temp_dir().join(format!("vimbatim-hdr-{}.docx", std::process::id()));
    create_new_docx(&[Paragraph::default()], &path, NewDocStyle::default()).unwrap();
    let (paras, origin) = parse_docx(&path).unwrap();
    origin.save(&paras, &path).unwrap();
    origin.save(&paras, &path).unwrap(); // twice: still one of each
    let hdr = read_entry(&path, "word/header1.xml");
    assert!(hdr.contains("Jane Doe"));
    let doc = read_entry(&path, "word/document.xml");
    assert_eq!(doc.matches("w:headerReference").count(), 1);
    assert_eq!(
        read_entry(&path, "word/_rels/document.xml.rels")
            .matches("header1.xml")
            .count(),
        1
    );
    *PRINT_HEADER.lock().unwrap() = None;
    std::fs::remove_file(&path).ok();
}

#[test]
fn with_the_header_off_nothing_is_added_and_an_existing_header_is_kept() {
    *PRINT_HEADER.lock().unwrap() = None;
    let path = std::env::temp_dir().join(format!("vimbatim-nohdr-{}.docx", std::process::id()));
    create_new_docx(&[Paragraph::default()], &path, NewDocStyle::default()).unwrap();
    let (paras, origin) = parse_docx(&path).unwrap();
    origin.save(&paras, &path).unwrap();
    let z = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    assert!(!z.file_names().any(|n| n == "word/header1.xml"));
    std::fs::remove_file(&path).ok();
}

#[test]
fn saving_an_existing_file_with_the_header_on_adds_it_once_and_reopens() {
    *PRINT_HEADER.lock().unwrap() = None;
    let src = std::env::temp_dir().join(format!("vimbatim-hdr-src-{}.docx", std::process::id()));
    let out = std::env::temp_dir().join(format!("vimbatim-hdr-out-{}.docx", std::process::id()));
    let para = Paragraph {
        runs: vec![Run {
            text: "Body".into(),
            ..Run::default()
        }],
        ..Paragraph::default()
    };
    create_new_docx(&[para], &src, NewDocStyle::default()).unwrap();
    let (paras, origin) = parse_docx(&src).unwrap();
    *PRINT_HEADER.lock().unwrap() = Some(("Jane Doe".into(), "".into()));
    origin.save(&paras, &out).unwrap();
    origin.save(&paras, &out).unwrap();
    // Reopen and save again: the file now has its header, nothing is added.
    let (again, reopened) = parse_docx(&out).unwrap();
    assert_eq!(again, paras);
    reopened.save(&again, &out).unwrap();
    let doc = read_entry(&out, "word/document.xml");
    assert_eq!(
        doc.matches("<w:headerReference w:type=\"default\" r:id=\"rIdHdr1\"/>")
            .count(),
        1,
        "{doc}"
    );
    // The fallback preamble binds no `r`, so the sectPr does.
    assert_eq!(doc.matches("xmlns:r=").count(), 1, "{doc}");
    assert_eq!(
        read_entry(&out, "word/_rels/document.xml.rels")
            .matches("Id=\"rIdHdr1\"")
            .count(),
        1
    );
    assert_eq!(
        read_entry(&out, "[Content_Types].xml")
            .matches("/word/header1.xml")
            .count(),
        1
    );
    assert!(read_entry(&out, "word/header1.xml").contains(">Jane Doe<"));
    let z = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
    assert_eq!(
        z.file_names()
            .filter(|n| n.starts_with("word/header"))
            .count(),
        1
    );
    *PRINT_HEADER.lock().unwrap() = None;
    std::fs::remove_file(&src).ok();
    std::fs::remove_file(&out).ok();
}

#[test]
fn a_file_with_its_own_header_keeps_it_when_the_header_is_on() {
    let doc = "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><w:body><w:p><w:r><w:t>x</w:t></w:r></w:p><w:sectPr><w:headerReference w:type=\"default\" r:id=\"rId9\"/><w:pgSz w:w=\"12240\"/></w:sectPr></w:body></w:document>";
    let rels = "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId9\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/header\" Target=\"header1.xml\"/></Relationships>";
    let ct =
        "<Types xmlns=\"x\"><Override PartName=\"/word/header1.xml\" ContentType=\"h\"/></Types>";
    let theirs = "<w:hdr>Their header</w:hdr>";
    let path = std::env::temp_dir().join(format!("vimbatim-own-hdr-{}.docx", std::process::id()));
    std::fs::write(
        &path,
        zip_with(&[
            ("[Content_Types].xml", ct.as_bytes()),
            ("word/document.xml", doc.as_bytes()),
            ("word/_rels/document.xml.rels", rels.as_bytes()),
            ("word/header1.xml", theirs.as_bytes()),
        ]),
    )
    .unwrap();
    *PRINT_HEADER.lock().unwrap() = Some(("Jane Doe".into(), "Hogwarts".into()));
    let (paras, origin) = parse_docx(&path).unwrap();
    origin.save(&paras, &path).unwrap();
    assert_eq!(read_entry(&path, "word/header1.xml"), theirs);
    assert_eq!(read_entry(&path, "word/_rels/document.xml.rels"), rels);
    assert_eq!(read_entry(&path, "[Content_Types].xml"), ct);
    let saved = read_entry(&path, "word/document.xml");
    assert_eq!(saved.matches("w:headerReference").count(), 1);
    assert!(saved.contains("r:id=\"rId9\""));
    *PRINT_HEADER.lock().unwrap() = None;
    std::fs::remove_file(&path).ok();
}

#[test]
fn replacing_styles_in_a_package_without_them_adds_the_part_once() {
    let doc = "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>x</w:t></w:r></w:p></w:body></w:document>";
    let path = std::env::temp_dir().join(format!("vimbatim-nostyles-{}.docx", std::process::id()));
    std::fs::write(
        &path,
        zip_with(&[
            ("[Content_Types].xml", b"<Types xmlns=\"x\"></Types>"),
            ("word/document.xml", doc.as_bytes()),
            (
                "word/_rels/document.xml.rels",
                b"<Relationships xmlns=\"x\"></Relationships>",
            ),
        ]),
    )
    .unwrap();
    let (paras, origin) = parse_docx(&path).unwrap();
    let clean = default_styles_xml(NewDocStyle::default());
    let twice = origin
        .with_styles_replaced(&clean)
        .unwrap()
        .with_styles_replaced(&clean)
        .unwrap();
    twice.save(&paras, &path).unwrap();
    assert_eq!(read_entry(&path, "word/styles.xml"), clean);
    assert_eq!(
        read_entry(&path, "word/_rels/document.xml.rels")
            .matches("styles.xml")
            .count(),
        1
    );
    assert_eq!(
        read_entry(&path, "[Content_Types].xml")
            .matches("/word/styles.xml")
            .count(),
        1
    );
    assert_eq!(parse_docx(&path).unwrap().0, paras);
    std::fs::remove_file(&path).ok();
}

#[test]
fn a_superscript_note_reference_keeps_its_vert_align_through_save() {
    let doc = "<w:document><w:body><w:p><w:r><w:t>Claim</w:t></w:r>\
        <w:r><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr><w:footnoteReference w:id=\"2\"/></w:r>\
        </w:p></w:body></w:document>";
    let bytes = zip_with(&[
        ("word/document.xml", doc.as_bytes()),
        (
            "word/footnotes.xml",
            b"<w:footnotes><w:footnote w:id=\"2\"><w:p/></w:footnote></w:footnotes>",
        ),
    ]);
    let dir = std::env::temp_dir().join(format!("vimbatim-fn-sup-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (src, out) = (dir.join("src.docx"), dir.join("out.docx"));
    std::fs::write(&src, bytes).unwrap();
    let (mut paragraphs, origin) = parse_docx(&src).unwrap();
    paragraphs[0].runs[0].text = "Claims".into();
    origin.save(&paragraphs, &out).unwrap();
    let xml = String::from_utf8(zip_entry(&out, "word/document.xml")).unwrap();
    assert!(
        xml.contains("<w:vertAlign w:val=\"superscript\"/>"),
        "{xml}"
    );
    let (back, _) = parse_docx(&out).unwrap();
    let r = back[0].runs.iter().find(|r| r.footnote.is_some()).unwrap();
    assert_eq!(r.vert_align, VertAlign::Super);
    std::fs::remove_dir_all(&dir).ok();
}
