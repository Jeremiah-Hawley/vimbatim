// Not `super::*`: its `gpui::*` brings in a `test` macro that shadows the one `#[gpui::test]`
// expands to.
use super::{Edit, Kind, Menu, OcrState, Paint, PdfView, Pos, Source, Spot};
use crate::document::TabId;
use crate::keybinds::{
    CopyAction, CutAction, HighlightAction, SelectAllAction, UnderlineAction, UndoAction,
};
use crate::pdf::marks::tests::whole;
use crate::pdf::page::tests::{hello, pdf, FONT};
use crate::state::{AppState, TabKind};
use gpui::{
    div, point, prelude::*, px, Context, Entity, MouseButton, TestAppContext, VisualTestContext,
    Window,
};
use std::path::PathBuf;

/// Clicks that reach `MainWindow`'s root take the focus away, so the tests' window does the same.
struct Root(Entity<PdfView>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.blur())
            .child(self.0.clone())
    }
}

/// Writes a PDF to a temp file and opens it beside a document.
fn open<'a>(
    name: &str,
    bytes: &[u8],
    cx: &'a mut TestAppContext,
) -> (
    Entity<AppState>,
    Entity<PdfView>,
    &'a mut VisualTestContext,
    PathBuf,
) {
    let path = std::env::temp_dir().join(format!("vimbatim-{}-{name}.pdf", std::process::id()));
    std::fs::write(&path, bytes).unwrap();
    let state = cx.new(|_| AppState::new());
    // The split takes one id for a blank tab, which the PDF then replaces.
    let next = TabId(state.read_with(cx, |s, _| s.workspace().next_tab_id) + 1);
    let (root, cx) =
        cx.add_window_view(|_, cx| Root(cx.new(|cx| PdfView::new(state.clone(), next, cx))));
    let view = root.update(cx, |root, _| root.0.clone());
    // After the window, whose creation runs all background work: here none of it has run yet.
    state.update(cx, |s, cx| {
        s.open_file_in_side_pane(path.clone());
        cx.notify();
    });
    (state, view, cx, path)
}

/// Shows another PDF in the same view, as if its tab had changed.
fn show(
    state: &Entity<AppState>,
    view: &Entity<PdfView>,
    path: PathBuf,
    cx: &mut VisualTestContext,
) {
    let id = state.update(cx, |s, _| s.open_view(TabKind::Pdf(path)));
    view.update(cx, |v, _| v.tab = id);
    state.update(cx, |_, cx| cx.notify());
}

/// Three pages, each a full-page picture with no text.
fn scan() -> Vec<u8> {
    let page = |n: u8| {
        format!(
            "{n} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]/Contents 4 0 R\
             /Resources<</XObject<</I 5 0 R>>>>>>endobj\n"
        )
    };
    let image = "5 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/BitsPerComponent 8\
                 /ColorSpace/DeviceGray/Length 1>>stream\nz\nendstream endobj\n";
    let objects = format!("{image}{}{}", page(6), page(7));
    let one = pdf(
        "q 300 0 0 300 0 0 cm /I Do Q",
        "/XObject<</I 5 0 R>>",
        &objects,
    );
    String::from_utf8(one)
        .unwrap()
        .replace("/Kids[3 0 R]/Count 1", "/Kids[3 0 R 6 0 R 7 0 R]/Count 3")
        .into_bytes()
}

