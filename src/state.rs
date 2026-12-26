use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::case_converter;
use crate::document::{DocumentBuffer, TabId};
use crate::document_ops::{
    apply_format_op, apply_formatting, apply_paragraph_alignment, buffer_delete_range,
    buffer_insert_char, buffer_insert_str, buffer_insert_str_with_runs, is_uniformly_active,
    map_text_in_range, ranges_matching_format, reset_card_style_in_range, runs_in_range,
    toggled_off, FormatOp,
};
use crate::docx_parser::{
    parse_docx, Alignment, CardStyle, DocxOrigin, ListItem, ListKind, Paragraph, Run,
};
use crate::recovery::RecoveryEntry;
use crate::wikifi_export;

/// Edits within this window share one undo step.
const UNDO_COALESCE_WINDOW: Duration = Duration::from_millis(300);
/// Undo depth cap; large documents are capped further by the byte budget.
const UNDO_STACK_CAP: usize = 200;
/// Approximate byte budget for a tab's undo/redo stacks.
const UNDO_STACK_BYTE_BUDGET: usize = 100_000_000;

/// Measured allocator overhead per run; re-measure with
/// `bench_diagnostic_undo_memory_growth_per_tab`.
const PER_RUN_ALLOCATION_OVERHEAD: usize = 30;
/// Minimum undo depth, however large the document.
const UNDO_STACK_MIN_CAP: usize = 10;

/// Collapsed newline: a space plus a zero-width space, which uncondense finds without matching
/// ordinary spaces.
const CONDENSE_MARKER: &str = "\u{200B} ";

/// Turns `CONDENSE_MARKER` and `¶` back into newlines.
fn uncondense_markers(text: &str) -> String {
    text.replace(CONDENSE_MARKER, "\n").replace('¶', "\n")
}

/// Must count struct and allocator overhead, not just text: debate files are run-dense.
fn snapshot_byte_estimate(content: &str, paragraphs: &[Paragraph]) -> usize {
    let runs: usize = paragraphs.iter().map(|p| p.runs.len()).sum();
    content.len()
        + std::mem::size_of_val(paragraphs)
        + runs * (std::mem::size_of::<Run>() + PER_RUN_ALLOCATION_OVERHEAD)
        + paragraphs
            .iter()
            .flat_map(|p| &p.runs)
            .map(|r| {
                r.text.len()
                    + r.highlight_color.len()
                    + r.font.as_deref().map_or(0, str::len)
                    + r.color.as_deref().map_or(0, str::len)
            })
            .sum::<usize>()
}

/// Logs save time and run count to crash.log; rising runs would point to fragmentation.
fn log_save_cost(paragraphs: &[Paragraph], elapsed: std::time::Duration) {
    let runs: usize = paragraphs.iter().map(|p| p.runs.len()).sum();
    let bytes: usize = paragraphs
        .iter()
        .flat_map(|p| &p.runs)
        .map(|r| r.text.len())
        .sum();
    // Runs per KB is the actual signal — it holds steady on a healthy
    // document however much text is added, and climbs on a fragmenting one.
    let runs_per_kb = runs as f32 / (bytes as f32 / 1024.0).max(1.0);
    log_line(&format!(
        "[save] {:.1}ms  paragraphs={}  runs={}  bytes={}  runs/KB={:.1}",
        elapsed.as_secs_f32() * 1000.0,
        paragraphs.len(),
        runs,
        bytes,
        runs_per_kb,
    ));
}

fn undo_stack_cap_for_snapshot_size(snapshot_bytes: usize) -> usize {
    // Halved: undo and redo are capped independently.
    let budget_based = UNDO_STACK_BYTE_BUDGET / 2 / snapshot_bytes.max(1);
    budget_based.clamp(UNDO_STACK_MIN_CAP, UNDO_STACK_CAP)
}

/// `Insert` behaves like the plain editor; other modes swallow unrecognised keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VimMode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
    Command,
    /// `R`: typing overwrites.
    Replace,
    /// `/` or `?` pattern entry; shares the command buffer.
    Search,
}

/// Outcome of one keystroke fed to `capture_vim_line_input`, the text
/// entry state machine shared by Command and Search mode.
enum VimLineInput {
    /// The keystroke was captured (a character appended, or a backspace
    /// that still left text); no further action needed this keystroke.
    Consumed,
    /// `Enter` was pressed; the accumulated (and already-cleared) line
    /// text is ready for the caller's mode-specific dispatch.
    Dispatch(String),
    /// `Escape`, or `Backspace` on an already-empty buffer; the caller
    /// should return to Normal mode without dispatching anything.
    Cancelled,
}

/// How a motion target and the cursor form a range (vim exclusive/inclusive/linewise).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MotionKind {
    /// `dw`-style: the range is `[min(cursor, target), max(cursor, target))`
    /// — the target position itself is excluded.
    ExclusiveChar,
    /// Includes the character at the target.
    InclusiveChar,
    /// Whole lines, newline included.
    Linewise,
}

/// Result of the shared motion state machine, used by movement, selection and operators.
#[derive(Debug, PartialEq)]
enum MotionResolution {
    /// `key` isn't part of the shared motion system at all (mode-switch
    /// keys, or genuinely unmapped) — the caller decides what to do.
    NotAMotion,
    /// A count digit or partial command; no target.
    Pending,
    /// Needs viewport context (up/down/j/k).
    NeedsGpui,
    /// A motion fully resolved to a target byte offset and its kind.
    Resolved { target: usize, kind: MotionKind },
}

