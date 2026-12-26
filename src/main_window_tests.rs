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
        s.open_in_split(id);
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