#[gpui::test]
fn late_result_for_a_closed_pdf_is_dropped(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("late", &hello(0), cx);
    state.update(cx, |s, cx| {
        s.close_tab(s.focused_position());
        cx.notify();
    });
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert!(v.file.is_none() && v.sizes.is_empty() && v.slots.is_empty());
    });
    // Opening it again works.
    show(&state, &view, path.clone(), cx);
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert_eq!(v.sizes, [(300.0, 300.0)]);
        assert!(v.slots[0].image.is_some());
    });
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn an_unreadable_pdf_shows_a_message(cx: &mut TestAppContext) {
    let (_, view, cx, path) = open("broken", b"%PDF-1.4\njunk", cx);
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert_eq!(v.error.as_deref(), Some("Couldn't read this PDF"));
    });
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn ocr_runs_one_page_at_a_time(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("scan", &scan(), cx);
    // Stop as soon as a page is being read.
    while view.update(cx, |v, _| v.ocr_running.is_none()) {
        assert!(cx.executor().tick(), "OCR never started");
    }
    view.update(cx, |v, cx| {
        let first = v.ocr_running;
        v.slots.iter_mut().for_each(|s| s.ocr = OcrState::Queued);
        v.run_ocr(cx);
        assert_eq!(v.ocr_running, first);
    });
    // Another PDF opened meanwhile must not get that page's text.
    let other = path.with_extension("other.pdf");
    std::fs::write(&other, hello(0)).unwrap();
    show(&state, &view, other.clone(), cx);
    view.update(cx, |v, _| assert!(v.ocr_running.is_some()));
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert_eq!(v.ocr_running, None);
        let text = v.texts[0].as_ref().unwrap();
        assert!(text.source == Source::Embedded);
        assert_eq!(text.lines[0].text, "Hello world");
        assert_eq!(v.slots[0].ocr, OcrState::No);
    });
    // And the pane still reads scans afterwards.
    show(&state, &view, path.clone(), cx);
    cx.run_until_parked();
    view.update(cx, |v, _| assert_eq!(v.slots[0].ocr, OcrState::Done));
    std::fs::remove_file(other).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn copy_in_the_pane_copies_pdf_text(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("copy", &hello(0), cx);
    state.update(cx, |s, _| s.insert_str("my document"));
    cx.run_until_parked();
    let selection = state.update(cx, |s, _| s.copy_selection());

    // Drag from the start of "Hello" to past the end of the line, 100pt down the page.
    let at = |x: f32| {
        move |v: &mut PdfView, _: &mut Context<PdfView>| {
            let origin = v.viewport.origin + v.scroll.offset();
            let x = v.page_left(0) + x * v.zoom;
            origin + point(px(x), px(v.page_top(0) + 95.0 * v.zoom))
        }
    };
    let (from, to) = (view.update(cx, at(41.0)), view.update(cx, at(290.0)));
    cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Default::default());
    cx.dispatch_action(CopyAction);
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("Hello world"));
    assert_eq!(state.update(cx, |s, _| s.copy_selection()), selection);

    cx.simulate_keystrokes("enter");
    state.update(cx, |s, _| {
        assert_eq!(
            s.workspace().tabs[0].document.content(),
            "my documentHello world"
        );
    });
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn zoom_keeps_the_place_and_stops_at_its_limits(cx: &mut TestAppContext) {
    let (_, view, cx, path) = open("zoom", &scan(), cx);
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        v.scroll_to(v.page_top(1));
        let page = v.current_page();
        v.zoom_by(1.2, cx);
        assert_eq!(v.current_page(), page);
        (0..40).for_each(|_| v.zoom_by(1.2, cx));
        assert_eq!(v.zoom, super::MAX_ZOOM);
        assert_eq!(v.current_page(), page);
        // Selecting across a page that has no lines must not panic.
        let end = Pos {
            page: 2,
            line: 9,
            col: 9,
        };
        v.selection = Some((
            Pos {
                page: 0,
                line: 0,
                col: 0,
            },
            end,
        ));
        assert_eq!(v.selection_text().0, "");
    });
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn j_and_k_scroll_only_in_vim_mode(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("vim", &scan(), cx);
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| window.focus(&v.focus, cx));
    let set_vim = |on| {
        move |s: &mut AppState, _: &mut Context<AppState>| {
            s.replace_vim_settings(Default::default(), on)
        }
    };
    let scrolled = |v: &mut PdfView, _: &mut Context<PdfView>| v.scrolled();

    state.update(cx, set_vim(false));
    cx.simulate_keystrokes("j");
    assert_eq!(view.update(cx, scrolled), 0.0);

    state.update(cx, set_vim(true));
    cx.simulate_keystrokes("j j");
    let two = view.update(cx, scrolled);
    assert!(two > 0.0);
    cx.simulate_keystrokes("k");
    assert_eq!(view.update(cx, scrolled), two / 2.0);
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn select_all_and_cut_in_the_pane_leave_the_document_alone(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("all", &hello(0), cx);
    // Stands in for the app's own handlers, which act on the document.
    let (all, cut) = (state.clone(), state.clone());
    cx.update(|_, cx| {
        cx.on_action(move |_: &SelectAllAction, cx| all.update(cx, |s, _| s.select_all()));
        cx.on_action(move |_: &CutAction, cx| {
            cut.update(cx, |s, _| {
                s.cut_selection();
            })
        });
    });
    state.update(cx, |s, _| s.insert_str("my document"));
    cx.run_until_parked();
    view.update_in(cx, |v, window, cx| window.focus(&v.focus, cx));
    cx.run_until_parked();
    cx.dispatch_action(SelectAllAction);
    cx.dispatch_action(CutAction);
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("Hello world"));
    cx.simulate_keystrokes("enter");
    state.update(cx, |s, _| {
        assert_eq!(
            s.workspace().tabs[0].document.content(),
            "my documentHello world"
        );
    });
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn opening_the_same_pdf_again_picks_up_a_changed_file(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("again", b"%PDF-1.4\njunk", cx);
    let reopen = |cx: &mut VisualTestContext| {
        state.update(cx, |s, cx| {
            s.open_pdf(path.clone());
            cx.notify();
        });
        cx.run_until_parked();
    };
    cx.run_until_parked();
    view.update(cx, |v, _| assert!(v.error.is_some()));

    std::fs::write(&path, scan()).unwrap();
    reopen(cx);
    view.update(cx, |v, _| {
        assert_eq!(v.sizes.len(), 3);
        v.scroll_to(100.0);
    });
    // Unchanged: keep the place.
    reopen(cx);
    view.update(cx, |v, _| assert_eq!(v.scrolled(), 100.0));

    std::fs::write(&path, hello(0)).unwrap();
    reopen(cx);
    view.update(cx, |v, _| assert_eq!(v.sizes.len(), 1));
    std::fs::remove_file(&path).unwrap();
}