/// A single editor tab, representing either an unsaved "new" tab or an opened .docx file.
#[derive(Clone, Debug)]
pub struct Tab {
    pub id: TabId,
    pub document: DocumentBuffer,
    pub title: String,
    pub file_path: Option<PathBuf>,
    /// True from save preparation until that save's matching completion is applied.
    pub is_saving: bool,
    /// Content version captured by the in-flight save.
    pub saving_version: Option<u64>,
    /// File's (mtime, length) when opened or last saved by us; see `file_safety::is_conflict`.
    pub disk_stamp: Option<crate::file_safety::DiskStamp>,
    /// Original ZIP and XML for saving; `None` for new or unparseable files.
    pub docx_origin: Option<Arc<DocxOrigin>>,
    /// The file had unparseable bytes, so the tab is detached from its path and a warning strip
    /// points at Save As.
    pub opened_detached: bool,
    /// Set with `opened_detached`: the unreadable file, kept so `open_repaired_copy` can salvage its text.
    pub damaged_path: Option<PathBuf>,
    /// True once the user has dismissed this tab's warning strip. View-level UI
    /// state, same as every other per-tab boolean already in this struct.
    pub banner_dismissed: bool,
    /// Made by "New File" and not yet opened-and-edited: closing it empty deletes it.
    pub created_empty: bool,
    /// Resumed from a crash-recovery snapshot and not yet saved by the user:
    /// autosave skips it so the recovered text never silently overwrites the file.
    pub recovered: bool,
    /// Formats armed with no selection, applied in order to typed text. At most one per kind.
    pub pending_formats: Vec<FormatOp>,
    /// `(content_version, cursor, typed_end)` right after an autocorrect conversion;
    /// Backspace at the same version and cursor undoes it (cursor to `typed_end`)
    /// instead of deleting a character.
    pub autocorrect_version: Option<(u64, usize, usize)>,
    /// Byte offset into `content` where the cursor currently sits.
    /// Always points to a valid UTF-8 char boundary.
    pub cursor: usize,
    /// (anchor, focus) byte offsets; normalise before range ops.
    pub selection: Option<(usize, usize)>,
    /// Last `content_version` written to a recovery snapshot.
    pub last_snapshot_version: u64,
    /// Feeds `recovery::snapshot_interval`.
    pub last_snapshot_cost: Option<Duration>,
    /// The tab's current vim mode. Only meaningful when `AppState.vim_enabled`
    /// is true; unused otherwise.
    pub vim_mode: VimMode,
    /// Count digits plus a pending trigger (`g`, `f`...), or the `:` command text.
    pub vim_command_buf: String,
    /// Last f/F/t/T, for `;` and `,`.
    pub last_find: Option<(char, char)>,
    /// Operator (`d`/`y`/`c`) awaiting a motion or text object.
    pub vim_pending_operator: Option<char>,
    /// Count typed before the operator (`3dd`).
    pub vim_operator_count: Option<usize>,
    /// What each `R` keystroke overwrote, for Backspace: position, typed character, original.
    pub vim_replaced: Vec<(usize, char, Option<Run>)>,
    /// `Some(true)` after `i`, `Some(false)` after `a`, awaiting the object key.
    pub vim_pending_text_object_prefix: Option<bool>,
    /// The `:command` text, separate from `vim_command_buf`'s digit+trigger parser.
    pub vim_command_line: String,
    /// Error from the last `:command`, shown in the mode indicator.
    pub vim_command_error: Option<String>,
    /// After `"`, awaiting the register character.
    pub vim_pending_register_select: bool,
    /// Consumed by the next d/y/c/p; `None` is the default register.
    pub vim_selected_register: Option<char>,
    /// After `r`, awaiting the replacement character.
    pub vim_pending_replace: bool,
    /// Keys typed toward a user-configured vim sequence; non-empty only when no other pending state
    /// claimed them.
    pub vim_keybind_seq: String,
    /// `true` for `/`, `false` for `?`.
    pub vim_search_direction: bool,
    /// Jump list (`Ctrl+o`/`Ctrl+i`); pushed by motions over more than one line.
    pub vim_jump_back: Vec<usize>,
    pub vim_jump_forward: Vec<usize>,
    /// Set by Nav jumps; consumed by the editor's next render (Nav has no `TextEditor` handle).
    pub pending_scroll_to_cursor: bool,
    /// Scroll on next render only if the cursor is off screen (undo, redo, paste).
    pub pending_reveal_cursor: bool,
    /// Collapsed heading paragraph indices: view state, never saved. ponytail: index-keyed and
    /// cleared when the paragraph count changes unexpectedly; give paragraphs stable ids if folds
    /// need to survive more edits.
    pub folded_headings: std::collections::HashSet<usize>,
    /// Paragraph count `folded_headings` was built against — see above.
    pub folded_para_count: usize,
    /// Bumped on every fold change so the editor's row cache invalidates.
    /// Folding is not a content edit, so `content_version` must not move.
    pub fold_version: u64,
    /// "Select similar" matches, used by formatting in place of `selection`; cleared by any key or
    /// click. ponytail: formatting only, not copy/cut/delete.
    pub similar_ranges: Vec<(usize, usize)>,
}

/// A dirty tab as plain data, so the panic hook can snapshot it without GPUI.
#[derive(Clone)]
pub struct TabSnapshot {
    pub id: TabId,
    pub paragraphs: Vec<Paragraph>,
    pub origin: Option<Arc<DocxOrigin>>,
    pub file_path: Option<PathBuf>,
    pub title: String,
    /// So a panic-hook snapshot keeps the user's sizes and spacing.
    pub doc_style: crate::docx_parser::NewDocStyle,
}

/// Never empty: rich-text code assumes one paragraph with one run.
pub fn default_paragraphs() -> Vec<Paragraph> {
    vec![Paragraph {
        list: None,
        runs: vec![Run::default()],
        heading: 0,
        alignment: Alignment::default(),
        ..Default::default()
    }]
}

