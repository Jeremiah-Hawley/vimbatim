#[cfg(test)]
#[path = "main_window_tests.rs"]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;

use crate::app::repository::WorkspaceRepository;
use crate::app_toolbar::AppToolbar;
use crate::close_confirm::CloseConfirm;
use crate::command_palette::CommandPaletteView;
use crate::document::TabId;
use crate::document_ops::FormatOp;
use crate::docx_parser::{DocxOrigin, Paragraph};
use crate::file_explorer::{FileExplorer, SidebarResizePayload};
use crate::find_bar::FindBarView;
use crate::font_import_modal::FontImportModal;
use crate::formatting_ribbon::FormattingRibbon;
use crate::keybinds::{
    read_mode_key, AddQuickCardAction, AnalyticAction, ArrangeSpeechDocAction, AutoCiteAction,
    BlockAction, BoldAction, CiteAction, ClearDropzoneAction, ClearFormattingAction,
    CloseTabAction, CommandPaletteAction, CondenseAction, CopyAction, CopyPreviousCiteAction,
    CopyRichTextAction, CreateReferenceAction, CutAction, DeleteHeadingAction, DeleteTagsAction,
    DropMarkerAction, EmphasisAction, EmphasizeAcronymAction, ExpandQuickCardAction,
    ExtractCardAction, ExtractUndertagAction, FindAction, FindReplaceAction, HatAction,
    HighlightAcronymAction, HighlightAction, HighlightUnderlinedAction, InsertPictureAction,
    ItalicAction, LockHighlightingAction, ManageQuickCardsAction, MarkSpeechDocAction,
    MoveSectionToBottomAction, NewFileAction, NewSpeechDocAction, NewTabAction, NextBlockAction,
    NextHatAction, NextHeadingAction, NextPocketAction, NextTabAction, NextTagAction,
    NumberTagsAction, OpenFileAction, OpenFolderAction, OpenShareRoomAction, OpenStatsAction,
    PasteAction, PasteCondenseAction, PasteSmartAction, PasteWithoutFormattingAction, PocketAction,
    PopOutTimerAction, PrevBlockAction, PrevHatAction, PrevHeadingAction, PrevPocketAction,
    PrevTabAction, PrevTagAction, ReadModeKey, RecoverPreviousVersionAction, RedoAction,
    RefreshFileTreeAction, RegrowAction, ReopenClosedTabAction, RepairParagraphIntegrityAction,
    SaveAction, SaveAsAction, SaveMarkedCardsAction, SaveReadDocAction, SaveSendDocAction,
    SelectAllAction, SelectSimilarFormattingAction, SendToDropzoneAction, SendToSpeechAction,
    SendToSpeechEndAction, ShowRecentMessagesAction, ShrinkAction, ShrinkAllAction,
    ShrinkPilcrowsAction, SmartShrinkAction, StartTimerAction, SubscriptAction, SuperscriptAction,
    SwitchActivePaneAction, TagAction, TogglePaintbrushAction, ToggleReadModeAction,
    ToggleSettingsAction, ToggleShowFormattingAction, ToggleSidebarAction, ToggleSidebarModeAction,
    ToggleUnderlineModeAction, UnderlineAcronymAction, UnderlineAction, UnderlineKeyAction,
    UndertagAction, UndoAction, UnshrinkAllAction, WikifiAction, ZoomInAction, ZoomOutAction,
    ZoomResetAction,
};
use crate::recovery_prompt::RecoveryPrompt;
use crate::settings_modal::SettingsModal;
use crate::state::{clamp_sidebar_width, clamp_split_ratio, AppState, CardStyleKind, SidebarMode};
use crate::tab_bar::TabBar;
use crate::text_editor::TextEditor;
use crate::timer::Timer;
use crate::word_count::WordCount;

/// Carried by the split-view divider's drag, and picked up by this window's
/// `on_drag_move` handler.
///
/// A distinct type rather than a flag on the sidebar's payload: GPUI
/// discriminates `on_drag_move` listeners *by payload type*, which is the whole
/// reason `SidebarResizePayload` is its own struct. Two drags, two types, no
/// interference.
#[derive(Clone)]
pub struct SplitResizePayload;