fn select(
    view: &Entity<PdfView>,
    cx: &mut VisualTestContext,
    a: (usize, usize),
    b: (usize, usize),
) {
    let at = |(page, col)| Pos { page, line: 0, col };
    view.update_in(cx, |v, window, cx| {
        v.selection = Some((at(a), at(b)));
        window.focus(&v.focus, cx);
        cx.notify();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn marks_are_saved_copied_inserted_and_undone(cx: &mut TestAppContext) {
    let source = whole(hello(0));
    let (state, view, cx, path) = open("marks", &source, cx);
    // Stand in for the app's own handlers, which act on the document.
    let doc = state.clone();
    cx.update(|_, cx| {
        cx.on_action(move |_: &UndoAction, cx| doc.update(cx, |s, _| s.insert_str("undone")));
    });
    cx.run_until_parked();
    select(&view, cx, (0, 0), (0, 5));
    cx.dispatch_action(HighlightAction);
    cx.dispatch_action(UnderlineAction);
    cx.run_until_parked();
    assert!(std::fs::metadata(&path).unwrap().len() > source.len() as u64);
    view.update(cx, |v, _| {
        assert_eq!(v.marks.len(), 2);
        // Drawn again with the marks.
        assert!(v.slots[0].image.as_ref().is_some_and(|i| i.1 > 0.0));
    });

    select(&view, cx, (0, 0), (0, 11));
    cx.dispatch_action(CopyAction);
    let item = cx.read_from_clipboard().unwrap();
    assert_eq!(item.text().as_deref(), Some("Hello world"));
    let marked = |s: &AppState| {
        let p = s.workspace().tabs[0].document.paragraphs()[0].clone();
        let runs = p.runs.into_iter().filter(|r| !r.text.is_empty());
        runs.map(|r| (r.text, r.underline, r.highlight_color))
            .collect::<Vec<_>>()
    };
    let wanted = [
        ("Hello".to_string(), true, "yellow".to_string()),
        (" world".to_string(), false, String::new()),
    ];
    let meta = item.metadata().cloned();
    state.update(cx, |s, _| {
        s.paste_clipboard("Hello world", meta.as_deref(), None);
        assert_eq!(marked(s), wanted);
        s.undo();
    });
    cx.simulate_keystrokes("enter");
    state.update(cx, |s, _| assert_eq!(marked(s), wanted));

    cx.dispatch_action(UndoAction);
    cx.dispatch_action(UndoAction);
    cx.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), source);
    view.update(cx, |v, _| assert!(v.marks.is_empty()));
    state.update(cx, |s, _| {
        assert_eq!(s.workspace().tabs[0].document.content(), "Hello world");
    });
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn marks_are_saved_even_if_the_pdf_is_closed_at_once(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("closing", &whole(hello(0)), cx);
    cx.run_until_parked();
    select(&view, cx, (0, 0), (0, 5));
    view.update(cx, |v, cx| {
        v.paint(Paint::Underline, cx);
        v.mark_section(cx);
    });
    state.update(cx, |s, cx| {
        s.close_tab(s.focused_position());
        cx.notify();
    });
    cx.run_until_parked();
    let file = crate::pdf::page::PdfFile::open(&path).unwrap();
    assert_eq!(crate::pdf::marks::read(&file).len(), 2);
    std::fs::remove_file(path).unwrap();
}

/// Closing a tab drops its view, with marks perhaps still being written.
#[gpui::test]
fn marks_outlive_the_view_and_so_do_their_errors(cx: &mut TestAppContext) {
    for changed in [false, true] {
        let (state, view, cx, path) = open("dropped", &whole(hello(0)), cx);
        cx.run_until_parked();
        select(&view, cx, (0, 0), (0, 5));
        if changed {
            std::fs::write(&path, whole(three_pages())).unwrap();
        }
        view.update(cx, |v, cx| {
            v.paint(Paint::Underline, cx);
            v.paint(Paint::Highlight("yellow".into()), cx);
        });
        let weak = view.downgrade();
        drop(view);
        state.update(cx, |s, cx| {
            s.close_tab(s.focused_position());
            cx.notify();
        });
        cx.update(|window, cx| {
            let root = window.root::<Root>().flatten().unwrap();
            let other = cx.new(|cx| PdfView::new(state.clone(), TabId(999), cx));
            root.update(cx, |root, _| root.0 = other);
        });
        assert!(weak.upgrade().is_none());
        cx.run_until_parked();
        let file = crate::pdf::page::PdfFile::open(&path).unwrap();
        let saved = crate::pdf::marks::read(&file).len();
        assert_eq!(saved, if changed { 0 } else { 2 });
        let told = state.update(cx, |s, _| s.ui().notifications.len());
        assert_eq!(told > 0, changed);
        std::fs::remove_file(path).unwrap();
    }
}

#[gpui::test]
fn a_file_saved_by_another_program_is_reloaded_not_overwritten(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("elsewhere", &whole(hello(0)), cx);
    cx.run_until_parked();
    select(&view, cx, (0, 0), (0, 5));
    let theirs = whole(three_pages());
    std::fs::write(&path, &theirs).unwrap();
    cx.dispatch_action(HighlightAction);
    cx.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), theirs);
    view.update(cx, |v, _| assert_eq!(v.sizes.len(), 3));
    state.update(cx, |s, _| {
        let told = s.notifications().last().unwrap().message.clone();
        assert!(told.contains("another program"), "{told}");
    });
    std::fs::remove_file(path).unwrap();
}