/// Not persisted. Wide enough for the header buttons plus a folder name.
pub const DEFAULT_SIDEBAR_WIDTH: f32 = 300.0;

pub fn clamp_sidebar_width(width: f32) -> f32 {
    width.clamp(180.0, 480.0)
}

/// `Primary` is the only pane when the split is closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Pane {
    #[default]
    Primary,
    Secondary,
}

/// Keeps both panes visible.
pub fn clamp_split_ratio(ratio: f32) -> f32 {
    ratio.clamp(0.2, 0.8)
}

impl Tab {
    /// An untouched blank tab, reused when opening a file. Undo back to empty doesn't count.
    pub fn is_blank_new_tab(&self) -> bool {
        self.file_path.is_none()
            && self.document.content().is_empty()
            && !self.document.is_modified
            && self.document.redo_stack.is_empty()
    }

    pub fn new_empty(id: TabId) -> Self {
        Tab {
            id,
            title: "New Tab".to_string(),
            file_path: None,
            is_saving: false,
            saving_version: None,
            disk_stamp: None,
            document: DocumentBuffer::default(),
            docx_origin: None,
            pending_formats: Vec::new(),
            autocorrect_version: None,
            cursor: 0,
            selection: None,

            last_snapshot_version: 0,
            last_snapshot_cost: None,
            vim_mode: VimMode::Normal,
            vim_command_buf: String::new(),
            last_find: None,
            vim_pending_operator: None,
            vim_operator_count: None,
            vim_replaced: Vec::new(),
            vim_pending_text_object_prefix: None,
            vim_command_line: String::new(),
            vim_command_error: None,
            vim_pending_register_select: false,
            vim_selected_register: None,
            vim_pending_replace: false,
            vim_keybind_seq: String::new(),
            vim_search_direction: true,
            vim_jump_back: Vec::new(),
            vim_jump_forward: Vec::new(),
            pending_scroll_to_cursor: false,
            pending_reveal_cursor: false,
            folded_headings: std::collections::HashSet::new(),
            folded_para_count: 0,
            fold_version: 0,
            similar_ranges: Vec::new(),
            opened_detached: false,
            damaged_path: None,
            banner_dismissed: false,
            recovered: false,
            created_empty: false,
        }
    }

    /// One warning slot: a failed parse has no origin, so the cases can't coincide.
    pub fn can_repair(&self) -> bool {
        self.damaged_path.is_some()
    }

    pub fn banner_message(&self) -> Option<&'static str> {
        if self.banner_dismissed {
            return None;
        }
        if self.opened_detached {
            return Some(
                "Vimbatim couldn't read this file, so this tab isn't linked to it — \
                 Save will do nothing. Use Save As to write your changes somewhere else.",
            );
        }
        None
    }

    pub fn from_path(id: TabId, path: PathBuf) -> Self {
        // A tab for an existing file; `open_file` parses it next.
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Untitled")
            .to_string();
        Tab {
            id,
            title,
            file_path: Some(path),
            is_saving: false,
            saving_version: None,
            disk_stamp: None,
            document: DocumentBuffer::default(),
            docx_origin: None,
            pending_formats: Vec::new(),
            autocorrect_version: None,
            cursor: 0,
            selection: None,

            last_snapshot_version: 0,
            last_snapshot_cost: None,
            vim_mode: VimMode::Normal,
            vim_command_buf: String::new(),
            last_find: None,
            vim_pending_operator: None,
            vim_operator_count: None,
            vim_replaced: Vec::new(),
            vim_pending_text_object_prefix: None,
            vim_command_line: String::new(),
            vim_command_error: None,
            vim_pending_register_select: false,
            vim_selected_register: None,
            vim_pending_replace: false,
            vim_keybind_seq: String::new(),
            vim_search_direction: true,
            vim_jump_back: Vec::new(),
            vim_jump_forward: Vec::new(),
            pending_scroll_to_cursor: false,
            pending_reveal_cursor: false,
            folded_headings: std::collections::HashSet::new(),
            folded_para_count: 0,
            fold_version: 0,
            similar_ranges: Vec::new(),
            opened_detached: false,
            damaged_path: None,
            banner_dismissed: false,
            recovered: false,
            created_empty: false,
        }
    }
}

/// A node in the file explorer tree representing either a directory or a .docx file.
#[derive(Clone, Debug)]
pub enum FileNode {
    Dir {
        name: String,
        path: PathBuf,
        children: Vec<FileNode>,
        expanded: bool,
    },
    File {
        name: String,
        path: PathBuf,
    },
}

impl FileNode {
    pub fn name(&self) -> &str {
        match self {
            FileNode::Dir { name, .. } => name,
            FileNode::File { name, .. } => name,
        }
    }

    pub fn path(&self) -> &PathBuf {
        match self {
            FileNode::Dir { path, .. } => path,
            FileNode::File { path, .. } => path,
        }
    }
}

/// Which view the left sidebar (`FileExplorer`) currently shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidebarMode {
    #[default]
    Files,
    Nav,
    Timer,
}

/// What was right-clicked: decides what Delete acts on and where New File goes.
#[derive(Clone, Debug, PartialEq)]
pub enum FileContextMenuTarget {
    File(PathBuf),
    Dir(PathBuf),
    /// Right-click on empty space below the tree — "New File" creates at
    /// `working_directory`'s root; "Delete" has nothing to act on.
    Background,
}

