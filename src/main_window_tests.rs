use super::MainWindow;
use crate::app::command::AppCommand;
use crate::state::{AppState, Pane, TabKind};
use gpui::{AppContext, TestAppContext};

#[gpui::test]
fn save_effects_can_be_requested_inside_a_state_update(cx: &mut TestAppContext) {
    let directory =
        std::env::temp_dir().join(format!("vimbatim-save-effects-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("saved.docx");
    let state = cx.new(|_| AppState::new());

    // Match the global action handlers: effects are submitted while the
    // entity is leased. Before deferral this panics before showing a dialog.
    state.update(cx, |st, cx| {
        st.insert_str("saved text");
        let effects = st.execute(AppCommand::SaveAs);
        MainWindow::handle_app_effects(state.clone(), effects, cx);
    });
    cx.run_until_parked();
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(path.clone()));
    cx.run_until_parked();
    assert!(path.exists());

    state.update(cx, |st, cx| {
        st.insert_str(" plus edit");
        let effects = st.execute(AppCommand::Save);
        MainWindow::handle_app_effects(state.clone(), effects, cx);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let st = state.read(cx);
        let tab = &st.workspace().tabs[st.workspace().active_tab];
        assert!(!tab.is_saving);
        assert!(!tab.document.is_modified);
        assert_eq!(tab.file_path.as_ref(), Some(&path));
    });
    let (paragraphs, _) = crate::docx_parser::parse_docx(&path).unwrap();
    assert_eq!(
        crate::docx_parser::paragraphs_to_plain_text(&paragraphs),
        "saved text plus edit"
    );
    std::fs::remove_dir_all(directory).unwrap();
}

/// Every shortcut and palette command with only a PDF on screen, first with two documents open and
/// then with none: they may not touch a document the user can't see, or crash. New commands are
/// covered as soon as they are in `KeybindAction::all` or the palette.
#[gpui::test]
fn no_command_changes_a_hidden_document(cx: &mut TestAppContext) {
    use crate::command_palette::PaletteAction;
    let (view, cx) = cx.add_window_view(|_, cx| MainWindow::new(cx));
    let state = view.update(cx, |v, _| v.state.clone());
    let text = "Tag line\nsome body text here\nmore words";
    state.update(cx, |s, _| {
        s.insert_str(text);
        s.new_tab();
        s.insert_str(text);
    });
    let docs: Vec<_> = state.update(cx, |s, _| s.workspace().tabs.iter().map(|t| t.id).collect());
    let contents = |s: &AppState| {
        let tabs = s.workspace().tabs.iter();
        let tabs = tabs.filter(|t| docs.contains(&t.id));
        tabs.map(|t| t.document.paragraphs().to_vec())
            .collect::<Vec<_>>()
    };
    let before = state.update(cx, |s, _| contents(s));
    let only_a_pdf = |s: &mut AppState| {
        s.open_view(TabKind::Pdf("/no/such.pdf".into()));
        s.close_split();
        assert_eq!(s.workspace().active_tab, crate::state::NO_DOCUMENT);
    };
    for documents in [true, false] {
        let reset = |s: &mut AppState| {
            only_a_pdf(s);
            if !documents {
                while !s.workspace().tabs.is_empty() {
                    let id = s.workspace().tabs[0].id;
                    let position = s.strip().iter().position(|&t| t == id).unwrap();
                    s.close_tab(position);
                }
            }
        };
        for &action in crate::keybinds::KeybindAction::all() {
            state.update(cx, |s, cx| {
                reset(s);
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.dispatch_action(crate::keybinds::action_for(action), cx));
            cx.run_until_parked();
            if documents {
                let same = state.update(cx, |s, _| contents(s) == before);
                assert!(same, "{action:?} changed a hidden document");
            }
        }
        for command in crate::command_palette::registry(true) {
            let PaletteAction::State(run) = command.action else {
                continue;
            };
            state.update(cx, |s, cx| {
                reset(s);
                run(s);
                cx.notify();
                if documents {
                    assert!(contents(s) == before, "{} changed one", command.label);
                }
            });
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn a_pdf_tab_gets_the_keyboard_and_closes_with_the_shortcut(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| MainWindow::new(cx));
    let state = view.update(cx, |v, _| v.state.clone());
    let id = state.update(cx, |s, cx| {
        s.insert_str("draft");
        cx.notify();
        s.open_view(TabKind::Pdf("/no/such.pdf".into()))
    });
    cx.run_until_parked();
    let pdf = view.update(cx, |v, _| v.pdf_views[&id].clone());
    assert!(cx.update(|window, cx| pdf.read(cx).focus_handle().is_focused(window)));
    // Typing goes nowhere rather than into the hidden document.
    cx.simulate_keystrokes("x y");
    state.update(cx, |s, cx| {
        assert_eq!(s.workspace().tabs[0].document.content(), "draft");
        s.move_to_other_pane(id);
        cx.notify();
    });
    cx.run_until_parked();
    // Clicking the document's side focuses that pane, and clicking the PDF's side goes back.
    let size = cx.update(|window, _| window.viewport_size());
    let at = |x: f32| gpui::point(size.width * x, size.height * 0.7);
    cx.simulate_click(at(0.5), gpui::Modifiers::default());
    state.update(cx, |s, _| {
        assert_eq!(s.workspace().focused_pane, Pane::Primary)
    });
    cx.simulate_click(at(0.9), gpui::Modifiers::default());
    state.update(cx, |s, _| {
        assert_eq!(s.workspace().focused_pane, Pane::Secondary)
    });

    cx.dispatch_action(crate::keybinds::CloseTabAction);
    cx.run_until_parked();
    state.update(cx, |s, _| assert_eq!(s.strip().len(), 1));
    view.update(cx, |v, _| assert!(v.pdf_views.is_empty()));
}

#[gpui::test]
fn keys_reach_a_pdf_that_fills_the_window(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!("vimbatim-{}-keys.pdf", std::process::id()));
    std::fs::write(&path, crate::pdf::page::tests::hello(0)).unwrap();
    let (view, cx) = cx.add_window_view(|_, cx| MainWindow::new(cx));
    let state = view.update(cx, |v, _| v.state.clone());
    state.update(cx, |s, cx| {
        s.insert_str("draft ");
        s.open_file(path.clone());
        cx.notify();
    });
    cx.run_until_parked();
    // Select the page, then insert: the document comes back beside the PDF.
    cx.dispatch_action(crate::keybinds::SelectAllAction);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    state.update(cx, |s, _| {
        assert_eq!(
            s.workspace().tabs[0].document.content(),
            "draft Hello world"
        );
        assert_eq!(s.pane_tab_index(Pane::Primary), Some(0));
        assert!(s.workspace().split_view);
        assert_eq!(s.workspace().focused_pane, Pane::Primary);
    });
    std::fs::remove_file(path).unwrap();
}

/// With the mouse: a tab dragged onto the right half of the window splits it, and dragged to the
/// other side's tabs it closes the split again.
#[gpui::test]
fn dragging_a_tab_splits_and_joins(cx: &mut TestAppContext) {
    use crate::state::Pane;
    use gpui::{point, px, Modifiers, MouseButton};
    let (view, cx) = cx.add_window_view(|_, cx| MainWindow::new(cx));
    let state = view.update(cx, |v, _| v.state.clone());
    state.update(cx, |s, cx| {
        s.insert_str("first");
        s.new_tab();
        s.insert_str("second");
        cx.notify();
    });
    cx.run_until_parked();
    let drag = |cx: &mut gpui::VisualTestContext, from: (f32, f32), to: (f32, f32)| {
        let at = |(x, y): (f32, f32)| point(px(x), px(y));
        cx.simulate_mouse_down(at(from), MouseButton::Left, Modifiers::none());
        for step in [0.2, 0.6, 1.0, 1.0] {
            let along = |a: f32, b: f32| a + (b - a) * step;
            let here = at((along(from.0, to.0), along(from.1, to.1)));
            cx.simulate_mouse_move(here, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
        }
        cx.simulate_mouse_up(at(to), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    };
    let size = cx.update(|window, _| window.viewport_size());
    let (w, h) = (size.width.as_f32(), size.height.as_f32());
    let first = state.update(cx, |s, _| s.strip()[0]);
    drag(cx, (30.0, 18.0), (w - 60.0, h / 2.0));
    state.update(cx, |s, _| {
        assert!(s.workspace().split_view, "the drop didn't split");
        assert_eq!(s.pane_tab_id(Pane::Secondary), Some(first));
        assert_eq!(s.workspace().tabs.len(), 2);
    });
    // Its tab now sits above its own side.
    let x = state.update(cx, |s, _| {
        let left = s.panes_left();
        left + (w - left) * s.workspace().split_ratio + 30.0
    });
    drag(cx, (x, 18.0), (30.0, 18.0));
    state.update(cx, |s, _| {
        assert!(!s.workspace().split_view, "the drop didn't join");
        assert_eq!(s.pane_tab_id(Pane::Primary), Some(first));
        assert_eq!(s.strip()[0], first);
    });
}

/// Letting go of the divider keeps its new place for the next launch.
#[gpui::test]
fn a_dragged_divider_is_let_go_and_double_click_evens_it(cx: &mut TestAppContext) {
    use gpui::{point, px, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
    let (view, cx) = cx.add_window_view(|_, cx| MainWindow::new(cx));
    let state = view.update(cx, |v, _| v.state.clone());
    state.update(cx, |s, cx| {
        s.insert_str("text");
        s.open_split();
        cx.notify();
    });
    cx.run_until_parked();
    let size = cx.update(|window, _| window.viewport_size());
    let y = size.height / 2.0;
    let divider = |cx: &mut gpui::VisualTestContext| {
        state.update(cx, |s, _| {
            let left = s.panes_left();
            let width = size.width.as_f32() - left - crate::tab_bar::SPLIT_DIVIDER_W;
            left + width * s.workspace().split_ratio + 2.0
        })
    };
    let x = divider(cx);
    cx.simulate_mouse_down(point(px(x), y), MouseButton::Left, Modifiers::none());
    for by in [10.0, 60.0, 100.0] {
        cx.simulate_mouse_move(point(px(x + by), y), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(
        point(px(x + 100.0), y),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    state.update(cx, |s, _| {
        assert!(s.workspace().split_ratio > 0.52);
        assert!(!s.workspace().split_dragging, "the drag never ended");
    });
    let position = point(px(divider(cx)), y);
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        cx.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
    }
    cx.run_until_parked();
    state.update(cx, |s, _| assert_eq!(s.workspace().split_ratio, 0.5));
}

/// In a narrow pane the tab on top is scrolled into view, from the first frame it is squeezed in.
#[gpui::test]
fn the_tab_on_top_is_in_view_in_a_narrow_pane(cx: &mut TestAppContext) {
    use crate::state::Pane;
    let (view, cx) = cx.add_window_view(|_, cx| MainWindow::new(cx));
    let (state, bar) = view.update(cx, |v, _| (v.state.clone(), v.tab_bar.clone()));
    state.update(cx, |s, cx| {
        for _ in 0..4 {
            s.insert_str("text");
            s.new_tab();
        }
        let ids = s.strip();
        s.move_to_pane(ids[1], Pane::Secondary);
        s.move_to_pane(ids[2], Pane::Secondary);
        s.move_to_pane(ids[3], Pane::Secondary);
        s.update_split_drag(0.8);
        cx.notify();
    });
    cx.run_until_parked();
    bar.update(cx, |bar, _| {
        let scroll = &bar.scroll[1].0;
        let (area, tab) = (scroll.bounds(), scroll.bounds_for_item(2).unwrap());
        assert!(
            tab.right() > area.right(),
            "the pane isn't narrow enough to test this"
        );
        let left = tab.left() + scroll.offset().x;
        assert!(
            left >= area.left() && left < area.right(),
            "{left:?} {area:?}"
        );
    });
}
