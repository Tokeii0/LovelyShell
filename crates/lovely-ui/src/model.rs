//! Shared UI view-model contracts and action enums connecting `titlebar`, `sidebar`,
//! `statusbar`, `inline_overlays`, `terminal_view`, `split_view`, and `app`.

use std::time::{Duration, Instant};

use cpui::IconName;
use lovely_ai::{ChatMessage, InlineAiMode, primary_command};
use lovely_config::{HistoryEntry, ShellKind, SnippetEntry, SshHostEntry};
use lovely_term::{
    DetectedLink, GitStatusInfo, GutterCommandMark, PaneId, SelectionType, Side, SplitAxis,
    SplitterPath,
};
pub use lovely_win::SystemMetrics;
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Shared summaries
// ---------------------------------------------------------------------------

/// Lightweight Shell profile summary for dropdowns, titlebar, and statusbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub shell_kind: ShellKind,
}

/// Lightweight workspace summary for top-bar switcher and sidebar header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSummary {
    pub id: Uuid,
    pub name: String,
    pub tab_count: usize,
    pub active: bool,
}

/// Compact status dot displayed beside each vertical tab.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabStatusDot {
    #[default]
    Idle,
    Running,
    Success,
    Error,
}

/// Vertical tab entry shown in the left sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarTabSummary {
    pub id: Uuid,
    pub title: String,
    pub cwd_short: Option<String>,
    pub shell_kind: ShellKind,
    pub active: bool,
    pub pinned: bool,
    pub pane_count: usize,
    pub status: TabStatusDot,
    pub has_unread_bell: bool,
}

// ---------------------------------------------------------------------------
// Titlebar
// ---------------------------------------------------------------------------

/// Immutable per-frame view model for the custom slim top bar.
#[derive(Debug, Clone)]
pub struct TitlebarView {
    pub sidebar_visible: bool,
    pub workspaces: Vec<WorkspaceSummary>,
    pub active_workspace_name: String,
    pub active_title: String,
    pub profiles: Vec<ProfileSummary>,
    pub broadcast_active: bool,
    pub zoom_active: bool,
    pub window_maximized: bool,
    pub show_window_controls: bool,
}

/// Actions emitted by the custom top bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TitlebarAction {
    ToggleSidebar,
    SwitchWorkspace(Uuid),
    CreateWorkspace(String),
    NewTab(Option<String>),
    OpenCommandPalette,
    OpenAiInline,
    SplitHorizontal,
    SplitVertical,
    ToggleBroadcast,
    ToggleZoom,
    OpenSettings,
    MinimizeWindow,
    ToggleMaximizeWindow,
    CloseWindow,
}

// ---------------------------------------------------------------------------
// Sidebar
// ---------------------------------------------------------------------------

/// Active panel tab inside the collapsible left sidebar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SidebarSection {
    #[default]
    Workspaces,
    Snippets,
    History,
    Ssh,
    Ai,
}

impl SidebarSection {
    pub const ALL: &'static [Self] = &[
        Self::Workspaces,
        Self::Snippets,
        Self::History,
        Self::Ssh,
        Self::Ai,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Workspaces => "工作区",
            Self::Snippets => "片段",
            Self::History => "历史",
            Self::Ssh => "SSH",
            Self::Ai => "AI",
        }
    }

    pub const fn icon(self) -> IconName {
        match self {
            Self::Workspaces => IconName::Terminal,
            Self::Snippets => IconName::Code,
            Self::History => IconName::History,
            Self::Ssh => IconName::Server,
            Self::Ai => IconName::Sparkle,
        }
    }
}

/// Inline editor buffer for creating/editing a command snippet inside the sidebar.
#[derive(Debug, Clone, Default)]
pub struct SnippetDraft {
    pub editing_id: Option<Uuid>,
    pub name: String,
    pub command: String,
    pub tags_csv: String,
    pub auto_run: bool,
}

/// Inline editor buffer for creating/editing a custom SSH host inside the sidebar.
#[derive(Debug, Clone)]
pub struct SshHostDraft {
    pub editing_id: Option<String>,
    pub alias: String,
    pub host_name: String,
    pub user: String,
    pub port_str: String,
    pub identity_file: String,
    pub favorite: bool,
}