/// `position` is window-relative pixels; a tuple because state is gpui-free.
#[derive(Clone, Debug, PartialEq)]
pub struct FileContextMenu {
    pub position: (f32, f32),
    pub target: FileContextMenuTarget,
    /// Delete needs a second click: it can't be undone.
    pub confirming_delete: bool,
    /// `Some` turns the menu into a rename input.
    pub rename_buffer: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NavContextMenuTarget {
    Heading(usize),
    /// Right-click on empty space in the Nav list — only the "Show Heading
    /// Level 1–4" rows apply, since there's no heading to act on.
    Background,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NavContextMenu {
    pub position: (f32, f32),
    pub target: NavContextMenuTarget,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditorContextMenu {
    pub position: (f32, f32),
    /// Misspelled word under the click.
    pub spell_target: Option<SpellTarget>,
}

/// Resolved at click time: `suggest` is too slow to run per frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SpellTarget {
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
    pub word: String,
    pub suggestions: Vec<String>,
}

/// Enter always runs the top result, so no selection index.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandPaletteState {
    pub query: String,
    /// The highlighted row, which Enter and Tab act on.
    pub selected: usize,
    /// Insert Block mode: `query` is a `group/file/block` path into these files. `None` until
    /// the file list has been read.
    pub blocks: Option<Option<Vec<crate::blocks::BlockFile>>>,
    /// The group or file being renamed in Insert Block, and the name typed so far.
    pub renaming: Option<(crate::blocks::Target, String)>,
    /// Browsing one file's outline (Tab on an `f` row); Esc leaves it.
    pub dive: Option<DiveState>,
}

/// What the tab bar's one-line prompt is asking for.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum PromptKind {
    #[default]
    SpeechDoc,
    QuickCard,
    /// The group to put this file or folder in.
    BlockGroup(PathBuf),
}

/// A file dive: `headings` is `None` while the file is read in the background.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiveState {
    pub path: PathBuf,
    pub headings: Option<Vec<(usize, u8, String)>>,
    pub saved_query: String,
}

/// Which of the find bar's two text fields keystrokes go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FindField {
    #[default]
    Query,
    Replace,
}

/// App-wide, so the query survives tab switches.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FindBar {
    pub query: String,
    pub replacement: String,
    pub focus: FindField,
    /// Match count and which one the cursor is on (1-based), recomputed after
    /// every query change or jump — drives the "3 of 12" readout.
    pub match_count: usize,
    pub current_match: usize,
    /// Search From List mode: steps through every word's matches; `query` is kept. Every open path
    /// must set it.
    pub list_mode: bool,
}