impl Render for SplitResizePayload {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The root view of the application window.
///
/// Owns all child views and the shared `AppState` model, and composes the
/// full layout. Every configurable, non-vim keybind action (`src/keybinds.rs`)
/// is handled by a closure registered via `App::on_action` in `new()` below
/// — deliberately *not* `.on_action(cx.listener(...))` on a div in
/// `render()`, which was the original approach and turned out to be broken:
/// that form only fires when the specific div it's attached to is on the
/// *currently focused* dispatch path (computed from `Window.focus`), so
/// e.g. Ctrl+, silently did nothing unless the text editor specifically had
/// focus — clicking the sidebar, the ribbon, or nothing at all left no
/// path to this view's div at all. `App::on_action` is registered globally
/// (`App.global_action_listeners`) and fires for a matching action
/// regardless of `dispatch_path`/focus entirely (confirmed against GPUI's
/// own `Window::dispatch_action_on_node_inner` — its "Bubble phase for
/// global actions" block never reads `dispatch_path`), which is what these
/// need: they're meant to work everywhere in the app, not just inside one
/// specific view.
pub struct MainWindow {
    pub state: Entity<AppState>,
    tab_bar: Entity<TabBar>,
    app_toolbar: Entity<AppToolbar>,
    formatting_ribbon: Entity<FormattingRibbon>,
    text_editor: Entity<TextEditor>,
    text_editor_secondary: Entity<TextEditor>,
    file_explorer: Entity<FileExplorer>,
    find_bar: Entity<FindBarView>,
    command_palette: Entity<CommandPaletteView>,
    settings_modal: Entity<SettingsModal>,
    close_confirm: Entity<CloseConfirm>,
    font_import_modal: Entity<FontImportModal>,
    recovery_prompt: Entity<RecoveryPrompt>,
    word_count: Entity<WordCount>,
    timer: Entity<Timer>,
    ai_store: Entity<crate::ai::AiStore>,
    ai_sidebar: Entity<crate::ai::sidebar::AiSidebar>,
}

/// Writes a SEND/READ/MARKED copy of the active tab on the background executor.
/// The tab itself (path, undo, modified flag) is never touched.
pub(crate) fn spawn_copy_save(
    st: &mut AppState,
    kind: crate::round_files::CopyKind,
    cx: &mut Context<AppState>,
) {
    let (paragraphs, origin, path, doc_style) = match st.prepare_copy(kind) {
        Ok(job) => job,
        Err(e) => return st.info(e),
    };
    cx.spawn(async move |this, cx| {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let result = cx
            .background_executor()
            .spawn(async move {
                crate::app::store::DocumentStore::save_document(
                    &paragraphs,
                    origin.as_deref(),
                    &path,
                    doc_style,
                )
            })
            .await;
        this.update(cx, |st, cx| {
            match result {
                Ok(()) => st.info(format!("Saved {name}")),
                Err(e) => st.apply_effect(crate::app::command::AppEffect::ShowError(format!(
                    "Save failed: {e}"
                ))),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

impl MainWindow {
    pub fn new(cx: &mut Context<Self>) -> Self {
        /*
         * Constructs the MainWindow and all child views. A single shared AppState entity
         * is created here and passed (cloned as a handle) to every child view so they
         * all read/write the same state without explicit message-passing.
         *
         * Global keybind action handlers are also registered here, once, via
         * `cx.on_action` (see the struct's doc comment for why) — each
         * closure captures its own clone of `state`.
         */
        let state = cx.new(|_cx| {
            let mut s = AppState::new();
            if s.preferences().reopen_last_session {
                s.restore_session();
            }
            s
        });

        let tab_bar = cx.new(|cx| TabBar::new(state.clone(), cx));
        let app_toolbar = cx.new(|_cx| AppToolbar::new(state.clone()));
        let formatting_ribbon = cx.new(|cx| FormattingRibbon::new(state.clone(), cx));
        let text_editor = cx.new(|cx| TextEditor::new(state.clone(), cx));
        // Constructed always, mounted only while the split is open. Each pane
        // needs its own scroll handle, row cache, spell cache and focus handle
        // — sharing one editor would make the panes fight over all four.
        let text_editor_secondary =
            cx.new(|cx| TextEditor::for_pane(state.clone(), crate::state::Pane::Secondary, cx));
        {
            let s = state.clone();
            cx.intercept_keystrokes(move |event, _window, cx| {
                if !s.read(cx).ui().read_mode
                    || !event.context_stack.iter().any(|c| c.contains("TextEditor"))
                {
                    return;
                }
                let ks = &event.keystroke;
                let kind = read_mode_key(s.read(cx).keybinds(), &ks.modifiers, &ks.key);
                match kind {
                    ReadModeKey::PassThrough => return,
                    ReadModeKey::NextPage | ReadModeKey::PrevPage => s.update(cx, |st, cx| {
                        if st.read_mode_page(kind == ReadModeKey::NextPage) {
                            cx.notify();
                        }
                    }),
                    ReadModeKey::Exit => s.update(cx, |st, cx| {
                        st.toggle_read_mode();
                        cx.notify();
                    }),
                    ReadModeKey::DropMarker => s.update(cx, |st, cx| {
                        st.toggle_reading_marker(&jiff::Zoned::now().strftime("%H:%M").to_string());
                        cx.notify();
                    }),
                    ReadModeKey::Swallow => {}
                }
                cx.stop_propagation();
            })
            .detach();
        }
        let timer = cx.new(|cx| Timer::new(state.clone(), cx));
        let (ai_store, ai_sidebar) = crate::ai::install(state.clone(), cx);
        cx.observe(&ai_store, |_, _, cx| cx.notify()).detach();
        let file_explorer = cx.new(|cx| FileExplorer::new(state.clone(), timer.clone(), cx));
        let find_bar = cx.new(|cx| FindBarView::new(state.clone(), cx));
        let command_palette = cx.new(|cx| CommandPaletteView::new(state.clone(), cx));
        let settings_modal = cx.new(|cx| SettingsModal::new(state.clone(), cx));
        let close_confirm = cx.new(|_cx| CloseConfirm::new(state.clone()));
        let font_import_modal = cx.new(|_cx| FontImportModal::new(state.clone()));
        let recovery_prompt = cx.new(|_cx| RecoveryPrompt::new(state.clone()));
        let word_count = cx.new(|_cx| WordCount::new(state.clone()));

        // ── Crash-recovery snapshots ────────────────────────────────────
        // One task for the whole app, not one per tab: it wakes on a fixed
        // 1s tick and asks each tab whether it is due, using that tab's own
        // interval (derived from what its last snapshot actually cost). So
        // a cheap tab and an expensive one in the same window snapshot at
        // 3s and 30s off the same tick.
        //
        // The write itself runs on the background executor so a slow zip
        // never blocks the tick, and never blocks the UI thread.
        //
        // Held as a *weak* handle: this task must not be the thing keeping
        // AppState alive. When the window (and with it `state`) is dropped,
        // `read_with`/`update` start returning `Err` and the loop exits
        // instead of spinning forever on a dead entity.
        let snapshot_state = state.downgrade();
        cx.spawn(async move |_this, cx| {
            let mut tick = 0u32;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;

                // Collect the work under one short read, then release it
                // before doing any (potentially slow) I/O. Keyed by the
                // tab's stable `id` rather than its index into `tabs`: a tab
                // can close while an earlier entry in this same batch is
                // being written (each write below is awaited in turn), which
                // would shift every later index — the id is immune to that.
                let due: Vec<(
                    TabId,
                    u64,
                    Vec<Paragraph>,
                    Option<Arc<DocxOrigin>>,
                    Option<PathBuf>,
                    String,
                    crate::docx_parser::NewDocStyle,
                )> = match snapshot_state.read_with(cx, |s, _| {
                    let now = Instant::now();
                    // Read once per tick, not per tab: it is the same
                    // for every tab in the document.
                    let doc_style = s.new_doc_style();
                    s.workspace()
                        .tabs
                        .iter()
                        .filter(|t| {
                            crate::recovery::needs_snapshot(
                                t.document.is_modified,
                                t.document.content_version,
                                t.last_snapshot_version,
                                t.document.last_edit_at,
                                now,
                                crate::recovery::snapshot_interval(t.last_snapshot_cost),
                            )
                        })
                        .map(|t| {
                            (
                                t.id,
                                t.document.content_version,
                                t.document.paragraphs().to_vec(),
                                t.docx_origin.clone(),
                                t.file_path.clone(),
                                t.title.clone(),
                                doc_style,
                            )
                        })
                        .collect()
                }) {
                    Ok(due) => due,
                    // The AppState entity is gone: the app is shutting
                    // down, so stop ticking.
                    Err(_) => return,
                };

                // Every 5th tick: open files a partner dropped in the auto-open folder.
                tick += 1;
                if tick.is_multiple_of(5) {
                    let _ = snapshot_state.update(cx, |s, cx| {
                        for path in s.auto_open_scan() {
                            let name = path
                                .file_name()
                                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                            s.open_file_in_background(path);
                            s.info(format!("Opened {name} from the auto-open folder"));
                        }
                        cx.notify();
                    });
                }

                // Keep the panic hook's view of the dirty tabs current. Cheap
                // relative to the snapshot writes below, and it must be fresh
                // at the instant of a panic, which we cannot predict.
                if let Ok(mirror) = snapshot_state.read_with(cx, |s, _| s.dirty_tab_snapshots()) {
                    if let Some(slot) = crate::recovery::PANIC_SNAPSHOT.get() {
                        if let Ok(mut guard) = slot.lock() {
                            *guard = mirror;
                        }
                    }
                }

                // Autosave rides the same PerformSave path as Ctrl+S, so it gets
                // the conflict check and the in-flight guard in `prepare_save`.
                if let Ok(ids) = snapshot_state.read_with(cx, |s, _| s.autosave_due(Instant::now()))
                {
                    if let Some(state) = snapshot_state.upgrade() {
                        let effects = ids
                            .into_iter()
                            .map(crate::app::command::AppEffect::PerformSave)
                            .collect::<Vec<_>>();
                        if !effects.is_empty() {
                            cx.update(|cx| Self::handle_app_effects(state, effects, cx));
                        }
                    }
                }

                for (tab_id, version, paragraphs, origin, path, title, doc_style) in due {
                    // `version` is the content_version captured above, before
                    // the write — not re-read afterwards, or an edit landing
                    // mid-write would be silently marked as snapshotted.
                    let cost = cx
                        .background_executor()
                        .spawn(async move {
                            crate::recovery::write_snapshot(
                                tab_id,
                                &paragraphs,
                                origin.as_deref(),
                                path.as_deref(),
                                &title,
                                doc_style,
                            )
                        })
                        .await;

                    // Only record success. A failed write leaves
                    // last_snapshot_version untouched so the next tick
                    // retries — snapshotting is best-effort and never
                    // surfaces an error to the user mid-edit.
                    if let Ok(cost) = cost {
                        let _ = snapshot_state.update(cx, |s, _| {
                            s.complete_recovery_snapshot(tab_id, version, cost);
                        });
                    }
                }
            }
        })
        .detach();

        Self::register_global_actions(state.clone(), cx);

        MainWindow {
            state,
            tab_bar,
            app_toolbar,
            formatting_ribbon,
            text_editor,
            text_editor_secondary,
            file_explorer,
            find_bar,
            command_palette,
            settings_modal,
            close_confirm,
            font_import_modal,
            recovery_prompt,
            word_count,
            timer,
            ai_store,
            ai_sidebar,
        }
    }

    /// Registers one `App::on_action` handler per configurable keybind
    /// action. Takes `&mut App` specifically, not `&mut Context<Self>` —
    /// `Context<T>` has its own, differently-shaped `on_action` (window-
    /// scoped, tied to a specific view) that shadows `App::on_action` by
    /// name, so calling this through a `Context<MainWindow>` would silently
    /// resolve to the wrong method. `Context<Self>` derefs to `&mut App`,
    /// so callers just pass their `cx` straight through.
    ///
    /// Adding a future bindable action means: one enum variant in
    /// `keybinds.rs`, one action struct there, one keybinding arm in
    /// `rebuild_keymap`, and one `cx.on_action` call here.
    /// Evaluates application effects that require platform/window capabilities
    /// (shelling out, dialogs, clipboard, keybinds), resolving them asynchronously
    /// or mutating `state` when done.
    pub fn handle_app_effects(
        state: Entity<AppState>,
        effects: Vec<crate::app::command::AppEffect>,
        cx: &mut App,
    ) {
        // Callers may still hold AppState's update lease. Effects can read
        // or update that same entity, so run them only after it is released.
        cx.defer(move |cx| Self::run_app_effects(state, effects, cx));
    }

    fn run_app_effects(
        state: Entity<AppState>,
        effects: Vec<crate::app::command::AppEffect>,
        cx: &mut App,
    ) {
        for effect in effects {
            match effect {
                crate::app::command::AppEffect::WriteClipboard { text, metadata } => {
                    cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, metadata));
                }
                crate::app::command::AppEffect::DispatchKeybind(action) => {
                    state.update(cx, |st, cx| {
                        st.push_pending_keybind(action);
                        cx.notify();
                    });
                }
                effect @ (crate::app::command::AppEffect::ReportError(_)
                | crate::app::command::AppEffect::ShowError(_)
                | crate::app::command::AppEffect::ShowInfo(_)) => {
                    state.update(cx, |st, cx| {
                        st.apply_effect(effect);
                        cx.notify();
                    });
                }
                crate::app::command::AppEffect::LoadDocument(file) => {
                    let load_path = file.clone();
                    let s = state.clone();
                    cx.spawn(async move |cx| {
                        use crate::app::repository::DocumentRepository;
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                crate::app::store::DocumentStore.load_document(&load_path)
                            })
                            .await;
                        s.update(cx, |st, cx| {
                            st.complete_open_file(file, result);
                            cx.notify();
                        });
                    })
                    .detach();
                }
                crate::app::command::AppEffect::LoadDocumentInCurrentTab(file, target_tab_id) => {
                    let load_path = file.clone();
                    let s = state.clone();
                    cx.spawn(async move |cx| {
                        use crate::app::repository::DocumentRepository;
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                crate::app::store::DocumentStore.load_document(&load_path)
                            })
                            .await;
                        s.update(cx, |st, cx| {
                            st.complete_open_file_in_current_tab(file, target_tab_id, result);
                            cx.notify();
                        });
                    })
                    .detach();
                }
                crate::app::command::AppEffect::ScanWorkspace(dir) => {
                    let scan_dir = dir.clone();
                    let s = state.clone();
                    cx.spawn(async move |cx| {
                        let scan_dir_clone = scan_dir.clone();
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                crate::app::repository::WorkspaceRepository::scan_directory(
                                    &crate::app::store::WorkspaceFs,
                                    &scan_dir_clone,
                                )
                            })
                            .await;
                        s.update(cx, |st, cx| {
                            match result {
                                Ok(file_tree) => st.complete_file_tree_scan(&scan_dir, file_tree),
                                Err(error) => st.apply_effect(
                                    crate::app::command::AppEffect::ReportError(error),
                                ),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
                crate::app::command::AppEffect::PromptOpenFile => {
                    let rx = cx.prompt_for_paths(PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: true,
                        prompt: None,
                    });
                    let s = state.clone();
                    cx.spawn(async move |cx| {
                        if let Ok(Ok(Some(paths))) = rx.await {
                            for file in paths {
                                let load_path = file.clone();
                                let result = cx
                                    .background_executor()
                                    .spawn(async move {
                                        use crate::app::repository::DocumentRepository;
                                        crate::app::store::DocumentStore.load_document(&load_path)
                                    })
                                    .await;
                                s.update(cx, |st, cx| {
                                    st.complete_open_file(file, result);
                                    cx.notify();
                                });
                            }
                        }
                    })
                    .detach();
                }
                crate::app::command::AppEffect::PromptOpenFolder => {
                    let rx = cx.prompt_for_paths(PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: None,
                    });
                    let s = state.clone();
                    cx.spawn(async move |cx| {
                        if let Ok(Ok(Some(mut paths))) = rx.await {
                            if let Some(dir) = paths.pop() {
                                let scan_dir = dir.clone();
                                s.update(cx, |st, cx| {
                                    st.begin_working_directory(dir);
                                    cx.notify();
                                });
                                let scan_dir_clone = scan_dir.clone();
                                let result = cx
                                    .background_executor()
                                    .spawn(async move {
                                        crate::app::repository::WorkspaceRepository::scan_directory(
                                            &crate::app::store::WorkspaceFs,
                                            &scan_dir_clone,
                                        )
                                    })
                                    .await;
                                s.update(cx, |st, cx| {
                                    match result {
                                        Ok(file_tree) => {
                                            st.complete_file_tree_scan(&scan_dir, file_tree)
                                        }
                                        Err(error) => st.apply_effect(
                                            crate::app::command::AppEffect::ReportError(error),
                                        ),
                                    }
                                    cx.notify();
                                });
                            }
                        }
                    })
                    .detach();
                }
                crate::app::command::AppEffect::PromptCleanFolder => {
                    let rx = cx.prompt_for_paths(PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: None,
                    });
                    let style = state.read(cx).new_doc_style();
                    let s = state.clone();
                    cx.spawn(async move |cx| {
                        let Ok(Ok(Some(mut paths))) = rx.await else {
                            return;
                        };
                        let Some(dir) = paths.pop() else {
                            return;
                        };
                        let (count, errors) = cx
                            .background_executor()
                            .spawn(async move { crate::docx_parser::clean_folder(&dir, style) })
                            .await;
                        s.update(cx, |st, cx| {
                            st.info(format!(
                                "Cleaned {count} files into cleaned/; {} failed",
                                errors.len()
                            ));
                            for e in errors {
                                st.push_notification(
                                    crate::state::NotificationSeverity::Error,
                                    format!("Couldn't clean {e}"),
                                );
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
                crate::app::command::AppEffect::PromptSaveAs(id) => {
                    let (dir, suggested) = {
                        let st = state.read(cx);
                        let tab = st
                            .tab_index(id)
                            .and_then(|idx| st.workspace().tabs.get(idx));
                        let dir = tab
                            .and_then(|t| t.file_path.as_ref())
                            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
                            .unwrap_or_else(|| st.workspace().working_directory.clone());
                        let suggested = tab
                            .map(|t| t.title.clone())
                            .filter(|t| t.ends_with(".docx"))
                            .unwrap_or_else(|| "Untitled.docx".to_string());
                        (dir, suggested)
                    };

                    let rx = cx.prompt_for_new_path(&dir, Some(&suggested));
                    let s = state.clone();
                    cx.spawn(async move |cx| {
                        if let Ok(Ok(Some(path))) = rx.await {
                            let prepared = s.update(cx, |st, cx| {
                                let p = st
                                    .tab_index(id)
                                    .map(|idx| st.prepare_save_as(idx, path))
                                    .transpose()
                                    .map(Option::flatten);
                                cx.notify();
                                p
                            });

                            if let Ok(Some((tab_id, paragraphs, origin, p, doc_style))) = prepared {
                                let start = std::time::Instant::now();
                                let save_path = p.clone();
                                let result = cx
                                    .background_executor()
                                    .spawn(async move {
                                        crate::app::store::DocumentStore::save_document(
                                            &paragraphs,
                                            origin.as_deref(),
                                            &save_path,
                                            doc_style,
                                        )
                                    })
                                    .await;
                                s.update(cx, |st, cx| {
                                    st.complete_save(tab_id, Some(p), result, start.elapsed());
                                    cx.notify();
                                });
                            } else if let Err(e) = prepared {
                                crate::state::log_line(&format!("[save as] {e}"));
                                s.update(cx, |st, _| {
                                    st.apply_effect(crate::app::command::AppEffect::ShowError(
                                        format!("Save As failed: {e}"),
                                    ));
                                });
                            }
                        }
                    })
                    .detach();
                }
                crate::app::command::AppEffect::PerformSave(id) => {
                    let prepared = state.update(cx, |st, cx| {
                        let p = st
                            .tab_index(id)
                            .map(|idx| st.prepare_save(idx))
                            .transpose()
                            .map(Option::flatten);
                        cx.notify();
                        p
                    });
                    if let Ok(Some((tab_id, paragraphs, origin, p, doc_style))) = prepared {
                        let s = state.clone();
                        let (versions_root, keep) = state.read_with(cx, |st, _| {
                            (
                                st.versions_root.clone(),
                                st.preferences().keep_versions as usize,
                            )
                        });
                        cx.spawn(async move |cx| {
                            let start = std::time::Instant::now();
                            let result = cx
                                .background_executor()
                                .spawn(async move {
                                    // Version first, so a hung save still leaves one.
                                    crate::file_safety::snapshot_before_save(
                                        &versions_root,
                                        &p,
                                        keep,
                                    );
                                    crate::app::store::DocumentStore::save_document(
                                        &paragraphs,
                                        origin.as_deref(),
                                        &p,
                                        doc_style,
                                    )
                                })
                                .await;
                            s.update(cx, |st, cx| {
                                st.complete_save(tab_id, None, result, start.elapsed());
                                cx.notify();
                            });
                        })
                        .detach();
                    } else if let Err(e) = prepared {
                        crate::state::log_line(&format!("[save] {e}"));
                        state.update(cx, |st, _| {
                            st.apply_effect(crate::app::command::AppEffect::ShowError(format!(
                                "Save failed: {e}"
                            )));
                        });
                    }
                }
            }
        }
    }

    fn register_global_actions(state: Entity<AppState>, cx: &mut App) {
        let s = state.clone();
        cx.on_action(move |_: &NewTabAction, cx| {
            s.update(cx, |st, cx| {
                st.new_tab();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &CloseTabAction, cx| {
            // Routes through request_close_tab (not close_tab directly) so
            // the Ctrl+W keybind gets the same Save/Discard/Cancel dialog
            // as the tab bar's × button (tab_bar.rs) when the tab is dirty
            // — otherwise this keybind would be a silent-discard backdoor
            // around the whole point of this confirmation flow.
            let idx = s.read(cx).workspace().active_tab;
            s.update(cx, |st, cx| {
                st.request_close_tab(idx);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ReopenClosedTabAction, cx| {
            let effects = s.update(cx, |st, cx| {
                let effects = st.execute(crate::app::command::AppCommand::ReopenClosedTab);
                cx.notify();
                effects
            });
            Self::handle_app_effects(s.clone(), effects, cx);
        });

        let s = state.clone();
        cx.on_action(move |_: &CommandPaletteAction, cx| {
            // The *handler* is what the Toggle Features switch gates, not the
            // key binding: `rebuild_keymap` binds unconditionally, and making
            // it conditional would mean rebuilding the keymap on every toggle
            // flip. Nothing else claims Ctrl+P, so swallowing the keystroke
            // while the feature is off costs nothing.
            if !s.read(cx).preferences().command_palette_enabled {
                return;
            }
            s.update(cx, |st, cx| {
                st.open_command_palette();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ToggleSettingsAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_settings();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ToggleSidebarAction, cx| {
            s.update(cx, |st, cx| {
                for effect in st.execute(crate::app::command::AppCommand::ToggleSidebar) {
                    st.apply_effect(effect);
                }
                cx.notify();
            });
        });

        // Flips the sidebar between Files and Nav. Ships unbound (see
        // `keybinds.rs`) — the handler exists so the action does something
        // the moment a user assigns it a key in Settings.
        let s = state.clone();
        cx.on_action(move |_: &ToggleSidebarModeAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ToggleSidebarMode);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SaveAction, cx| {
            s.update(cx, |st, cx| {
                let effects = st.execute(crate::app::command::AppCommand::Save);
                Self::handle_app_effects(s.clone(), effects, cx);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SaveAsAction, cx| {
            s.update(cx, |st, cx| {
                let effects = st.execute(crate::app::command::AppCommand::SaveAs);
                Self::handle_app_effects(s.clone(), effects, cx);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &OpenFileAction, cx| {
            s.update(cx, |st, cx| {
                let effects = st.execute(crate::app::command::AppCommand::OpenFile);
                Self::handle_app_effects(s.clone(), effects, cx);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &OpenFolderAction, cx| {
            s.update(cx, |st, cx| {
                let effects = st.execute(crate::app::command::AppCommand::OpenFolder);
                Self::handle_app_effects(s.clone(), effects, cx);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SwitchActivePaneAction, cx| {
            s.update(cx, |st, cx| {
                st.switch_active_pane();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &NewFileAction, cx| {
            s.update(cx, |st, cx| {
                st.create_new_file_in_working_directory();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &RefreshFileTreeAction, cx| {
            let directory = s.read(cx).workspace().working_directory.clone();
            let state = s.clone();
            cx.spawn(async move |cx| {
                let scan_dir = directory.clone();
                let file_tree = cx
                    .background_executor()
                    .spawn(async move {
                        crate::app::store::WorkspaceFs
                            .scan_directory(&scan_dir)
                            .unwrap_or_default()
                    })
                    .await;
                state.update(cx, |st, cx| {
                    st.complete_file_tree_scan(&directory, file_tree);
                    cx.notify();
                });
            })
            .detach();
        });

        // Ctrl+F and Ctrl+H open the same panel — it always carries both a
        // Find and a Replace field, so there is nothing for the two bindings
        // to differ on beyond which field starts focused.
        let s = state.clone();
        cx.on_action(move |_: &FindAction, cx| {
            s.update(cx, |st, cx| {
                st.open_find_bar();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &FindReplaceAction, cx| {
            s.update(cx, |st, cx| {
                st.open_find_bar();
                if let Some(bar) = st.find_bar_mut() {
                    bar.focus = crate::state::FindField::Replace;
                }
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &CopyAction, cx| {
            let state = s.read(cx);
            let Some(text) = state.copy_selection() else {
                return;
            };
            let runs = state.copy_selection_runs().unwrap_or_default();
            let paras = state.copy_selection_paragraph_attrs().unwrap_or_default();
            let metadata = crate::rich_clipboard::encode_with_lengths(&runs, &paras);
            cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, metadata));
        });

        let s = state.clone();
        cx.on_action(move |_: &CutAction, cx| {
            let runs = s.read(cx).copy_selection_runs().unwrap_or_default();
            let paras = s
                .read(cx)
                .copy_selection_paragraph_attrs()
                .unwrap_or_default();
            let text = s.update(cx, |st, cx| {
                let result = st.cut_selection();
                if result.is_some() {
                    cx.notify();
                }
                result
            });
            if let Some(text) = text {
                let metadata = crate::rich_clipboard::encode_with_lengths(&runs, &paras);
                cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, metadata));
            }
        });

        let s = state.clone();
        cx.on_action(move |_: &PasteAction, cx| {
            let Some(item) = cx.read_from_clipboard() else {
                return;
            };
            // A copied picture (a screenshot, an image from a browser). Only
            // when there's no text: Word can put a rendering of copied text
            // on the clipboard beside the text itself.
            let picture = item
                .text()
                .is_none()
                .then(|| {
                    item.entries().iter().find_map(|e| match e {
                        ClipboardEntry::Image(img)
                            if matches!(img.format, ImageFormat::Png | ImageFormat::Jpeg) =>
                        {
                            Some(img.bytes.clone())
                        }
                        _ => None,
                    })
                })
                .flatten();
            if let Some(bytes) = picture {
                s.update(cx, |st, cx| {
                    if let Err(msg) = st.insert_picture(bytes) {
                        st.info(msg);
                    }
                    cx.notify();
                });
                return;
            }
            let Some(text) = item.text() else { return };
            // HTML only when this isn't Vimbatim's own copy.
            // ponytail: arboard errors (no display, no HTML flavor) read as no HTML
            let html = item
                .metadata()
                .is_none()
                .then(|| {
                    arboard::Clipboard::new()
                        .and_then(|mut c| c.get().html())
                        .ok()
                })
                .flatten();
            s.update(cx, |st, cx| {
                st.paste_clipboard(&text, item.metadata().map(|m| m.as_str()), html.as_deref());
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &CopyRichTextAction, cx| {
            let Some((plain, html)) = s.read(cx).rich_text_for_copy() else {
                return;
            };
            // ponytail: separate from Copy so Copy keeps Vimbatim's exact in-app metadata; one item with both flavors if GPUI gains HTML
            if let Ok(mut c) = arboard::Clipboard::new() {
                c.set().html(html, Some(plain)).ok();
            }
        });

        let s = state.clone();
        cx.on_action(move |_: &PasteWithoutFormattingAction, cx| {
            if let Some(item) = cx.read_from_clipboard() {
                if let Some(text) = item.text() {
                    // Plain text by request — but "without formatting" is
                    // about the pasted text, not about the line it lands in.
                    s.update(cx, |st, cx| {
                        st.insert_str_with_runs(&text, &[]);
                        cx.notify();
                    });
                }
            }
        });

        let s = state.clone();
        cx.on_action(move |_: &UndoAction, cx| {
            s.update(cx, |st, cx| {
                for effect in st.execute(crate::app::command::AppCommand::Undo) {
                    st.apply_effect(effect);
                }
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &RedoAction, cx| {
            s.update(cx, |st, cx| {
                for effect in st.execute(crate::app::command::AppCommand::Redo) {
                    st.apply_effect(effect);
                }
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SelectAllAction, cx| {
            s.update(cx, |st, cx| {
                st.select_all();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SelectSimilarFormattingAction, cx| {
            s.update(cx, |st, cx| {
                st.select_similar_formatting();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &BoldAction, cx| {
            s.update(cx, |st, cx| {
                for effect in st.execute(crate::app::command::AppCommand::ApplyFormatting(
                    crate::document_ops::FormatOp::Bold(true),
                )) {
                    st.apply_effect(effect);
                }
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ItalicAction, cx| {
            s.update(cx, |st, cx| {
                for effect in st.execute(crate::app::command::AppCommand::ApplyFormatting(
                    crate::document_ops::FormatOp::Italic(true),
                )) {
                    st.apply_effect(effect);
                }
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &UnderlineAction, cx| {
            s.update(cx, |st, cx| {
                for effect in st.execute(crate::app::command::AppCommand::ApplyFormatting(
                    crate::document_ops::FormatOp::Underline(true),
                )) {
                    st.apply_effect(effect);
                }
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ShrinkAction, cx| {
            s.update(cx, |st, cx| {
                st.shrink_text();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SuperscriptAction, cx| {
            s.update(cx, |st, cx| {
                st.superscript();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SubscriptAction, cx| {
            s.update(cx, |st, cx| {
                st.subscript();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &InsertPictureAction, cx| {
            let rx = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: None,
            });
            let s = s.clone();
            cx.spawn(async move |cx| {
                let Ok(Ok(Some(paths))) = rx.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                s.update(cx, |st, cx| {
                    let result = std::fs::read(&path)
                        .map_err(|e| format!("Couldn't read the picture: {e}"))
                        .and_then(|bytes| st.insert_picture(bytes));
                    if let Err(msg) = result {
                        st.info(msg);
                    }
                    cx.notify();
                });
            })
            .detach();
        });

        let s = state.clone();
        cx.on_action(move |_: &ClearFormattingAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ClearFormatting);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ZoomInAction, cx| {
            s.update(cx, |st, cx| {
                st.zoom_in();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ZoomOutAction, cx| {
            s.update(cx, |st, cx| {
                st.zoom_out();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ZoomResetAction, cx| {
            s.update(cx, |st, cx| {
                st.zoom_reset();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &NextTabAction, cx| {
            s.update(cx, |st, cx| {
                st.next_tab();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &PrevTabAction, cx| {
            s.update(cx, |st, cx| {
                st.prev_tab();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &PasteSmartAction, cx| {
            if let Some(item) = cx.read_from_clipboard() {
                if let Some(text) = item.text() {
                    s.update(cx, |st, cx| {
                        st.paste_text(&text);
                        cx.notify();
                    });
                }
            }
        });

        let s = state.clone();
        cx.on_action(move |_: &CondenseAction, cx| {
            s.update(cx, |st, cx| {
                st.condense_selection();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &PocketAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ApplyCardStyle(
                    CardStyleKind::Pocket,
                ));
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &HatAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ApplyCardStyle(
                    CardStyleKind::Hat,
                ));
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &BlockAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ApplyCardStyle(
                    crate::state::CardStyleKind::Block,
                ));
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &TagAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ApplyCardStyle(
                    CardStyleKind::Tag,
                ));
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &CiteAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ApplyCiteStyle);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &UndertagAction, cx| {
            s.update(cx, |st, cx| {
                st.apply_undertag_style();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &AnalyticAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ApplyAnalyticStyle);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &EmphasisAction, cx| {
            s.update(cx, |st, cx| {
                st.dispatch(crate::app::command::AppCommand::ApplyEmphasisStyle);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &HighlightAction, cx| {
            s.update(cx, |st, cx| {
                let color = st.preferences().highlight_color.clone();
                st.dispatch(crate::app::command::AppCommand::ApplyFormatting(
                    FormatOp::Highlight(Some(color)),
                ));
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SendToSpeechAction, cx| {
            s.update(cx, |st, cx| {
                st.send_to_speech(false);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SendToSpeechEndAction, cx| {
            s.update(cx, |st, cx| {
                st.send_to_speech(true);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SendToDropzoneAction, cx| {
            s.update(cx, |st, cx| {
                st.send_to_dropzone();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &AddQuickCardAction, cx| {
            s.update(cx, |st, cx| {
                st.ask_quick_card_name();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ExpandQuickCardAction, cx| {
            s.update(cx, |st, cx| {
                st.expand_quick_card();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ManageQuickCardsAction, cx| {
            let dir = s.update(cx, |st, _| st.quick_cards_dir());
            cx.open_url(&format!("file://{}", dir.display()));
        });

        // ponytail: share.tabroom has no documented upload API (Phase 12, I3);
        // open the site and the file's folder so the user drags the file in.
        let s = state.clone();
        cx.on_action(move |_: &OpenShareRoomAction, cx| {
            cx.open_url("https://share.tabroom.com");
            if let Some(dir) = s.read(cx).share_room_folder() {
                cx.open_url(&format!("file://{}", dir.display()));
            }
        });

        let s = state.clone();
        cx.on_action(move |_: &ClearDropzoneAction, cx| {
            s.update(cx, |st, cx| {
                st.clear_dropzone();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &MarkSpeechDocAction, cx| {
            s.update(cx, |st, cx| {
                st.mark_speech_doc();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &NewSpeechDocAction, cx| {
            s.update(cx, |st, cx| {
                st.ask_speech_info();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SaveSendDocAction, cx| {
            s.update(cx, |st, cx| {
                crate::main_window::spawn_copy_save(st, crate::round_files::CopyKind::Send, cx);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SaveReadDocAction, cx| {
            s.update(cx, |st, cx| {
                crate::main_window::spawn_copy_save(st, crate::round_files::CopyKind::Read, cx);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SaveMarkedCardsAction, cx| {
            s.update(cx, |st, cx| {
                crate::main_window::spawn_copy_save(st, crate::round_files::CopyKind::Marked, cx);
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &DropMarkerAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_reading_marker(&jiff::Zoned::now().strftime("%H:%M").to_string());
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ArrangeSpeechDocAction, cx| {
            s.update(cx, |st, cx| {
                st.arrange_speech_doc();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &MoveSectionToBottomAction, cx| {
            s.update(cx, |st, cx| {
                st.move_section_to_bottom();
                cx.notify();
            });
        });

        macro_rules! jump {
            ($act:ty, $lvl:expr, $fwd:expr) => {{
                let s = state.clone();
                cx.on_action(move |_: &$act, cx| {
                    s.update(cx, |st, cx| {
                        st.jump_heading($lvl, $fwd);
                        cx.notify();
                    });
                });
            }};
        }
        jump!(NextPocketAction, Some(1), true);
        jump!(PrevPocketAction, Some(1), false);
        jump!(NextHatAction, Some(2), true);
        jump!(PrevHatAction, Some(2), false);
        jump!(NextBlockAction, Some(3), true);
        jump!(PrevBlockAction, Some(3), false);
        jump!(NextTagAction, Some(4), true);
        jump!(PrevTagAction, Some(4), false);
        jump!(NextHeadingAction, None, true);
        jump!(PrevHeadingAction, None, false);

        let s = state.clone();
        cx.on_action(move |_: &DeleteHeadingAction, cx| {
            s.update(cx, |st, cx| {
                st.delete_heading();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &RecoverPreviousVersionAction, cx| {
            s.update(cx, |st, cx| {
                st.show_version_list();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ShowRecentMessagesAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_message_log();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &NumberTagsAction, cx| {
            s.update(cx, |st, cx| {
                st.number_tags();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ExtractCardAction, cx| {
            s.update(cx, |st, cx| {
                st.extract_card();
                cx.notify();
            });
        });
        let s = state.clone();
        cx.on_action(move |_: &ExtractUndertagAction, cx| {
            s.update(cx, |st, cx| {
                st.extract_undertag();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ToggleShowFormattingAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_show_formatting();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &DeleteTagsAction, cx| {
            s.update(cx, |st, cx| {
                st.delete_tags();
                cx.notify();
            });
        });

        // Opens the timer popup rather than starting the clock directly: Start
        // lives on the panel, and starting an invisible timer is not something
        // anyone can act on.
        let s = state.clone();
        cx.on_action(move |_: &StartTimerAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_timer();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &PopOutTimerAction, cx| crate::timer::Timer::pop_out(s.clone(), cx));

        let s = state.clone();
        cx.on_action(move |_: &ToggleReadModeAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_read_mode();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &OpenStatsAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_word_count();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &AutoCiteAction, cx| {
            if s.read(cx).cite_line_is_url() {
                if let Some(store) = crate::ai::store(cx) {
                    store.update(cx, |s, cx| s.run_skill_or_report("cite", cx));
                }
                return;
            }
            s.update(cx, |st, cx| {
                st.auto_cite();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &CopyPreviousCiteAction, cx| {
            s.update(cx, |st, cx| {
                st.copy_previous_cite();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &EmphasizeAcronymAction, cx| {
            s.update(cx, |st, cx| {
                st.emphasize_acronym();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &HighlightAcronymAction, cx| {
            s.update(cx, |st, cx| {
                st.highlight_acronym();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &UnderlineAcronymAction, cx| {
            s.update(cx, |st, cx| {
                st.underline_acronym();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &HighlightUnderlinedAction, cx| {
            s.update(cx, |st, cx| {
                st.highlight_underlined();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &RepairParagraphIntegrityAction, cx| {
            s.update(cx, |st, cx| {
                st.open_repair_integrity();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ToggleUnderlineModeAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_underline_mode();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &TogglePaintbrushAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_paintbrush();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &LockHighlightingAction, cx| {
            s.update(cx, |st, cx| {
                st.lock_highlighting();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ShrinkAllAction, cx| {
            s.update(cx, |st, cx| {
                st.shrink_all_cards();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &UnshrinkAllAction, cx| {
            s.update(cx, |st, cx| {
                st.unshrink_all_cards();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &SmartShrinkAction, cx| {
            s.update(cx, |st, cx| {
                st.smart_shrink_card();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &RegrowAction, cx| {
            s.update(cx, |st, cx| {
                st.regrow_card();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &ShrinkPilcrowsAction, cx| {
            s.update(cx, |st, cx| {
                st.shrink_pilcrows_target();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &PasteCondenseAction, cx| {
            if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                s.update(cx, |st, cx| {
                    st.paste_condensed(&text);
                    cx.notify();
                });
            }
        });

        let s = state.clone();
        cx.on_action(move |_: &UnderlineKeyAction, cx| {
            s.update(cx, |st, cx| {
                st.underline_key();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &CreateReferenceAction, cx| {
            s.update(cx, |st, cx| match st.create_reference() {
                Some((text, meta)) => {
                    cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, meta))
                }
                None => st.info("Put the cursor in a card that has a cite"),
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &WikifiAction, cx| {
            s.update(cx, |st, _cx| {
                let _ = st.wikify_current_tab();
            });
        });
    }
}

impl Render for MainWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        /*
         * Lays out the full application chrome:
         *
         *   ┌─────────────────────────────────────────┐
         *   │ Tab bar                                 │
         *   ├─────────────────────────────────────────┤
         *   │ Formatting ribbon (2 rows of buttons)   │
         *   ├────────────────────────────┬────────────┤
         *   │ Text editor (flex-1)       │ Sidebar    │
         *   └────────────────────────────┴────────────┘
         *
         * When settings_visible is true, SettingsModal is rendered as an absolute-
         * positioned child that overlays everything else.
         *
         * The outer container has `.relative()` so the modal's `.absolute()` is
         * scoped to this window rather than the display.
         */
        let pending_keybinds = self
            .state
            .update(cx, |state, _| state.take_pending_keybinds());
        for action in pending_keybinds {
            _window.dispatch_action(crate::keybinds::action_for(action), cx);
        }
        let ai_visible = {
            let ai = self.ai_store.read(cx);
            ai.settings.enabled && ai.visible
        };
        let ai_resize_store = self.ai_store.clone();
        let sidebar_visible = self.state.read(cx).ui().sidebar_visible;
        let read_mode = self.state.read(cx).ui().read_mode;
        let settings_visible = self.state.read(cx).ui().settings_visible;
        let pending_close = self.state.read(cx).ui().pending_close;
        let font_import_modal_open = self.state.read(cx).ui().font_import_modal_open;
        let has_recovery = !self.state.read(cx).recovery().pending_entries.is_empty();
        let welcome_visible = self.state.read(cx).ui().welcome_visible;
        let version_list = self.state.read(cx).ui().version_list.clone();
        let word_count_visible = self.state.read(cx).ui().word_count_visible;
        let timer_visible = self.state.read(cx).ui().timer.visible;
        let timer_panel_enabled = self.state.read(cx).preferences().timer_panel_enabled;
        let timer_panel_showing =
            timer_panel_enabled && self.state.read(cx).sidebar_mode() == SidebarMode::Timer;
        let split_view = self.state.read(cx).workspace().split_view;
        let split_ratio = self.state.read(cx).workspace().split_ratio;
        let sidebar_width = self.state.read(cx).sidebar_width();
        let find_bar_visible = self.state.read(cx).ui().find_bar.is_some()
            || self.state.read(cx).ui().repair_integrity.is_some();
        let command_palette_visible = self.state.read(cx).ui().command_palette.is_some();
        let notification = self
            .state
            .read(cx)
            .ui()
            .notifications
            .last()
            .cloned()
            .filter(|n| n.created_at.elapsed() < Duration::from_secs(5));
        let message_log_open = self.state.read(cx).ui().show_message_log;
        let message_log: Option<Vec<_>> = message_log_open.then(|| {
            self.state
                .read(cx)
                .ui()
                .notifications
                .iter()
                .rev()
                .take(20)
                .cloned()
                .collect()
        });
        let toast_state = self.state.clone();
        let log_state = self.state.clone();
        let p = self.state.read(cx).current_palette();

        let ctx_menu_state = self.state.clone();
        let resize_state = self.state.clone();
        let split_state = self.state.clone();
        let ai_split_store = self.ai_store.clone();
        let drag_end_state = self.state.clone();
        // The divider drag reports a window-absolute X; converting it to a
        // ratio needs the window's own width, sampled here rather than inside
        // the handler (which has no view to measure from).
        let window_width = _window.viewport_size().width.as_f32();
        div()
            // Closes the file explorer's right-click menu (found_bugs.md)
            // on any left-click elsewhere in the app — its own rows call
            // `cx.stop_propagation()` so a click inside the menu never
            // reaches here.
            // Ends a divider drag. `on_mouse_up` fires on release wherever the
            // cursor happens to be, and this root spans the window, so the flag
            // can't be stranded on — which would otherwise leave the document
            // wrapped at a stale width indefinitely.
            .on_mouse_up(MouseButton::Left, {
                let s = drag_end_state.clone();
                let ai = ai_resize_store.clone();
                move |_ev, _window, cx| {
                    s.update(cx, |st, cx| {
                        if st.end_split_drag() {
                            cx.notify();
                        }
                    });
                    ai.update(cx, |store, cx| store.finish_sidebar_resize(cx));
                }
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.blur();
                ctx_menu_state.update(cx, |s, cx| {
                    if s.ui().file_context_menu.is_some()
                        || s.ui().nav_context_menu.is_some()
                        || s.ui().editor_context_menu.is_some()
                    {
                        s.close_file_context_menu();
                        s.close_nav_context_menu();
                        s.close_editor_context_menu();
                        cx.notify();
                    }
                });
            })
            // Sidebar resize drag (FileExplorer's handle starts it via
            // `.on_drag(SidebarResizePayload, ...)`). Registered on this
            // root, window-spanning div — not on the sidebar itself, whose
            // handle is only 4px wide — so the drag keeps tracking even
            // when the cursor moves faster than the handle's own bounds.
            // Mirrors Zed's own `Workspace::on_drag_move` dock-resize
            // pattern (`workspace.rs`), the reference this was built from.
            // Split-view divider. Registered on this same window-spanning
            // root, and for the same reason as the sidebar's: a 4px handle
            // cannot track a cursor moving faster than its own width.
            .on_drag_move(move |e: &DragMoveEvent<SplitResizePayload>, _window, cx| {
                let x = e.event.position.x.as_f32();
                split_state.update(cx, |s, cx| {
                    // Measured against the editor area, which starts after the
                    // sidebar when one is showing.
                    let left = if s.ui().timer.visible
                        || (s.preferences().timer_panel_enabled
                            && s.sidebar_mode() == SidebarMode::Timer)
                    {
                        s.sidebar_width().max(280.0)
                    } else if s.ui().sidebar_visible {
                        s.sidebar_width()
                    } else {
                        0.0
                    };
                    let ai = ai_split_store.read(cx);
                    let right = if ai.settings.enabled && ai.visible {
                        ai.settings.sidebar_width
                    } else {
                        0.0
                    };
                    let width = (window_width - left - right).max(1.0);
                    let next = clamp_split_ratio((x - left) / width);
                    // Suspends the editors' full-document re-wrap for the
                    // duration of the drag — see `AppState.split_dragging`.
                    if s.update_split_drag(next) {
                        cx.notify();
                    }
                });
            })
            .on_drag_move(
                move |e: &DragMoveEvent<crate::ai::sidebar::AiResizePayload>, _window, cx| {
                    let new_width = window_width - e.event.position.x.as_f32();
                    ai_resize_store.update(cx, |store, cx| store.resize_sidebar(new_width, cx));
                },
            )
            .on_drag_move(
                move |e: &DragMoveEvent<SidebarResizePayload>, _window, cx| {
                    let new_width = clamp_sidebar_width(e.event.position.x.as_f32());
                    resize_state.update(cx, |s, cx| {
                        s.set_sidebar_width(new_width);
                        cx.notify();
                    });
                },
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.app_bg))
            // Needed so the modal overlay's `absolute` is relative to this container
            .relative()
            // ── Tab bar ────────────────────────────────────────────────────
            .child(self.tab_bar.clone())
            // ── App toolbar (Vimbatim label, sidebar toggle, placeholders) ──
            .when(!read_mode, |d| d.child(self.app_toolbar.clone()))
            // ── Formatting ribbon ──────────────────────────────────────────
            // Keep the command palette centred against the full window width.
            .child(
                div()
                    .relative()
                    .when(!read_mode, |d| d.child(self.formatting_ribbon.clone()))
                    // ── Command palette ────────────────────────────────────
                    // Hosted by this ribbon-relative wrapper: centring against the
                    // *window* is what "centred" actually means to the eye,
                    // and the editor area below is offset by the sidebar, so a
                    // palette centred there sits visibly off-centre whenever
                    // the sidebar is open. `left_0`/`right_0` here span the
                    // ribbon's own full width, so `relative(0.5)` is half the
                    // ribbon regardless of sidebar state or window size.
                    //
                    // `deferred` with a priority above the ribbon's own
                    // dropdowns (100): the palette is
                    // taller than the ribbon and deliberately overlays it,
                    // spilling down over the editor.
                    .when(command_palette_visible, |d| {
                        d.child(
                            deferred(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div().w(relative(0.5)).child(self.command_palette.clone()),
                                    ),
                            )
                            .with_priority(160),
                        )
                    }),
            )
            // ── Main content row ───────────────────────────────────────────
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    // min_h_0 is critical: without it a flex child won't respect
                    // the parent's height and will overflow.
                    .min_h_0()
                    .when(!read_mode && (sidebar_visible || timer_visible), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_none()
                                .w(px(if timer_visible || timer_panel_showing {
                                    sidebar_width.max(280.0)
                                } else {
                                    sidebar_width
                                }))
                                .min_h_0()
                                .overflow_hidden()
                                .when(timer_visible && !timer_panel_enabled, |d| {
                                    d.child(
                                        div()
                                            .id("timer-dock")
                                            .flex_shrink_0()
                                            .max_h_full()
                                            .overflow_y_scroll()
                                            .child(self.timer.clone()),
                                    )
                                })
                                .when(sidebar_visible, |d| {
                                    d.child(
                                        div().flex_1().min_h_0().child(self.file_explorer.clone()),
                                    )
                                }),
                        )
                    })
                    // The editor and the find bar share a stacking context so
                    // the bar can float over the top-left of the editor area
                    // (spec 4.6) without taking layout space from it — an
                    // inline sibling would reflow the document every time the
                    // bar opened, re-wrapping every line.
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            // Primary pane. `flex_grow` carries the ratio so
                            // the two panes always fill the row exactly, with
                            // no leftover gap to reconcile.
                            .child(
                                div()
                                    .flex()
                                    .flex_grow(if split_view { split_ratio } else { 1.0 })
                                    .flex_basis(px(0.0))
                                    .min_w_0()
                                    .min_h_0()
                                    .child(self.text_editor.clone()),
                            )
                            .when(split_view || read_mode, |d| {
                                d.when(!read_mode, |d| {
                                    d.child(
                                    div()
                                        .id("split-divider")
                                        .w(px(4.0))
                                        .h_full()
                                        .flex_none()
                                        .bg(rgb(p.border))
                                        .cursor_col_resize()
                                        .occlude()
                                        .on_drag(
                                            SplitResizePayload,
                                            |payload: &SplitResizePayload, _offset, _window, cx| {
                                                cx.new(|_| payload.clone())
                                            },
                                        ),
                                )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_grow(if read_mode { 1.0 } else { 1.0 - split_ratio })
                                        .when(read_mode, |d| {
                                            d.border_l_1().border_color(rgb(p.border))
                                        })
                                        .flex_basis(px(0.0))
                                        .min_w_0()
                                        .min_h_0()
                                        .child(self.text_editor_secondary.clone()),
                                )
                            })
                            .when(find_bar_visible, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(8.0))
                                        .right(px(8.0))
                                        .child(self.find_bar.clone()),
                                )
                            }),
                    )
                    .when(!read_mode && ai_visible, |d| {
                        d.child(self.ai_sidebar.clone())
                    }),
            )
            // ── Settings modal overlay ─────────────────────────────────────
            // Added last so it paints on top of all other children
            .when(settings_visible, |d| d.child(self.settings_modal.clone()))
            // ── Close-confirm overlay ───────────────────────────────────────
            // Mounted only while a tab-close or app-close is awaiting a
            // Save/Discard/Cancel answer; painted after the settings modal
            // so it's still on top even if somehow both were open at once.
            .when(pending_close.is_some(), |d| {
                d.child(self.close_confirm.clone())
            })
            // ── Add Font overlay ─────────────────────────────────────────────
            // Mounted from the Font Family dropdown's "+ Add Font" row or the
            // Fonts settings section; painted after close-confirm so it can
            // still be opened from within Settings.
            .when(font_import_modal_open, |d| {
                d.child(self.font_import_modal.clone())
            })
            // ── Recovery prompt overlay ─────────────────────────────────────
            // Mounted at launch when a previous session left unsaved work
            // behind. Painted last so it sits above both other modals — it
            // must be answered before anything else is usable.
            .when(welcome_visible, |d| {
                d.child(crate::recovery_prompt::welcome_modal(
                    self.state.clone(),
                    self.state.read(cx).current_palette(),
                ))
            })
            .when(has_recovery, |d| d.child(self.recovery_prompt.clone()))
            // ── Recover Previous Version list ───────────────────────────────
            // Styled like the recovery prompt; a backdrop click or Esc closes it.
            .when_some(version_list, |d, versions| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(black().opacity(0.55))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _ev, _window, cx| {
                                this.state.update(cx, |s, cx| {
                                    s.close_version_list();
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            div()
                                .id("version-list-panel")
                                .on_mouse_down(MouseButton::Left, |_ev, _window, cx| {
                                    cx.stop_propagation()
                                })
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .p(px(20.0))
                                .w(px(440.0))
                                .max_h(px(480.0))
                                .overflow_y_scroll()
                                .rounded(px(8.0))
                                .shadow_lg()
                                .bg(rgb(p.editor_bg_raised))
                                .border_1()
                                .border_color(rgb(p.border))
                                .text_color(rgb(p.text))
                                .child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .pb(px(8.0))
                                        .child("Recover Previous Version"),
                                )
                                .when(versions.is_empty(), |d| {
                                    d.child(div().text_sm().child("No saved versions yet"))
                                })
                                .children(versions.into_iter().enumerate().map(
                                    |(i, (path, _))| {
                                        let stamp =
                                            path.file_stem().unwrap_or_default().to_string_lossy();
                                        let label = crate::file_safety::version_when(&stamp);
                                        div()
                                            .id(("version-row", i))
                                            .px(px(10.0))
                                            .py(px(6.0))
                                            .rounded(px(4.0))
                                            .text_sm()
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(rgb(p.accent_muted)))
                                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                                this.state.update(cx, |s, cx| {
                                                    s.open_listed_version(&path);
                                                    cx.notify();
                                                });
                                            }))
                                            .child(label)
                                    },
                                )),
                        ),
                )
            })
            // ── Word count panel ────────────────────────────────────────────
            .when(word_count_visible, |d| d.child(self.word_count.clone()))
            // ── Recent messages log ─────────────────────────────────────────
            // Same spot as the toast, which it replaces while open.
            .when_some(message_log, |d, log| {
                d.child(
                    deferred(
                        div()
                            .absolute()
                            .bottom(px(16.0))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .on_mouse_down_out(move |_ev: &MouseDownEvent, _window, cx| {
                                        log_state.update(cx, |s, cx| {
                                            s.toggle_message_log();
                                            cx.notify();
                                        });
                                    })
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .px(px(14.0))
                                    .py(px(10.0))
                                    .bg(rgb(p.sidebar))
                                    .border_1()
                                    .border_color(rgb(p.border))
                                    .text_color(rgb(p.text))
                                    .when(log.is_empty(), |d| d.child("No recent messages"))
                                    .children(log.into_iter().map(|n| {
                                        format!(
                                            "{}s ago  {:?}  {}",
                                            n.created_at.elapsed().as_secs(),
                                            n.severity,
                                            n.message
                                        )
                                    })),
                            ),
                    )
                    .with_priority(200),
                )
            })
            .when_some(
                notification.filter(|_| !message_log_open),
                |d, notification| {
                    d.child(
                        deferred(
                            div()
                                .absolute()
                                .bottom(px(16.0))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .on_mouse_down(MouseButton::Left, move |_, _window, cx| {
                                            cx.stop_propagation();
                                            toast_state.update(cx, |s, cx| {
                                                s.toggle_message_log();
                                                cx.notify();
                                            });
                                        })
                                        .px(px(14.0))
                                        .py(px(10.0))
                                        .bg(rgb(p.sidebar))
                                        .border_1()
                                        .border_color(rgb(p.border))
                                        .text_color(rgb(p.text))
                                        .child(notification.message),
                                ),
                        )
                        .with_priority(200),
                    )
                },
            )
    }
}
