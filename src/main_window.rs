#[cfg(test)]
#[path = "main_window_tests.rs"]
mod tests;

use std::collections::HashMap;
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
    HighlightAcronymAction, HighlightAction, HighlightUnderlinedAction, InsertBlockAction,
    InsertPictureAction, ItalicAction, LockHighlightingAction, ManageQuickCardsAction,
    MarkSpeechDocAction, MoveSectionToBottomAction, MoveTabToOtherPaneAction, NewFileAction,
    NewSpeechDocAction, NewTabAction, NextBlockAction, NextHatAction, NextHeadingAction,
    NextPocketAction, NextTabAction, NextTagAction, NumberTagsAction, OpenFileAction,
    OpenFolderAction, OpenShareRoomAction, OpenStatsAction, PasteAction, PasteCondenseAction,
    PasteSmartAction, PasteWithoutFormattingAction, PocketAction, PopOutTimerAction,
    PrevBlockAction, PrevHatAction, PrevHeadingAction, PrevPocketAction, PrevTabAction,
    PrevTagAction, ReadModeKey, RecoverPreviousVersionAction, RedoAction, RefreshFileTreeAction,
    RegrowAction, ReopenClosedTabAction, RepairParagraphIntegrityAction, SaveAction, SaveAsAction,
    SaveMarkedCardsAction, SaveReadDocAction, SaveSendDocAction, SelectAllAction,
    SelectSimilarFormattingAction, SendToDropzoneAction, SendToSpeechAction, SendToSpeechEndAction,
    ShowRecentMessagesAction, ShrinkAction, ShrinkAllAction, ShrinkPilcrowsAction,
    SmartShrinkAction, StartTimerAction, SubscriptAction, SuperscriptAction,
    SwitchActivePaneAction, TagAction, TogglePaintbrushAction, ToggleReadModeAction,
    ToggleSettingsAction, ToggleShowFormattingAction, ToggleSidebarAction, ToggleSidebarModeAction,
    ToggleSplitAction, ToggleUnderlineModeAction, UnderlineAcronymAction, UnderlineAction,
    UnderlineKeyAction, UndertagAction, UndoAction, UnshrinkAllAction, WikifiAction, ZoomInAction,
    ZoomOutAction, ZoomResetAction,
};
use crate::pdf::view::PdfView;
use crate::recovery_prompt::RecoveryPrompt;
use crate::settings_modal::SettingsModal;
use crate::state::{
    clamp_sidebar_width, clamp_split_ratio, AppState, CardStyleKind, Pane, SidebarMode, TabKind,
};
use crate::tab_bar::{PaneDrag, TabBar, SPLIT_DIVIDER_W};
use crate::text_editor::TextEditor;
use crate::timer::Timer;
use crate::word_count::WordCount;

/// A separate type: GPUI routes `on_drag_move` by payload type.
#[derive(Clone)]
pub struct SplitResizePayload;

impl Render for SplitResizePayload {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The root view. Keybind actions use `App::on_action` (global): element `.on_action` only fires on
/// the focused path.
pub struct MainWindow {
    pub state: Entity<AppState>,
    tab_bar: Entity<TabBar>,
    app_toolbar: Entity<AppToolbar>,
    formatting_ribbon: Entity<FormattingRibbon>,
    text_editor: Entity<TextEditor>,
    text_editor_secondary: Entity<TextEditor>,
    /// One for each open PDF tab.
    pdf_views: HashMap<TabId, Entity<PdfView>>,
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
        // Each pane needs its own scroll handle, caches and focus.
        let text_editor_secondary =
            cx.new(|cx| TextEditor::for_pane(state.clone(), crate::state::Pane::Secondary, cx));
        // Dialogs that need an answer keep keys from the document behind them.
        {
            let s = state.clone();
            cx.intercept_keystrokes(move |event, _window, cx| {
                let st = s.read(cx);
                let closing = st.ui().pending_close.is_some();
                if !closing && !st.ui().welcome_visible && st.recovery().pending_entries.is_empty()
                {
                    return;
                }
                if closing && event.keystroke.key == "escape" {
                    s.update(cx, |st, cx| {
                        st.cancel_close();
                        cx.notify();
                    });
                }
                cx.stop_propagation();
            })
            .detach();
        }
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
        cx.observe(&ai_store, |this, ai, cx| {
            let ai = ai.read(cx);
            let (enabled, chat) = (ai.settings.enabled, ai.conversation.id.clone());
            this.state.update(cx, |s, cx| {
                if (!enabled && s.close_chat_tab()) || s.set_chat_id(&chat) {
                    cx.notify();
                }
            });
            cx.notify()
        })
        .detach();
        // The last session's chat tab.
        let chat = state.read(cx).chat_tab().map(|(_, chat)| chat.to_string());
        if let Some(chat) = chat {
            ai_store.update(cx, |ai, cx| ai.open_conversation(&chat, cx));
        }
        let file_explorer = cx.new(|cx| FileExplorer::new(state.clone(), timer.clone(), cx));
        let find_bar = cx.new(|cx| FindBarView::new(state.clone(), cx));
        let command_palette = cx.new(|cx| CommandPaletteView::new(state.clone(), cx));
        let settings_modal = cx.new(|cx| SettingsModal::new(state.clone(), cx));
        let close_confirm = cx.new(|_cx| CloseConfirm::new(state.clone()));
        let font_import_modal = cx.new(|_cx| FontImportModal::new(state.clone()));
        let recovery_prompt = cx.new(|_cx| RecoveryPrompt::new(state.clone()));
        let word_count = cx.new(|_cx| WordCount::new(state.clone()));