/// A close awaiting Save/Discard/Cancel.
#[derive(Default)]
pub struct RecoveryState {
    pub pending_entries: Vec<RecoveryEntry>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NotificationSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notification {
    pub severity: NotificationSeverity,
    pub message: String,
    pub created_at: std::time::Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PendingClose {
    Tab(TabId),
    App,
}

/// Transient UI overlays and menus.
pub struct UiState {
    pub file_context_menu: Option<FileContextMenu>,
    pub nav_context_menu: Option<NavContextMenu>,
    pub editor_context_menu: Option<EditorContextMenu>,
    pub find_bar: Option<FindBar>,
    pub command_palette: Option<CommandPaletteState>,
    /// Session-only shelf of parked cards: `(label, paragraphs)`.
    pub dropzone: Vec<(String, Vec<Paragraph>)>,
    pub settings_visible: bool,
    /// First-run welcome modal (set from FIRST_LAUNCH in AppState::new).
    pub welcome_visible: bool,
    /// Outline every run and name its formatting on hover (F10).
    pub show_formatting: bool,
    pub font_import_modal_open: bool,
    pub pending_close: Option<PendingClose>,
    /// Unsaved tabs a batch close still has to ask about.
    pub close_queue: Vec<TabId>,
    pub sidebar_visible: bool,
    pub word_count_visible: bool,
    pub timer: crate::timer::TimerState,
    pub prep_timer: crate::timer::PrepTimerState,
    /// The timer is shown in its own pop-out window, not the sidebar.
    pub timer_popped_out: bool,
    /// The "New Speech Doc" name being typed in the tab bar, `None` when closed.
    pub speech_prompt: Option<String>,
    /// What that input is naming; speech docs aren't its only use.
    pub prompt_kind: PromptKind,
    pub read_mode: bool,
    pub sidebar_before_read_mode: bool,
    /// Read mode's left-hand page (0-based); the right pane shows the next one.
    pub read_page: Option<usize>,
    /// Byte offset of the reader's place. Only turning the page moves it; zooming doesn't.
    pub read_top: usize,
    /// Pages in the document at the current pane size and zoom.
    pub read_page_count: usize,
    /// Byte offset at the top of each read-mode page, from the last layout.
    pub read_page_starts: Vec<usize>,
    pub invisibility_mode: bool,
    pub print_layout: bool,
    pub notifications: Vec<Notification>,
    pub show_message_log: bool,
    /// Window-scoped keybind dispatch requested by an app effect.
    pub pending_keybinds: Vec<crate::keybinds::KeybindAction>,
    /// Underline Mode / Paintbrush: applied to each mouse selection on mouse-up.
    pub brush: Option<crate::document_ops::FormatOp>,
    /// Repair Paragraph Integrity: the bar's card heading and phrase.
    pub repair_integrity: Option<RepairState>,
    /// Recover Previous Version: the active file's versions, newest first.
    pub version_list: Option<Vec<(std::path::PathBuf, std::time::SystemTime)>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepairState {
    pub card: usize,
    pub phrase: String,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            file_context_menu: None,
            nav_context_menu: None,
            editor_context_menu: None,
            find_bar: None,
            command_palette: None,
            dropzone: Vec::new(),
            settings_visible: false,
            welcome_visible: false,
            show_formatting: false,
            font_import_modal_open: false,
            pending_close: None,
            close_queue: Vec::new(),
            sidebar_visible: true,
            word_count_visible: false,
            timer: crate::timer::TimerState::default(),
            prep_timer: crate::timer::PrepTimerState::new(5),
            timer_popped_out: false,
            speech_prompt: None,
            prompt_kind: PromptKind::default(),
            read_mode: false,
            sidebar_before_read_mode: true,
            read_page: None,
            read_top: 0,
            read_page_count: 1,
            read_page_starts: Vec::new(),
            invisibility_mode: false,
            print_layout: false,
            notifications: Vec::new(),
            show_message_log: false,
            pending_keybinds: Vec::new(),
            brush: None,
            repair_integrity: None,
            version_list: None,
        }
    }
}

/// Vim state shared across tabs: registers, macros, searches, and repeat state.
pub struct GlobalVimState {
    pub vim_enabled: bool,
    pub vim_keybinds: crate::vim_keybinds::VimKeybinds,
    pub pending_vim_action: Option<crate::keybinds::KeybindAction>,
    /// Platform work requested by a Vim command (for example `:e path`).
    pub pending_effects: Vec<crate::app::command::AppEffect>,
    pub vim_macros: HashMap<char, Vec<RecordedVimKey>>,
    vim_macro_recording: Option<(char, Vec<RecordedVimKey>)>,
    vim_macro_record_pending: bool,
    pub vim_last_macro_register: Option<char>,
    pub registers: HashMap<char, String>,
    pub register_formats: HashMap<char, String>,
    pub pending_clipboard_sync: Option<(String, String)>,
    pub last_search: Option<(String, bool)>,
    pub last_change: Option<VimChange>,
    pub(crate) vim_change_recording: Option<Vec<RecordedVimKey>>,
    vim_insertion_recording: Option<String>,
    vim_pending_change_before_insert: Option<(char, Vec<RecordedVimKey>)>,
}

impl Default for GlobalVimState {
    fn default() -> Self {
        Self {
            vim_enabled: false,
            vim_keybinds: crate::vim_keybinds::VimKeybinds::defaults(),
            pending_vim_action: None,
            pending_effects: Vec::new(),
            vim_macros: HashMap::new(),
            vim_macro_recording: None,
            vim_macro_record_pending: false,
            vim_last_macro_register: None,
            registers: HashMap::new(),
            register_formats: HashMap::new(),
            pending_clipboard_sync: None,
            last_search: None,
            last_change: None,
            vim_change_recording: None,
            vim_insertion_recording: None,
            vim_pending_change_before_insert: None,
        }
    }
}

/// `active_tab` when neither pane shows a document. Past the end of any list, so `tabs.get` is `None`.
pub const NO_DOCUMENT: usize = usize::MAX;

/// What a tab that isn't a Word document shows. A new kind goes here and in
/// `MainWindow::pane_view`; documents are `Tab`s, which are autosaved and restored as `.docx`.
#[derive(Clone, Debug, PartialEq)]
pub enum TabKind {
    Pdf(PathBuf),
    /// An AI chat, by its conversation's id.
    Chat(String),
}

pub struct ViewTab {
    pub id: TabId,
    pub kind: TabKind,
}

/// One tab as the tab bar draws it.
#[derive(Clone)]
pub struct StripTab {
    pub id: TabId,
    pub title: String,
    pub modified: bool,
    /// `None` for a document.
    pub kind: Option<TabKind>,
    /// The pane whose tabs it is among.
    pub pane: Pane,
    /// On top in that pane.
    pub shown: bool,
}

/// Tab, pane, and filesystem-navigation state.
pub struct WorkspaceState {
    /// The open Word documents. `AppState::strip` has every tab, in the order shown.
    pub tabs: Vec<Tab>,
    /// Index in `tabs` of the document that commands act on: the focused pane's, else the other
    /// pane's, else `NO_DOCUMENT`. Only `set_panes` moves it.
    pub active_tab: usize,
    /// Tabs that aren't documents.
    pub views: Vec<ViewTab>,
    /// Order of the tab bar. May miss new tabs or name closed ones: read it through `strip`.
    pub tab_order: Vec<TabId>,
    /// The second pane's tabs; all others are the first pane's. Only `set_panes` and the functions
    /// that split change it.
    pub second_tabs: Vec<TabId>,
    /// The document last shown, for commands that need one while none is on screen.
    pub last_document: Option<TabId>,
    pub pending_focus_editor: Option<Pane>,
    pub next_tab_id: usize,
    pub closed_tabs: Vec<PathBuf>,
    pub working_directory: PathBuf,
    pub file_tree: Vec<FileNode>,
    pub split_view: bool,
    pub secondary_tab_id: Option<TabId>,
    pub focused_pane: Pane,
    pub primary_tab_id: Option<TabId>,
    pub split_ratio: f32,
    pub split_dragging: bool,
    /// Explicitly marked speech doc (`speech_tab_id` falls back to a title match).
    pub speech_tab: Option<TabId>,
    /// Goes up with every request to open a PDF, so asking for the same one again is noticed.
    pub pdf_requests: usize,
}

/// The shared application state, owned as a GPUI Model and read/written by all views.
pub struct AppState {
    workspace: WorkspaceState,
    ui: UiState,
    global_vim: GlobalVimState,
    /// Canonical persisted preferences; no writable scalar mirrors.
    preferences: crate::preferences::Preferences,
    /// Session-only sidebar width, clamped by its setter.
    sidebar_width: f32,
    /// Pending file-tree paste: source path and whether to cut rather than copy.
    copied_file: Option<(PathBuf, bool)>,
    /// Trimmed words persisted separately in search_word_list.txt.
    search_word_list: Vec<String>,
    /// Parsed `from -> to` autocorrect entries; the raw text lives in autocorrect.txt.
    autocorrect_entries: Vec<(String, String)>,
    sidebar_mode: SidebarMode,
    recovery: RecoveryState,
    keybinds: crate::keybinds::Keybinds,
    /// Imported (dark, light) palettes; resolve through current_palette().
    custom_theme: Option<(crate::theme::Palette, crate::theme::Palette)>,
    /// Session-only document zoom, not application chrome zoom.
    zoom: f32,
    /// Instance-specific path so tests never write the user's settings.
    settings_path: PathBuf,
    /// Where pre-save versions live; a field so tests stay out of the real app data folder.
    pub(crate) versions_root: PathBuf,
    /// Where Quick Cards live; a field so tests stay out of the real app data folder.
    pub(crate) quick_cards_root: PathBuf,
    /// Parsed outlines of files that are not open, keyed by disk stamp.
    pub(crate) outline_cache: crate::outline_cache::OutlineCache,
    /// Lowercase words; Rc avoids cloning the dictionary on every render.
    user_dictionary: Rc<HashSet<String>>,
    /// Files already in the auto-open folder (or saved there by us).
    pub(crate) auto_open_seen: HashSet<PathBuf>,
    pub(crate) auto_open_primed: bool,
}

impl AppState {
    pub(crate) fn sidebar_width(&self) -> f32 {
        self.sidebar_width
    }
    pub(crate) fn sidebar_mode(&self) -> SidebarMode {
        self.sidebar_mode
    }
    pub(crate) fn copied_file(&self) -> Option<&(PathBuf, bool)> {
        self.copied_file.as_ref()
    }
    pub(crate) fn search_word_list(&self) -> &[String] {
        &self.search_word_list
    }
    pub(crate) fn recovery(&self) -> &RecoveryState {
        &self.recovery
    }
    pub(crate) fn keybinds(&self) -> &crate::keybinds::Keybinds {
        &self.keybinds
    }
    pub(crate) fn zoom(&self) -> f32 {
        self.zoom
    }
    pub(crate) fn user_dictionary(&self) -> &Rc<HashSet<String>> {
        &self.user_dictionary
    }