impl Default for SshHostDraft {
    fn default() -> Self {
        Self {
            editing_id: None,
            alias: String::new(),
            host_name: String::new(),
            user: String::new(),
            port_str: "22".into(),
            identity_file: String::new(),
            favorite: false,
        }
    }
}

/// Mutable UI input/editor state owned by the sidebar across frames.
#[derive(Debug, Clone, Default)]
pub struct SidebarUiState {
    pub section: SidebarSection,
    pub snippet_query: String,
    pub snippet_tag: Option<String>,
    pub snippet_draft: Option<SnippetDraft>,
    pub history_query: String,
    pub ssh_query: String,
    pub ssh_draft: Option<SshHostDraft>,
    pub ai_input: String,
    pub renaming_tab_id: Option<Uuid>,
    pub rename_buf: String,
    pub creating_workspace: bool,
    pub renaming_workspace_id: Option<Uuid>,
    pub workspace_name_buf: String,
}

/// Borrowed per-frame view model rendered by the collapsible left sidebar.
#[derive(Debug, Clone)]
pub struct SidebarView<'a> {
    pub width: f32,
    pub workspaces: &'a [WorkspaceSummary],
    pub active_workspace_id: Option<Uuid>,
    pub tabs: &'a [SidebarTabSummary],
    pub profiles: &'a [ProfileSummary],
    pub snippets: &'a [SnippetEntry],
    pub snippet_tags: &'a [String],
    pub history: &'a [HistoryEntry],
    pub ssh_hosts: &'a [SshHostEntry],
    pub ai_messages: &'a [ChatMessage],
    pub ai_streaming: bool,
    pub ai_include_context: bool,
    pub ai_model_name: &'a str,
    pub ai_error: Option<&'a str>,
}

/// Actions emitted by the left sidebar across all 5 sections.
#[derive(Debug, Clone)]
pub enum SidebarAction {
    SwitchSection(SidebarSection),
    ResizeWidth(f32),
    SwitchWorkspace(Uuid),
    CreateWorkspace(String),
    RenameWorkspace { id: Uuid, name: String },
    DeleteWorkspace(Uuid),
    SelectTab(Uuid),
    PinTab { id: Uuid, pinned: bool },
    RenameTab { id: Uuid, title: Option<String> },
    DuplicateTab(Uuid),
    CloseTab(Uuid),
    CloseOtherTabs(Uuid),
    NewTab(Option<String>),
    SnippetInsert(String),
    SnippetRun(String),
    SnippetSave(SnippetEntry),
    SnippetDelete(Uuid),
    HistoryInsert(String),
    HistoryRun(String),
    HistoryDelete(Uuid),
    HistoryClear,
    SshConnect(SshHostEntry),
    SshSave(SshHostEntry),
    SshDelete(String),
    SshToggleFavorite(String),
    AiSend(String),
    AiCancel,
    AiToggleContext(bool),
    AiClearChat,
    AiCodeCopy(String),
    AiCodeInsert(String),
    AiCodeRun(String),
}

// ---------------------------------------------------------------------------
// Statusbar
// ---------------------------------------------------------------------------

/// Summary of the most recent OSC 133 tracked command in the active pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastCommandStatus {
    pub command_id: u64,
    pub command_text: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub duration_ms: Option<u64>,
}

impl LastCommandStatus {
    /// Format a compact human-readable duration (`42ms`, `1.2s`, `2m 15s`).
    pub fn format_duration(ms: u64) -> String {
        if ms < 1_000 {
            format!("{ms}ms")
        } else if ms < 60_000 {
            format!("{:.1}s", (ms as f64) / 1_000.0)
        } else {
            let secs = ms / 1_000;
            format!("{}m {}s", secs / 60, secs % 60)
        }
    }
}

/// Immutable per-frame view model for the bottom status bar.
#[derive(Debug, Clone)]
pub struct StatusbarView {
    pub cwd: Option<String>,
    pub git: Option<GitStatusInfo>,
    pub profile_id: String,
    pub profile_name: String,
    pub shell_kind: ShellKind,
    pub profiles: Vec<ProfileSummary>,
    pub last_command: Option<LastCommandStatus>,
    pub broadcast_active: bool,
    pub zoom_active: bool,
    pub log_highlight_active: bool,
    pub cols: u16,
    pub rows: u16,
    pub encoding: String,
    pub toast_text: Option<String>,
}

