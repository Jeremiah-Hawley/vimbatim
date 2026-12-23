// Not `super::*`: its `gpui::*` brings in a `test` macro that shadows the one `#[gpui::test]`
// expands to.
use super::{OcrState, PdfView, Pos, Source};
use crate::keybinds::{CopyAction, CutAction, SelectAllAction};
use crate::pdf::page::tests::{hello, pdf};
use crate::state::AppState;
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

/// Writes a PDF to a temp file and opens it.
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
    let (root, cx) = cx.add_window_view(|_, cx| Root(cx.new(|cx| PdfView::new(state.clone(), cx))));
    let view = root.update(cx, |root, _| root.0.clone());
    // After the window, whose creation runs all background work: here none of it has run yet.
    state.update(cx, |s, cx| {
        s.open_pdf(path.clone());
        cx.notify();
    });
    (state, view, cx, path)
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
        s.close_pdf();
        cx.notify();
    });
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert!(v.file.is_none() && v.sizes.is_empty() && v.slots.is_empty());
    });
    // Opening it again works.
    state.update(cx, |s, cx| {
        s.open_pdf(path.clone());
        cx.notify();
    });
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
    state.update(cx, |s, cx| {
        s.open_pdf(other.clone());
        cx.notify();
    });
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
    state.update(cx, |s, cx| {
        s.open_pdf(path.clone());
        cx.notify();
    });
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
        assert_eq!(v.selection_text(), "");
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