    pub(crate) fn workspace(&self) -> &WorkspaceState {
        &self.workspace
    }

    pub(crate) fn ui(&self) -> &UiState {
        &self.ui
    }

    pub(crate) fn preferences(&self) -> &crate::preferences::Preferences {
        &self.preferences
    }

    pub(crate) fn global_vim(&self) -> &GlobalVimState {
        &self.global_vim
    }
}

#[cfg(test)]
impl AppState {
    pub(crate) fn ai_test_state(lines: &[&str]) -> Self {
        crate::state::editing::tests::make_state(&lines.join("\n"), 0, None)
    }
    pub(crate) fn ai_test_set_workdir(&mut self, dir: PathBuf) {
        self.workspace.working_directory = dir;
    }
    pub(crate) fn ai_test_set_path(&mut self, id: TabId, path: PathBuf) {
        if let Some(tab) = self.workspace.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.file_path = Some(path);
        }
    }
}

/// The last repeatable change — see `AppState.last_change`.
#[derive(Clone, Debug, PartialEq)]
pub enum VimChange {
    /// A non-inserting operator plus the keys that completed it.
    Operator(char, Vec<RecordedVimKey>),
    /// `c` plus its completion keystrokes, plus the text typed in the
    /// Insert session it led into.
    OperatorInsert(char, Vec<RecordedVimKey>, String),
    /// A plain `i`/`a`/`I`/`A`-style insertion with no preceding operator.
    Insertion(String),
}

/// One recorded keystroke, captured verbatim so macro replay can feed it
/// back through the same key-handling path a live keypress takes.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedVimKey {
    pub key: String,
    pub shift: bool,
    pub key_char: Option<String>,
}

/// Line-based card styles: bold, size, extras and centering on the whole line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardStyleKind {
    Pocket,
    Hat,
    Block,
    Tag,
}

impl CardStyleKind {
    fn is_centered(&self) -> bool {
        matches!(
            self,
            CardStyleKind::Pocket | CardStyleKind::Hat | CardStyleKind::Block
        )
    }

    /// The run marker that identifies the style; `heading_level` is also the markdown and Nav
    /// depth.
    fn card_style(&self) -> CardStyle {
        match self {
            CardStyleKind::Pocket => CardStyle::Pocket,
            CardStyleKind::Hat => CardStyle::Hat,
            CardStyleKind::Block => CardStyle::Block,
            CardStyleKind::Tag => CardStyle::Tag,
        }
    }

    fn heading_level(&self) -> u8 {
        match self {
            CardStyleKind::Pocket => 1,
            CardStyleKind::Hat => 2,
            CardStyleKind::Block => 3,
            CardStyleKind::Tag => 4,
        }
    }
}

/// In `app_data_dir()`: writing beside the executable breaks signed or read-only installs.
pub fn settings_conf_path() -> PathBuf {
    crate::recovery::app_data_dir().join("settings.conf")
}

/// The read-only defaults: beside the binary, macOS `../Resources`, then a relative path.
pub fn bundled_default_settings_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join("default_settings.conf");
            if beside.exists() {
                return beside;
            }
            // macOS .app: Contents/MacOS/vimbatim -> Contents/Resources/
            let resources = dir.join("../Resources/default_settings.conf");
            if resources.exists() {
                return resources;
            }
        }
    }
    PathBuf::from("default_settings.conf")
}