/// Optional version & update availability badge shown at the far bottom-right of the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusbarVersionBadge {
    pub current_version: String,
    pub available_version: Option<String>,
    pub checking: bool,
}

/// Actions emitted by the bottom status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusbarAction {
    CopyCwd(String),
    RevealCwdInExplorer(String),
    DiagnoseLastError(u64),
    ToggleBroadcast,
    ToggleZoom,
    ToggleLogHighlight,
    OpenSettings,
    SwitchProfile(String),
}

// ---------------------------------------------------------------------------
// Floating in-pane overlays & toasts
// ---------------------------------------------------------------------------

/// Live regex search bar state (`Ctrl+Shift+F`).
#[derive(Debug, Clone, Default)]
pub struct SearchOverlayState {
    pub open: bool,
    pub query: String,
    pub regex_enabled: bool,
    pub case_sensitive: bool,
    pub match_count: usize,
    pub current_match: usize,
    pub just_opened: bool,
}

impl SearchOverlayState {
    pub fn open(&mut self) {
        self.open = true;
        self.just_opened = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.just_opened = false;
    }

    pub fn count_label(&self) -> String {
        if self.match_count == 0 {
            "0/0".into()
        } else {
            let cur = (self.current_match + 1).min(self.match_count);
            format!("{cur}/{}", self.match_count)
        }
    }
}

/// Inline AI command bar state (`Ctrl+K`).
#[derive(Debug, Clone, Default)]
pub struct InlineAiOverlayState {
    pub open: bool,
    pub mode: InlineAiMode,
    pub prompt: String,
    pub response: String,
    pub streaming: bool,
    pub error: Option<String>,
    pub just_opened: bool,
}

impl InlineAiOverlayState {
    pub fn open(&mut self, mode: InlineAiMode) {
        self.open = true;
        self.mode = mode;
        self.error = None;
        self.just_opened = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.streaming = false;
        self.error = None;
        self.just_opened = false;
    }

    pub fn primary_command(&self) -> Option<String> {
        primary_command(&self.response)
    }
}

/// Popover menu state triggered when clicking an OSC 133 command gutter dot.
#[derive(Debug, Clone, Default)]
pub struct GutterMenuState {
    pub open: bool,
    pub pane_id: Option<PaneId>,
    pub mark: Option<GutterCommandMark>,
    pub anchor: (f32, f32),
    pub command_text: String,
    pub has_output: bool,
}

impl GutterMenuState {
    pub fn open(
        &mut self,
        pane_id: PaneId,
        mark: GutterCommandMark,
        anchor: (f32, f32),
        command_text: String,
        has_output: bool,
    ) {
        self.open = true;
        self.pane_id = Some(pane_id);
        self.mark = Some(mark);
        self.anchor = anchor;
        self.command_text = command_text;
        self.has_output = has_output;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.pane_id = None;
        self.mark = None;
        self.command_text.clear();
        self.has_output = false;
    }
}

/// Visual tone for transient floating feedback toast pills.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToastTone {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

/// Short transient UI feedback toast (e.g. `已复制`, `配置已重载`).
#[derive(Debug, Clone)]
pub struct ToastState {
    pub message: String,
    pub tone: ToastTone,
    pub expires_at: Instant,
}

impl ToastState {
    pub fn show(message: impl Into<String>, tone: ToastTone, duration: Duration) -> Self {
        Self {
            message: message.into(),
            tone,
            expires_at: Instant::now() + duration,
        }
    }

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }
}

/// Actions emitted by in-pane floating overlays (search, `Ctrl+K` AI, gutter menu).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayAction {
    SearchQueryChanged {
        query: String,
        regex_enabled: bool,
        case_sensitive: bool,
    },
    SearchNext,
    SearchPrev,
    SearchClose,
    AiInlineModeChanged(InlineAiMode),
    AiInlineSubmit {
        mode: InlineAiMode,
        prompt: String,
    },
    AiInlineCancel,
    AiInlineExecute(String),
    AiInlineInsert(String),
    AiInlineCopy(String),
    AiInlineClose,
    GutterCopyCommand {
        pane_id: PaneId,
        command_id: u64,
    },
    GutterCopyOutput {
        pane_id: PaneId,
        command_id: u64,
    },
    GutterRerun {
        pane_id: PaneId,
        command_id: u64,
    },
    GutterAiDiagnose {
        pane_id: PaneId,
        command_id: u64,
    },
    GutterClose,
}

