use gpui::prelude::*;
use gpui::*;

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use crate::state::{
    AppState, FileContextMenu, FileContextMenuTarget, FileNode, NavContextMenuTarget, SidebarMode,
};
use crate::theme::{radius, space, Palette};
use crate::timer::Timer;

/// Drag payload used solely to identify a sidebar-resize drag to
/// `MainWindow`'s `on_drag_move` handler (`main_window.rs`) — GPUI
/// discriminates `on_drag_move` listeners by payload type, so this carries
/// no data of its own (the live mouse position comes from the drag event
/// itself). Must implement `Render` because GPUI uses the payload as the
/// ghost view that would follow the cursor while dragging; an invisible
/// `gpui::Empty` is correct here since the resize is felt through the
/// sidebar's own width changing live, not a floating ghost — mirrors
/// `workspace::DraggedDock` in Zed's own dock-resize implementation, the
/// reference this was built from.
#[derive(Clone)]
pub struct SidebarResizePayload;

impl Render for SidebarResizePayload {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// What a Nav heading drag carries: the heading's line, and its text and
/// colours for the label that follows the cursor (GPUI renders the payload
/// itself as the drag preview).
#[derive(Clone)]
struct NavHeadingDrag {
    line_idx: usize,
    text: SharedString,
    palette: Palette,
}

impl Render for NavHeadingDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div()
            .px(px(space::SM))
            .py(px(space::XXS))
            .rounded(px(radius::SM))
            .bg(rgb(p.editor_bg_raised))
            .border_1()
            .border_color(rgb(p.accent))
            .text_sm()
            .text_color(rgb(p.text))
            .child(self.text.clone())
    }
}

/// The collapsible file explorer sidebar shown on the left side of the window.
///
/// Has two modes (`AppState.sidebar_mode`), toggled by the Files/Nav button
/// pair in its own header or the ribbon's Nav button:
///   • Files (default): a recursive tree of directories and .docx files
///     rooted at the working directory. Double-clicking a file opens it in
///     a new tab.
///   • Nav: an outline of the active tab's Pocket/Hat/Block/Tag headings,
///     nested by type. Clicking one jumps the editor to that line.
///
/// Width is `AppState.sidebar_width`, changeable by dragging the resize
/// handle on its right edge (`render`, bottom).
pub struct FileExplorer {
    state: Entity<AppState>,
    timer: Entity<Timer>,
    /// Line indices (into the active tab's content) of Nav headings the
    /// user has collapsed, hiding their nested headings. View-only UI
    /// state — unlike the file tree's own expand/collapse (`FileNode::Dir.
    /// expanded`, stored in `AppState` since file-tree structure is itself
    /// shared app state), nothing else needs to know or persist this, so it
    /// lives here rather than being threaded through `AppState`. Cleared
    /// implicitly by nothing — collapsed state for a line index survives
    /// edits elsewhere in the document, same as the file tree's `expanded`
    /// flags survive unrelated file operations.
    nav_collapsed: HashSet<usize>,
    /// Nav's "Show Heading Level 1–4" filter: `Some(n)` hides every heading
    /// deeper than `n` from the outline (the document itself is untouched).
    ///
    /// A *filter applied before* `build_nav_entries`, deliberately not a bulk
    /// write into `nav_collapsed`: that function derives `has_children` from
    /// the immediately-following heading alone, so a collapsed heading whose
    /// next neighbour isn't deeper arms no skip at all and its descendants
    /// leak back into view (`Pocket(1), Block(3), Hat(2)` at level 2 would
    /// still show the Block). Filtering is correct by construction, and the
    /// two mechanisms stay independent — per-heading arrows keep working
    /// inside whatever the filter left visible.
    nav_max_level: Option<u8>,
    /// Claims keyboard focus for the context menu's inline rename input so
    /// its `on_key_down` actually receives keystrokes. Same
    /// `focus_handle`/`track_focus`/`on_key_down` trio `tab_bar.rs` uses for
    /// its own inline tab rename — see `handle_rename_key`.
    rename_focus: FocusHandle,
    /// Nav search (E11): the query typed above the outline, the "in text"
    /// toggle (also match inside each section), and the input's focus.
    nav_query: String,
    nav_search_text: bool,
    nav_focus: FocusHandle,
    /// The tab the query was typed against; switching tabs clears it.
    nav_query_tab: Option<crate::document::TabId>,
    /// Nav multi-select (E12): Shift/Ctrl-clicked heading lines, the
    /// Shift-click anchor, and the (tab, content_version) they were picked
    /// at. Any edit or tab switch clears them.
    nav_selected: BTreeSet<usize>,
    nav_anchor: Option<usize>,
    nav_selected_at: Option<(crate::document::TabId, u64)>,
}

impl FileExplorer {
    pub fn new(state: Entity<AppState>, timer: Entity<Timer>, cx: &mut Context<Self>) -> Self {
        /*
         * Constructs the FileExplorer. File tree data lives in AppState so that
         * the rest of the app can react to file changes without querying the
         * sidebar directly. Takes `cx` (like `TabBar::new`) only to mint its
         * own `rename_focus` handle up front.
         */
        FileExplorer {
            state,
            timer,
            nav_collapsed: HashSet::new(),
            nav_max_level: None,
            rename_focus: cx.focus_handle(),
            nav_query: String::new(),
            nav_search_text: false,
            nav_focus: cx.focus_handle(),
            nav_query_tab: None,
            nav_selected: BTreeSet::new(),
            nav_anchor: None,
            nav_selected_at: None,
        }
    }