/// Seeds settings.conf on first launch; best-effort, loaders have defaults.
pub fn ensure_settings_file() {
    if seed_settings_file(&settings_conf_path(), &bundled_default_settings_path()) {
        FIRST_LAUNCH.store(true, Ordering::Relaxed);
    }
}

/// Set by `ensure_settings_file` when it seeds settings.conf, i.e. first launch.
pub(crate) static FIRST_LAUNCH: AtomicBool = AtomicBool::new(false);

/// Copies `bundled` to `path` when `path` does not exist. True only when that
/// copy happened.
pub fn seed_settings_file(path: &Path, bundled: &Path) -> bool {
    if path.exists() {
        return false;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::copy(bundled, path) {
        Ok(_) => true,
        Err(e) => {
            log_line(&format!("[settings] couldn't seed {}: {e}", path.display()));
            false
        }
    }
}

/// The crash log, at one predictable path per OS.
pub fn crash_log_path() -> PathBuf {
    crate::recovery::app_data_dir().join("crash.log")
}

/// Use instead of println!: with `windows_subsystem = "windows"` there is no stdout and printing
/// panics.
pub fn log_line(msg: &str) {
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{msg}");
    }
}

/// Home (Documents on Windows), not the CWD, which is arbitrary for double-clicked apps.
fn default_working_directory() -> PathBuf {
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .map(|home| home.join("Documents"))
    } else {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Documents"))
    };
    let path = base
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .join("Vimbatim");
    let _ = std::fs::create_dir_all(&path);
    path
}
fn save_working_directory(path: &std::path::Path, dir: &std::path::Path) -> std::io::Result<()> {
    crate::preferences::Preferences::update(path, "working_directory", &dir.display().to_string())
}
/// Expanded folders as one `|`-joined line.
pub(crate) fn save_expanded_dirs(path: &std::path::Path, dirs: &[PathBuf]) -> std::io::Result<()> {
    let joined = dirs
        .iter()
        .map(|d| d.display().to_string())
        .collect::<Vec<_>>()
        .join("|");
    crate::preferences::Preferences::update(path, "expanded_dirs", &joined)
}

/// Appends `.docx` rather than `set_extension`, which would eat "neg.v2".
pub fn clamp_shrink_size_points(points: u16) -> u16 {
    points.clamp(4, 48)
}

pub fn clamp_emphasis_size_points(points: u16) -> u16 {
    points.clamp(4, 48)
}

pub fn clamp_card_size_points(points: u16) -> u16 {
    points.clamp(4, 48)
}

/// Zero would divide by zero.
pub fn clamp_spreading_wpm(wpm: u32) -> u32 {
    wpm.clamp(50, 1000)
}

/// 1.0 renders as before the setting existed.
pub const DEFAULT_LINE_SPACING: f32 = 1.0;

/// NaN survives `clamp`, so check for non-finite first.
pub fn clamp_line_spacing(spacing: f32) -> f32 {
    if !spacing.is_finite() {
        return DEFAULT_LINE_SPACING;
    }
    spacing.clamp(0.5, 3.0)
}
/// `spoken` (tags plus highlighted text) drives the time estimate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentStats {
    pub total_words: usize,
    pub tag_words: usize,
    pub highlighted_words: usize,
    pub cite_words: usize,
    pub spoken_words: usize,
}

impl DocumentStats {
    /// `spoken_words` at `wpm`, as `(minutes, seconds)`.
    pub fn estimated_time(&self, wpm: u32) -> (u64, u64) {
        let wpm = clamp_spreading_wpm(wpm) as f64;
        let seconds = (self.spoken_words as f64 / wpm * 60.0).round() as u64;
        (seconds / 60, seconds % 60)
    }
}

/// Word stats for a slice of paragraphs. Cite runs count as spoken unless
/// highlighted (highlighted runs are already counted there).
pub fn stats_for(p: &[Paragraph]) -> DocumentStats {
    let mut stats = DocumentStats::default();
    for para in p {
        let text: String = para.runs.iter().map(|r| r.text.as_str()).collect();
        stats.total_words += count_words(&text);
        if para.heading == 4 {
            stats.tag_words += count_words(&text);
        }
        for run in &para.runs {
            if run.highlight {
                stats.highlighted_words += count_words(&run.text);
            } else if run.style == Some(CardStyle::Cite) {
                stats.cite_words += count_words(&run.text);
            }
        }
    }
    stats.spoken_words = stats.tag_words + stats.highlighted_words + stats.cite_words;
    stats
}

/// Whitespace-delimited word count — the same rule Word's own counter uses,
/// and the only one that matches what a user eyeballing a page expects.
fn count_words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// ASCII-only case folding keeps byte offsets exact; `to_lowercase` can change lengths.
pub(crate) fn find_from(content: &str, needle: &str, from: usize) -> Option<usize> {
    if needle.is_empty() || needle.len() > content.len() {
        return None;
    }
    let last = content.len() - needle.len();
    (from.min(content.len())..=last)
        .filter(|i| content.is_char_boundary(*i) && content.is_char_boundary(i + needle.len()))
        .find(|i| content[*i..i + needle.len()].eq_ignore_ascii_case(needle))
}

/// Last occurrence of `needle` that *starts* strictly before `before`. The
/// backward counterpart of `find_from`, with the same ASCII-folding caveat.
pub(crate) fn rfind_before(content: &str, needle: &str, before: usize) -> Option<usize> {
    if needle.is_empty() || needle.len() > content.len() || before == 0 {
        return None;
    }
    // `before - 1`, not saturating: at 0 the search must wrap.
    let last = (content.len() - needle.len()).min(before - 1);
    (0..=last)
        .rev()
        .filter(|i| content.is_char_boundary(*i) && content.is_char_boundary(i + needle.len()))
        .find(|i| content[*i..i + needle.len()].eq_ignore_ascii_case(needle))
}