/// Lifecycle phase of the in-app GitHub Releases auto-updater modal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UpdateModalPhase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        notes: String,
        html_url: String,
        size_bytes: u64,
    },
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
    },
    Verifying {
        version: String,
    },
    ReadyToInstall {
        version: String,
    },
    Error(String),
}

/// Stateful backing data for the software update modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateModalState {
    pub open: bool,
    pub current_version: String,
    pub phase: UpdateModalPhase,
}

impl UpdateModalState {
    pub fn new(current_version: impl Into<String>) -> Self {
        Self {
            open: false,
            current_version: current_version.into(),
            phase: UpdateModalPhase::Idle,
        }
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn close(&mut self) {
        self.open = false;
    }
}

/// Actions emitted by the software update modal (`inline_overlays::render_update_modal`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateModalAction {
    CheckNow,
    Download,
    CancelDownload,
    InstallAndRestart,
    OpenReleasePage(String),
    Close,
}

/// Decoupled view status for Windows 11 Default Terminal registration and delegation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultTerminalViewStatus {
    pub developer_mode_enabled: bool,
    pub console_host_available: bool,
    pub sparse_package_registered: bool,
    pub com_registry_registered: bool,
    pub is_active_default: bool,
    pub context_menu_registered: bool,
    pub busy: bool,
    pub feedback: Option<String>,
    pub feedback_is_error: bool,
}

/// Actions emitted by the Settings -> Desktop -> Default Terminal section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultTerminalAction {
    RegisterSparsePackage,
    UnregisterSparsePackage,
    SetAsDefault,
    RestoreDefault,
    RegisterContextMenu,
    UnregisterContextMenu,
    OpenWindowsSettings,
    OpenExecutionAliasesSettings,
    RefreshStatus,
}

// ---------------------------------------------------------------------------
// Terminal pane & recursive split view
// ---------------------------------------------------------------------------

/// Rendering & interaction metadata passed to a single terminal pane view.
#[derive(Debug, Clone)]
pub struct TerminalPaneMeta {
    pub pane_id: PaneId,
    pub custom_area_tag: u32,
    pub focused: bool,
    pub revision: u64,
    pub title: String,
    pub cwd: Option<String>,
    pub wsl_distro: Option<String>,
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    pub cursor_blink: bool,
    pub inactive_dim: f32,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    pub padding_x: f32,
    pub padding_y: f32,
}

/// Actions emitted by a terminal pane (`terminal_view`).
#[derive(Debug, Clone)]
pub enum TerminalPaneAction {
    Focus(PaneId),
    SendBytes {
        pane_id: PaneId,
        bytes: Vec<u8>,
    },
    SendPaste {
        pane_id: PaneId,
        text: String,
    },
    Resize {
        pane_id: PaneId,
        cols: u16,
        rows: u16,
    },
    ScrollDelta {
        pane_id: PaneId,
        lines: i32,
    },
    StartSelection {
        pane_id: PaneId,
        col: usize,
        row: usize,
        side: Side,
        ty: SelectionType,
    },
    UpdateSelection {
        pane_id: PaneId,
        col: usize,
        row: usize,
        side: Side,
    },
    FinishSelection {
        pane_id: PaneId,
        copy_to_clipboard: bool,
    },
    ClearSelection(PaneId),
    CopySelection(PaneId),
    OpenLink {
        pane_id: PaneId,
        link: DetectedLink,
    },
    OpenGutterMenu {
        pane_id: PaneId,
        mark: GutterCommandMark,
        anchor: (f32, f32),
    },
    ContextMenuPaste(PaneId),
    SplitPane {
        pane_id: PaneId,
        axis: SplitAxis,
    },
    ClosePane(PaneId),
    ClearPane(PaneId),
    RequestRepaint,
}

/// Actions emitted by the recursive split-pane container (`split_view`).
#[derive(Debug, Clone, PartialEq)]
pub enum SplitViewAction {
    FocusPane(PaneId),
    DragSplitter { path: SplitterPath, ratio: f32 },
    ToggleZoom(PaneId),
}