    /// Key handler for the context menu's rename input. Byte-for-byte the
    /// same little state machine `tab_bar.rs::handle_rename_key` runs
    /// (Escape cancels, Enter commits, Backspace pops, everything else
    /// resolves to a literal through `vim_find_target_char` so shifted
    /// punctuation behaves) — the buffer just lives in `FileContextMenu`
    /// instead of on the view, since the menu owns its own mode.
    fn handle_rename_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        self.state.update(cx, |s, cx| {
            let Some(menu) = s.file_context_menu_mut() else {
                return;
            };
            let Some(buffer) = menu.rename_buffer.as_mut() else {
                return;
            };
            match ks.key.as_str() {
                "escape" => s.close_file_context_menu(),
                "enter" => {
                    let new_name = std::mem::take(buffer);
                    let target = menu.target.clone();
                    s.close_file_context_menu();
                    if let FileContextMenuTarget::File(old) | FileContextMenuTarget::Dir(old) =
                        target
                    {
                        if let Err(e) = s.rename_path(&old, &new_name) {
                            let message = format!("Rename failed: {e}");
                            crate::state::log_line(&format!("[FileExplorer] {message}"));
                            s.apply_effect(crate::app::command::AppEffect::ShowError(message));
                        }
                    }
                }
                "backspace" => {
                    buffer.pop();
                }
                _ => {
                    if let Some(c) = crate::state::vim_find_target_char(
                        &ks.key,
                        ks.modifiers.shift,
                        ks.key_char.as_deref(),
                    ) {
                        buffer.push(c);
                    }
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Key handler for the nav search input, the same state machine as
    /// `handle_rename_key`: Escape clears, Backspace pops, the rest types.
    fn handle_nav_search_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        match ks.key.as_str() {
            "escape" => self.nav_query.clear(),
            "backspace" => {
                self.nav_query.pop();
            }
            _ => {
                if let Some(c) = crate::state::vim_find_target_char(
                    &ks.key,
                    ks.modifiers.shift,
                    ks.key_char.as_deref(),
                ) {
                    self.nav_query.push(c);
                }
            }
        }
        cx.notify();
    }

    /// One clickable row in either right-click menu — the shape every item in
    /// `render_context_menu`/`render_nav_context_menu` had been spelling out
    /// by hand. `danger` swaps the text for the destructive red the Delete
    /// item already used.
    fn menu_item(
        id: &'static str,
        label: impl Into<SharedString>,
        danger: bool,
        p: Palette,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .h(px(26.0))
            .px(px(space::SM))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_sm()
            .when(danger, |d| {
                d.text_color(rgb(0xf14c4c))
                    .hover(move |s| s.bg(rgba(0xf14c4c33)))
            })
            .when(!danger, |d| {
                d.text_color(rgb(p.text))
                    .hover(move |s| s.bg(rgb(p.chrome_hover)))
            })
            .on_click(on_click)
            .child(label.into())
    }

    /// A hairline between groups of menu items.
    fn menu_separator(p: Palette) -> impl IntoElement {
        div().h(px(1.0)).my(px(space::XXS)).bg(rgb(p.border_subtle))
    }

    fn create_new_file(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        /*
         * Creates a new blank .docx file in the working directory via
         * `AppState::create_new_docx_in`, shared with the right-click
         * menu's "New File" (which targets wherever was clicked instead of
         * always the tree's root).
         *
         * In a future iteration this should open a modal asking for a custom name
         * rather than auto-generating one.
         */
        let dir = self.state.read(cx).workspace().working_directory.clone();
        self.state.update(cx, |s, cx| {
            if let Err(e) = s.create_new_docx_in(&dir) {
                let message = format!("Failed to create a file in {}: {e}", dir.display());
                crate::state::log_line(&format!("[FileExplorer] {message}"));
                s.apply_effect(crate::app::command::AppEffect::ShowError(message));
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Recursively renders a single FileNode and (if expanded) its children.
    ///
    /// Returns `AnyElement` so the two arms of the match can have different
    /// concrete element types (`Div` vs `Stateful<Div>`) while still unifying
    /// into a single return type for Rust's type checker.
    fn render_node(
        node: &FileNode,
        depth: usize,
        active_path: &Option<PathBuf>,
        p: Palette,
        state_handle: &Entity<AppState>,
        _cx: &mut Context<FileExplorer>,
    ) -> AnyElement {
        /*
         * Renders one row in the tree:
         *   • Directory → shows a chevron that toggles expand/collapse on click
         *   • File      → opens the file on double-click (click_count == 2)
         *
         * Indentation is achieved with left-padding proportional to `depth`.
         * IDs are derived from the filesystem path so they are stable across renders.
         */
        let indent = px((depth * 16) as f32);

        match node {
            FileNode::Dir {
                name,
                path,
                children,
                expanded,
            } => {
                let path_clone = path.clone();
                let state_clone = state_handle.clone();
                let path_for_ctx = path.clone();
                let state_for_ctx = state_handle.clone();
                let children_snap = children.clone();
                let is_expanded = *expanded;
                let dir_name = name.clone();
                // Use path string as a unique element ID for this directory
                let dir_row_id = ElementId::from(path.to_string_lossy().into_owned());

                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(dir_row_id)
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .min_h(px(24.0))
                            .pl(indent)
                            .pr(px(space::SM))
                            .cursor_pointer()
                            .text_sm()
                            .text_color(rgb(p.text))
                            .border_l_2()
                            .border_color(rgb(p.sidebar))
                            .hover(move |s| s.bg(rgb(p.chrome_hover)))
                            .active(move |s| s.bg(rgb(p.chrome_active)))
                            .on_click(move |_ev, _window, cx| {
                                let p = path_clone.clone();
                                state_clone.update(cx, |s, cx| {
                                    s.toggle_directory_expanded(&p);
                                    cx.notify();
                                });
                            })
                            // Right-click: open the context menu targeting
                            // this directory ("New File" creates inside it).
                            // stop_propagation so the sidebar body's own
                            // Background right-click handler doesn't also fire.
                            .on_mouse_down(MouseButton::Right, move |ev, _window, cx| {
                                cx.stop_propagation();
                                let position = (ev.position.x.as_f32(), ev.position.y.as_f32());
                                let target = FileContextMenuTarget::Dir(path_for_ctx.clone());
                                state_for_ctx.update(cx, |s, cx| {
                                    s.open_file_context_menu(position, target);
                                    cx.notify();
                                });
                            })
                            .child(
                                crate::icons::icon(
                                    if is_expanded {
                                        crate::icons::Icon::DisclosureExpanded
                                    } else {
                                        crate::icons::Icon::DisclosureCollapsed
                                    },
                                    p.text_muted,
                                    14.0,
                                )
                                .flex_none(),
                            )
                            .child(
                                crate::icons::icon(
                                    if is_expanded {
                                        crate::icons::Icon::FolderOpen
                                    } else {
                                        crate::icons::Icon::Folder
                                    },
                                    p.text_muted,
                                    14.0,
                                )
                                .flex_none(),
                            )
                            .child(div().flex_1().min_w_0().line_clamp(2).child(dir_name)),
                    )
                    // Recursively render children when the directory is expanded
                    .when(is_expanded, |d| {
                        d.children(children_snap.iter().map(|child| {
                            Self::render_node(child, depth + 1, active_path, p, state_handle, _cx)
                        }))
                    })
                    .into_any_element()
            }

            FileNode::File { name, path } => {
                let is_active = active_path.as_ref().is_some_and(|active| active == path);
                let path_clone = path.clone();
                let state_clone = state_handle.clone();
                let path_for_ctx = path.clone();
                let state_for_ctx = state_handle.clone();
                let file_name = name.clone();
                // Use path string as a unique element ID for this file row
                let file_id = ElementId::from(path.to_string_lossy().into_owned());

                div()
                    .id(file_id)
                    .flex()
                    .flex_row()
                    .items_center()
                    .min_h(px(24.0))
                    .pl(indent)
                    .pr(px(space::SM))
                    .cursor_pointer()
                    .text_sm()
                    .text_color(if is_active {
                        rgb(p.text)
                    } else {
                        rgb(p.text_muted)
                    })
                    .bg(if is_active {
                        rgb(p.selection)
                    } else {
                        rgb(p.sidebar)
                    })
                    .border_l_2()
                    .border_color(if is_active {
                        rgb(p.accent)
                    } else {
                        rgb(p.sidebar)
                    })
                    .hover(move |s| s.bg(rgb(p.chrome_hover)))
                    .active(move |s| s.bg(rgb(p.chrome_active)))
                    // Open on double-click; single click is for selection (future)
                    .on_click(move |ev, _window, cx| {
                        if ev.click_count() >= 2 {
                            let path: PathBuf = path_clone.clone();
                            let load_path = path.clone();
                            let state = state_clone.clone();
                            cx.spawn(async move |cx| {
                                use crate::app::repository::DocumentRepository;
                                let result = cx
                                    .background_executor()
                                    .spawn(async move {
                                        crate::app::store::DocumentStore.load_document(&load_path)
                                    })
                                    .await;
                                state.update(cx, |s, cx| {
                                    s.complete_open_file(path, result);
                                    cx.notify();
                                });
                            })
                            .detach();
                        }
                    })
                    // Right-click: open the context menu targeting this
                    // file ("Delete" acts on it; "New File" creates
                    // alongside it, in its parent directory).
                    // stop_propagation so the sidebar body's own Background
                    // right-click handler doesn't also fire.
                    .on_mouse_down(MouseButton::Right, move |ev, _window, cx| {
                        cx.stop_propagation();
                        let position = (ev.position.x.as_f32(), ev.position.y.as_f32());
                        let target = FileContextMenuTarget::File(path_for_ctx.clone());
                        state_for_ctx.update(cx, |s, cx| {
                            s.open_file_context_menu(position, target);
                            cx.notify();
                        });
                    })
                    .child(div().w(px(28.0)).child(crate::icons::icon(
                        crate::icons::Icon::FileDocx,
                        if is_active { p.text } else { p.text_muted },
                        14.0,
                    )))
                    .child(div().flex_1().min_w_0().line_clamp(2).child(file_name))
                    .into_any_element()
            }
        }
    }

    /// Renders the file explorer's right-click menu (`AppState.file_context_menu`,
    /// found_bugs.md's Forgotten Implicit Feature) as a floating panel pinned
    /// to the click position via GPUI's `anchored()` (window-relative
    /// coordinates, matching `MouseDownEvent.position`) wrapped in
    /// `deferred()` so it paints above the file tree regardless of where it
    /// sits in the element tree — the same two primitives Zed's own
    /// context menus are built on.
    ///
    /// Three states, checked in that order:
    ///   • "Delete <name>? Confirm / Cancel" once "Delete" has been clicked
    ///     once (`FileContextMenu.confirming_delete`) — a real filesystem
    ///     delete has no undo, so it isn't one click.
    ///   • the rename input, once "Rename" has been clicked
    ///     (`FileContextMenu.rename_buffer`).
    ///   • otherwise the item list, whose contents depend on the target:
    ///     open/duplicate/copy/rename/delete for a File, open-all/paste for a
    ///     Dir, create-only for Background. "Delete" is File-only —
    ///     deleting a whole directory tree needs stronger confirmation than
    ///     this menu offers.
    fn render_context_menu(
        menu: FileContextMenu,
        has_copied_file: bool,
        pending_cut: bool,
        rename_focus: &FocusHandle,
        p: Palette,
        state_handle: &Entity<AppState>,
        cx: &mut Context<FileExplorer>,
    ) -> AnyElement {
        let (x, y) = menu.position;
        // Clicking "Rename" has to claim focus from inside a plain (non-
        // listener) click closure, which only gets `&mut App` — so the handle
        // is cloned up front rather than reached for through `cx`.
        let rename_focus_for_click = rename_focus.clone();

        let panel = if menu.confirming_delete {
            let display_name = match &menu.target {
                FileContextMenuTarget::File(path) => path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("this file")
                    .to_string(),
                _ => "this file".to_string(),
            };
            let cancel_state = state_handle.clone();
            let confirm_state = state_handle.clone();

            div()
                .flex()
                .flex_col()
                .gap(px(space::XS))
                .w(px(220.0))
                .bg(rgb(p.chrome))
                .border_1()
                .border_color(rgb(p.border))
                .rounded(px(radius::MD))
                .shadow_lg()
                .p(px(space::SM))
                .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                .child(div().text_sm().text_color(rgb(p.text)).child(format!(
                    "Delete \"{}\"? This can't be undone.",
                    display_name
                )))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(space::XS))
                        .child(
                            div()
                                .id("ctx-menu-cancel")
                                .flex_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .h(px(26.0))
                                .rounded(px(radius::MD))
                                .cursor_pointer()
                                .text_sm()
                                .text_color(rgb(p.text_muted))
                                .border_1()
                                .border_color(rgb(p.border_subtle))
                                .hover(move |s| s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text)))
                                .on_click(move |_ev, _window, cx| {
                                    cancel_state.update(cx, |s, cx| {
                                        s.close_file_context_menu();
                                        cx.notify();
                                    });
                                })
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("ctx-menu-confirm-delete")
                                .flex_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .h(px(26.0))
                                .rounded(px(radius::MD))
                                .cursor_pointer()
                                .text_sm()
                                .text_color(rgb(0xf14c4c))
                                .border_1()
                                .border_color(rgb(0xf14c4c))
                                .hover(move |s| s.bg(rgba(0xf14c4c33)))
                                .on_click(move |_ev, _window, cx| {
                                    confirm_state.update(cx, |s, cx| {
                                        if let Err(e) = s.confirm_context_menu_delete() {
                                            let message = format!("Delete failed: {e}");
                                            crate::state::log_line(&format!(
                                                "[FileExplorer] {message}"
                                            ));
                                            s.apply_effect(
                                                crate::app::command::AppEffect::ShowError(message),
                                            );
                                        }
                                        cx.notify();
                                    });
                                })
                                .child("Delete"),
                        ),
                )
                .into_any_element()
        } else if let Some(buffer) = menu.rename_buffer.clone() {
            // Rename mode. `stop_propagation` on left mouse-down is
            // load-bearing here, not just tidiness: `main_window.rs`'s root
            // handler calls `window.blur()` on every click that reaches it,
            // which would drop `rename_focus` and stop the input receiving
            // keystrokes after the very first click inside it.
            div()
                .flex()
                .flex_col()
                .gap(px(space::XS))
                .w(px(220.0))
                .bg(rgb(p.chrome))
                .border_1()
                .border_color(rgb(p.border))
                .rounded(px(radius::MD))
                .shadow_lg()
                .p(px(space::SM))
                .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.text_muted))
                        .child("Rename to (Enter to confirm)"),
                )
                .child(
                    div()
                        .id("ctx-menu-rename-input")
                        .track_focus(rename_focus)
                        .on_key_down(cx.listener(Self::handle_rename_key))
                        .h(px(26.0))
                        .px(px(space::XS))
                        .flex()
                        .items_center()
                        .rounded(px(radius::SM))
                        .bg(rgb(p.editor_bg))
                        .border_1()
                        .border_color(rgb(p.accent_muted))
                        .text_sm()
                        .text_color(rgb(p.text))
                        .truncate()
                        // Trailing "▏" as a text-cursor stand-in, same as the
                        // tab-bar rename input's.
                        .child(format!("{buffer}\u{258f}")),
                )
                .into_any_element()
        } else {
            let is_file = matches!(menu.target, FileContextMenuTarget::File(_));
            let file_path = match &menu.target {
                FileContextMenuTarget::File(p) => Some(p.clone()),
                _ => None,
            };
            let dir_path = match &menu.target {
                FileContextMenuTarget::Dir(p) => Some(p.clone()),
                _ => None,
            };
            // "Paste File" only appears once "Copy File" has put something on
            // the (in-memory) clipboard — an always-visible dead item would be
            // worse than no item. `dir_path` is already `None` for anything
            // but a folder, so that half needs no separate check.
            let can_paste = has_copied_file;

            // Every item closes the menu as part of its own state update:
            // several of these (`create_file_at_context_menu_location`,
            // `confirm_context_menu_delete`) already `take()` the menu
            // themselves, and the rest call `close_file_context_menu`
            // explicitly, so no item leaves a stale panel behind.
            div()
                .flex()
                .flex_col()
                .w(px(200.0))
                .bg(rgb(p.chrome))
                .border_1()
                .border_color(rgb(p.border))
                .rounded(px(radius::MD))
                .shadow_lg()
                .py(px(space::XXS))
                .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
                // ── File-only: the three "open it where?" variants ──────────
                .when_some(file_path.clone(), |d, path| {
                    let (new_tab, current_tab, side_pane) = (
                        state_handle.clone(),
                        state_handle.clone(),
                        state_handle.clone(),
                    );
                    let (p1, p2, p3) = (path.clone(), path.clone(), path);
                    d.child(Self::menu_item(
                        "ctx-open-new-tab",
                        "Open in New Tab",
                        false,
                        p,
                        move |_, _, cx| {
                            let path = p1.clone();
                            new_tab.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                let effects =
                                    s.execute(crate::app::command::AppCommand::OpenFileAt(path));
                                crate::main_window::MainWindow::handle_app_effects(
                                    new_tab.clone(),
                                    effects,
                                    cx,
                                );
                                cx.notify();
                            });
                        },
                    ))
                    .child(Self::menu_item(
                        "ctx-open-current-tab",
                        "Open in Current Tab",
                        false,
                        p,
                        move |_, _, cx| {
                            let path = p2.clone();
                            current_tab.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                let effects = s.execute(
                                    crate::app::command::AppCommand::OpenFileInCurrentTab(path),
                                );
                                crate::main_window::MainWindow::handle_app_effects(
                                    current_tab.clone(),
                                    effects,
                                    cx,
                                );
                                cx.notify();
                            });
                        },
                    ))
                    .child(Self::menu_item(
                        "ctx-open-side-pane",
                        "Open in Side Pane",
                        false,
                        p,
                        move |_, _, cx| {
                            let path = p3.clone();
                            let load_path = path.clone();
                            let state = side_pane.clone();
                            side_pane.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                s.open_split();
                                cx.notify();
                            });
                            cx.spawn(async move |cx| {
                                use crate::app::repository::DocumentRepository;
                                let result = cx
                                    .background_executor()
                                    .spawn(async move {
                                        crate::app::store::DocumentStore.load_document(&load_path)
                                    })
                                    .await;
                                state.update(cx, |s, cx| {
                                    s.complete_open_file(path, result);
                                    cx.notify();
                                });
                            })
                            .detach();
                        },
                    ))
                    .child(Self::menu_separator(p))
                })
                // ── Dir-only: open everything inside it / cut / rename it ───
                .when_some(dir_path.clone(), |d, path| {
                    let open_all = state_handle.clone();
                    let rename = state_handle.clone();
                    let cut = state_handle.clone();
                    let rename_focus_for_dir_click = rename_focus_for_click.clone();
                    let (p1, p2, p3) = (path.clone(), path.clone(), path);
                    // Seed with the folder's full name — unlike a file, a
                    // folder has no extension for `rename_path` to re-apply,
                    // so there's nothing to strip off first.
                    let dir_name = p2
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default()
                        .to_string();
                    d.child(Self::menu_item(
                        "ctx-open-all",
                        "Open All Files in New Tabs",
                        false,
                        p,
                        move |_, _, cx| {
                            let dir = p1.clone();
                            let state = open_all.clone();
                            open_all.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                cx.notify();
                            });
                            cx.spawn(async move |cx| {
                                use crate::app::repository::{
                                    DocumentRepository, WorkspaceRepository,
                                };
                                let loaded = cx
                                    .background_executor()
                                    .spawn(async move {
                                        crate::app::store::WorkspaceFs
                                            .scan_directory(&dir)
                                            .unwrap_or_default()
                                            .into_iter()
                                            .filter_map(|node| match node {
                                                crate::state::FileNode::File { path, .. } => {
                                                    Some(path)
                                                }
                                                crate::state::FileNode::Dir { .. } => None,
                                            })
                                            .map(|path| {
                                                let result = crate::app::store::DocumentStore
                                                    .load_document(&path);
                                                (path, result)
                                            })
                                            .collect::<Vec<_>>()
                                    })
                                    .await;
                                state.update(cx, |s, cx| {
                                    for (path, result) in loaded {
                                        s.complete_open_file(path, result);
                                    }
                                    cx.notify();
                                });
                            })
                            .detach();
                        },
                    ))
                    .child(Self::menu_item(
                        "ctx-cut-dir",
                        "Cut Folder",
                        false,
                        p,
                        move |_, _, cx| {
                            cut.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                s.cut_file(p3.clone());
                                cx.notify();
                            });
                        },
                    ))
                    .child(Self::menu_item(
                        "ctx-rename-dir",
                        "Rename",
                        false,
                        p,
                        move |_, window, cx| {
                            rename.update(cx, |s, cx| {
                                if let Some(menu) = s.file_context_menu_mut() {
                                    menu.rename_buffer = Some(dir_name.clone());
                                }
                                cx.notify();
                            });
                            rename_focus_for_dir_click.focus(window, cx);
                        },
                    ))
                    .child(Self::menu_separator(p))
                })
                // ── File-only: duplicate / copy / cut / rename ─────────────
                .when_some(file_path, |d, path| {
                    let (dup, copy, cut, rename) = (
                        state_handle.clone(),
                        state_handle.clone(),
                        state_handle.clone(),
                        state_handle.clone(),
                    );
                    let (p1, p2, p3) = (path.clone(), path.clone(), path.clone());
                    // Seed the rename buffer with the stem, not the full file
                    // name — `rename_path` re-applies `.docx` via
                    // `with_docx_extension`, so the extension is never the
                    // user's to retype (or to accidentally delete).
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_string();
                    d.child(Self::menu_item(
                        "ctx-duplicate",
                        "Duplicate File",
                        false,
                        p,
                        move |_, _, cx| {
                            dup.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                if let Err(e) = s.duplicate_file(&p1) {
                                    let message = format!("Duplicate failed: {e}");
                                    crate::state::log_line(&format!("[FileExplorer] {message}"));
                                    s.apply_effect(crate::app::command::AppEffect::ShowError(
                                        message,
                                    ));
                                }
                                cx.notify();
                            });
                        },
                    ))
                    .child(Self::menu_item(
                        "ctx-copy-file",
                        "Copy File",
                        false,
                        p,
                        move |_, _, cx| {
                            copy.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                s.copy_file(p2.clone());
                                cx.notify();
                            });
                        },
                    ))
                    .child(Self::menu_item(
                        "ctx-cut-file",
                        "Cut File",
                        false,
                        p,
                        move |_, _, cx| {
                            cut.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                s.cut_file(p3.clone());
                                cx.notify();
                            });
                        },
                    ))
                    .child(Self::menu_item(
                        "ctx-rename",
                        "Rename",
                        false,
                        p,
                        move |_, window, cx| {
                            rename.update(cx, |s, cx| {
                                if let Some(menu) = s.file_context_menu_mut() {
                                    menu.rename_buffer = Some(stem.clone());
                                }
                                cx.notify();
                            });
                            rename_focus_for_click.focus(window, cx);
                        },
                    ))
                    .child(Self::menu_separator(p))
                })
                // ── Paste (folders only, and only with something on the
                // file clipboard). Labelled for what the pending entry
                // actually is: a cut moves the original, a copy duplicates
                // it, and the two are easy to mistake once the menu is open.
                .when_some(dir_path.filter(|_| can_paste), |d, path| {
                    let paste = state_handle.clone();
                    let label = if pending_cut {
                        "Move Here"
                    } else {
                        "Paste File"
                    };
                    d.child(Self::menu_item(
                        "ctx-paste-file",
                        label,
                        false,
                        p,
                        move |_, _, cx| {
                            paste.update(cx, |s, cx| {
                                s.close_file_context_menu();
                                if let Err(e) = s.paste_file_into(&path) {
                                    let message = format!("Paste failed: {e}");
                                    crate::state::log_line(&format!("[FileExplorer] {message}"));
                                    s.apply_effect(crate::app::command::AppEffect::ShowError(
                                        message,
                                    ));
                                }
                                cx.notify();
                            });
                        },
                    ))
                })
                // ── Create, on every target ────────────────────────────────
                .child({
                    let new_file_state = state_handle.clone();
                    Self::menu_item(
                        "ctx-menu-new-file",
                        "New File",
                        false,
                        p,
                        move |_, _, cx| {
                            new_file_state.update(cx, |s, cx| {
                                if let Err(e) = s.create_file_at_context_menu_location() {
                                    let message = format!("Failed to create file: {e}");
                                    crate::state::log_line(&format!("[FileExplorer] {message}"));
                                    s.apply_effect(crate::app::command::AppEffect::ShowError(
                                        message,
                                    ));
                                }
                                cx.notify();
                            });
                        },
                    )
                })
                .child({
                    // Same "where did the click land?" resolution "New File"
                    // uses: inside a folder, beside a file, or at the tree root.
                    let new_folder_state = state_handle.clone();
                    Self::menu_item("ctx-new-folder", "New Folder", false, p, move |_, _, cx| {
                        new_folder_state.update(cx, |s, cx| {
                            let dir = match s.take_file_context_menu().map(|m| m.target) {
                                Some(FileContextMenuTarget::File(path)) => path
                                    .parent()
                                    .map(|p| p.to_path_buf())
                                    .unwrap_or_else(|| s.workspace().working_directory.clone()),
                                Some(FileContextMenuTarget::Dir(path)) => path,
                                _ => s.workspace().working_directory.clone(),
                            };
                            if let Err(e) = s.create_new_folder_in(&dir) {
                                let message = format!("Failed to create folder: {e}");
                                crate::state::log_line(&format!("[FileExplorer] {message}"));
                                s.apply_effect(crate::app::command::AppEffect::ShowError(message));
                            }
                            cx.notify();
                        });
                    })
                })
                .when(is_file, |d| {
                    let delete_state = state_handle.clone();
                    d.child(Self::menu_separator(p)).child(Self::menu_item(
                        "ctx-menu-delete",
                        "Delete",
                        true,
                        p,
                        move |_, _, cx| {
                            delete_state.update(cx, |s, cx| {
                                s.request_context_menu_delete_confirmation();
                                cx.notify();
                            });
                        },
                    ))
                })
                .into_any_element()
        };

        // The root-level dismiss handler in main_window.rs never sees editor
        // clicks — text_editor.rs stops propagation on its own mouse-down.
        // `on_mouse_down_out` is dispatched in the capture phase, so it fires
        // regardless of who stops the bubble phase later. Wrapping here covers
        // both panel branches with one handler.
        let dismiss_state = state_handle.clone();
        deferred(
            anchored()
                .position(point(px(x), px(y)))
                .snap_to_window()
                .child(
                    div()
                        .id("file-context-menu-dismiss")
                        .on_mouse_down_out(move |_ev: &MouseDownEvent, _window, cx| {
                            dismiss_state.update(cx, |s, cx| {
                                if s.ui().file_context_menu.is_some() {
                                    s.close_file_context_menu();
                                    cx.notify();
                                }
                            });
                        })
                        .child(panel),
                ),
        )
        .with_priority(1)
        .into_any_element()
    }

    /// Nav mode's right-click menu. Same `deferred(anchored(...))` +
    /// `on_mouse_down_out` construction as the file tree's, since both float
    /// over the same sidebar.
    ///
    /// On a heading: Select / Copy / Cut / Delete "Heading and Contents", all
    /// four built on the single `select_heading_and_contents` +
    /// existing-operation pairing (see `AppState::heading_contents_range`) —
    /// Copy and Cut then dispatch the app's own `CopyAction`/`CutAction`, so
    /// they get the rich-clipboard encoding rather than a second, plainer
    /// copy path. Those actions are registered on `App` (globally, in
    /// `main_window.rs`), so dispatching them from the sidebar works without
    /// the editor holding focus.
    ///
    /// Always: the four "Show Heading Level N" rows, which set the view-only
    /// `nav_max_level` filter (clicking the active level clears it).
    fn render_nav_context_menu(
        menu: crate::state::NavContextMenu,
        multi: Option<Vec<usize>>,
        p: Palette,
        state_handle: &Entity<AppState>,
        cx: &mut Context<FileExplorer>,
    ) -> AnyElement {
        let (x, y) = menu.position;
        let heading_line = match menu.target {
            NavContextMenuTarget::Heading(line) => Some(line),
            NavContextMenuTarget::Background => None,
        }
        .filter(|_| multi.is_none());

        let panel = div()
            .flex()
            .flex_col()
            .w(px(220.0))
            .bg(rgb(p.chrome))
            .border_1()
            .border_color(rgb(p.border))
            .rounded(px(radius::MD))
            .shadow_lg()
            .py(px(space::XXS))
            .on_mouse_down(MouseButton::Left, |_ev, _window, cx| cx.stop_propagation())
            .when_some(heading_line, |d, line| {
                let (sel, copy, cut, del) = (
                    state_handle.clone(),
                    state_handle.clone(),
                    state_handle.clone(),
                    state_handle.clone(),
                );
                d.child(Self::menu_item(
                    "nav-ctx-select",
                    "Select Heading and Contents",
                    false,
                    p,
                    move |_, _, cx| {
                        sel.update(cx, |s, cx| {
                            s.close_nav_context_menu();
                            s.select_heading_and_contents(line);
                            cx.notify();
                        });
                    },
                ))
                .child(Self::menu_item(
                    "nav-ctx-copy",
                    "Copy Heading and Contents",
                    false,
                    p,
                    move |_, window, cx| {
                        copy.update(cx, |s, cx| {
                            s.close_nav_context_menu();
                            s.select_heading_and_contents(line);
                            cx.notify();
                        });
                        window.dispatch_action(Box::new(crate::keybinds::CopyAction), cx);
                    },
                ))
                .child(Self::menu_item(
                    "nav-ctx-cut",
                    "Cut Heading and Contents",
                    false,
                    p,
                    move |_, window, cx| {
                        cut.update(cx, |s, cx| {
                            s.close_nav_context_menu();
                            s.select_heading_and_contents(line);
                            cx.notify();
                        });
                        window.dispatch_action(Box::new(crate::keybinds::CutAction), cx);
                    },
                ))
                .child(Self::menu_item(
                    "nav-ctx-delete",
                    "Delete Heading and Contents",
                    true,
                    p,
                    move |_, _, cx| {
                        del.update(cx, |s, cx| {
                            s.close_nav_context_menu();
                            s.select_heading_and_contents(line);
                            // Pushes its own undo snapshot — a section delete can
                            // be large, and Ctrl+Z is the only way back.
                            s.delete_selection();
                            cx.notify();
                        });
                    },
                ))
                .child(Self::menu_separator(p))
            })
            // Nav multi-select: the same actions on every selected section.
            .when_some(multi, |d, set| {
                let n = set.len();
                let set: std::rc::Rc<[usize]> = set.into();
                let item = |id, label: String, danger, f: fn(&mut AppState, &[usize], &mut App)| {
                    let (set, st) = (set.clone(), state_handle.clone());
                    Self::menu_item(id, label, danger, p, move |_, _, cx| {
                        st.update(cx, |s, cx| {
                            s.close_nav_context_menu();
                            f(s, &set, cx);
                            cx.notify();
                        });
                    })
                };
                fn copy(s: &mut AppState, set: &[usize], cx: &mut App) {
                    if let Some((text, meta)) = s.copy_sections(set) {
                        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, meta));
                    }
                }
                d.child(item(
                    "nav-ctx-multi-copy",
                    format!("Copy {n} headings"),
                    false,
                    copy,
                ))
                .child(item(
                    "nav-ctx-multi-cut",
                    format!("Cut {n} headings"),
                    false,
                    |s, set, cx| {
                        copy(s, set, cx);
                        s.delete_sections(set);
                    },
                ))
                .child(item(
                    "nav-ctx-multi-delete",
                    format!("Delete {n} headings"),
                    true,
                    |s, set, _| s.delete_sections(set),
                ))
                .child(item(
                    "nav-ctx-multi-alpha",
                    format!("Alphabetize {n} headings"),
                    false,
                    |s, set, _| s.alphabetize_sections_at(set),
                ))
                .child(Self::menu_separator(p))
            })
            .children((1u8..=4).map(|level| {
                let state_clone = state_handle.clone();
                div()
                    .id(ElementId::named_usize("nav-ctx-level", level as usize))
                    .h(px(26.0))
                    .px(px(space::SM))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(rgb(p.text))
                    .hover(move |s| s.bg(rgb(p.chrome_hover)))
                    .on_click(cx.listener(move |this, _ev, _window, cx| {
                        this.set_nav_max_level(level);
                        state_clone.update(cx, |s, cx| {
                            s.close_nav_context_menu();
                            cx.notify();
                        });
                        cx.notify();
                    }))
                    .child(format!("Show Heading Level {level}"))
            }))
            .into_any_element();

        let dismiss_state = state_handle.clone();
        deferred(
            anchored()
                .position(point(px(x), px(y)))
                .snap_to_window()
                .child(
                    div()
                        .id("nav-context-menu-dismiss")
                        .on_mouse_down_out(move |_ev: &MouseDownEvent, _window, cx| {
                            dismiss_state.update(cx, |s, cx| {
                                if s.ui().nav_context_menu.is_some() {
                                    s.close_nav_context_menu();
                                    cx.notify();
                                }
                            });
                        })
                        .child(panel),
                ),
        )
        .with_priority(1)
        .into_any_element()
    }

    /// Applies (or, on the level that's already applied, clears) the Nav
    /// outline's "Show Heading Level N" filter. Shared by the right-click
    /// menu's rows and the optional 1/2/3/4 button strip, so the two can
    /// never drift apart. Level 4 is "everything", which is what no filter
    /// already means — so it clears rather than setting a redundant `Some(4)`
    /// that the buttons would then paint as active.
    fn set_nav_max_level(&mut self, level: u8) {
        self.nav_max_level = if self.nav_max_level == Some(level) || level >= 4 {
            None
        } else {
            Some(level)
        };
    }

    /// One half of the Files/Nav header toggle: highlighted when it
    /// matches the sidebar's current mode, click sets `AppState.sidebar_mode`
    /// to `mode` otherwise. A plain closure (not `cx.listener`) since it
    /// only ever needs `state_handle`, never `FileExplorer`'s own fields —
    /// same pattern `render_node`'s click handlers already use.
    fn render_mode_toggle_btn(
        id: &'static str,
        icon: gpui::Svg,
        label: &'static str,
        mode: SidebarMode,
        current: SidebarMode,
        p: Palette,
        state_handle: &Entity<AppState>,
    ) -> impl IntoElement {
        let is_active = mode == current;
        let state_clone = state_handle.clone();
        div()
            .id(id)
            .flex()
            .flex_row()
            .gap(px(4.0))
            .items_center()
            .justify_center()
            .h(px(24.0))
            .px(px(space::SM))
            .rounded(px(radius::MD))
            .cursor_pointer()
            .text_xs()
            .border_1()
            .when(is_active, |d| {
                d.bg(rgb(p.accent_wash))
                    .text_color(rgb(p.text))
                    .border_color(rgb(p.accent_muted))
            })
            .when(!is_active, |d| {
                d.text_color(rgb(p.text_muted))
                    .border_color(rgb(p.border_subtle))
                    .hover(move |s| s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text)))
            })
            .on_click(move |_ev, _window, cx| {
                state_clone.update(cx, |s, cx| {
                    s.set_sidebar_mode(mode);
                    cx.notify();
                });
            })
            .child(icon.flex_none())
            .child(label)
    }

    /// Keeps Nav's collapse state on the same headings after a section
    /// move. It's keyed by line, like the editor's folds, so without this a
    /// collapsed heading's arrow would land on whatever slid into its line.
    fn follow_section_move(&mut self, moved: Option<crate::document_ops::SectionMove>) {
        if let Some(moved) = moved {
            self.nav_collapsed = self
                .nav_collapsed
                .iter()
                .map(|&line| moved.new_index(line))
                .collect();
        }
    }

    /// Same for a Ctrl-drag copy: headings at or past the copy shift down by
    /// its length.
    fn follow_section_copy(&mut self, copied: Option<std::ops::Range<usize>>) {
        if let Some(r) = copied {
            let n = r.len();
            self.nav_collapsed = self
                .nav_collapsed
                .iter()
                .map(|&line| if line >= r.start { line + n } else { line })
                .collect();
        }
    }

    /// Renders the Nav mode's heading outline: every line in the active tab
    /// whose `Paragraph.heading` is 1–4 (Pocket/Hat/Block/Tag — set by
    /// `AppState::apply_card_style`), nested by actual document structure
    /// (see `build_nav_entries`) rather than raw heading level, so a
    /// heading's collapse arrow hides exactly the headings between it and
    /// its next sibling — not an unrelated, fixed set of "everything at a
    /// deeper type". Clicking a row's text jumps the editor to that line
    /// via `AppState::jump_to_line`; clicking its arrow (present only when
    /// it has nested headings) toggles `self.nav_collapsed` instead. Shows
    /// a placeholder message instead of an empty list when the active tab
    /// has no headings yet.
    fn render_nav_tree(
        &self,
        state_handle: &Entity<AppState>,
        p: Palette,
        cx: &mut Context<FileExplorer>,
    ) -> AnyElement {
        let state = state_handle.read(cx);
        let Some(tab) = state.workspace().tabs.get(state.workspace().active_tab) else {
            return div().into_any_element();
        };

        // content and paragraphs are always kept 1:1 (one paragraph per
        // line) — the same pairing wikifi_export.rs's own heading walk uses.
        // `nav_max_level` (the "Show Heading Level N" filter) is applied right
        // here, before any tree building — see the field's own doc comment for
        // why it isn't expressed as a bulk collapse instead.
        let headings = nav_headings(
            &tab.document.content(),
            tab.document.paragraphs(),
            self.nav_max_level.unwrap_or(4),
            &self.nav_query,
            self.nav_search_text,
        );

        // Right-click on empty Nav space — offers only the "Show Heading
        // Level" rows, since there's no heading under the cursor to act on.
        // Shared by the placeholder and the list, so the level filter is
        // reachable even from a document with nothing (left) to show.
        let background_right_click = {
            let state_clone = state_handle.clone();
            move |ev: &MouseDownEvent, _window: &mut Window, cx: &mut App| {
                let position = (ev.position.x.as_f32(), ev.position.y.as_f32());
                state_clone.update(cx, |s, cx| {
                    s.open_nav_context_menu(position, NavContextMenuTarget::Background);
                    cx.notify();
                });
            }
        };

        if headings.is_empty() {
            return div()
                .id("nav-empty")
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p(px(space::MD))
                .text_sm()
                .text_color(rgb(p.text_faint))
                .on_mouse_down(MouseButton::Right, background_right_click)
                .child(if !self.nav_query.is_empty() {
                    "No matches"
                } else if self.nav_max_level.is_some() {
                    "No headings at this level"
                } else {
                    "No headings yet"
                })
                .into_any_element();
        }

        let entries = build_nav_entries(&headings, &self.nav_collapsed);
        // Display-only, recomputed from the current paragraphs each render.
        let card_nums = if state.preferences().card_numbers {
            crate::document_ops::card_numbers(tab.document.paragraphs())
        } else {
            Vec::new()
        };

        // Which row the cursor is currently "inside" — the last shown heading
        // at or before the cursor's line. Because `entries` is already the
        // filtered, non-collapsed set, scanning it (rather than the raw
        // heading list) is what makes this land on "whichever the lowest level
        // currently shown is": when a Tag is hidden by the level filter or by
        // a collapsed parent, the nearest ancestor that *is* shown highlights
        // instead of nothing at all.
        let active_line_idx = current_nav_line_idx(&entries, state.cursor_line_col().0);
        let visible: std::rc::Rc<[usize]> = entries.iter().map(|e| e.line_idx).collect();

        div()
            .id("nav-scroll")
            .flex_1()
            .overflow_y_scroll()
            .py(px(space::XS))
            .on_mouse_down(MouseButton::Right, background_right_click)
            .children(entries.into_iter().map(|entry| {
                let indent = px((entry.depth as f32) * 16.0);
                let line_idx = entry.line_idx;
                let is_collapsed = self.nav_collapsed.contains(&line_idx);
                let is_current = active_line_idx == Some(line_idx);
                let is_selected = self.nav_selected.contains(&line_idx);
                let visible = visible.clone();
                let state_clone = state_handle.clone();
                let state_for_ctx = state_handle.clone();

                div()
                    .id(ElementId::named_usize("nav-row", line_idx))
                    .flex()
                    .flex_row()
                    .items_center()
                    .h(px(24.0))
                    // Same treatment the file list already gives the open
                    // file — fill plus an accent bar on the leading edge —
                    // so "where am I" reads the same way in both sidebar
                    // modes. The indent is reduced by the bar's own width so
                    // adding it doesn't shift the row's text sideways.
                    .bg(if is_selected {
                        rgb(p.accent_wash)
                    } else if is_current {
                        rgb(p.selection)
                    } else {
                        rgb(p.sidebar)
                    })
                    .border_l_2()
                    .border_color(if is_current {
                        rgb(p.accent)
                    } else {
                        rgb(p.sidebar)
                    })
                    .pl(indent + px(space::SM - 2.0))
                    .pr(px(space::SM))
                    // Drag a heading onto another to move its whole section
                    // (everything up to the next heading of equal or higher
                    // rank) directly above that one. The accent line along
                    // this row's top edge is where it will land.
                    .on_drag(
                        NavHeadingDrag {
                            line_idx,
                            text: entry.text.clone().into(),
                            palette: p,
                        },
                        |drag, _offset, _window, cx| cx.new(|_| drag.clone()),
                    )
                    .drag_over::<NavHeadingDrag>(move |style, _drag, _window, _cx| {
                        style.border_t_2().border_color(rgb(p.accent))
                    })
                    .on_drop(cx.listener(move |this, drag: &NavHeadingDrag, window, cx| {
                        // ponytail: no "+" drag preview; add it if users ask.
                        let copy = window.modifiers().secondary();
                        let (moved, copied) = this.state.update(cx, |s, cx| {
                            let r = if copy {
                                (None, s.copy_heading_section(drag.line_idx, line_idx))
                            } else {
                                (s.move_heading_section(drag.line_idx, line_idx), None)
                            };
                            cx.notify();
                            r
                        });
                        this.follow_section_move(moved);
                        this.follow_section_copy(copied);
                        cx.notify();
                    }))
                    // Right-click a heading: the Select/Copy/Cut/Delete
                    // "Heading and Contents" items, plus the level rows.
                    // stop_propagation so the list's own background
                    // right-click handler doesn't retarget it to Background.
                    .on_mouse_down(
                        MouseButton::Right,
                        move |ev: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            let position = (ev.position.x.as_f32(), ev.position.y.as_f32());
                            state_for_ctx.update(cx, |s, cx| {
                                s.open_nav_context_menu(
                                    position,
                                    NavContextMenuTarget::Heading(line_idx),
                                );
                                cx.notify();
                            });
                        },
                    )
                    // Arrow: only present when this heading has nested
                    // headings to collapse. A fixed-width spacer otherwise,
                    // so leaf headings' text still lines up with siblings
                    // that do have one.
                    .child(if entry.has_children {
                        let arrow_id = ElementId::named_usize("nav-arrow", line_idx);
                        div()
                            .id(arrow_id)
                            .w(px(16.0))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .on_click(cx.listener(move |this, _ev, _window, cx| {
                                if !this.nav_collapsed.remove(&line_idx) {
                                    this.nav_collapsed.insert(line_idx);
                                }
                                cx.notify();
                            }))
                            .child(crate::icons::icon(
                                if is_collapsed {
                                    crate::icons::Icon::DisclosureCollapsed
                                } else {
                                    crate::icons::Icon::DisclosureExpanded
                                },
                                p.text_muted,
                                14.0,
                            ))
                            .into_any_element()
                    } else {
                        div().w(px(16.0)).flex_shrink_0().into_any_element()
                    })
                    .child(
                        div()
                            .id(ElementId::named_usize("nav-heading", line_idx))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .text_sm()
                            .text_color(rgb(p.text))
                            .when(is_current, |d| d.font_weight(FontWeight::BOLD))
                            .truncate()
                            .hover(move |s| s.bg(rgb(p.chrome_hover)))
                            .active(move |s| s.bg(rgb(p.chrome_active)))
                            .on_click(cx.listener(move |this, _ev, window, cx| {
                                let m = window.modifiers();
                                apply_nav_click(
                                    &mut this.nav_selected,
                                    &mut this.nav_anchor,
                                    line_idx,
                                    m.shift,
                                    m.secondary(),
                                    &visible,
                                );
                                // A plain click navigates, as before.
                                if !m.shift && !m.secondary() {
                                    this.nav_selected.clear();
                                    state_clone.update(cx, |s, cx| {
                                        s.jump_to_line(line_idx);
                                        cx.notify();
                                    });
                                }
                                cx.notify();
                            }))
                            .child(match card_nums.get(line_idx).copied().flatten() {
                                Some(n) => format!("{n}. {}", entry.text),
                                None => entry.text,
                            }),
                    )
            }))
            // Below the last heading: drop a heading here to move its section
            // to the bottom of the document. Tall enough to hit easily even
            // when the list fills the panel; the accent line on its top edge
            // marks the spot, same as dropping onto a heading.
            .child(
                div()
                    .id("nav-drop-end")
                    .min_h(px(48.0))
                    .drag_over::<NavHeadingDrag>(move |style, _drag, _window, _cx| {
                        style.border_t_2().border_color(rgb(p.accent))
                    })
                    .on_drop(cx.listener(|this, drag: &NavHeadingDrag, window, cx| {
                        let copy = window.modifiers().secondary();
                        let (moved, copied) = this.state.update(cx, |s, cx| {
                            let r = if copy {
                                // Past the end clamps to "append".
                                (None, s.copy_heading_section(drag.line_idx, usize::MAX))
                            } else {
                                (s.move_heading_section_to_end(drag.line_idx), None)
                            };
                            cx.notify();
                            r
                        });
                        this.follow_section_move(moved);
                        this.follow_section_copy(copied);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}

/// Nav multi-select click: plain click selects only `line`; `toggle`
/// (Ctrl/Cmd) adds or removes it; `shift` selects the `visible` lines between
/// `anchor` and `line`. Non-shift clicks move the anchor.
fn apply_nav_click(
    selected: &mut BTreeSet<usize>,
    anchor: &mut Option<usize>,
    line: usize,
    shift: bool,
    toggle: bool,
    visible: &[usize],
) {
    if shift {
        let a = anchor.unwrap_or(line);
        let (lo, hi) = (a.min(line), a.max(line));
        *selected = visible
            .iter()
            .copied()
            .filter(|l| (lo..=hi).contains(l))
            .collect();
        return;
    }
    *anchor = Some(line);
    if !toggle {
        selected.clear();
    }
    if !selected.remove(&line) {
        selected.insert(line);
    }
}

/// Which Nav row the cursor is currently inside: the last shown heading at or
/// before `cursor_line`, or `None` when the cursor sits above the first one.
///
/// Beta feedback: "highlight the tag which you are currently operating in on
/// the nav pane, or whichever the lowest level currently shown is". Taking
/// `entries` — the already filtered and un-collapsed rows — rather than the
/// raw heading list is what delivers the second half of that: when the Tag the
/// cursor is really in is hidden behind the "Show Heading Level" filter or a
/// collapsed parent, the nearest *visible* ancestor highlights instead of
/// nothing at all.
fn current_nav_line_idx(entries: &[NavEntry], cursor_line: usize) -> Option<usize> {
    entries
        .iter()
        .rev()
        .find(|e| e.line_idx <= cursor_line)
        .map(|e| e.line_idx)
}

/// One row in the Nav tree, already resolved to its rendering position —
/// see `build_nav_entries`.
struct NavEntry {
    line_idx: usize,
    text: String,
    /// Nesting depth from actual document structure (0 = no ancestor
    /// heading), NOT the raw `heading` level — a Tag with no preceding
    /// Pocket/Hat/Block ancestor sits at depth 0, not depth 3.
    depth: usize,
    /// True when the next heading in document order has a numerically
    /// greater `heading` value (i.e. is nested under this one) — controls
    /// whether this row gets a collapse arrow at all.
    has_children: bool,
}

/// Turns a flat, document-order list of `(line_idx, heading_level, text)`
/// into the actual tree Nav's collapse arrows operate on, using the same
/// "a heading's children are everything up to the next heading at an
/// equal-or-shallower level" rule Markdown/VSCode outline views use for a
/// flat heading list. `collapsed` filters out any heading whose nearest
/// collapsed ancestor's subtree it falls inside — nested collapse state is
/// preserved even while hidden (an inner collapse isn't lost when its
/// outer ancestor re-expands, since `collapsed` itself is untouched here).
fn build_nav_entries(
    headings: &[(usize, u8, String)],
    collapsed: &HashSet<usize>,
) -> Vec<NavEntry> {
    let mut stack: Vec<u8> = Vec::new();
    let mut entries = Vec::new();
    // Once we enter a collapsed heading's subtree, set to the depth its
    // children sit at; cleared the moment we reach something shallower.
    let mut skip_from_depth: Option<usize> = None;

    for (i, (line_idx, level, text)) in headings.iter().enumerate() {
        while stack.last().is_some_and(|top| top >= level) {
            stack.pop();
        }
        let depth = stack.len();

        let is_skipped = skip_from_depth.is_some_and(|skip_depth| depth >= skip_depth);
        if !is_skipped {
            skip_from_depth = None;
            let has_children = headings
                .get(i + 1)
                .is_some_and(|(_, next_level, _)| next_level > level);
            entries.push(NavEntry {
                line_idx: *line_idx,
                text: text.clone(),
                depth,
                has_children,
            });
            if has_children && collapsed.contains(line_idx) {
                skip_from_depth = Some(depth + 1);
            }
        }

        stack.push(*level);
    }
    entries
}

/// Nav search filter: the `line_idx` values to show for `query` — matches
/// plus their ancestors, so each match stays in context. With `content`, a
/// heading also matches when its section body contains `query`. Empty query
/// shows everything. See `build_nav_entries` for the heading list shape.
fn nav_filter(
    headings: &[(usize, u8, String)],
    content: Option<&[crate::document::Paragraph]>,
    query: &str,
) -> HashSet<usize> {
    let query = query.to_ascii_lowercase();
    if query.is_empty() {
        return headings.iter().map(|(line_idx, _, _)| *line_idx).collect();
    }
    let mut keep = HashSet::new();
    for (i, (line_idx, level, text)) in headings.iter().enumerate() {
        let in_body = content.is_some_and(|paras| {
            let end = crate::document_ops::section_end(paras, *line_idx).unwrap_or(*line_idx);
            (line_idx + 1..end).any(|p| {
                paras[p]
                    .runs
                    .iter()
                    .map(|r| r.text.as_str())
                    .collect::<String>()
                    .to_ascii_lowercase()
                    .contains(&query)
            })
        });
        if !(text.to_ascii_lowercase().contains(&query) || in_body) {
            continue;
        }
        keep.insert(*line_idx);
        let mut bound = *level;
        for (anc_idx, anc_level, _) in headings[..i].iter().rev() {
            if *anc_level < bound {
                keep.insert(*anc_idx);
                bound = *anc_level;
            }
        }
    }
    keep
}

/// The outline rows to show: headings at or above `max_level`, narrowed by
/// `nav_filter` for `query` (both filters apply). `search_text` also
/// searches inside each section. `content` and `paragraphs` are 1:1.
fn nav_headings(
    content: &str,
    paragraphs: &[crate::document::Paragraph],
    max_level: u8,
    query: &str,
    search_text: bool,
) -> Vec<(usize, u8, String)> {
    let mut headings: Vec<(usize, u8, String)> = content
        .split('\n')
        .enumerate()
        .filter_map(|(line_idx, line_text)| {
            let heading = paragraphs.get(line_idx)?.heading;
            (1..=max_level)
                .contains(&heading)
                .then(|| (line_idx, heading, line_text.to_string()))
        })
        .collect();
    let shown = nav_filter(&headings, search_text.then_some(paragraphs), query);
    headings.retain(|h| shown.contains(&h.0));
    headings
}

impl Render for FileExplorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        /*
         * Renders the sidebar as a fixed-width 240px panel with two modes
         * (AppState.sidebar_mode), both toggled by the same Files/Nav
         * button pair in the header (and mirrored by the ribbon's own Nav
         * button, formatting_ribbon.rs):
         *   • Files: working-directory name + refresh/+ buttons, body is
         *     the scrollable file tree built by render_node().
         *   • Nav:   active tab's title, no refresh/+ (not applicable),
         *     body is the heading outline built by render_nav_tree().
         *
         * The scroll container requires `.id()` before `.overflow_y_scroll()` because
         * scroll state is tracked per-element-ID in GPUI.
         */
        let state = self.state.read(cx);
        let active_tab_id = state
            .workspace()
            .tabs
            .get(state.workspace().active_tab)
            .map(|t| t.id);
        if active_tab_id != self.nav_query_tab {
            self.nav_query_tab = active_tab_id;
            self.nav_query.clear();
        }
        let selected_at = state
            .workspace()
            .tabs
            .get(state.workspace().active_tab)
            .map(|t| (t.id, t.document.content_version));
        if selected_at != self.nav_selected_at {
            self.nav_selected_at = selected_at;
            self.nav_selected.clear();
            self.nav_anchor = None;
        }
        let p = state.current_palette();
        let sidebar_mode = state.sidebar_mode();
        let dir_name = state
            .workspace()
            .working_directory
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(".")
            .to_string();
        let active_tab_title = state
            .workspace()
            .tabs
            .get(state.workspace().active_tab)
            .map(|t| t.title.clone());
        let file_tree = state.workspace().file_tree.clone();
        let active_path = state
            .workspace()
            .tabs
            .get(state.workspace().active_tab)
            .and_then(|tab| tab.file_path.clone());
        let sidebar_width = if state.ui().timer.visible
            || (state.preferences().timer_panel_enabled && sidebar_mode == SidebarMode::Timer)
        {
            state.sidebar_width().max(280.0)
        } else {
            state.sidebar_width()
        };
        let has_copied_file = state.copied_file().is_some();
        let pending_cut = state.copied_file().is_some_and(|(_, cut)| *cut);
        let nav_fold_buttons = state.preferences().nav_fold_buttons;
        let timer_panel_enabled = state.preferences().timer_panel_enabled;
        let _ = state;

        let state_handle = self.state.clone();
        let rename_focus = self.rename_focus.clone();
        let nav_max_level = self.nav_max_level;

        div()
            .flex()
            .flex_col()
            .relative()
            .w(px(sidebar_width))
            .h_full()
            .bg(rgb(p.sidebar))
            .border_r_1()
            .border_color(rgb(p.border))
            // ── Header ────────────────────────────────────────────────────────
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(6.0))
                    .py(px(space::MD))
                    .px(px(space::MD))
                    .border_b_1()
                    .border_color(rgb(p.border))
                    // Label and controls share a top edge; the folder gets its own row.
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .justify_between()
                            .w_full()
                            .child(div().text_sm().font_weight(FontWeight::BOLD)
                                .text_color(rgb(p.text))
                                .child(match sidebar_mode {
                                    SidebarMode::Files => "Files",
                                    SidebarMode::Nav => "Nav",
                                    SidebarMode::Timer => "Timer",
                                }))
                            // Files/Nav toggle
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_none()
                                    .gap(px(space::XS))
                                    .child(Self::render_mode_toggle_btn(
                                        "files-mode-btn",
                                        crate::icons::icon(crate::icons::Icon::Sidebar, p.text, 14.0),
                                        "Files",
                                        SidebarMode::Files,
                                        sidebar_mode,
                                        p,
                                        &state_handle,
                                    ))
                                    .child(Self::render_mode_toggle_btn(
                                        "nav-mode-btn",
                                        crate::icons::icon(crate::icons::Icon::Nav, p.text, 14.0),
                                        "Nav",
                                        SidebarMode::Nav,
                                        sidebar_mode,
                                        p,
                                        &state_handle,
                                    ))
                                    .when(timer_panel_enabled, |d| d.child(Self::render_mode_toggle_btn(
                                        "timer-mode-btn", crate::icons::icon(crate::icons::Icon::Timer, p.text, 14.0),
                                        "Timer", SidebarMode::Timer, sidebar_mode, p, &state_handle,
                                    )))
                            )
                            // RHS Control Buttons (New File, Refresh)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .when(sidebar_mode == SidebarMode::Files, |d| {
                                        d.child(
                                            div()
                                                .id("refresh-file-btn")
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .w(px(26.0))
                                                .h(px(24.0))
                                                .rounded(px(radius::MD))
                                                .cursor_pointer()
                                                .border_1()
                                                .border_color(rgb(p.border_subtle))
                                                .hover(move |s| {
                                                    s.bg(rgb(p.chrome_hover))
                                                        .border_color(rgb(p.border))
                                                })
                                                .active(move |s| s.bg(rgb(p.chrome_active)))
                                                .tooltip(move |_window, cx| {
                                                    cx.new(|_| crate::formatting_ribbon::RibbonTooltip {
                                                        label: "Refresh".into(), palette: p,
                                                    }).into()
                                                })
                                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                                    this.state.update(cx, |s, cx| {
                                                        let effects = s.execute(
                                                            crate::app::command::AppCommand::RefreshFileTree,
                                                        );
                                                        crate::main_window::MainWindow::handle_app_effects(
                                                            this.state.clone(),
                                                            effects,
                                                            cx,
                                                        );
                                                        cx.notify();
                                                    });
                                                    cx.notify();
                                                }))
                                                .child(crate::icons::icon(crate::icons::Icon::Refresh, p.text_muted, 14.0)),
                                        )
                                        .child(
                                            div()
                                                .id("new-file-btn")
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .w(px(26.0))
                                                .h(px(24.0))
                                                .rounded(px(radius::MD))
                                                .cursor_pointer()
                                                .border_1()
                                                .border_color(rgb(p.border_subtle))
                                                .hover(move |s| {
                                                    s.bg(rgb(p.chrome_hover))
                                                        .border_color(rgb(p.border))
                                                })
                                                .active(move |s| s.bg(rgb(p.chrome_active)))
                                                .tooltip(move |_window, cx| {
                                                    cx.new(|_| crate::formatting_ribbon::RibbonTooltip {
                                                        label: "New File".into(), palette: p,
                                                    }).into()
                                                })
                                                .on_click(cx.listener(|this, _ev, window, cx| {
                                                    this.create_new_file(window, cx);
                                                }))
                                                .child(crate::icons::icon(crate::icons::Icon::NewFile, p.text_muted, 14.0)),
                                        )
                                    }),
                            ),
                    )
                    .child({
                        let title = match sidebar_mode {
                            SidebarMode::Files => dir_name,
                            SidebarMode::Nav => active_tab_title.unwrap_or_default(),
                            SidebarMode::Timer => "Timer".to_string(),
                        };
                        let tip = title.clone();
                        div().id("sidebar-folder-title").w_full().min_w_0()
                            .text_xs().truncate().text_color(rgb(p.text_faint))
                            .tooltip(move |_window, cx| {
                                cx.new(|_| crate::formatting_ribbon::RibbonTooltip {
                                    label: tip.clone().into(), palette: p,
                                }).into()
                            })
                            .child(title)
                    }),
            )
            // ── Nav heading-fold buttons (Settings → Toggle Features) ────────
            // Its own strip below the header rather than inside it: the header
            // is a fixed 44px already carrying two lines of text and four
            // buttons. This row carries the bottom rule, so it reads as "under
            // the folder name, above the line" — where the feature was asked
            // for. Runs the same `set_nav_max_level` the right-click menu's
            // rows do, so the two can't disagree about what's showing.
            .when(sidebar_mode == SidebarMode::Nav && nav_fold_buttons, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(space::XS))
                        .px(px(space::MD))
                        .py(px(space::XS))
                        .border_b_1()
                        .border_color(rgb(p.border))
                        .children((1u8..=4).map(|level| {
                            // Level 4 shows everything, which is the same as
                            // no filter — so it's the button that reads active
                            // when nothing is filtered.
                            let is_active = nav_max_level.unwrap_or(4) == level;
                            div()
                                .id(ElementId::named_usize("nav-fold-btn", level as usize))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(24.0))
                                .h(px(22.0))
                                .rounded(px(radius::SM))
                                .cursor_pointer()
                                .text_xs()
                                .border_1()
                                .when(is_active, |d| {
                                    d.bg(rgb(p.accent_wash))
                                        .text_color(rgb(p.text))
                                        .border_color(rgb(p.accent_muted))
                                })
                                .when(!is_active, |d| {
                                    d.text_color(rgb(p.text_muted))
                                        .border_color(rgb(p.border_subtle))
                                        .hover(move |s| {
                                            s.bg(rgb(p.chrome_hover)).text_color(rgb(p.text))
                                        })
                                })
                                .on_click(cx.listener(move |this, _ev, _window, cx| {
                                    this.set_nav_max_level(level);
                                    cx.notify();
                                }))
                                .child(level.to_string())
                        })),
                )
            })
            // ── Nav search (E11): query field and "in text" toggle ───────────
            // Styled like the find bar's field; it draws its own caret since
            // GPUI has no text input.
            .when(sidebar_mode == SidebarMode::Nav, |d| {
                let focused = self.nav_focus.is_focused(window);
                let search_text = self.nav_search_text;
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(space::XS))
                        .px(px(space::MD))
                        .py(px(space::XS))
                        .border_b_1()
                        .border_color(rgb(p.border))
                        .child(
                            div()
                                .id("nav-search")
                                .flex_1()
                                .min_w_0()
                                .h(px(22.0))
                                .px(px(space::SM))
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .rounded(px(radius::MD))
                                .bg(rgb(p.editor_bg))
                                .border_1()
                                .border_color(rgb(if focused { p.accent } else { p.border_subtle }))
                                .cursor_text()
                                .text_xs()
                                .text_color(rgb(if self.nav_query.is_empty() && !focused {
                                    p.text_faint
                                } else {
                                    p.text
                                }))
                                .track_focus(&self.nav_focus)
                                .on_key_down(cx.listener(Self::handle_nav_search_key))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _ev, window, cx| {
                                        this.nav_focus.clone().focus(window, cx);
                                        cx.notify();
                                    }),
                                )
                                .child(if self.nav_query.is_empty() && !focused {
                                    "Search headings".to_string()
                                } else {
                                    self.nav_query.clone()
                                })
                                .when(focused, |d| {
                                    d.child(div().w(px(1.0)).h(px(14.0)).ml(px(1.0)).bg(rgb(p.text)))
                                }),
                        )
                        .child(
                            div()
                                .id("nav-search-text")
                                .flex_none()
                                .h(px(22.0))
                                .px(px(space::XS))
                                .flex()
                                .items_center()
                                .rounded(px(radius::SM))
                                .cursor_pointer()
                                .text_xs()
                                .border_1()
                                .when(search_text, |d| {
                                    d.bg(rgb(p.accent_wash))
                                        .text_color(rgb(p.text))
                                        .border_color(rgb(p.accent_muted))
                                })
                                .when(!search_text, |d| {
                                    d.text_color(rgb(p.text_muted))
                                        .border_color(rgb(p.border_subtle))
                                        .hover(move |s| s.bg(rgb(p.chrome_hover)))
                                })
                                .on_click(cx.listener(|this, _ev, _window, cx| {
                                    this.nav_search_text = !this.nav_search_text;
                                    cx.notify();
                                }))
                                .child("in text"),
                        ),
                )
            })
            // ── Body: file tree or heading outline, depending on sidebar_mode ──
            // `.id()` must come before `.overflow_y_scroll()` because GPUI tracks
            // scroll position per unique element ID.
            .child(match sidebar_mode {
                SidebarMode::Files => {
                    div()
                        .id("sidebar-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .py(px(space::XS))
                        // Right-click on empty space (not a file/dir row, which
                        // stop_propagation()s its own right-click first) — "New
                        // File" creates at the tree's root; "Delete" has
                        // nothing to act on.
                        .on_mouse_down(MouseButton::Right, {
                            let state_clone = state_handle.clone();
                            move |ev, _window, cx| {
                                let position = (ev.position.x.as_f32(), ev.position.y.as_f32());
                                state_clone.update(cx, |s, cx| {
                                    s.open_file_context_menu(
                                        position,
                                        FileContextMenuTarget::Background,
                                    );
                                    cx.notify();
                                });
                            }
                        })
                        .children(file_tree.iter().map(|node| {
                            Self::render_node(node, 0, &active_path, p, &state_handle, cx)
                        }))
                        .into_any_element()
                }
                SidebarMode::Nav => self.render_nav_tree(&state_handle, p, cx),
                SidebarMode::Timer => self.timer.clone().into_any_element(),
            })
            .when_some(
                self.state.read(cx).ui().file_context_menu.clone(),
                |el, menu| {
                    el.child(Self::render_context_menu(
                        menu,
                        has_copied_file,
                        pending_cut,
                        &rename_focus,
                        p,
                        &state_handle,
                        cx,
                    ))
                },
            )
            .when_some(
                self.state.read(cx).ui().nav_context_menu.clone(),
                |el, menu| {
                    let multi = match menu.target {
                        NavContextMenuTarget::Heading(line)
                            if self.nav_selected.len() > 1 && self.nav_selected.contains(&line) =>
                        {
                            Some(self.nav_selected.iter().copied().collect())
                        }
                        _ => None,
                    };
                    el.child(Self::render_nav_context_menu(menu, multi, p, &state_handle, cx))
                },
            )
            // ── Resize handle ────────────────────────────────────────────────
            // A thin strip on the sidebar's right edge (the border shared
            // with the text editor). Dragging it fires MainWindow's
            // `on_drag_move::<SidebarResizePayload>` (main_window.rs), which
            // covers the whole window so the drag keeps tracking even if
            // the cursor slips off this 4px strip mid-drag.
            .child(
                div()
                    .id("sidebar-resize-handle")
                    .absolute()
                    .top(px(0.0))
                    .right(px(-2.0))
                    .h_full()
                    .w(px(4.0))
                    .cursor_col_resize()
                    .occlude()
                    .on_drag(
                        SidebarResizePayload,
                        |payload: &SidebarResizePayload, _offset, _window, cx| {
                            cx.new(|_| payload.clone())
                        },
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    // Import only what's needed, not `super::*` — file_explorer.rs has
    // `use gpui::*;` at module scope, and gpui exports its own `test`
    // attribute macro (for async GPUI tests) that shadows std's `#[test]`
    // and sends the test-attribute expansion into infinite recursion if
    // it's in scope here (same fix as text_editor.rs's own test module).
    use super::{
        apply_nav_click, build_nav_entries, current_nav_line_idx, nav_filter, nav_headings,
    };
    use std::collections::{BTreeSet, HashSet};

    #[test]
    fn plain_click_selects_one_and_toggle_adds_and_removes() {
        let (mut sel, mut anchor) = (BTreeSet::new(), None);
        let vis = [0, 2, 5, 9];
        apply_nav_click(&mut sel, &mut anchor, 2, false, false, &vis);
        assert_eq!(sel, [2].into_iter().collect());
        apply_nav_click(&mut sel, &mut anchor, 9, false, true, &vis);
        assert_eq!(sel, [2, 9].into_iter().collect());
        apply_nav_click(&mut sel, &mut anchor, 2, false, true, &vis);
        assert_eq!(sel, [9].into_iter().collect());
    }

    #[test]
    fn shift_click_selects_the_visible_range_from_the_anchor() {
        let (mut sel, mut anchor) = (BTreeSet::new(), None);
        let vis = [0, 2, 5, 9];
        apply_nav_click(&mut sel, &mut anchor, 2, false, false, &vis);
        apply_nav_click(&mut sel, &mut anchor, 9, true, false, &vis);
        assert_eq!(sel, [2, 5, 9].into_iter().collect());
    }

    /// (line_idx, heading_level, text) shorthand matching build_nav_entries'
    /// own input shape, so test cases read as close to real headings as
    /// possible without pulling in AppState/Paragraph.
    fn h(line_idx: usize, level: u8, text: &str) -> (usize, u8, String) {
        (line_idx, level, text.to_string())
    }

    #[test]
    fn flat_siblings_all_depth_zero_no_children() {
        // Three Pockets in a row: none nests under another.
        let headings = vec![h(0, 1, "A"), h(1, 1, "B"), h(2, 1, "C")];
        let entries = build_nav_entries(&headings, &HashSet::new());

        assert_eq!(entries.len(), 3);
        assert!(entries.iter().all(|e| e.depth == 0));
        assert!(entries.iter().all(|e| !e.has_children));
    }

    #[test]
    fn strictly_increasing_levels_nest_and_flag_has_children() {
        // Pocket > Hat > Block > Tag, each nested one deeper than the last.
        let headings = vec![
            h(0, 1, "Pocket"),
            h(1, 2, "Hat"),
            h(2, 3, "Block"),
            h(3, 4, "Tag"),
        ];
        let entries = build_nav_entries(&headings, &HashSet::new());

        let depths: Vec<usize> = entries.iter().map(|e| e.depth).collect();
        assert_eq!(depths, vec![0, 1, 2, 3]);
        assert_eq!(
            entries.iter().map(|e| e.has_children).collect::<Vec<_>>(),
            vec![true, true, true, false],
        );
    }

    #[test]
    fn a_tag_with_no_ancestor_sits_at_depth_zero_not_its_type_level() {
        // A lone Tag (heading level 4) with nothing before it has no
        // ancestor at all — it should render flush left, not indented as
        // if it were nested three levels deep by raw type.
        let headings = vec![h(0, 4, "orphan tag")];
        let entries = build_nav_entries(&headings, &HashSet::new());

        assert_eq!(entries[0].depth, 0);
        assert!(!entries[0].has_children);
    }

    #[test]
    fn sibling_after_deeper_subtree_pops_back_to_correct_depth() {
        // Pocket > Hat > Block, then a second Pocket at the top level again —
        // the second Pocket must be depth 0, not still nested under the first.
        let headings = vec![
            h(0, 1, "Pocket A"),
            h(1, 2, "Hat under A"),
            h(2, 3, "Block under Hat"),
            h(3, 1, "Pocket B"),
        ];
        let entries = build_nav_entries(&headings, &HashSet::new());

        assert_eq!(entries[3].line_idx, 3);
        assert_eq!(entries[3].depth, 0);
        assert!(entries[0].has_children); // Pocket A has Hat/Block nested under it
    }

    #[test]
    fn collapsing_a_heading_hides_only_its_own_subtree() {
        let headings = vec![
            h(0, 1, "Pocket A"),
            h(1, 2, "Hat under A"),
            h(2, 3, "Block under Hat"),
            h(3, 1, "Pocket B"),
            h(4, 2, "Hat under B"),
        ];
        let mut collapsed = HashSet::new();
        collapsed.insert(0); // collapse "Pocket A"

        let entries = build_nav_entries(&headings, &collapsed);
        let visible: Vec<usize> = entries.iter().map(|e| e.line_idx).collect();

        // Pocket A itself still shows (with its arrow); its Hat/Block are
        // hidden. Pocket B and its own Hat are untouched.
        assert_eq!(visible, vec![0, 3, 4]);
    }

    #[test]
    fn collapsing_outer_heading_preserves_inner_collapse_state() {
        // A Pocket containing a Hat, which itself contains a Block. Collapse
        // both; only the Pocket's collapse should determine what's hidden
        // right now, but the Hat's own collapsed flag must survive being
        // hidden, so re-expanding the Pocket alone doesn't also silently
        // re-expand the Hat.
        let headings = vec![h(0, 1, "Pocket"), h(1, 2, "Hat"), h(2, 3, "Block")];
        let mut collapsed = HashSet::new();
        collapsed.insert(0); // Pocket collapsed
        collapsed.insert(1); // Hat (currently hidden) also collapsed

        // While the Pocket is collapsed, only it is visible.
        let entries = build_nav_entries(&headings, &collapsed);
        assert_eq!(
            entries.iter().map(|e| e.line_idx).collect::<Vec<_>>(),
            vec![0]
        );

        // Re-expand just the Pocket (remove line 0 from the set) — the Hat's
        // own collapse (line 1, never removed) should still hide the Block.
        collapsed.remove(&0);
        let entries = build_nav_entries(&headings, &collapsed);
        assert_eq!(
            entries.iter().map(|e| e.line_idx).collect::<Vec<_>>(),
            vec![0, 1]
        );
    }

    #[test]
    fn non_collapsed_heading_with_no_children_shows_no_arrow() {
        let headings = vec![h(0, 1, "Pocket"), h(1, 4, "Tag under it")];
        let entries = build_nav_entries(&headings, &HashSet::new());

        assert!(entries[0].has_children); // Pocket has the Tag nested under it
        assert!(!entries[1].has_children); // Tag itself has nothing nested under it
    }

    // ── current nav row (beta feedback: highlight the tag you are in) ────────

    #[test]
    fn current_nav_row_is_the_last_heading_at_or_before_the_cursor() {
        let headings = vec![h(0, 1, "Pocket"), h(4, 2, "Hat"), h(9, 4, "Tag")];
        let entries = build_nav_entries(&headings, &HashSet::new());

        // Cursor on a heading's own line selects that heading.
        assert_eq!(current_nav_line_idx(&entries, 0), Some(0));
        assert_eq!(current_nav_line_idx(&entries, 9), Some(9));
        // Body text under a heading still belongs to it.
        assert_eq!(current_nav_line_idx(&entries, 7), Some(4));
        assert_eq!(current_nav_line_idx(&entries, 100), Some(9));
    }

    #[test]
    fn current_nav_row_is_none_above_the_first_heading() {
        let entries = build_nav_entries(&[h(3, 1, "Pocket")], &HashSet::new());
        assert_eq!(current_nav_line_idx(&entries, 0), None);
    }

    /// The "or whichever the lowest level currently shown is" half of the
    /// request: with the Tag's parent collapsed, the Tag has no row to
    /// highlight, so the visible ancestor takes it rather than nothing.
    #[test]
    fn current_nav_row_falls_back_to_the_nearest_visible_ancestor() {
        let headings = vec![h(0, 1, "Pocket"), h(4, 2, "Hat"), h(9, 4, "Tag")];
        let collapsed: HashSet<usize> = [4usize].into_iter().collect();
        let entries = build_nav_entries(&headings, &collapsed);

        assert!(
            entries.iter().all(|e| e.line_idx != 9),
            "the Tag row is collapsed away"
        );
        assert_eq!(current_nav_line_idx(&entries, 9), Some(4));
    }

    fn para(t: &str, heading: u8) -> crate::document::Paragraph {
        crate::document::Paragraph {
            runs: vec![crate::document::Run {
                text: t.into(),
                ..Default::default()
            }],
            heading,
            ..Default::default()
        }
    }

    #[test]
    fn nav_filter_keeps_ancestors_of_matches() {
        let headings = vec![h(0, 3, "Econ"), h(1, 4, "growth good"), h(2, 4, "other")];
        let shown = nav_filter(&headings, None, "growth");
        assert_eq!(shown, [0, 1].into_iter().collect::<HashSet<usize>>());
    }

    #[test]
    fn nav_filter_searches_inside_sections_when_asked() {
        let content = vec![
            para("Econ", 3),
            para("tag", 4),
            para("body mentions inflation", 0),
            para("other", 4),
        ];
        let headings = vec![h(0, 3, "Econ"), h(1, 4, "tag"), h(3, 4, "other")];
        assert!(nav_filter(&headings, None, "inflation").is_empty());
        let shown = nav_filter(&headings, Some(&content), "inflation");
        assert_eq!(shown, [0, 1].into_iter().collect::<HashSet<usize>>());
    }

    #[test]
    fn nav_filter_empty_query_shows_everything() {
        let headings = vec![h(0, 3, "A"), h(1, 4, "b")];
        assert_eq!(nav_filter(&headings, None, "").len(), 2);
    }

    #[test]
    fn nav_filter_ignores_case() {
        let headings = vec![h(0, 4, "Growth")];
        assert_eq!(nav_filter(&headings, None, "GROW").len(), 1);
    }

    // Review Focus 4: the level filter and the search both apply.
    #[test]
    fn nav_headings_applies_level_filter_and_query() {
        let paras = vec![
            para("Econ", 3),
            para("growth tag", 4),
            para("Politics", 3),
            para("growth body", 0),
        ];
        let content = "Econ\ngrowth tag\nPolitics\ngrowth body";
        let lines = |v: Vec<(usize, u8, String)>| v.into_iter().map(|h| h.0).collect::<Vec<_>>();
        assert_eq!(
            lines(nav_headings(content, &paras, 4, "growth", false)),
            [0, 1]
        );
        assert_eq!(
            lines(nav_headings(content, &paras, 3, "growth", false)),
            Vec::<usize>::new()
        );
        assert_eq!(
            lines(nav_headings(content, &paras, 3, "growth", true)),
            [0, 2]
        );
        assert_eq!(
            lines(nav_headings(content, &paras, 4, "", false)),
            [0, 1, 2]
        );
    }
}