// ── Search From List matching; returns (start, end) since match lengths differ ──

/// Whole-word test; an apostrophe counts as a boundary.
fn is_whole_word_at(content: &str, start: usize, end: usize) -> bool {
    let before_ok = content[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric());
    let after_ok = content[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric());
    before_ok && after_ok
}

/// Earliest match of any word at or after `from`.
pub(crate) fn find_list_from(
    content: &str,
    words: &[String],
    whole_words: bool,
    from: usize,
) -> Option<(usize, usize)> {
    words
        .iter()
        .filter_map(|word| {
            // Keep scanning past non-whole-word hits.
            let mut at = from;
            loop {
                let start = find_from(content, word, at)?;
                let end = start + word.len();
                if !whole_words || is_whole_word_at(content, start, end) {
                    return Some((start, end));
                }
                at = start + 1;
            }
        })
        .min()
}

/// Last match of any word in `words` that *starts* strictly before `before`,
/// as `(start, end)`. The backward counterpart of `find_list_from`.
pub(crate) fn rfind_list_before(
    content: &str,
    words: &[String],
    whole_words: bool,
    before: usize,
) -> Option<(usize, usize)> {
    words
        .iter()
        .filter_map(|word| {
            let mut bound = before;
            loop {
                let start = rfind_before(content, word, bound)?;
                let end = start + word.len();
                if !whole_words || is_whole_word_at(content, start, end) {
                    return Some((start, end));
                }
                bound = start; // strictly-before, so this can't loop forever
            }
        })
        .max()
}

/// All matches in Next's order, O(words x len); repeated `find_list_from` would be quadratic.
pub(crate) fn list_matches(
    content: &str,
    words: &[String],
    whole_words: bool,
) -> Vec<(usize, usize)> {
    let mut all: Vec<(usize, usize)> = Vec::new();
    for word in words {
        let mut at = 0;
        while let Some(start) = find_from(content, word, at) {
            let end = start + word.len();
            if !whole_words || is_whole_word_at(content, start, end) {
                all.push((start, end));
            }
            at = start + 1;
        }
    }
    all.sort_unstable();

    let mut out = Vec::new();
    let mut at = 0;
    for (start, end) in all {
        if start >= at {
            out.push((start, end));
            at = end.max(start + 1);
        }
    }
    out
}

/// Drop blank lines so the word count is honest.
pub(crate) fn parse_word_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub(crate) fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

pub fn with_docx_extension(path: &Path) -> PathBuf {
    let already_docx = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("docx"));
    if already_docx {
        return path.to_path_buf();
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".docx");
    path.with_file_name(name)
}

/// Highlight and font custom colors are separate lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomColorTarget {
    Font,
    Highlight,
}

impl CustomColorTarget {
    /// The settings.conf `[FORMATTING]` key this list is stored under.
    pub fn settings_key(self) -> &'static str {
        match self {
            CustomColorTarget::Font => "custom_font_colors",
            CustomColorTarget::Highlight => "custom_highlight_colors",
        }
    }
}

/// ponytail: oldest dropped past the cap; add a manage-colors UI if more are needed.
pub const MAX_CUSTOM_COLORS: usize = 16;
pub(crate) fn save_custom_colors(
    path: &std::path::Path,
    key: &str,
    colors: &[u32],
) -> std::io::Result<()> {
    let joined = colors
        .iter()
        .map(|c| format!("{c:06x}"))
        .collect::<Vec<_>>()
        .join("|");
    crate::theme::save_setting_line(path, key, &joined)
}
/// One lowercased word per line; separate from settings.conf as it grows without bound.
pub fn user_dictionary_path() -> PathBuf {
    settings_conf_path().with_file_name("user_dictionary.txt")
}

/// Imported theme copy, so it survives the original moving.
pub fn custom_theme_path() -> PathBuf {
    settings_conf_path().with_file_name("custom_theme.toml")
}

/// Where Search From List keeps its words — one per line, beside settings.conf.
/// See `AppState.search_word_list` for why this isn't a settings.conf key.
pub fn search_word_list_path() -> PathBuf {
    settings_conf_path().with_file_name("search_word_list.txt")
}

/// Where the autocorrect list lives: raw `from -> to` lines, beside settings.conf.
pub fn autocorrect_list_path() -> PathBuf {
    settings_conf_path().with_file_name("autocorrect.txt")
}

/// Reads the word list back. A missing file is the normal state before the
/// user has written one, not an error.
pub(crate) fn load_word_list(path: &std::path::Path) -> Vec<String> {
    parse_word_list(&std::fs::read_to_string(path).unwrap_or_default())
}

/// Errors are logged; the in-memory list still works.
pub(crate) fn save_word_list(path: &std::path::Path, words: &[String]) {
    if let Err(e) = std::fs::write(path, words.join("\n")) {
        log_line(&format!("[settings] failed to save search word list: {e}"));
    }
}

/// Lowercased on load; a missing file is normal.
fn load_user_dictionary(path: &std::path::Path) -> HashSet<String> {
    std::fs::read_to_string(path)
        .map(|contents| {
            contents
                .lines()
                .map(|l| l.trim().to_lowercase())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

mod ai_bridge;
pub(crate) use ai_bridge::{ai_match, AiSelection, AiStyle};
mod editing;
mod preferences;
mod ui;
mod vim;
mod vim_dispatch;
mod vim_motion;
mod workspace;

pub(crate) use vim_motion::{
    is_vim_reserved_normal_key, matches_shifted_symbol, vim_find_target_char,
};
