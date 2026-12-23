// GPUI render functions naturally carry view state as explicit parameters; grouping
// them into single-use structs would add indirection without reducing complexity.
#![allow(clippy::too_many_arguments, clippy::type_complexity)]

pub mod app;

#[doc(hidden)]
pub mod testing {
    pub use crate::app::command::{AppCommand, AppEffect};
    pub use crate::app::error::AppError;
    pub use crate::app::repository::{DocumentRepository, InMemoryDocumentRepository};
    pub use crate::document::TabId;
    pub use crate::preferences::Preferences;
    pub use crate::state::{AppState, Pane, Tab, UiState};
}

mod ai;
mod app_toolbar;
mod auto_scroll;
mod autocorrect;
mod blocks;
mod case_converter;
mod close_confirm;
mod color_picker;
mod command_palette;
mod cutting;
mod document;
mod document_ops;
mod docx_parser;
mod editor;
mod file_explorer;
mod file_safety;
mod find_bar;
mod font_import;
mod font_import_modal;
mod formatting_ribbon;
mod html_paste;
mod icons;
mod keybinds;
mod main_window;
mod outline_cache;
mod pdf;
mod picture;
mod preferences;
mod quick_cards;
mod recovery;
mod recovery_prompt;
mod rich_clipboard;
mod round_files;
mod settings_io;
mod settings_modal;
mod speech_doc;
mod spellcheck;
mod state;
mod tab_bar;
mod text_editor;
mod theme;
mod timer;
mod vim_keybinds;
mod wikifi_export;
mod word_count;

// No console window on Windows. Must stay the first item in the file.

use gpui::prelude::*;
use gpui::*;
use gpui_platform::application;
use keybinds::{rebuild_keymap, Keybinds};
use main_window::MainWindow;
use std::io::Write;

/// A GUI app has no console, so also append panics to a crash log with the build SHA.
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);

        // Unsaved work is not replaceable; the crash log is. Write snapshots
        // first, from the mirror the background task keeps current.
        if let Some(slot) = recovery::PANIC_SNAPSHOT.get() {
            if let Ok(tabs) = slot.lock() {
                recovery::write_all_snapshots(&tabs);
            }
        }

        let build = format!(
            "{} ({})",
            env!("CARGO_PKG_VERSION"),
            env!("VIMBATIM_GIT_SHA")
        );
        let backtrace = std::backtrace::Backtrace::force_capture();
        let entry = format!("\n--- vimbatim crash: build {build} ---\n{info}\n{backtrace}\n");

        let path = state::crash_log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = file.write_all(entry.as_bytes());
        }
    }));
}

/// Bundle every face: GPUI only resolves bold/italic when a family has more than one face loaded.
/// Licenses in assets/.
fn load_bundled_fonts(cx: &mut App) {
    let fonts = vec![
        std::borrow::Cow::Borrowed(include_bytes!("../assets/DejaVuSansMono.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/DejaVuSansMono-Bold.ttf").as_slice()),
        std::borrow::Cow::Borrowed(
            include_bytes!("../assets/DejaVuSansMono-Oblique.ttf").as_slice(),
        ),
        std::borrow::Cow::Borrowed(
            include_bytes!("../assets/DejaVuSansMono-BoldOblique.ttf").as_slice(),
        ),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/DejaVuSerif.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/DejaVuSerif-Bold.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/DejaVuSerif-Italic.ttf").as_slice()),
        std::borrow::Cow::Borrowed(
            include_bytes!("../assets/DejaVuSerif-BoldItalic.ttf").as_slice(),
        ),
        // Stand-ins for Calibri and Georgia (SIL OFL, see assets/*.LICENSE).
        std::borrow::Cow::Borrowed(include_bytes!("../assets/Carlito-Regular.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/Carlito-Bold.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/Carlito-Italic.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/Carlito-BoldItalic.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/Gelasio-Regular.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/Gelasio-Bold.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/Gelasio-Italic.ttf").as_slice()),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/Gelasio-BoldItalic.ttf").as_slice()),
    ];
    // A GUI app has no console; log font load failures to the crash log.
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        state::log_line(&format!(
            "\n--- vimbatim: failed to load bundled fonts: {e} ---"
        ));
    }
}