/// Each says "Hello world".
fn three_pages() -> Vec<u8> {
    let page = |n: u8| {
        format!(
            "{n} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]/Contents 4 0 R\
             /Resources<</Font<</F 5 0 R>>>>>>endobj\n"
        )
    };
    let bytes = pdf(
        "BT /F 24 Tf 40 200 Td (Hello world) Tj ET",
        "/Font<</F 5 0 R>>",
        &format!("{FONT}{}{}", page(6), page(7)),
    );
    let text = String::from_utf8(bytes).unwrap();
    text.replace("/Kids[3 0 R]/Count 1", "/Kids[3 0 R 6 0 R 7 0 R]/Count 3")
        .into_bytes()
}

#[gpui::test]
fn sections_are_bookmarks(cx: &mut TestAppContext) {
    let (_, view, cx, path) = open("sections", &whole(three_pages()), cx);
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        v.scroll_to(f32::MAX);
        cx.notify();
    });
    cx.run_until_parked();
    // Made out of order; the last two share the end of the file, where scrolling stops.
    for (from, to) in [((1, 6), (2, 5)), ((0, 0), (0, 5)), ((2, 6), (2, 11))] {
        select(&view, cx, from, to);
        view.update(cx, |v, cx| v.mark_section(cx));
        cx.run_until_parked();
    }
    let names = |v: &PdfView| {
        v.sections()
            .iter()
            .map(|s| s.1.to_string())
            .collect::<Vec<_>>()
    };
    view.update(cx, |v, _| {
        assert_eq!(names(v), ["Hello", "world Hello", "world"]);
        v.scroll_to(0.0);
        v.jumped = None;
    });
    let at = |cx: &mut VisualTestContext| {
        view.update(cx, |v, _| {
            let id = v.jumped.unwrap().0;
            v.sections().iter().position(|s| s.0 == id).unwrap()
        })
    };
    let mut seen = Vec::new();
    for key in ["]", "]", "]", "]", "[", "["] {
        cx.simulate_keystrokes(key);
        seen.push(at(cx));
    }
    assert_eq!(seen, [0, 1, 2, 2, 1, 0]);

    // Right-click finds the section, whose text spans two pages.
    let id = view.update(cx, |v, cx| {
        let id = v
            .section_at(Pos {
                page: 2,
                line: 0,
                col: 2,
            })
            .unwrap();
        assert_eq!(
            v.section_at(Pos {
                page: 1,
                line: 0,
                col: 1
            }),
            None
        );
        v.copy_section(id, cx);
        id
    });
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("world Hello"));

    view.update(cx, |v, _| {
        let name = "Imp".into();
        v.menu = Some(Menu::Rename {
            at: point(px(0.0), px(0.0)),
            id,
            name,
        });
    });
    cx.simulate_keystrokes("a c ] t enter");
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        assert_eq!(names(v), ["Hello", "Impac]t", "world"]);
        v.edit(Edit::Remove(id), cx);
    });
    cx.run_until_parked();
    view.update(cx, |v, _| assert_eq!(names(v), ["Hello", "world"]));
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn right_click_opens_the_section_menu(cx: &mut TestAppContext) {
    let (_, view, cx, path) = open("right", &whole(hello(0)), cx);
    cx.run_until_parked();
    select(&view, cx, (0, 0), (0, 5));
    cx.dispatch_action(HighlightAction);
    view.update(cx, |v, cx| v.mark_section(cx));
    cx.run_until_parked();
    let spot = view.update(cx, |v, _| {
        let q = v
            .marks
            .iter()
            .find_map(|m| m.quads.first())
            .copied()
            .unwrap();
        let x = v.page_left(0) + (q[0] + q[2]) / 2.0 * v.zoom;
        let y = v.page_top(0) + (q[1] + q[3]) / 2.0 * v.zoom - v.scrolled();
        v.viewport.origin + point(px(x), px(y))
    });
    cx.simulate_mouse_down(spot, MouseButton::Right, Default::default());
    cx.run_until_parked();
    view.update(cx, |v, _| match &v.menu {
        Some(Menu::Context {
            section, painted, ..
        }) => {
            assert!(section.is_some());
            assert_eq!(painted.len(), 1);
        }
        _ => panic!("no menu"),
    });
    cx.simulate_keystrokes("escape");
    view.update(cx, |v, _| assert!(v.menu.is_none()));
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn a_section_on_unread_pages_is_read_first(cx: &mut TestAppContext) {
    let (_, view, cx, path) = open("unread", &whole(three_pages()), cx);
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        let end = Spot {
            page: 2,
            x: 300.0,
            y: 95.0,
        };
        let start = Spot {
            page: 0,
            x: 0.0,
            y: 95.0,
        };
        v.edit(
            Edit::AddSection {
                name: "all".into(),
                start,
                end,
            },
            cx,
        );
    });
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        let id = v.marks[0].id;
        assert!(matches!(v.marks[0].kind, Kind::Section { .. }));
        v.texts[2] = None;
        v.slots[2].text_asked = false;
        v.copy_section(id, cx);
        assert!(v.wanted.contains(&2));
        cx.notify();
    });
    cx.run_until_parked();
    view.update(cx, |v, cx| v.copy_section(v.marks[0].id, cx));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(
        copied.as_deref(),
        Some("Hello world Hello world Hello world")
    );
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn the_highlight_key_works_in_the_pdf_but_not_while_renaming(cx: &mut TestAppContext) {
    let (_, view, cx, path) = open("f11", &whole(hello(0)), cx);
    cx.update(|_, cx| crate::keybinds::rebuild_keymap(cx, &crate::keybinds::Keybinds::defaults()));
    cx.run_until_parked();
    select(&view, cx, (0, 0), (0, 5));
    cx.simulate_keystrokes("f11");
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        assert_eq!(v.marks.len(), 1);
        v.menu = Some(Menu::Rename {
            at: point(px(0.0), px(0.0)),
            id: v.marks[0].id,
            name: "x".into(),
        });
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("f11");
    cx.run_until_parked();
    view.update(cx, |v, _| assert_eq!(v.marks.len(), 1));
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn a_covered_pdf_keeps_its_place_but_not_its_pictures(cx: &mut TestAppContext) {
    let (state, view, cx, path) = open("covered", &three_pages(), cx);
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        v.zoom_by(2.0, cx);
        v.scroll_to(200.0);
    });
    cx.run_until_parked();
    let pictures = |v: &PdfView| v.slots.iter().filter(|s| s.image.is_some()).count();
    let zoom = view.update(cx, |v, _| {
        assert!(pictures(v) > 0);
        v.zoom
    });
    state.update(cx, |s, cx| {
        s.new_tab();
        cx.notify();
    });
    view.update(cx, |v, _| {
        assert!(!v.shown && v.ocr.is_none());
        assert_eq!(pictures(v), 0);
        assert_eq!((v.scrolled(), v.zoom), (200.0, zoom));
    });
    state.update(cx, |s, cx| {
        s.prev_tab();
        cx.notify();
    });
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert!(pictures(v) > 0);
        assert_eq!((v.scrolled(), v.zoom), (200.0, zoom));
    });
    std::fs::remove_file(path).unwrap();
}