        // ── Crash-recovery snapshots: one task ticks every 1s and asks each tab if it is due. Weak
        // handle, so it doesn't keep AppState alive ──
        let snapshot_state = state.downgrade();
        cx.spawn(async move |_this, cx| {
            let mut tick = 0u32;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;

                // Collect under a short read; key by tab id since indices shift during the awaits.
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
                        let dropped = s.auto_open_scan();
                        if dropped.is_empty() {
                            return;
                        }
                        for path in dropped {
                            let name = path
                                .file_name()
                                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                            s.open_file_in_background(path);
                            s.info(format!("Opened {name} from the auto-open folder"));
                        }
                        cx.notify();
                    });
                }

                // Keep the panic hook's dirty-tab mirror fresh.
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
                    // `version` was captured before the write.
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

                    // Record only success, so failures retry.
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
            pdf_views: HashMap::new(),
        }
    }

    /// Takes `&mut App`: `Context::on_action` is a different, window-scoped method.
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
            // Goes through the unsaved-changes prompt.
            s.update(cx, |st, cx| {
                st.request_close_tab(st.focused_position());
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
            // Gate the handler, not the binding.
            if !s.read(cx).preferences().command_palette_enabled {
                return;
            }
            s.update(cx, |st, cx| {
                st.open_command_palette();
                cx.notify();
            });
        });

        // Works with the command palette switched off: it has its own shortcut.
        let s = state.clone();
        cx.on_action(move |_: &InsertBlockAction, cx| {
            s.update(cx, |st, cx| {
                st.open_blocks();
                cx.notify();
            });
            crate::command_palette::load_blocks(&s, cx);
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
        cx.on_action(move |_: &ToggleSplitAction, cx| {
            s.update(cx, |st, cx| {
                st.toggle_split();
                cx.notify();
            });
        });

        let s = state.clone();
        cx.on_action(move |_: &MoveTabToOtherPaneAction, cx| {
            s.update(cx, |st, cx| {
                if let Some(id) = st.pane_tab_id(st.workspace().focused_pane) {
                    st.move_to_other_pane(id);
                }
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
            let metadata = state.copy_selection_metadata();
            cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, metadata));
        });

        let s = state.clone();
        cx.on_action(move |_: &CutAction, cx| {
            let metadata = s.read(cx).copy_selection_metadata();
            let text = s.update(cx, |st, cx| {
                let result = st.cut_selection();
                if result.is_some() {
                    cx.notify();
                }
                result
            });
            if let Some(text) = text {
                cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, metadata));
            }
        });

        let s = state.clone();
        cx.on_action(move |_: &PasteAction, cx| {
            let Some(item) = cx.read_from_clipboard() else {
                return;
            };
            // Only when there's no text: Word puts a rendering of copied text beside it.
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

        // ponytail: share.tabroom has no documented upload API;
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

        // Opens the panel; Start lives there.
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
                st.wikify_current_tab();
            });
        });
    }
}