pub(crate) fn run_app() {
    install_panic_hook();

    // Application entry point.
    // Must run before any setting is read: seeds settings.conf on first launch.
    state::ensure_settings_file();

    application()
        .with_assets(crate::icons::VimbatimAssets)
        .run(|cx: &mut App| {
            load_bundled_fonts(cx);
            let keybinds = Keybinds::load(&state::settings_conf_path());
            rebuild_keymap(cx, &keybinds);

            let bounds = Bounds::centered(None, size(px(1280.0), px(768.0)), cx);

            let _ = recovery::PANIC_SNAPSHOT
                .set(std::sync::Arc::new(std::sync::Mutex::new(Vec::new())));

            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: Some(TitlebarOptions {
                            title: Some("Vimbatim".into()),
                            // `false` on Windows would show the native caption above our own; macOS
                            // ignores it.
                            appears_transparent: cfg!(target_os = "windows"),
                            traffic_light_position: None,
                        }),
                        ..Default::default()
                    },
                    |_window, cx| cx.new(MainWindow::new),
                )
                .expect("Failed to open main window");

            // Recovery scanning can recursively read a directory, so defer it
            // until the window exists and keep it off the UI thread.
            let recovery_state = window
                .update(cx, |view, _, _| view.state.clone())
                .expect("Failed to access application state");

            // Read persisted font files in the background; registration still
            // happens on the UI thread because it uses GPUI's text system.
            let state_for_fonts = recovery_state.clone();
            cx.spawn(async move |cx| {
                let fonts = cx
                    .background_executor()
                    .spawn(async { font_import::prepare_persisted() })
                    .await;
                state_for_fonts.update(cx, |_state, cx| {
                    font_import::activate_persisted(cx, fonts);
                    cx.notify();
                });
            })
            .detach();

            let state_for_scan = recovery_state.clone();
            cx.spawn(async move |cx| {
                use crate::app::repository::RecoveryRepository;
                let result = cx
                    .background_executor()
                    .spawn(async move { crate::app::store::RecoveryStore.list_entries() })
                    .await;
                state_for_scan.update(cx, |state, cx| {
                    match result {
                        Ok(entries) => state.set_recovery_entries(entries),
                        Err(error) => state.apply_effect(app::command::AppEffect::ShowError(
                            format!("Could not check crash recovery: {error}"),
                        )),
                    }
                    cx.notify();
                });
            })
            .detach();

            // Route the OS close button through the unsaved-changes prompt.
            window
                .update(cx, |view, window, cx| {
                    let state = view.state.clone();
                    window.on_window_should_close(cx, move |_window, cx| {
                        let quit_now = state.update(cx, |s, cx| {
                            s.request_close_app();
                            cx.notify();
                            s.ui().pending_close.is_none()
                        });
                        // Returning true doesn't quit on macOS, so quit explicitly.
                        if quit_now {
                            cx.quit();
                        }
                        quit_now
                    });
                })
                .expect("Failed to install window close handler");

            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    // GPUI matches families by exact name string; if the faces registered as separate families,
    // bold/italic would silently fail.
    fn assert_family_has_four_distinct_faces(expected_family: &str, fonts: [(&str, &[u8]); 4]) {
        let mut seen = std::collections::HashSet::new();
        for (label, bytes) in fonts {
            let face = ttf_parser::Face::parse(bytes, 0)
                .unwrap_or_else(|e| panic!("{label}: not a valid font file: {e:?}"));
            let family = face
                .names()
                .into_iter()
                .find(|n| n.name_id == ttf_parser::name_id::FAMILY && n.is_unicode())
                .and_then(|n| n.to_string())
                .unwrap_or_else(|| panic!("{label}: no Unicode family name record"));
            assert_eq!(
                family, expected_family,
                "{label}: bundled font must register under the exact family requested"
            );
            let bold = face.is_bold();
            let italic = face.is_italic();
            assert!(
                seen.insert((bold, italic)),
                "{label}: (bold={bold}, italic={italic}) duplicates a face already seen — \
                 GPUI's weight/style matching can't tell these two apart"
            );
        }
        assert_eq!(
            seen.len(),
            4,
            "expected 4 distinct (bold, italic) combinations, got {seen:?}"
        );
    }

    #[test]
    fn test_bundled_fonts_register_as_one_family_with_four_distinct_faces() {
        assert_family_has_four_distinct_faces(
            "DejaVu Sans Mono",
            [
                ("Book", include_bytes!("../assets/DejaVuSansMono.ttf")),
                ("Bold", include_bytes!("../assets/DejaVuSansMono-Bold.ttf")),
                (
                    "Oblique",
                    include_bytes!("../assets/DejaVuSansMono-Oblique.ttf"),
                ),
                (
                    "BoldOblique",
                    include_bytes!("../assets/DejaVuSansMono-BoldOblique.ttf"),
                ),
            ],
        );
    }

    #[test]
    fn test_bundled_serif_fonts_register_as_one_family_with_four_distinct_faces() {
        assert_family_has_four_distinct_faces(
            "DejaVu Serif",
            [
                ("Book", include_bytes!("../assets/DejaVuSerif.ttf")),
                ("Bold", include_bytes!("../assets/DejaVuSerif-Bold.ttf")),
                ("Italic", include_bytes!("../assets/DejaVuSerif-Italic.ttf")),
                (
                    "BoldItalic",
                    include_bytes!("../assets/DejaVuSerif-BoldItalic.ttf"),
                ),
            ],
        );
    }

    #[test]
    fn test_bundled_word_stand_ins_register_as_one_family_with_four_distinct_faces() {
        assert_family_has_four_distinct_faces(
            crate::editor::style::CARLITO,
            [
                ("Regular", include_bytes!("../assets/Carlito-Regular.ttf")),
                ("Bold", include_bytes!("../assets/Carlito-Bold.ttf")),
                ("Italic", include_bytes!("../assets/Carlito-Italic.ttf")),
                (
                    "BoldItalic",
                    include_bytes!("../assets/Carlito-BoldItalic.ttf"),
                ),
            ],
        );
        assert_family_has_four_distinct_faces(
            crate::editor::style::GELASIO,
            [
                ("Regular", include_bytes!("../assets/Gelasio-Regular.ttf")),
                ("Bold", include_bytes!("../assets/Gelasio-Bold.ttf")),
                ("Italic", include_bytes!("../assets/Gelasio-Italic.ttf")),
                (
                    "BoldItalic",
                    include_bytes!("../assets/Gelasio-BoldItalic.ttf"),
                ),
            ],
        );
    }
}