impl MainWindow {
    /// The view of whatever tab a pane shows.
    fn pane_view(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        self.pdf_views
            .retain(|&id, _| state.view_kind(id).is_some());
        let shown = state.pane_tab_id(pane);
        let shown = shown.and_then(|id| Some((id, state.view_kind(id)?.clone())));
        let Some((id, kind)) = shown else {
            let editor = match pane {
                Pane::Primary => &self.text_editor,
                Pane::Secondary => &self.text_editor_secondary,
            };
            return editor.clone().into_any_element();
        };
        let (view, focus) = match kind {
            TabKind::Pdf(_) => {
                let state = self.state.clone();
                let view = self.pdf_views.entry(id);
                let view = view.or_insert_with(|| cx.new(|cx| PdfView::new(state, id, cx)));
                let focus = view.read(cx).focus_handle().clone();
                (view.clone().into_any_element(), focus)
            }
            TabKind::Chat(_) => {
                let focus = self.ai_sidebar.read(cx).focus_handle().clone();
                (self.ai_sidebar.clone().into_any_element(), focus)
            }
        };
        // The editors do these two for themselves.
        if self
            .state
            .update(cx, |s, _| s.take_pending_editor_focus(pane))
        {
            focus.focus(window, cx);
        }
        div()
            .size_full()
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    if s.workspace().focused_pane != pane {
                        s.focus_pane(pane);
                        // The click itself decides what in the view gets the keyboard.
                        s.take_pending_editor_focus(pane);
                        cx.notify();
                    }
                });
            }))
            .child(view)
            .into_any_element()
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Lays out tab bar, ribbon, sidebar and editor, plus overlays.
        let pending_keybinds = self
            .state
            .update(cx, |state, _| state.take_pending_keybinds());
        for action in pending_keybinds {
            window.dispatch_action(crate::keybinds::action_for(action), cx);
        }
        let ai_visible = self.ai_store.read(cx).is_docked(cx);
        let ai_resize_store = self.ai_store.clone();
        let sidebar_visible = self.state.read(cx).ui().sidebar_visible;
        let read_mode = self.state.read(cx).ui().read_mode;
        // Read mode's two pages must be equally wide, in whole device pixels: any difference wraps
        // lines differently, and text goes missing between them.
        let page_w = read_mode.then(|| {
            let scale = window.scale_factor();
            px((window.viewport_size().width.as_f32() * scale / 2.0).floor() / scale)
        });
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
        let first_pane = self.pane_view(Pane::Primary, window, cx);
        let second_pane =
            (split_view || read_mode).then(|| self.pane_view(Pane::Secondary, window, cx));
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
        let window_width = window.viewport_size().width.as_f32();
        div()
            // Closes the file context menu; the root also ends a divider drag so the flag can't
            // stick.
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
            // Drag handlers sit on the window-spanning root: a 4px handle can't track a fast
            // cursor.
            .on_drag_move(move |e: &DragMoveEvent<SplitResizePayload>, _window, cx| {
                let x = e.event.position.x.as_f32();
                split_state.update(cx, |s, cx| {
                    let left = s.panes_left();
                    let right = ai_split_store.read(cx).docked_width(cx);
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
                    // ── Command palette: centred on the window; `deferred` above the ribbon
                    // dropdowns ──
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
                    // Shared stacking context so the find bar floats over the editor without
                    // reflowing it.
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            // `flex_grow` carries the split ratio.
                            .child(
                                div()
                                    .flex()
                                    .map(|d| match page_w {
                                        Some(w) => d.flex_none().w(w),
                                        None => d
                                            .flex_grow(if split_view { split_ratio } else { 1.0 })
                                            .flex_basis(px(0.0)),
                                    })
                                    .min_w_0()
                                    .min_h_0()
                                    .child(first_pane),
                            )
                            .when_some(second_pane, |d, second_pane| {
                                d.when(!read_mode, |d| {
                                    d.child(
                                    div()
                                        .id("split-divider")
                                        .w(px(SPLIT_DIVIDER_W))
                                        .h_full()
                                        .flex_none()
                                        .bg(rgb(p.border))
                                        .hover(move |s| s.bg(rgb(p.accent)))
                                        .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                                            if ev.click_count() >= 2 {
                                                this.state.update(cx, |s, cx| {
                                                    s.even_split();
                                                    cx.notify();
                                                });
                                            }
                                        }))
                                        .cursor_col_resize()
                                        // Not `occlude`: the root has to see the mouse let go.
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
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
                                        .map(|d| match page_w {
                                            Some(w) => d.flex_none().w(w),
                                            None => {
                                                d.flex_grow(1.0 - split_ratio).flex_basis(px(0.0))
                                            }
                                        })
                                        .min_w_0()
                                        .min_h_0()
                                        .child(second_pane),
                                )
                            })
                            // While a tab or file is dragged: where each pane is, or would be.
                            .when(cx.has_active_drag() && !read_mode, |d| {
                                let first = if split_view { split_ratio } else { 0.5 };
                                let zones =
                                    [(Pane::Primary, first), (Pane::Secondary, 1.0 - first)];
                                let zones = zones.map(|(pane, share)| {
                                    div()
                                        .id(("pane-drop", pane as usize))
                                        .h_full()
                                        .flex_grow(share)
                                        .flex_basis(px(0.0))
                                        .drag_over::<PaneDrag>(move |style, _, _, _| {
                                            style.bg(rgba((p.accent << 8) | 0x33))
                                        })
                                        .on_drop(cx.listener(
                                            move |this, dragged: &PaneDrag, _, cx| {
                                                dragged.drop_on_pane(pane, &this.state, cx);
                                            },
                                        ))
                                });
                                d.child(div().absolute().inset_0().flex().children(zones))
                            })
                            // Drawn over the pages: a border would make one of them narrower.
                            .when_some(page_w, |d, w| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(w)
                                        .w(px(1.0))
                                        .bg(rgb(p.border)),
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
            // ── Close-confirm overlay, above settings ──
            .when(pending_close.is_some(), |d| {
                d.child(self.close_confirm.clone())
            })
            // ── Add Font overlay, above close-confirm so it opens from Settings ──
            .when(font_import_modal_open, |d| {
                d.child(self.font_import_modal.clone())
            })
            // ── Recovery prompt overlay, above everything ──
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
