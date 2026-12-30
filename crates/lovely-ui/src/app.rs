//! Top-level CPUI 0.4.3 application controller (`LovelyApp`) wiring together
//! `lovely-config`, `lovely-term`, `lovely-ai`, `lovely-win`, and all `lovely-ui` views.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use cpui::{
    App, AppControl, Color, Frame, Key, KeyCode as CpuiKeyCode, MotionEffect, Rect, Shortcut,
    Sizing, Ui, Waker, Window,
};
use lovely_ai::{
    AiClient, AiRequestHandle, AiStreamEvent, ChatMessage, ConnectionTestResult,
    FailedCommandContext, InlineAiMode, TerminalContext,
};
use lovely_config::{
    AiConfig, AppConfig, BackdropMode, ConfigEvent, ConfigManager, HistoryEntry, HistoryStore,
    KeyAction, KeyChord, KeyCode as ConfigKeyCode, KeybindingMap, Modifiers as ConfigModifiers,
    PromptConfig, SessionState, SessionStore, ShellKind, ShellProfile, SnippetEntry, SnippetStore,
    SplitNodeState, SshHostEntry, SshStore, TabState, ThemePalette, WallpaperConfig,
    WallpaperScope, WorkspaceState, builtin_themes,
};
#[cfg(windows)]
use lovely_term::AttachedConPtyHandles;
use lovely_term::{
    DetectedLink, FocusDirection, GitStatusInfo, GitStatusMonitor, LinkTarget, PaneId,
    SessionOptions, SplitAxis, SplitNode, TermWakeupCallback, TermWakeupEvent, TerminalSession,
    sync_prompt_env_file,
};
use lovely_win::{
    CURRENT_VERSION, DefaultTerminalStatus, GlobalHotkeyManager, HotkeyEvent, IncomingHandoff,
    NotificationManager, ReleaseInfo, SingleInstanceGuard, SystemMetrics, SystemMetricsSampler,
    TrayEvent, TrayManager, UpdateCheckOutcome, UpdateDownloadEvent,
    apply_staged_update_and_relaunch, apply_window_appearance, check_latest_release_async,
    download_and_verify_async, effective_app_id, extract_hwnd, is_com_handoff_invocation,
    open_file_in_editor, open_url_or_path, open_windows_app_execution_aliases_settings,
    open_windows_default_terminal_settings, query_default_terminal_status, register_context_menu,
    register_sparse_package, restore_default_terminal, reveal_in_explorer,
    sanitize_explorer_dir_arg, set_as_default_terminal, toggle_window_visibility,
    unregister_context_menu, unregister_sparse_package,
};
use uuid::Uuid;

use crate::command_palette::{
    CommandPaletteState, PaletteCategory, PaletteItem, PaletteSelection, render_command_palette,
};
use crate::inline_overlays::{
    render_ai_inline_overlay_in_rect, render_gutter_menu, render_search_bar, render_toast,
    render_update_modal,
};
use crate::model::{
    DefaultTerminalAction, DefaultTerminalViewStatus, GutterMenuState, InlineAiOverlayState,
    LastCommandStatus, OverlayAction, ProfileSummary, SearchOverlayState, SidebarAction,
    SidebarSection, SidebarTabSummary, SidebarUiState, SidebarView, SplitViewAction,
    StatusbarAction, StatusbarVersionBadge, StatusbarView, TabStatusDot, TerminalPaneAction,
    TerminalPaneMeta, TitlebarAction, TitlebarView, ToastState, ToastTone, UpdateModalAction,
    UpdateModalPhase, UpdateModalState, WorkspaceSummary,
};
use crate::settings_view::{
    FontSlot, SettingsAction, SettingsAiCommand, SettingsState, SettingsTab, SettingsViewContext,
    render_settings_modal_with_context,
};
use crate::sidebar::render_sidebar_with_metrics;
use crate::split_view::{SplitDragState, render_split_tree_with_wallpaper};
use crate::statusbar::render_statusbar_with_version;
use crate::terminal_view::{
    PanePaintJob, TerminalViewState, WallpaperBackdrop, paint_terminal_pane,
};
use crate::theme_bridge::{
    SystemFontEntry, UiTokens, apply_runtime_fonts, list_installed_fonts, with_alpha,
};
use crate::titlebar::{TitlebarUiState, render_titlebar};
use crate::wallpaper::{RenderedWallpaper, WallpaperCache, WallpaperImage, paint_wallpaper_rect};

const TOAST_DURATION: Duration = Duration::from_secs(2);
const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 30;
const WALLPAPER_WINDOW_TAG: u32 = 1;
const WALLPAPER_VIEWPORT_TAG: u32 = 2;
const FIRST_PANE_AREA_TAG: u32 = 100;

#[derive(Clone)]
struct WallpaperPaintJob {
    rendered: RenderedWallpaper,
    origin_logical: (f32, f32),
    scale: f32,
    overlay_tint: Color,
}

impl WallpaperPaintJob {
    fn revision(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.rendered.revision.hash(&mut h);
        self.rendered.width_px.hash(&mut h);
        self.rendered.height_px.hash(&mut h);
        self.origin_logical.0.to_bits().hash(&mut h);
        self.origin_logical.1.to_bits().hash(&mut h);
        self.scale.to_bits().hash(&mut h);
        self.overlay_tint.r.to_bits().hash(&mut h);
        self.overlay_tint.g.to_bits().hash(&mut h);
        self.overlay_tint.b.to_bits().hash(&mut h);
        self.overlay_tint.a.to_bits().hash(&mut h);
        h.finish()
    }
}

struct PaneRecord {
    custom_area_tag: u32,
    profile_id: String,
    profile_name: String,
    shell_kind: ShellKind,
    wsl_distro: Option<String>,
    fallback_cwd: Option<String>,
    override_title: Option<String>,
    has_unread_bell: bool,
    last_git_cwd: Option<String>,
    last_command: Option<LastCommandStatus>,
    last_cols: u16,
    last_rows: u16,
}

struct TabRecord {
    id: Uuid,
    custom_title: Option<String>,
    pinned: bool,
    split_root: SplitNode,
    active_pane_id: PaneId,
    zoomed_pane: Option<PaneId>,
    broadcast_active: bool,
    split_drag: SplitDragState,
}

struct WorkspaceRecord {
    id: Uuid,
    name: String,
    tabs: Vec<TabRecord>,
    active_tab_id: Option<Uuid>,
}

enum AiStreamTarget {
    Inline,
    SidebarChat { message_id: Uuid },
}

struct ActiveAiStream {
    handle: AiRequestHandle,
    target: AiStreamTarget,
}

struct DefaultTerminalResult {
    status: DefaultTerminalStatus,
    feedback: Option<String>,
    is_error: bool,
}

#[derive(Default)]
struct DesktopRuntime {
    single_instance: Option<SingleInstanceGuard>,
    tray: Option<TrayManager>,
    hotkeys: Option<GlobalHotkeyManager>,
    notifications: Option<NotificationManager>,
    initialized_on_main: bool,
    registered_quake_spec: Option<String>,
    last_dwm_state: Option<(isize, bool, BackdropMode, u8)>,
    hide_requested: bool,
}

/// Complete LovelyShell application implementing [`cpui::App`].
pub struct LovelyApp {
    is_headless: bool,
    config_mgr: Option<ConfigManager>,
    config: AppConfig,
    palette: Arc<ThemePalette>,
    tokens: UiTokens,
    keymap: KeybindingMap,
    config_rx: Option<mpsc::Receiver<ConfigEvent>>,

    history_store: Option<HistoryStore>,
    snippet_store: Option<SnippetStore>,
    ssh_store: Option<SshStore>,
    discovered_ssh: Vec<SshHostEntry>,
    cached_history: Vec<HistoryEntry>,
    cached_snippets: Vec<SnippetEntry>,
    cached_ssh: Vec<SshHostEntry>,

    workspaces: Vec<WorkspaceRecord>,
    active_workspace_id: Uuid,
    panes: HashMap<PaneId, PaneRecord>,
    sessions: HashMap<PaneId, TerminalSession>,
    view_states: HashMap<PaneId, TerminalViewState>,
    paint_jobs: HashMap<u32, PanePaintJob>,
    next_area_tag: u32,

    waker_slot: Arc<OnceLock<Waker>>,
    wake_pending: Arc<AtomicBool>,
    term_tx: mpsc::Sender<TermWakeupEvent>,
    term_rx: mpsc::Receiver<TermWakeupEvent>,
    git_monitor: Option<GitStatusMonitor>,
    demo_git_status: Option<GitStatusInfo>,
    demo_primary_pane: Option<PaneId>,
    demo_refresh_gen: u64,

    ai_client: AiClient,
    ai_messages: Vec<ChatMessage>,
    ai_error: Option<String>,
    active_ai: Option<ActiveAiStream>,

    titlebar_state: TitlebarUiState,
    sidebar_state: SidebarUiState,
    palette_state: CommandPaletteState,
    settings_state: SettingsState,
    search_state: SearchOverlayState,
    ai_inline_state: InlineAiOverlayState,
    gutter_menu_state: GutterMenuState,
    toast: Option<ToastState>,

    window_focused: bool,
    force_quit: bool,
    pending_clipboard_copy: Option<String>,
    desktop: DesktopRuntime,

    // Live system font discovery & hot-reload tracking
    fonts_rx: Option<mpsc::Receiver<Vec<SystemFontEntry>>>,
    applied_font_key: (String, String, String),
    last_font_revision: u64,

    // Software wallpaper cache & paint jobs
    wallpaper_cache: WallpaperCache,
    demo_wallpaper_path: Option<String>,
    wallpaper_window_job: Option<WallpaperPaintJob>,
    wallpaper_viewport_job: Option<WallpaperPaintJob>,
    last_viewport_rect: Rect,

    // Sidebar native CPU/Memory resource monitor
    sysmon_sampler: SystemMetricsSampler,
    cached_sysmon: SystemMetrics,
    last_sysmon_sample: Option<Instant>,

    // Async AI settings actions (model list fetching & endpoint connection test)
    pending_ai_models_rx: Option<mpsc::Receiver<Result<Vec<String>, String>>>,
    pending_ai_test_rx: Option<mpsc::Receiver<ConnectionTestResult>>,

    // GitHub Releases auto-updater state
    update_modal: UpdateModalState,
    latest_release: Option<ReleaseInfo>,
    staged_update_path: Option<PathBuf>,
    update_check_rx: Option<mpsc::Receiver<UpdateCheckOutcome>>,
    update_download_rx: Option<mpsc::Receiver<UpdateDownloadEvent>>,
    update_download_cancel: Option<Arc<AtomicBool>>,
    update_api_override: Option<String>,

    // Windows 11 Default Terminal COM handoff & Settings integration
    handoff_rx: Option<mpsc::Receiver<IncomingHandoff>>,
    pending_focus_window: bool,
    default_terminal_rx: Option<mpsc::Receiver<DefaultTerminalResult>>,
    default_terminal_status_loaded: bool,
    last_settings_tab: SettingsTab,
}

impl LovelyApp {
    /// Construct the full production Windows application wired to ConPTY, DWM, tray,
    /// global Quake hotkey, toast notifications, Git monitor, and TOML hot-reload.
    pub fn new_live(
        config_mgr: ConfigManager,
        discovered_ssh: Vec<SshHostEntry>,
        single_instance: Option<SingleInstanceGuard>,
        initial_cwd: Option<String>,
    ) -> Self {
        Self::new_live_with_handoff(config_mgr, discovered_ssh, single_instance, initial_cwd, None)
    }

    /// Construct the production Windows application, optionally attaching an initial
    /// cold-start Windows 11 Default Terminal ConPTY handoff as the active tab.
    pub fn new_live_with_handoff(
        mut config_mgr: ConfigManager,
        discovered_ssh: Vec<SshHostEntry>,
        single_instance: Option<SingleInstanceGuard>,
        initial_cwd: Option<String>,
        initial_handoff: Option<IncomingHandoff>,
    ) -> Self {
        let paths = config_mgr.paths().clone();
        let config = config_mgr.config().clone();
        let palette = Arc::new(config.theme());
        let tokens = UiTokens::from_config(&config);
        let keymap = config.keybinding_map();

        let waker_slot = Arc::new(OnceLock::new());
        let wake_pending = Arc::new(AtomicBool::new(false));
        let wake_fn = build_coalesced_wake_fn(Arc::clone(&waker_slot), Arc::clone(&wake_pending));

        let config_rx = match config_mgr.start_watching(Some(Arc::clone(&wake_fn))) {
            Ok(rx) => Some(rx),
            Err(err) => {
                tracing::warn!(error = %err, "config watcher failed to start");
                None
            }
        };

        let git_wake = Arc::clone(&wake_fn);
        let git_monitor = Some(GitStatusMonitor::new(Some(Arc::new(move |_| {
            git_wake();
        }))));

        let history_store = HistoryStore::load(&paths).ok();
        let snippet_store = SnippetStore::load(&paths).ok();
        let ssh_store = SshStore::load(&paths).ok();

        let cached_history = history_store
            .as_ref()
            .map(|s| s.entries().to_vec())
            .unwrap_or_default();
        let cached_snippets = snippet_store
            .as_ref()
            .map(|s| s.entries().to_vec())
            .unwrap_or_default();
        let cached_ssh = ssh_store
            .as_ref()
            .map(|s| s.merged_with_discovered(&discovered_ssh))
            .unwrap_or_else(|| discovered_ssh.clone());

        let (term_tx, term_rx) = mpsc::channel::<TermWakeupEvent>();
        let mut settings_state = SettingsState::new(&config);
        settings_state.fonts_loading = true;

        // Pre-warm OS font catalog on a background thread so opening Settings never stutters.
        let (fonts_tx, fonts_rx) = mpsc::channel::<Vec<SystemFontEntry>>();
        let font_wake = Arc::clone(&wake_fn);
        let _ = std::thread::Builder::new()
            .name("lovely-font-scan".into())
            .spawn(move || {
                let fonts = list_installed_fonts();
                let _ = fonts_tx.send(fonts);
                font_wake();
            });

        let applied_font_key = font_key_for(&config);
        let mut wallpaper_cache = WallpaperCache::new();
        wallpaper_cache.ensure_loaded(config.appearance.wallpaper.path.as_deref());

        let mut sysmon_sampler = SystemMetricsSampler::new();
        let cached_sysmon = sysmon_sampler.sample();

        let update_check_rx = if config.window.check_updates_on_startup {
            Some(check_latest_release_async(
                CURRENT_VERSION,
                None,
                Some(Arc::clone(&wake_fn)),
            ))
        } else {
            None
        };

        let mut app = Self {
            is_headless: false,
            config_mgr: Some(config_mgr),
            config,
            palette,
            tokens,
            keymap,
            config_rx,
            history_store,
            snippet_store,
            ssh_store,
            discovered_ssh,
            cached_history,
            cached_snippets,
            cached_ssh,
            workspaces: Vec::new(),
            active_workspace_id: Uuid::nil(),
            panes: HashMap::new(),
            sessions: HashMap::new(),
            view_states: HashMap::new(),
            paint_jobs: HashMap::new(),
            next_area_tag: FIRST_PANE_AREA_TAG,
            waker_slot,
            wake_pending,
            term_tx,
            term_rx,
            git_monitor,
            demo_git_status: None,
            demo_primary_pane: None,
            demo_refresh_gen: 0,
            ai_client: AiClient::new(),
            ai_messages: Vec::new(),
            ai_error: None,
            active_ai: None,
            titlebar_state: TitlebarUiState::default(),
            sidebar_state: SidebarUiState::default(),
            palette_state: CommandPaletteState::default(),
            settings_state,
            search_state: SearchOverlayState::default(),
            ai_inline_state: InlineAiOverlayState::default(),
            gutter_menu_state: GutterMenuState::default(),
            toast: None,
            window_focused: true,
            force_quit: false,
            pending_clipboard_copy: None,
            desktop: DesktopRuntime {
                single_instance,
                ..DesktopRuntime::default()
            },
            fonts_rx: Some(fonts_rx),
            applied_font_key,
            last_font_revision: 0,
            wallpaper_cache,
            demo_wallpaper_path: None,
            wallpaper_window_job: None,
            wallpaper_viewport_job: None,
            last_viewport_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            sysmon_sampler,
            cached_sysmon,
            last_sysmon_sample: Some(Instant::now()),
            pending_ai_models_rx: None,
            pending_ai_test_rx: None,
            update_modal: UpdateModalState::new(CURRENT_VERSION),
            latest_release: None,
            staged_update_path: None,
            update_check_rx,
            update_download_rx: None,
            update_download_cancel: None,
            update_api_override: None,
            handoff_rx: None,
            pending_focus_window: false,
            default_terminal_rx: None,
            default_terminal_status_loaded: false,
            last_settings_tab: SettingsTab::Appearance,
        };

        let _ = sync_prompt_env_file(&app.config.terminal.prompt, app.palette.is_dark);

        let restored = app.config.terminal.restore_session
            && app.restore_saved_session(&paths);

        if !restored || app.workspaces.is_empty() {
            let ws_id = Uuid::new_v4();
            app.workspaces.push(WorkspaceRecord {
                id: ws_id,
                name: "默认工作区".into(),
                tabs: Vec::new(),
                active_tab_id: None,
            });
            app.active_workspace_id = ws_id;
            if let Some(handoff) = initial_handoff {
                if app.open_handoff_tab(handoff).is_none() {
                    app.spawn_tab_in_active_workspace(None, initial_cwd);
                }
            } else {
                app.spawn_tab_in_active_workspace(None, initial_cwd);
            }
        } else if let Some(handoff) = initial_handoff {
            let _ = app.open_handoff_tab(handoff);
        } else if let Some(cwd) = initial_cwd {
            app.spawn_tab_in_active_workspace(None, Some(cwd));
        }

        app.sync_pane_focus();
        app
    }

    /// Construct a deterministic headless demo instance for `cpui-test` verification and
    /// visual screenshot audits (no live ConPTY shells, no tray/hotkey OS side effects).
    pub fn new_demo_headless(mut config: AppConfig) -> Self {
        if config.profiles.is_empty() {
            config.merge_discovered_profiles(demo_profiles());
        }
        config.sanitize();

        let palette = Arc::new(config.theme());
        let tokens = UiTokens::from_config(&config);
        let keymap = config.keybinding_map();
        let mut settings_state = SettingsState::new(&config);
        settings_state.set_system_fonts(list_installed_fonts());
        let applied_font_key = font_key_for(&config);
        let mut wallpaper_cache = WallpaperCache::new();
        wallpaper_cache.ensure_loaded(config.appearance.wallpaper.path.as_deref());
        let (term_tx, term_rx) = mpsc::channel::<TermWakeupEvent>();

        let mut app = Self {
            is_headless: true,
            config_mgr: None,
            config,
            palette,
            tokens,
            keymap,
            config_rx: None,
            history_store: None,
            snippet_store: None,
            ssh_store: None,
            discovered_ssh: Vec::new(),
            cached_history: demo_history(),
            cached_snippets: demo_snippets(),
            cached_ssh: demo_ssh_hosts(),
            workspaces: Vec::new(),
            active_workspace_id: Uuid::nil(),
            panes: HashMap::new(),
            sessions: HashMap::new(),
            view_states: HashMap::new(),
            paint_jobs: HashMap::new(),
            next_area_tag: FIRST_PANE_AREA_TAG,
            waker_slot: Arc::new(OnceLock::new()),
            wake_pending: Arc::new(AtomicBool::new(false)),
            term_tx,
            term_rx,
            git_monitor: None,
            demo_git_status: Some(GitStatusInfo {
                branch: "main".into(),
                dirty: true,
                staged: 1,
                unstaged: 2,
                untracked: 0,
                ahead: 1,
                behind: 0,
            }),
            demo_primary_pane: None,
            demo_refresh_gen: 0,
            ai_client: AiClient::new(),
            ai_messages: demo_ai_messages(),
            ai_error: None,
            active_ai: None,
            titlebar_state: TitlebarUiState::default(),
            sidebar_state: SidebarUiState::default(),
            palette_state: CommandPaletteState::default(),
            settings_state,
            search_state: SearchOverlayState::default(),
            ai_inline_state: InlineAiOverlayState::default(),
            gutter_menu_state: GutterMenuState::default(),
            toast: None,
            window_focused: true,
            force_quit: false,
            pending_clipboard_copy: None,
            desktop: DesktopRuntime::default(),
            fonts_rx: None,
            applied_font_key,
            last_font_revision: 0,
            wallpaper_cache,
            demo_wallpaper_path: None,
            wallpaper_window_job: None,
            wallpaper_viewport_job: None,
            last_viewport_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            sysmon_sampler: SystemMetricsSampler::new(),
            cached_sysmon: SystemMetrics {
                cpu_percent: 18.4,
                mem_percent: 46.2,
                mem_used_gb: 14.8,
                mem_total_gb: 32.0,
            },
            last_sysmon_sample: None,
            pending_ai_models_rx: None,
            pending_ai_test_rx: None,
            update_modal: UpdateModalState::new(CURRENT_VERSION),
            latest_release: None,
            staged_update_path: None,
            update_check_rx: None,
            update_download_rx: None,
            update_download_cancel: None,
            update_api_override: None,
            handoff_rx: None,
            pending_focus_window: false,
            default_terminal_rx: None,
            default_terminal_status_loaded: false,
            last_settings_tab: SettingsTab::Appearance,
        };

        app.populate_demo_workspaces();
        app.sync_pane_focus();
        app
    }

    // -----------------------------------------------------------------------
    // Public helpers for tests & visual verification harnesses
    // -----------------------------------------------------------------------

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn tokens(&self) -> UiTokens {
        self.tokens
    }

    pub fn set_theme(&mut self, theme_id: &str) {
        self.config.appearance.theme_id = theme_id.to_string();
        self.apply_config_update(self.config.clone(), false);
    }

    /// Inject an in-memory wallpaper directly for deterministic `cpui-test` visual tests.
    pub fn set_demo_wallpaper(&mut self, name: &str, image: WallpaperImage) {
        self.demo_wallpaper_path = Some(name.to_string());
        self.config.appearance.wallpaper.path = Some(name.to_string());
        self.wallpaper_cache.set_image_direct(name, image);
        self.settings_state.draft.appearance.wallpaper = self.config.appearance.wallpaper.clone();
        for vs in self.view_states.values_mut() {
            vs.bump_revision();
        }
    }

    /// Mutate active wallpaper settings (scope, fit, opacity, blur, clear) cleanly in tests.
    pub fn update_wallpaper_config(&mut self, f: impl FnOnce(&mut WallpaperConfig)) {
        let mut cfg = self.config.clone();
        f(&mut cfg.appearance.wallpaper);
        self.apply_config_update(cfg, false);
        self.settings_state.draft.appearance.wallpaper = self.config.appearance.wallpaper.clone();
    }

    /// Update all 3 font family slots (`font_family`, `cjk_font_family`, `ui_font_family`).
    pub fn set_fonts(&mut self, terminal: &str, cjk: &str, ui_font: &str) {
        let mut cfg = self.config.clone();
        cfg.appearance.font_family = terminal.to_string();
        cfg.appearance.cjk_font_family = cjk.to_string();
        cfg.appearance.ui_font_family = ui_font.to_string();
        self.apply_config_update(cfg, false);
        self.settings_state.draft.appearance = self.config.appearance.clone();
    }

    /// Open Settings on `外观` with the searchable font picker expanded for `slot`.
    pub fn open_settings_font_picker(&mut self, slot: FontSlot) {
        self.open_settings(SettingsTab::Appearance);
        if self.settings_state.active_font_picker != Some(slot) {
            self.settings_state.toggle_font_picker(slot);
        }
    }

    /// Most recently observed CPUI `FontSystem::revision()`.
    pub fn last_font_revision(&self) -> u64 {
        self.last_font_revision
    }

    /// Mutate AI settings directly in headless integration tests & screenshot harnesses.
    pub fn set_ai_config(&mut self, f: impl FnOnce(&mut AiConfig)) {
        let mut cfg = self.config.clone();
        f(&mut cfg.ai);
        self.apply_config_update(cfg, false);
        self.settings_state.draft.ai = self.config.ai.clone();
    }

    /// Mutate built-in prompt beautifier settings directly in headless integration tests & demos.
    pub fn set_prompt_config(&mut self, f: impl FnOnce(&mut PromptConfig)) {
        let mut cfg = self.config.clone();
        f(&mut cfg.terminal.prompt);
        self.apply_config_update(cfg, false);
        self.settings_state.draft.terminal.prompt = self.config.terminal.prompt.clone();
    }

    /// Pre-populate AI Settings model autocomplete & connection test badge for deterministic visual demos.
    pub fn set_demo_ai_preview(
        &mut self,
        models: Vec<String>,
        open_dropdown: bool,
        test_result: Option<ConnectionTestResult>,
    ) {
        self.settings_state.ai_models = models;
        self.settings_state.ai_models_loading = false;
        self.settings_state.ai_models_error = None;
        self.settings_state.ai_model_dropdown_open = open_dropdown;
        self.settings_state.ai_test_loading = false;
        self.settings_state.ai_test_result = test_result;
    }

    /// Feed raw VT/OSC bytes into the active headless pane (used by integration tests).
    pub fn feed_active_pane_bytes(&self, bytes: &[u8]) {
        if let Some(pid) = self.active_pane_id()
            && let Some(sess) = self.sessions.get(&pid)
        {
            sess.feed_bytes(bytes);
        }
    }

    /// Return the resolved display title of the active tab (after OSC `.exe` path cleanup).
    pub fn active_tab_display_title(&self) -> Option<String> {
        self.active_tab().map(|t| self.resolve_tab_title(t))
    }

    pub fn set_sidebar_section(&mut self, section: SidebarSection) {
        self.config.appearance.sidebar_visible = true;
        self.sidebar_state.section = section;
    }

    pub fn set_sidebar_visible(&mut self, visible: bool) {
        self.config.appearance.sidebar_visible = visible;
    }

    pub fn open_command_palette(&mut self) {
        self.settings_state.close();
        self.gutter_menu_state.close();
        self.update_modal.close();
        self.palette_state.open();
    }

    pub fn open_settings(&mut self, tab: SettingsTab) {
        self.palette_state.close();
        self.gutter_menu_state.close();
        self.update_modal.close();
        self.settings_state.open_with(&self.config);
        self.settings_state.active_tab = tab;
    }

    /// Override the GitHub Releases API URL in integration tests (e.g. local mock `TcpListener`).
    pub fn set_update_api_override_for_test(&mut self, url: String) {
        self.update_api_override = Some(url);
    }

    /// Pre-populate software update modal state & latest release badge for deterministic visual demos.
    pub fn set_demo_update_modal(
        &mut self,
        open: bool,
        latest_release: Option<ReleaseInfo>,
        phase: UpdateModalPhase,
    ) {
        self.latest_release = latest_release;
        self.update_modal.open = open;
        self.update_modal.phase = phase;
    }

    pub fn is_update_modal_open(&self) -> bool {
        self.update_modal.open
    }

    pub fn staged_update_path(&self) -> Option<&Path> {
        self.staged_update_path.as_deref()
    }

    pub fn active_pane_display_offset(&self) -> usize {
        self.active_pane_id()
            .and_then(|pid| self.sessions.get(&pid))
            .map(|s| s.snapshot().display_offset)
            .unwrap_or(0)
    }

    pub fn active_pane_history_size(&self) -> usize {
        self.active_pane_id()
            .and_then(|pid| self.sessions.get(&pid))
            .map(|s| s.snapshot().history_size)
            .unwrap_or(0)
    }

    pub fn scroll_active_pane_to_offset(&mut self, offset: usize) {
        if let Some(pid) = self.active_pane_id()
            && let Some(s) = self.sessions.get(&pid)
            && s.scroll_to_display_offset(offset)
            && let Some(vs) = self.view_states.get_mut(&pid)
        {
            vs.bump_revision();
        }
    }

    /// Return bytes written to the active headless pane (used by integration tests).
    pub fn active_pane_take_headless_written(&self) -> Vec<u8> {
        self.active_pane_id()
            .and_then(|pid| self.sessions.get(&pid))
            .map(|s| s.take_headless_written())
            .unwrap_or_default()
    }

    /// Mutate terminal settings directly in headless integration tests & screenshot harnesses.
    pub fn set_terminal_config(&mut self, f: impl FnOnce(&mut lovely_config::TerminalConfig)) {
        let mut cfg = self.config.clone();
        f(&mut cfg.terminal);
        self.apply_config_update(cfg, false);
        self.settings_state.draft.terminal = self.config.terminal.clone();
    }

    /// Return recent visible lines from the active terminal pane (used by integration tests).
    pub fn active_pane_recent_text(&self, max_lines: usize) -> String {
        self.active_pane_id()
            .and_then(|pid| self.sessions.get(&pid))
            .map(|s| s.recent_lines(max_lines))
            .unwrap_or_default()
    }

    /// Pre-populate Default Terminal status in Settings for deterministic headless visual tests.
    pub fn set_demo_default_terminal_status(&mut self, status: DefaultTerminalViewStatus) {
        self.settings_state.set_default_terminal_status(status);
        self.default_terminal_status_loaded = true;
    }

    /// Return a coalesced wakeup closure suitable for background IPC / COM callbacks in `main.rs`.
    pub fn wake_callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.make_wake_fn()
    }

    /// Attach a channel delivering incoming Windows 11 Default Terminal ConPTY handoffs.
    pub fn attach_handoff_channel(&mut self, rx: mpsc::Receiver<IncomingHandoff>) {
        self.handoff_rx = Some(rx);
    }

    /// Open a received Windows 11 Default Terminal ConPTY handoff as a new active tab in the
    /// currently focused workspace, reusing the existing primary window.
    #[cfg(windows)]
    pub fn open_handoff_tab(&mut self, handoff: IncomingHandoff) -> Option<PaneId> {
        let pane_id = PaneId::new();
        let cleaned_title = handoff
            .title
            .as_deref()
            .map(|raw| clean_shell_osc_title(raw, "外部终端"))
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "外部终端".into());
        let cols = handoff.cols.max(2);
        let rows = handoff.rows.max(1);
        let handles = AttachedConPtyHandles {
            term_in_write: handoff.term_in_write,
            term_out_read: handoff.term_out_read,
            signal_write: handoff.signal_write,
            reference: handoff.reference,
            server_proc: handoff.server_proc,
            client_proc: handoff.client_proc,
            title: Some(cleaned_title.clone()),
            initial_cols: cols,
            initial_rows: rows,
        };

        let options = self.current_session_options();
        let wakeup = self.make_term_wakeup_cb();
        let session = match TerminalSession::attach_handoff_with_id(pane_id, handles, options, wakeup)
        {
            Ok(s) => s,
            Err(err) => {
                tracing::error!(error = %err, "failed to attach Windows Default Terminal handoff");
                self.show_toast("外部终端连接失败", ToastTone::Error);
                return None;
            }
        };

        let tag = self.allocate_tag();
        self.panes.insert(
            pane_id,
            PaneRecord {
                custom_area_tag: tag,
                profile_id: "default-terminal-handoff".into(),
                profile_name: cleaned_title.clone(),
                shell_kind: ShellKind::Custom,
                wsl_distro: None,
                fallback_cwd: None,
                override_title: Some(cleaned_title),
                has_unread_bell: false,
                last_git_cwd: None,
                last_command: None,
                last_cols: cols,
                last_rows: rows,
            },
        );
        self.sessions.insert(pane_id, session);
        self.view_states.insert(pane_id, TerminalViewState::new());

        let tab_id = Uuid::new_v4();
        let tab = TabRecord {
            id: tab_id,
            custom_title: None,
            pinned: false,
            split_root: SplitNode::leaf(pane_id),
            active_pane_id: pane_id,
            zoomed_pane: None,
            broadcast_active: false,
            split_drag: SplitDragState::new(),
        };

        if self.workspaces.is_empty() {
            let ws_id = Uuid::new_v4();
            self.workspaces.push(WorkspaceRecord {
                id: ws_id,
                name: "默认工作区".into(),
                tabs: vec![tab],
                active_tab_id: Some(tab_id),
            });
            self.active_workspace_id = ws_id;
        } else if let Some(ws) = self.active_workspace_mut() {
            ws.tabs.push(tab);
            ws.active_tab_id = Some(tab_id);
        }

        self.sync_pane_focus();
        self.pending_focus_window = true;
        if let Some(waker) = self.waker_slot.get() {
            waker.wake();
        }
        Some(pane_id)
    }

    #[cfg(not(windows))]
    pub fn open_handoff_tab(&mut self, _handoff: IncomingHandoff) -> Option<PaneId> {
        None
    }

    pub fn open_search(&mut self, query: &str) {
        if self.ai_inline_state.open {
            self.cancel_active_ai();
            self.ai_inline_state.close();
        }
        self.search_state.open();
        self.search_state.query = query.to_string();
        self.apply_search_to_active_pane();
    }

    pub fn open_ai_inline(&mut self, mode: InlineAiMode) {
        if self.search_state.open {
            self.search_state.close();
            self.apply_search_to_active_pane();
        }
        self.ai_inline_state.open(mode);
        if self.is_headless && self.ai_inline_state.prompt.is_empty() {
            self.ai_inline_state.prompt = "查找当前目录大于 10MB 的文件".into();
            self.ai_inline_state.response =
                "```powershell\nGet-ChildItem -Recurse -File | Where-Object Length -gt 10MB | Sort-Object Length -Descending\n```\n按体积降序检索超过 10MB 的文件。".into();
        }
    }

    pub fn open_gutter_menu_for_active(&mut self) {
        if let Some(pid) = self.active_pane_id()
            && let Some(session) = self.sessions.get(&pid)
        {
            let snap = session.snapshot();
            let preferred = snap
                .gutter_marks
                .iter()
                .rev()
                .find(|m| m.exit_code.is_some_and(|c| c != 0))
                .or_else(|| snap.gutter_marks.last())
                .cloned();
            if let Some(mark) = preferred {
                let has_output = session
                    .copy_command_output(mark.command_id)
                    .is_some_and(|o| !o.trim().is_empty());
                let cmd_text = mark.command_text.clone();
                self.gutter_menu_state
                    .open(pid, mark, (300.0, 220.0), cmd_text, has_output);
            }
        }
    }

    pub fn toggle_broadcast(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.broadcast_active = !tab.broadcast_active;
        }
    }

    pub fn toggle_zoom(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            if tab.zoomed_pane.is_some() {
                tab.zoomed_pane = None;
            } else {
                tab.zoomed_pane = Some(tab.active_pane_id);
            }
        }
    }

    pub fn active_pane_id(&self) -> Option<PaneId> {
        self.active_tab().map(|t| t.active_pane_id)
    }

    pub fn tab_count(&self) -> usize {
        self.active_workspace()
            .map(|ws| ws.tabs.len())
            .unwrap_or(0)
    }

    pub fn pane_count(&self) -> usize {
        self.active_tab()
            .map(|t| t.split_root.pane_count())
            .unwrap_or(0)
    }

    pub fn is_palette_open(&self) -> bool {
        self.palette_state.open
    }

    pub fn is_settings_open(&self) -> bool {
        self.settings_state.open
    }

    pub fn is_search_open(&self) -> bool {
        self.search_state.open
    }

    pub fn is_ai_inline_open(&self) -> bool {
        self.ai_inline_state.open
    }

    pub fn is_gutter_menu_open(&self) -> bool {
        self.gutter_menu_state.open
    }

    // -----------------------------------------------------------------------
    // Internal wakeup, session options & focus synchronization
    // -----------------------------------------------------------------------

    fn make_wake_fn(&self) -> Arc<dyn Fn() + Send + Sync> {
        build_coalesced_wake_fn(
            Arc::clone(&self.waker_slot),
            Arc::clone(&self.wake_pending),
        )
    }

    fn make_term_wakeup_cb(&self) -> TermWakeupCallback {
        let tx = self.term_tx.clone();
        let wake = self.make_wake_fn();
        Arc::new(move |ev: TermWakeupEvent| {
            let _ = tx.send(ev);
            wake();
        })
    }

    fn current_session_options(&self) -> SessionOptions {
        SessionOptions {
            scrollback_lines: self.config.terminal.scrollback_lines,
            cursor_style: self.config.terminal.cursor_style,
            cursor_blink: self.config.terminal.cursor_blink,
            semantic_escape_chars: self.config.terminal.word_separators.clone(),
            theme: (*self.palette).clone(),
            log_highlights: self.config.log_highlights.clone(),
            log_highlight_enabled: self.config.terminal.log_highlight_enabled,
            cell_pixel_width: 8,
            cell_pixel_height: 16,
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>, tone: ToastTone) {
        self.toast = Some(ToastState::show(msg, tone, TOAST_DURATION));
    }

    fn allocate_tag(&mut self) -> u32 {
        let tag = self.next_area_tag;
        self.next_area_tag = self.next_area_tag.wrapping_add(1).max(FIRST_PANE_AREA_TAG);
        tag
    }

    fn active_workspace(&self) -> Option<&WorkspaceRecord> {
        self.workspaces
            .iter()
            .find(|w| w.id == self.active_workspace_id)
            .or_else(|| self.workspaces.first())
    }

    fn active_workspace_mut(&mut self) -> Option<&mut WorkspaceRecord> {
        let target_id = self.active_workspace_id;
        if let Some(pos) = self.workspaces.iter().position(|w| w.id == target_id) {
            return self.workspaces.get_mut(pos);
        }
        self.workspaces.first_mut()
    }

    fn active_tab(&self) -> Option<&TabRecord> {
        let ws = self.active_workspace()?;
        ws.active_tab_id
            .and_then(|id| ws.tabs.iter().find(|t| t.id == id))
            .or_else(|| ws.tabs.first())
    }

    fn active_tab_mut(&mut self) -> Option<&mut TabRecord> {
        let ws = self.active_workspace_mut()?;
        if let Some(active_id) = ws.active_tab_id
            && let Some(pos) = ws.tabs.iter().position(|t| t.id == active_id)
        {
            return ws.tabs.get_mut(pos);
        }
        ws.tabs.first_mut()
    }

    /// Synchronize `TerminalSession::send_focus(true/false)` so the active pane gets
    /// solid cursor / DECSCUSR shapes while all inactive panes render hollow cursors.
    fn sync_pane_focus(&mut self) {
        let active_pid = self.active_pane_id();
        for (&pid, session) in &self.sessions {
            let focused = active_pid == Some(pid);
            session.send_focus(focused);
            if let Some(vs) = self.view_states.get_mut(&pid) {
                if focused {
                    vs.wants_focus = true;
                }
                vs.bump_revision();
            }
        }
        if let Some(pid) = active_pid
            && let Some(pane) = self.panes.get_mut(&pid)
        {
            pane.has_unread_bell = false;
        }
    }

    fn resolve_profile(&self, profile_id: Option<&str>) -> ShellProfile {
        if let Some(id) = profile_id
            && let Some(found) = self.config.profiles.iter().find(|p| p.id == id)
        {
            return found.clone();
        }
        self.config
            .active_default_profile()
            .cloned()
            .unwrap_or_default()
    }

    fn create_pane_session(
        &mut self,
        profile: &ShellProfile,
        cwd_override: Option<String>,
        override_title: Option<String>,
    ) -> PaneId {
        let pane_id = PaneId::new();
        let mut launch_profile = profile.clone();
        if let Some(ref cwd) = cwd_override
            && !cwd.trim().is_empty()
        {
            launch_profile.working_dir = Some(cwd.clone());
        }

        let options = self.current_session_options();
        let session = if self.is_headless {
            let s = TerminalSession::new_headless_with_options(
                pane_id,
                DEFAULT_COLS,
                DEFAULT_ROWS,
                options,
                Some(self.make_term_wakeup_cb()),
            );
            let cwd_disp = launch_profile
                .working_dir
                .as_deref()
                .unwrap_or("E:\\LovelyShell");
            let banner = format!(
                "\x1b]7;file://localhost/{}\x07\x1b]133;A\x07\x1b[38;2;110;168;254m{} \x1b[0m{} > \x1b]133;B\x07",
                cwd_disp.replace('\\', "/"),
                launch_profile.name,
                cwd_disp
            );
            s.feed_bytes(banner.as_bytes());
            s
        } else {
            let wakeup = self.make_term_wakeup_cb();
            match TerminalSession::spawn_with_id_and_prompt(
                pane_id,
                &launch_profile,
                DEFAULT_COLS,
                DEFAULT_ROWS,
                options.clone(),
                &self.config.terminal.prompt,
                wakeup,
            ) {
                Ok(s) => s,
                Err(err) => {
                    tracing::error!(error = %err, program = %launch_profile.program, "failed to spawn ConPTY");
                    let fallback = TerminalSession::new_headless_with_options(
                        pane_id,
                        DEFAULT_COLS,
                        DEFAULT_ROWS,
                        options,
                        None,
                    );
                    let msg = format!(
                        "\x1b[31m启动失败：{}\x1b[0m\r\n",
                        launch_profile.program
                    );
                    fallback.feed_bytes(msg.as_bytes());
                    fallback
                }
            }
        };

        let tag = self.allocate_tag();
        let initial_cwd = launch_profile.working_dir.clone();
        if let (Some(monitor), Some(cwd)) = (&self.git_monitor, initial_cwd.as_ref()) {
            monitor.request_refresh(pane_id, cwd.clone());
        }

        self.panes.insert(
            pane_id,
            PaneRecord {
                custom_area_tag: tag,
                profile_id: launch_profile.id.clone(),
                profile_name: launch_profile.name.clone(),
                shell_kind: launch_profile.shell_kind,
                wsl_distro: launch_profile.wsl_distro.clone(),
                fallback_cwd: initial_cwd.clone(),
                override_title,
                has_unread_bell: false,
                last_git_cwd: initial_cwd,
                last_command: None,
                last_cols: DEFAULT_COLS,
                last_rows: DEFAULT_ROWS,
            },
        );
        self.sessions.insert(pane_id, session);
        self.view_states.insert(pane_id, TerminalViewState::new());
        pane_id
    }

    fn spawn_tab_in_active_workspace(
        &mut self,
        profile_id: Option<&str>,
        cwd_override: Option<String>,
    ) -> Uuid {
        let profile = self.resolve_profile(profile_id);
        let pane_id = self.create_pane_session(&profile, cwd_override, None);
        let tab_id = Uuid::new_v4();
        let tab = TabRecord {
            id: tab_id,
            custom_title: None,
            pinned: false,
            split_root: SplitNode::leaf(pane_id),
            active_pane_id: pane_id,
            zoomed_pane: None,
            broadcast_active: false,
            split_drag: SplitDragState::new(),
        };

        if let Some(ws) = self.active_workspace_mut() {
            ws.tabs.push(tab);
            ws.active_tab_id = Some(tab_id);
        }
        self.sync_pane_focus();
        tab_id
    }

    fn spawn_ssh_tab(&mut self, host: &SshHostEntry) {
        let ssh_profile = ShellProfile {
            id: format!("ssh-{}", host.id),
            name: format!("SSH · {}", host.alias),
            shell_kind: ShellKind::Custom,
            program: "ssh.exe".into(),
            args: host.build_ssh_args(),
            working_dir: None,
            env: Default::default(),
            shell_integration: false,
            icon: "server".into(),
            wsl_distro: None,
            auto_discovered: false,
        };
        let title = format!("SSH · {}", host.alias);
        let pane_id = self.create_pane_session(&ssh_profile, None, Some(title.clone()));
        let tab_id = Uuid::new_v4();
        if let Some(ws) = self.active_workspace_mut() {
            ws.tabs.push(TabRecord {
                id: tab_id,
                custom_title: Some(title),
                pinned: false,
                split_root: SplitNode::leaf(pane_id),
                active_pane_id: pane_id,
                zoomed_pane: None,
                broadcast_active: false,
                split_drag: SplitDragState::new(),
            });
            ws.active_tab_id = Some(tab_id);
        }
        self.sync_pane_focus();
    }

    fn split_pane(&mut self, target_pane: PaneId, axis: SplitAxis) {
        let (profile_id, cwd) = self
            .panes
            .get(&target_pane)
            .map(|p| {
                let live_cwd = self
                    .sessions
                    .get(&target_pane)
                    .and_then(|s| s.cwd())
                    .or_else(|| p.fallback_cwd.clone());
                (Some(p.profile_id.clone()), live_cwd)
            })
            .unwrap_or((None, None));
        let profile = self.resolve_profile(profile_id.as_deref());
        let new_pane = self.create_pane_session(&profile, cwd, None);

        if let Some(tab) = self.active_tab_mut()
            && tab.split_root.split_pane(target_pane, axis, new_pane)
        {
            tab.active_pane_id = new_pane;
            tab.zoomed_pane = None;
        }
        self.sync_pane_focus();
    }

    fn close_pane_resources(&mut self, pane_id: PaneId) {
        if let Some(session) = self.sessions.remove(&pane_id) {
            session.kill();
        }
        self.panes.remove(&pane_id);
        self.view_states.remove(&pane_id);
        if let Some(ref monitor) = self.git_monitor {
            monitor.remove_pane(pane_id);
        }
        if self.gutter_menu_state.pane_id == Some(pane_id) {
            self.gutter_menu_state.close();
        }
    }

    fn close_pane(&mut self, pane_id: PaneId) {
        let Some(ws) = self.active_workspace_mut() else {
            return;
        };
        let Some(tab_pos) = ws
            .tabs
            .iter()
            .position(|t| t.split_root.contains(pane_id))
        else {
            return;
        };

        let result = ws.tabs[tab_pos].split_root.close_pane(pane_id);
        match result {
            lovely_term::ClosePaneResult::Closed { replacement_focus } => {
                let tab = &mut ws.tabs[tab_pos];
                if tab.active_pane_id == pane_id {
                    tab.active_pane_id = replacement_focus;
                }
                if tab.zoomed_pane == Some(pane_id) {
                    tab.zoomed_pane = None;
                }
                self.close_pane_resources(pane_id);
            }
            lovely_term::ClosePaneResult::ClosedLastPane => {
                let tab_id = ws.tabs[tab_pos].id;
                self.close_tab(tab_id);
                return;
            }
            lovely_term::ClosePaneResult::NotFound => return,
        }
        self.sync_pane_focus();
    }

    fn close_tab(&mut self, tab_id: Uuid) {
        let removed_panes = {
            let Some(ws) = self.active_workspace_mut() else {
                return;
            };
            let Some(pos) = ws.tabs.iter().position(|t| t.id == tab_id) else {
                return;
            };
            let removed = ws.tabs.remove(pos);
            if ws.active_tab_id == Some(tab_id) {
                let next_idx = pos.min(ws.tabs.len().saturating_sub(1));
                ws.active_tab_id = ws.tabs.get(next_idx).map(|t| t.id);
            }
            removed.split_root.pane_ids()
        };

        for pid in removed_panes {
            self.close_pane_resources(pid);
        }

        if self.tab_count() == 0 {
            self.spawn_tab_in_active_workspace(None, None);
        } else {
            self.sync_pane_focus();
        }
    }

    fn close_other_tabs(&mut self, keep_tab_id: Uuid) {
        let to_remove: Vec<Uuid> = self
            .active_workspace()
            .map(|ws| {
                ws.tabs
                    .iter()
                    .filter(|t| t.id != keep_tab_id && !t.pinned)
                    .map(|t| t.id)
                    .collect()
            })
            .unwrap_or_default();
        for tid in to_remove {
            self.close_tab(tid);
        }
        if let Some(ws) = self.active_workspace_mut() {
            ws.active_tab_id = Some(keep_tab_id);
        }
        self.sync_pane_focus();
    }

    fn duplicate_tab(&mut self, tab_id: Uuid) {
        let info = self.active_workspace().and_then(|ws| {
            let tab = ws.tabs.iter().find(|t| t.id == tab_id)?;
            let pid = tab.active_pane_id;
            let pane = self.panes.get(&pid)?;
            let cwd = self
                .sessions
                .get(&pid)
                .and_then(|s| s.cwd())
                .or_else(|| pane.fallback_cwd.clone());
            Some((pane.profile_id.clone(), cwd))
        });
        if let Some((profile_id, cwd)) = info {
            self.spawn_tab_in_active_workspace(Some(&profile_id), cwd);
        }
    }

    fn focus_pane_in_direction(&mut self, dir: FocusDirection) {
        let next = self.active_tab().and_then(|tab| {
            if tab.zoomed_pane.is_some() {
                return None;
            }
            tab.split_root.neighbor_in_direction(
                tab.active_pane_id,
                dir,
                lovely_term::RectF::new(0.0, 0.0, 1000.0, 700.0),
                4.0,
            )
        });
        if let Some(pid) = next {
            if let Some(tab) = self.active_tab_mut() {
                tab.active_pane_id = pid;
            }
            self.sync_pane_focus();
        }
    }

    fn switch_tab_relative(&mut self, delta: isize) {
        if let Some(ws) = self.active_workspace_mut() {
            if ws.tabs.len() <= 1 {
                return;
            }
            let cur = ws
                .active_tab_id
                .and_then(|id| ws.tabs.iter().position(|t| t.id == id))
                .unwrap_or(0);
            let next = (cur as isize + delta).rem_euclid(ws.tabs.len() as isize) as usize;
            ws.active_tab_id = ws.tabs.get(next).map(|t| t.id);
        }
        self.sync_pane_focus();
    }

    fn switch_tab_index(&mut self, index: usize) {
        if let Some(ws) = self.active_workspace_mut()
            && let Some(tab) = ws.tabs.get(index)
        {
            ws.active_tab_id = Some(tab.id);
        }
        self.sync_pane_focus();
    }

    fn write_to_active_or_broadcast(&self, bytes: &[u8]) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.broadcast_active {
            for pid in tab.split_root.pane_ids() {
                if let Some(session) = self.sessions.get(&pid) {
                    session.write_bytes(bytes);
                }
            }
        } else if let Some(session) = self.sessions.get(&tab.active_pane_id) {
            session.write_bytes(bytes);
        }
    }

    fn paste_to_active_or_broadcast(&self, text: &str) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.broadcast_active {
            for pid in tab.split_root.pane_ids() {
                if let Some(session) = self.sessions.get(&pid) {
                    session.send_paste(text);
                }
            }
        } else if let Some(session) = self.sessions.get(&tab.active_pane_id) {
            session.send_paste(text);
        }
    }

    fn insert_command_text(&self, command: &str, execute: bool) {
        let trimmed = command.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return;
        }
        if execute {
            let mut payload = trimmed.as_bytes().to_vec();
            payload.push(b'\r');
            self.write_to_active_or_broadcast(&payload);
        } else {
            self.paste_to_active_or_broadcast(trimmed);
        }
    }

    // -----------------------------------------------------------------------
    // Config, session persistence & search synchronization
    // -----------------------------------------------------------------------

    fn sync_wallpaper_cache(&mut self) {
        if self.demo_wallpaper_path.is_some()
            && self.config.appearance.wallpaper.path == self.demo_wallpaper_path
        {
            return;
        }
        self.demo_wallpaper_path = None;
        self.wallpaper_cache
            .ensure_loaded(self.config.appearance.wallpaper.path.as_deref());
    }

    fn drain_font_discovery(&mut self) {
        let mut received = None;
        if let Some(ref rx) = self.fonts_rx
            && let Ok(fonts) = rx.try_recv()
        {
            received = Some(fonts);
        }
        if let Some(fonts) = received {
            self.settings_state.set_system_fonts(fonts);
            self.fonts_rx = None;
        }
    }

    fn sync_runtime_fonts(&mut self, ui: &mut Ui<'_>) {
        let desired = font_key_for(&self.config);
        if desired != self.applied_font_key {
            if apply_runtime_fonts(ui, &self.config.appearance) {
                for vs in self.view_states.values_mut() {
                    vs.bump_revision();
                }
                ui.request_repaint();
            }
            self.applied_font_key = desired;
        }
        self.last_font_revision = ui.font_system().revision();
    }

    fn apply_dwm_if_needed(&mut self, ui: &Ui<'_>) {
        if self.is_headless {
            return;
        }
        let hwnd = extract_hwnd(ui);
        if hwnd == 0 {
            return;
        }
        let opacity_bucket = (self.config.appearance.window_opacity * 100.0).round() as u8;
        let desired = (
            hwnd,
            self.palette.is_dark,
            self.config.appearance.backdrop,
            opacity_bucket,
        );
        if self.desktop.last_dwm_state != Some(desired) {
            apply_window_appearance(
                hwnd,
                self.palette.is_dark,
                self.config.appearance.backdrop,
                self.config.appearance.window_opacity,
            );
            self.desktop.last_dwm_state = Some(desired);
        }
    }

    fn compute_frame_tokens(&self, window_wp: bool) -> UiTokens {
        if !window_wp {
            return self.tokens;
        }
        let wp_opacity = self.config.appearance.wallpaper.opacity.clamp(0.05, 1.0);
        let mut frosted = self.tokens.with_window_wallpaper();
        let chrome_alpha = if self.palette.is_dark {
            (1.0 - wp_opacity * 0.58).clamp(0.38, 0.96)
        } else {
            (1.0 - wp_opacity * 0.44).clamp(0.52, 0.96)
        };
        let panel_alpha = if self.palette.is_dark {
            (chrome_alpha - 0.02).clamp(0.36, 0.95)
        } else {
            (chrome_alpha - 0.02).clamp(0.50, 0.95)
        };
        let surface_alpha = wallpaper_scrim_alpha(wp_opacity, self.palette.is_dark);
        frosted.chrome_bg = with_alpha(self.tokens.chrome_bg, chrome_alpha);
        frosted.panel_bg = with_alpha(self.tokens.panel_bg, panel_alpha);
        frosted.surface_bg = with_alpha(self.tokens.surface_bg, surface_alpha);
        frosted.terminal_bg = with_alpha(self.tokens.terminal_bg, surface_alpha);
        frosted
    }

    fn apply_config_update(&mut self, mut new_cfg: AppConfig, persist: bool) {
        let prev_prompt = self.config.terminal.prompt.clone();
        let prev_is_dark = self.palette.is_dark;

        new_cfg.sanitize();
        self.config = new_cfg;
        self.palette = Arc::new(self.config.theme());
        self.tokens = UiTokens::from_config(&self.config);
        self.keymap = self.config.keybinding_map();
        self.sync_wallpaper_cache();

        if !self.is_headless
            && (self.config.terminal.prompt != prev_prompt || self.palette.is_dark != prev_is_dark)
        {
            let _ = sync_prompt_env_file(&self.config.terminal.prompt, self.palette.is_dark);
        }

        let opts = self.current_session_options();
        if self.is_headless
            && (self.palette.is_dark != prev_is_dark || self.config.terminal.prompt != prev_prompt)
            && let Some(primary_pid) = self.demo_primary_pane
            && self.sessions.contains_key(&primary_pid)
        {
            let refreshed = TerminalSession::new_headless_with_options(
                primary_pid,
                62,
                34,
                opts.clone(),
                None,
            );
            let stream =
                build_demo_powerline_stream(self.palette.is_dark, &self.config.terminal.prompt);
            refreshed.feed_bytes(stream.as_bytes());
            if let Some(pane) = self.panes.get_mut(&primary_pid) {
                pane.last_command = refreshed.last_finished_command().map(|r| LastCommandStatus {
                    command_id: r.id,
                    command_text: r.command_text,
                    running: false,
                    exit_code: r.exit_code,
                    duration_ms: Some(1_840),
                });
            }
            self.sessions.insert(primary_pid, refreshed);
            self.demo_refresh_gen = self.demo_refresh_gen.wrapping_add(1).max(1);
            let mut fresh_vs = TerminalViewState::new();
            for _ in 0..self.demo_refresh_gen {
                fresh_vs.bump_revision();
            }
            self.view_states.insert(primary_pid, fresh_vs);
        }

        for session in self.sessions.values() {
            session.update_options(opts.clone());
        }
        for vs in self.view_states.values_mut() {
            vs.bump_revision();
        }

        if persist && let Some(ref mut mgr) = self.config_mgr {
            *mgr.config_mut() = self.config.clone();
            if let Err(err) = mgr.save() {
                tracing::warn!(error = %err, "failed to save config.toml");
                self.show_toast("配置保存失败", ToastTone::Error);
            }
        }

        self.sync_quake_hotkey();
        if let Some(waker) = self.waker_slot.get() {
            waker.wake();
        }
    }

    fn sync_quake_hotkey(&mut self) {
        if self.is_headless {
            return;
        }
        let Some(ref mut hk) = self.desktop.hotkeys else {
            return;
        };
        if !self.config.window.quake_enabled {
            hk.unregister_quake_hotkey();
            self.desktop.registered_quake_spec = None;
            return;
        }
        let desired = self.config.window.quake_hotkey.trim().to_string();
        if self.desktop.registered_quake_spec.as_deref() == Some(desired.as_str()) {
            return;
        }
        match hk.register_quake_hotkey(&desired) {
            Ok(_) => {
                self.desktop.registered_quake_spec = Some(desired);
            }
            Err(err) => {
                tracing::debug!(error = %err, spec = %desired, "failed to register Quake hotkey");
            }
        }
    }

    fn build_session_state(&self) -> SessionState {
        let workspaces = self
            .workspaces
            .iter()
            .map(|ws| WorkspaceState {
                id: ws.id,
                name: ws.name.clone(),
                tabs: ws
                    .tabs
                    .iter()
                    .map(|t| {
                        let split_root = t.split_root.to_state(&|pid| {
                            let pane = self.panes.get(&pid);
                            let cwd = self
                                .sessions
                                .get(&pid)
                                .and_then(|s| s.cwd())
                                .or_else(|| pane.and_then(|p| p.fallback_cwd.clone()));
                            let title = self
                                .sessions
                                .get(&pid)
                                .and_then(|s| s.title())
                                .filter(|raw| !raw.trim().is_empty())
                                .map(|raw| {
                                    let fallback = pane
                                        .map(|p| p.profile_name.as_str())
                                        .unwrap_or("终端");
                                    clean_shell_osc_title(&raw, fallback)
                                })
                                .or_else(|| pane.and_then(|p| p.override_title.clone()));
                            lovely_term::LeafPersistInfo {
                                profile_id: pane
                                    .map(|p| p.profile_id.clone())
                                    .unwrap_or_else(|| "powershell5".into()),
                                cwd,
                                title,
                            }
                        });
                        TabState {
                            id: t.id,
                            title: self.resolve_tab_title(t),
                            custom_title: t.custom_title.clone(),
                            pinned: t.pinned,
                            split_root,
                            active_pane_id: t.active_pane_id.0,
                        }
                    })
                    .collect(),
                active_tab_id: ws.active_tab_id,
            })
            .collect();

        SessionState {
            version: 1,
            workspaces,
            active_workspace_id: Some(self.active_workspace_id),
            sidebar_visible: self.config.appearance.sidebar_visible,
            sidebar_width: self.config.appearance.sidebar_width,
            saved_at: chrono::Utc::now(),
        }
    }

    fn save_session_state(&self) {
        if self.is_headless {
            return;
        }
        if let Some(ref mgr) = self.config_mgr {
            let state = self.build_session_state();
            if let Err(err) = SessionStore::save(mgr.paths(), &state) {
                tracing::debug!(error = %err, "failed to save session.json");
            }
        }
    }

    fn restore_saved_session(&mut self, paths: &lovely_config::AppPaths) -> bool {
        let Ok(Some(saved)) = SessionStore::load(paths) else {
            return false;
        };
        if saved.workspaces.is_empty() {
            return false;
        }

        self.config.appearance.sidebar_visible = saved.sidebar_visible;
        self.config.appearance.sidebar_width = saved.sidebar_width.clamp(180.0, 360.0);

        for ws_state in saved.workspaces {
            let mut restored_tabs = Vec::new();
            for tab_state in ws_state.tabs {
                let mut pane_map: HashMap<Uuid, PaneId> = HashMap::new();
                let split_root = self.restore_split_node(&tab_state.split_root, &mut pane_map);
                let active_pane_id = pane_map
                    .get(&tab_state.active_pane_id)
                    .copied()
                    .unwrap_or_else(|| split_root.first_pane());
                restored_tabs.push(TabRecord {
                    id: tab_state.id,
                    custom_title: tab_state.custom_title,
                    pinned: tab_state.pinned,
                    split_root,
                    active_pane_id,
                    zoomed_pane: None,
                    broadcast_active: false,
                    split_drag: SplitDragState::new(),
                });
            }
            if !restored_tabs.is_empty() {
                let active_tab_id = ws_state
                    .active_tab_id
                    .filter(|id| restored_tabs.iter().any(|t| t.id == *id))
                    .or_else(|| restored_tabs.first().map(|t| t.id));
                self.workspaces.push(WorkspaceRecord {
                    id: ws_state.id,
                    name: ws_state.name,
                    tabs: restored_tabs,
                    active_tab_id,
                });
            }
        }

        if self.workspaces.is_empty() {
            return false;
        }

        self.active_workspace_id = saved
            .active_workspace_id
            .filter(|id| self.workspaces.iter().any(|w| w.id == *id))
            .unwrap_or(self.workspaces[0].id);
        true
    }

    fn restore_split_node(
        &mut self,
        state: &SplitNodeState,
        pane_map: &mut HashMap<Uuid, PaneId>,
    ) -> SplitNode {
        match state {
            SplitNodeState::Leaf {
                pane_id,
                profile_id,
                cwd,
                title,
            } => {
                let profile = self.resolve_profile(Some(profile_id));
                let cleaned_title = title
                    .as_deref()
                    .map(|raw| clean_shell_osc_title(raw, &profile.name))
                    .filter(|t| !t.trim().is_empty() && t != &profile.name);
                let live_pid = self.create_pane_session(&profile, cwd.clone(), cleaned_title);
                pane_map.insert(*pane_id, live_pid);
                SplitNode::leaf(live_pid)
            }
            SplitNodeState::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let a = self.restore_split_node(first, pane_map);
                let b = self.restore_split_node(second, pane_map);
                SplitNode::Split {
                    axis: (*axis).into(),
                    ratio: ratio.clamp(0.15, 0.85),
                    first: Box::new(a),
                    second: Box::new(b),
                }
            }
        }
    }

    fn apply_search_to_active_pane(&mut self) {
        let Some(pid) = self.active_pane_id() else {
            return;
        };
        if let Some(session) = self.sessions.get(&pid) {
            if self.search_state.open && !self.search_state.query.is_empty() {
                session.set_search(
                    self.search_state.query.clone(),
                    self.search_state.regex_enabled,
                    self.search_state.case_sensitive,
                );
                let (cur, total, _, _) = session.search_status();
                self.search_state.match_count = total;
                self.search_state.current_match = cur.unwrap_or(0);
            } else {
                session.clear_search();
                self.search_state.match_count = 0;
                self.search_state.current_match = 0;
            }
            if let Some(vs) = self.view_states.get_mut(&pid) {
                vs.bump_revision();
            }
        }
    }

    // -----------------------------------------------------------------------
    // AI tasks (Ctrl+K inline, OSC 133 error diagnose, sidebar chat)
    // -----------------------------------------------------------------------

    fn active_terminal_context(&self) -> TerminalContext {
        let Some(pid) = self.active_pane_id() else {
            return TerminalContext::default();
        };
        let pane = self.panes.get(&pid);
        let session = self.sessions.get(&pid);
        let cwd = session
            .and_then(|s| s.cwd())
            .or_else(|| pane.and_then(|p| p.fallback_cwd.clone()));
        let shell_name = pane
            .map(|p| p.profile_name.clone())
            .unwrap_or_else(|| "PowerShell".into());
        let recent_lines = session
            .map(|s| {
                s.recent_lines(self.config.ai.max_context_lines)
                    .lines()
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();
        TerminalContext {
            cwd,
            shell_name,
            os_info: "Windows 11".into(),
            recent_lines,
        }
    }

    fn cancel_active_ai(&mut self) {
        if let Some(active) = self.active_ai.take() {
            active.handle.cancel();
            match active.target {
                AiStreamTarget::Inline => {
                    self.ai_inline_state.streaming = false;
                }
                AiStreamTarget::SidebarChat { message_id } => {
                    if let Some(msg) = self.ai_messages.iter_mut().find(|m| m.id == message_id) {
                        msg.streaming = false;
                    }
                }
            }
        }
    }

    fn start_inline_ai(&mut self, mode: InlineAiMode, prompt: String) {
        let trimmed = prompt.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.cancel_active_ai();
        self.ai_inline_state.mode = mode;
        self.ai_inline_state.prompt = trimmed.clone();
        self.ai_inline_state.response.clear();
        self.ai_inline_state.error = None;
        self.ai_inline_state.streaming = true;

        let ctx = self.active_terminal_context();
        let wake = self.make_wake_fn();
        let handle = self
            .ai_client
            .generate_or_explain(&self.config.ai, mode, &trimmed, ctx, Some(wake));
        self.active_ai = Some(ActiveAiStream {
            handle,
            target: AiStreamTarget::Inline,
        });
    }

    fn start_sidebar_ai_chat(&mut self, user_text: String) {
        let trimmed = user_text.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.cancel_active_ai();
        self.ai_error = None;
        self.ai_messages.push(ChatMessage::user(trimmed));
        let history_snapshot = self.ai_messages.clone();

        let assistant = ChatMessage::assistant_streaming();
        let msg_id = assistant.id;
        self.ai_messages.push(assistant);

        let ctx = if self.config.ai.include_terminal_context {
            Some(self.active_terminal_context())
        } else {
            None
        };
        let wake = self.make_wake_fn();
        let handle = self
            .ai_client
            .stream_chat(&self.config.ai, &history_snapshot, ctx, Some(wake));
        self.active_ai = Some(ActiveAiStream {
            handle,
            target: AiStreamTarget::SidebarChat { message_id: msg_id },
        });
    }

    fn start_diagnose_command(&mut self, pane_id: PaneId, command_id: u64) {
        let Some(session) = self.sessions.get(&pane_id) else {
            return;
        };
        let record = session
            .command_records()
            .into_iter()
            .find(|r| r.id == command_id)
            .or_else(|| session.last_finished_command());
        let Some(record) = record else {
            return;
        };

        let pane = self.panes.get(&pane_id);
        let failed = FailedCommandContext {
            command: record.command_text.clone(),
            exit_code: record.exit_code,
            output: record.output_text.clone(),
            cwd: session
                .cwd()
                .or_else(|| pane.and_then(|p| p.fallback_cwd.clone())),
            shell_name: pane
                .map(|p| p.profile_name.clone())
                .unwrap_or_else(|| "PowerShell".into()),
        };

        self.config.appearance.sidebar_visible = true;
        self.sidebar_state.section = SidebarSection::Ai;
        self.cancel_active_ai();
        self.ai_error = None;

        let summary = format!(
            "诊断失败命令（退出码 {}）：`{}`",
            failed.exit_code.unwrap_or(1),
            failed.command
        );
        self.ai_messages.push(ChatMessage::user(summary));
        let assistant = ChatMessage::assistant_streaming();
        let msg_id = assistant.id;
        self.ai_messages.push(assistant);

        let wake = self.make_wake_fn();
        let handle = self
            .ai_client
            .diagnose_failed_command(&self.config.ai, failed, Some(wake));
        self.active_ai = Some(ActiveAiStream {
            handle,
            target: AiStreamTarget::SidebarChat { message_id: msg_id },
        });
    }

    fn drain_ai_stream(&mut self) {
        let mut finished = false;
        if let Some(ref active) = self.active_ai {
            while let Ok(evt) = active.handle.try_recv() {
                match (&active.target, evt) {
                    (AiStreamTarget::Inline, AiStreamEvent::Delta(chunk)) => {
                        self.ai_inline_state.response.push_str(&chunk);
                    }
                    (AiStreamTarget::Inline, AiStreamEvent::Done) => {
                        self.ai_inline_state.streaming = false;
                        finished = true;
                    }
                    (AiStreamTarget::Inline, AiStreamEvent::Error(err)) => {
                        self.ai_inline_state.streaming = false;
                        self.ai_inline_state.error = Some(err);
                        finished = true;
                    }
                    (AiStreamTarget::SidebarChat { message_id }, AiStreamEvent::Delta(chunk)) => {
                        if let Some(msg) =
                            self.ai_messages.iter_mut().find(|m| m.id == *message_id)
                        {
                            msg.content.push_str(&chunk);
                        }
                    }
                    (AiStreamTarget::SidebarChat { message_id }, AiStreamEvent::Done) => {
                        if let Some(msg) =
                            self.ai_messages.iter_mut().find(|m| m.id == *message_id)
                        {
                            msg.streaming = false;
                        }
                        finished = true;
                    }
                    (AiStreamTarget::SidebarChat { message_id }, AiStreamEvent::Error(err)) => {
                        if let Some(msg) =
                            self.ai_messages.iter_mut().find(|m| m.id == *message_id)
                        {
                            msg.streaming = false;
                            if msg.content.trim().is_empty() {
                                self.ai_messages.retain(|m| m.id != *message_id);
                            }
                        }
                        self.ai_error = Some(err);
                        finished = true;
                    }
                }
            }
        }
        if finished {
            self.active_ai = None;
        }

        if let Some(ref rx) = self.pending_ai_models_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.settings_state.set_ai_models_result(res);
                    self.pending_ai_models_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.settings_state.ai_models_loading = false;
                    self.pending_ai_models_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(ref rx) = self.pending_ai_test_rx {
            match rx.try_recv() {
                Ok(res) => {
                    self.settings_state.set_ai_test_result(res);
                    self.pending_ai_test_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.settings_state.ai_test_loading = false;
                    self.pending_ai_test_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    // -----------------------------------------------------------------------
    // GitHub Releases auto-updater (check, streaming download, SHA-256, apply)
    // -----------------------------------------------------------------------

    fn start_update_check(&mut self, open_modal: bool) {
        if open_modal {
            self.palette_state.close();
            self.settings_state.close();
            self.gutter_menu_state.close();
            self.update_modal.open();
        }
        if self.update_download_rx.is_some() {
            return;
        }
        if self.update_check_rx.is_none() {
            if self.update_modal.open {
                self.update_modal.phase = UpdateModalPhase::Checking;
            }
            let rx = check_latest_release_async(
                CURRENT_VERSION,
                self.update_api_override.clone(),
                Some(self.make_wake_fn()),
            );
            self.update_check_rx = Some(rx);
        } else if open_modal
            && !matches!(
                self.update_modal.phase,
                UpdateModalPhase::Downloading { .. }
                    | UpdateModalPhase::Verifying { .. }
                    | UpdateModalPhase::ReadyToInstall { .. }
            )
        {
            self.update_modal.phase = UpdateModalPhase::Checking;
        }
    }

    fn open_update_dialog(&mut self) {
        self.palette_state.close();
        self.settings_state.close();
        self.gutter_menu_state.close();
        self.update_modal.open();

        if self.update_download_rx.is_some()
            || matches!(
                self.update_modal.phase,
                UpdateModalPhase::Downloading { .. } | UpdateModalPhase::Verifying { .. }
            )
        {
            return;
        }
        if self
            .staged_update_path
            .as_ref()
            .is_some_and(|p| p.is_file())
        {
            let version = self
                .latest_release
                .as_ref()
                .map(|r| r.version.clone())
                .unwrap_or_default();
            self.update_modal.phase = UpdateModalPhase::ReadyToInstall { version };
            return;
        }
        if let Some(ref info) = self.latest_release {
            self.update_modal.phase = UpdateModalPhase::Available {
                version: info.version.clone(),
                notes: info.notes.clone(),
                html_url: info.html_url.clone(),
                size_bytes: info.download_size,
            };
            return;
        }
        self.start_update_check(true);
    }

    fn drain_updater_events(&mut self) -> bool {
        let mut changed = false;

        let check_result = if let Some(ref rx) = self.update_check_rx {
            match rx.try_recv() {
                Ok(outcome) => Some(Some(outcome)),
                Err(mpsc::TryRecvError::Disconnected) => Some(None),
                Err(mpsc::TryRecvError::Empty) => None,
            }
        } else {
            None
        };

        if let Some(maybe_outcome) = check_result {
            self.update_check_rx = None;
            changed = true;
            match maybe_outcome {
                Some(UpdateCheckOutcome::Available(info)) => {
                    if self.latest_release.as_ref().map(|r| &r.version) != Some(&info.version) {
                        self.staged_update_path = None;
                    }
                    let modal_phase = UpdateModalPhase::Available {
                        version: info.version.clone(),
                        notes: info.notes.clone(),
                        html_url: info.html_url.clone(),
                        size_bytes: info.download_size,
                    };
                    self.latest_release = Some(info);
                    if self.update_modal.open
                        && !matches!(
                            self.update_modal.phase,
                            UpdateModalPhase::Downloading { .. }
                                | UpdateModalPhase::Verifying { .. }
                                | UpdateModalPhase::ReadyToInstall { .. }
                        )
                    {
                        self.update_modal.phase = modal_phase;
                    }
                }
                Some(UpdateCheckOutcome::UpToDate) => {
                    self.latest_release = None;
                    self.staged_update_path = None;
                    if self.update_modal.open {
                        self.update_modal.phase = UpdateModalPhase::UpToDate;
                    }
                }
                Some(UpdateCheckOutcome::Failed(err)) => {
                    // Keep silent startup checks non-intrusive when the update modal is closed.
                    if self.update_modal.open {
                        self.update_modal.phase = UpdateModalPhase::Error(err);
                    }
                }
                None => {
                    if self.update_modal.open
                        && matches!(self.update_modal.phase, UpdateModalPhase::Checking)
                    {
                        self.update_modal.phase = UpdateModalPhase::Error("检查失败".into());
                    }
                }
            }
        }

        let mut dl_events = Vec::new();
        let mut dl_disconnected = false;
        if let Some(ref rx) = self.update_download_rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => dl_events.push(ev),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        dl_disconnected = true;
                        break;
                    }
                }
            }
        }

        let dl_version = self
            .latest_release
            .as_ref()
            .map(|r| r.version.clone())
            .unwrap_or_default();
        let mut dl_finished = false;

        for ev in dl_events {
            changed = true;
            match ev {
                UpdateDownloadEvent::Progress { downloaded, total } => {
                    self.update_modal.phase = UpdateModalPhase::Downloading {
                        version: dl_version.clone(),
                        downloaded,
                        total,
                    };
                }
                UpdateDownloadEvent::Verifying => {
                    self.update_modal.phase = UpdateModalPhase::Verifying {
                        version: dl_version.clone(),
                    };
                }
                UpdateDownloadEvent::ReadyToInstall(staged_path) => {
                    self.staged_update_path = Some(staged_path);
                    self.update_modal.phase = UpdateModalPhase::ReadyToInstall {
                        version: dl_version.clone(),
                    };
                    dl_finished = true;
                }
                UpdateDownloadEvent::Failed(err) => {
                    if err == "已取消"
                        && let Some(ref info) = self.latest_release
                    {
                        self.update_modal.phase = UpdateModalPhase::Available {
                            version: info.version.clone(),
                            notes: info.notes.clone(),
                            html_url: info.html_url.clone(),
                            size_bytes: info.download_size,
                        };
                    } else {
                        self.update_modal.phase = UpdateModalPhase::Error(err);
                    }
                    dl_finished = true;
                }
            }
        }

        if dl_finished || dl_disconnected {
            self.update_download_rx = None;
            self.update_download_cancel = None;
            if dl_disconnected
                && !dl_finished
                && matches!(
                    self.update_modal.phase,
                    UpdateModalPhase::Downloading { .. } | UpdateModalPhase::Verifying { .. }
                )
            {
                self.update_modal.phase = UpdateModalPhase::Error("下载失败".into());
                changed = true;
            }
        }

        changed
    }

    fn handle_update_modal_action(&mut self, ui: &mut Ui<'_>, action: UpdateModalAction) {
        match action {
            UpdateModalAction::CheckNow => {
                self.staged_update_path = None;
                self.start_update_check(true);
            }
            UpdateModalAction::Download => {
                if let Some(info) = self.latest_release.clone()
                    && self.update_download_rx.is_none()
                {
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.update_modal.phase = UpdateModalPhase::Downloading {
                        version: info.version.clone(),
                        downloaded: 0,
                        total: (info.download_size > 0).then_some(info.download_size),
                    };
                    let rx = download_and_verify_async(
                        info,
                        Arc::clone(&cancel),
                        Some(self.make_wake_fn()),
                    );
                    self.update_download_cancel = Some(cancel);
                    self.update_download_rx = Some(rx);
                }
            }
            UpdateModalAction::CancelDownload => {
                if let Some(cancel) = self.update_download_cancel.take() {
                    cancel.store(true, Ordering::Release);
                }
                self.update_download_rx = None;
                if let Some(ref info) = self.latest_release {
                    self.update_modal.phase = UpdateModalPhase::Available {
                        version: info.version.clone(),
                        notes: info.notes.clone(),
                        html_url: info.html_url.clone(),
                        size_bytes: info.download_size,
                    };
                } else {
                    self.update_modal.phase = UpdateModalPhase::Idle;
                }
            }
            UpdateModalAction::OpenReleasePage(url) => {
                if !self.is_headless && !url.trim().is_empty() {
                    let _ = open_url_or_path(&url);
                }
            }
            UpdateModalAction::InstallAndRestart => {
                if self.is_headless {
                    self.show_toast("准备重启更新", ToastTone::Info);
                    self.update_modal.close();
                    return;
                }
                if let Some(staged_path) = self.staged_update_path.clone() {
                    self.save_session_state();
                    if let Some(ref notif) = self.desktop.notifications {
                        notif.clear();
                    }
                    for session in self.sessions.values() {
                        session.kill();
                    }
                    match apply_staged_update_and_relaunch(&staged_path) {
                        Ok(()) => {
                            self.force_quit = true;
                            ui.request_close();
                            if let Some(waker) = self.waker_slot.get() {
                                waker.wake();
                            }
                        }
                        Err(err) => {
                            tracing::warn!(error = %err, "failed to launch staged updater");
                            self.update_modal.phase = UpdateModalPhase::Error("启动更新失败".into());
                        }
                    }
                }
            }
            UpdateModalAction::Close => {
                self.update_modal.close();
            }
        }
    }

    // -----------------------------------------------------------------------
    // Windows 11 Default Terminal COM handoff & Settings integration
    // -----------------------------------------------------------------------

    fn drain_handoff_events(&mut self) -> bool {
        let mut received = Vec::new();
        if let Some(ref rx) = self.handoff_rx {
            while let Ok(h) = rx.try_recv() {
                received.push(h);
            }
        }
        let mut opened = false;
        for handoff in received {
            if self.open_handoff_tab(handoff).is_some() {
                opened = true;
            }
        }
        opened
    }

    fn refresh_default_terminal_status_async(&mut self) {
        if self.is_headless || self.default_terminal_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let wake = self.make_wake_fn();
        let prev_feedback = self.settings_state.default_terminal.feedback.clone();
        let prev_is_error = self.settings_state.default_terminal.feedback_is_error;
        let _ = std::thread::Builder::new()
            .name("lovely-defterm-query".into())
            .spawn(move || {
                let status = query_default_terminal_status();
                let _ = tx.send(DefaultTerminalResult {
                    status,
                    feedback: prev_feedback,
                    is_error: prev_is_error,
                });
                wake();
            });
        self.default_terminal_rx = Some(rx);
    }

    fn run_default_terminal_action(&mut self, action: DefaultTerminalAction) {
        if self.is_headless {
            return;
        }
        match action {
            DefaultTerminalAction::OpenWindowsSettings => {
                if let Err(err) = open_windows_default_terminal_settings() {
                    tracing::warn!(error = %err, "failed to open Windows developer settings");
                    self.settings_state.default_terminal.feedback = Some("无法打开系统设置".into());
                    self.settings_state.default_terminal.feedback_is_error = true;
                }
            }
            DefaultTerminalAction::OpenExecutionAliasesSettings => {
                if let Err(err) = open_windows_app_execution_aliases_settings() {
                    tracing::warn!(error = %err, "failed to open Windows execution aliases settings");
                    self.settings_state.default_terminal.feedback =
                        Some("无法打开执行别名设置".into());
                    self.settings_state.default_terminal.feedback_is_error = true;
                }
            }
            DefaultTerminalAction::RefreshStatus => {
                self.refresh_default_terminal_status_async();
            }
            DefaultTerminalAction::RegisterSparsePackage
            | DefaultTerminalAction::UnregisterSparsePackage
            | DefaultTerminalAction::SetAsDefault
            | DefaultTerminalAction::RestoreDefault
            | DefaultTerminalAction::RegisterContextMenu
            | DefaultTerminalAction::UnregisterContextMenu => {
                if self.default_terminal_rx.is_some() {
                    return;
                }
                self.settings_state.default_terminal.busy = true;
                self.settings_state.default_terminal.feedback = None;
                self.settings_state.default_terminal.feedback_is_error = false;

                let (tx, rx) = mpsc::channel();
                let wake = self.make_wake_fn();
                let _ = std::thread::Builder::new()
                    .name("lovely-defterm-op".into())
                    .spawn(move || {
                        let outcome = match action {
                            DefaultTerminalAction::RegisterSparsePackage => {
                                std::env::current_exe()
                                    .map_err(lovely_win::WinError::Io)
                                    .and_then(|exe| register_sparse_package(&exe))
                                    .map(|()| "已注册到系统列表".to_string())
                            }
                            DefaultTerminalAction::UnregisterSparsePackage => {
                                unregister_sparse_package().map(|()| "已从系统列表注销".to_string())
                            }
                            DefaultTerminalAction::SetAsDefault => std::env::current_exe()
                                .map_err(lovely_win::WinError::Io)
                                .and_then(|exe| set_as_default_terminal(&exe))
                                .map(|()| "已设为默认终端".to_string()),
                            DefaultTerminalAction::RestoreDefault => {
                                restore_default_terminal().map(|()| "已恢复系统默认".to_string())
                            }
                            DefaultTerminalAction::RegisterContextMenu => std::env::current_exe()
                                .map_err(lovely_win::WinError::Io)
                                .and_then(|exe| register_context_menu(&exe))
                                .map(|()| "已添加资源管理器右键菜单".to_string()),
                            DefaultTerminalAction::UnregisterContextMenu => {
                                unregister_context_menu()
                                    .map(|()| "已移除资源管理器右键菜单".to_string())
                            }
                            DefaultTerminalAction::OpenWindowsSettings
                            | DefaultTerminalAction::OpenExecutionAliasesSettings
                            | DefaultTerminalAction::RefreshStatus => Ok(String::new()),
                        };

                        let (feedback, is_error) = match outcome {
                            Ok(msg) if !msg.is_empty() => (Some(msg), false),
                            Ok(_) => (None, false),
                            Err(err) => (Some(clean_default_terminal_error(&err)), true),
                        };
                        let status = query_default_terminal_status();
                        let _ = tx.send(DefaultTerminalResult {
                            status,
                            feedback,
                            is_error,
                        });
                        wake();
                    });
                self.default_terminal_rx = Some(rx);
            }
        }
    }

    fn drain_default_terminal_events(&mut self) -> bool {
        let result = if let Some(ref rx) = self.default_terminal_rx {
            match rx.try_recv() {
                Ok(res) => Some(Some(res)),
                Err(mpsc::TryRecvError::Disconnected) => Some(None),
                Err(mpsc::TryRecvError::Empty) => None,
            }
        } else {
            None
        };

        let Some(maybe_res) = result else {
            return false;
        };
        self.default_terminal_rx = None;
        match maybe_res {
            Some(res) => {
                self.settings_state
                    .set_default_terminal_status(DefaultTerminalViewStatus {
                        developer_mode_enabled: res.status.developer_mode_enabled,
                        console_host_available: res.status.console_host_available,
                        sparse_package_registered: res.status.sparse_package_registered,
                        com_registry_registered: res.status.com_registry_registered,
                        is_active_default: res.status.is_active_default,
                        context_menu_registered: res.status.context_menu_registered,
                        busy: false,
                        feedback: res.feedback,
                        feedback_is_error: res.is_error,
                    });
            }
            None => {
                self.settings_state.default_terminal.busy = false;
            }
        }
        true
    }

    // -----------------------------------------------------------------------
    // Background event draining (PTY, Config hot-reload, Desktop events)
    // -----------------------------------------------------------------------

    fn drain_config_events(&mut self) {
        let mut events = Vec::new();
        if let Some(ref rx) = self.config_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                ConfigEvent::Reloaded(cfg) => {
                    self.apply_config_update(cfg.clone(), false);
                    self.settings_state.sync_from_config(&self.config);
                    self.show_toast("配置已重载", ToastTone::Success);
                }
                ConfigEvent::Error(_) => {
                    self.show_toast("配置语法错误", ToastTone::Error);
                }
            }
        }
    }

    fn drain_terminal_events(&mut self) {
        let mut events = Vec::new();
        while let Ok(ev) = self.term_rx.try_recv() {
            events.push(ev);
        }
        let active_pid = self.active_pane_id();

        for ev in events {
            match ev {
                TermWakeupEvent::Output(pid) => {
                    if let Some(vs) = self.view_states.get_mut(&pid) {
                        vs.bump_revision();
                    }
                }
                TermWakeupEvent::TitleChanged(pid, _) => {
                    if let Some(vs) = self.view_states.get_mut(&pid) {
                        vs.bump_revision();
                    }
                }
                TermWakeupEvent::CwdChanged(pid, cwd) => {
                    let changed = self
                        .panes
                        .get_mut(&pid)
                        .is_some_and(|p| {
                            if p.last_git_cwd.as_deref() != Some(cwd.as_str()) {
                                p.last_git_cwd = Some(cwd.clone());
                                p.fallback_cwd = Some(cwd.clone());
                                true
                            } else {
                                false
                            }
                        });
                    if changed && let Some(ref monitor) = self.git_monitor {
                        monitor.request_refresh(pid, cwd);
                    }
                }
                TermWakeupEvent::CommandStarted {
                    pane_id,
                    command_id,
                    command,
                } => {
                    if let Some(pane) = self.panes.get_mut(&pane_id) {
                        pane.last_command = Some(LastCommandStatus {
                            command_id,
                            command_text: command,
                            running: true,
                            exit_code: None,
                            duration_ms: None,
                        });
                    }
                }
                TermWakeupEvent::CommandFinished { pane_id, record } => {
                    let (shell_name, cwd) = {
                        let pane = self.panes.get_mut(&pane_id);
                        let shell = pane
                            .as_ref()
                            .map(|p| p.profile_name.clone())
                            .unwrap_or_default();
                        if let Some(p) = pane {
                            p.last_command = Some(LastCommandStatus {
                                command_id: record.id,
                                command_text: record.command_text.clone(),
                                running: false,
                                exit_code: record.exit_code,
                                duration_ms: record.duration_ms,
                            });
                            if let Some(ref monitor) = self.git_monitor
                                && let Some(ref cwd) = p.last_git_cwd
                            {
                                monitor.request_refresh(pane_id, cwd.clone());
                            }
                        }
                        let cwd = self.sessions.get(&pane_id).and_then(|s| s.cwd());
                        (shell, cwd)
                    };

                    if !record.command_text.trim().is_empty()
                        && let Some(ref mut store) = self.history_store
                    {
                        store.record(
                            record.command_text.clone(),
                            cwd.clone(),
                            shell_name,
                            record.exit_code,
                            record.duration_ms,
                        );
                        let _ = store.save();
                        self.cached_history = store.entries().to_vec();
                    }

                    let duration_secs = record.duration_ms.unwrap_or(0) / 1_000;
                    let should_notify = !self.is_headless
                        && self.config.notifications.enabled
                        && duration_secs >= self.config.notifications.long_command_threshold_secs
                        && (!self.config.notifications.only_when_unfocused
                            || !self.window_focused
                            || active_pid != Some(pane_id));
                    if should_notify && let Some(ref notif) = self.desktop.notifications {
                        let success = record.exit_code.unwrap_or(0) == 0;
                        let _ = notif.send_command_finished(
                            &record.command_text,
                            duration_secs,
                            success,
                            &pane_id.0.to_string(),
                        );
                    }
                }
                TermWakeupEvent::ClipboardStore(_, text) => {
                    self.pending_clipboard_copy = Some(text);
                }
                TermWakeupEvent::Bell(pid) => {
                    if active_pid != Some(pid)
                        && let Some(pane) = self.panes.get_mut(&pid)
                    {
                        pane.has_unread_bell = true;
                    }
                }
                TermWakeupEvent::Exited { pane_id, .. } => {
                    if let Some(vs) = self.view_states.get_mut(&pane_id) {
                        vs.bump_revision();
                    }
                }
            }
        }
    }

    fn init_desktop_on_main(&mut self, waker: Waker) {
        if self.is_headless || self.desktop.initialized_on_main {
            return;
        }
        self.desktop.initialized_on_main = true;

        if let Some(ref single) = self.desktop.single_instance {
            single.wake_with(waker.clone());
        }

        let app_id = effective_app_id();
        match TrayManager::new(app_id, waker.clone()) {
            Ok(tray) => self.desktop.tray = Some(tray),
            Err(err) => tracing::debug!(error = %err, "tray init skipped"),
        }

        match GlobalHotkeyManager::new(app_id) {
            Ok(mut hk) => {
                hk.wake_with(waker.clone());
                if self.config.window.quake_enabled {
                    let spec = self.config.window.quake_hotkey.clone();
                    if hk.register_quake_hotkey(&spec).is_ok() {
                        self.desktop.registered_quake_spec = Some(spec);
                    }
                }
                self.desktop.hotkeys = Some(hk);
            }
            Err(err) => tracing::debug!(error = %err, "global hotkey init skipped"),
        }

        match NotificationManager::new("LovelyShell", waker) {
            Ok(notif) => self.desktop.notifications = Some(notif),
            Err(err) => tracing::debug!(error = %err, "desktop notification init skipped"),
        }
    }

    fn focus_pane_globally(&mut self, target_pid: PaneId) -> bool {
        for ws in &mut self.workspaces {
            for tab in &mut ws.tabs {
                if tab.split_root.contains(target_pid) {
                    let ws_id = ws.id;
                    let tab_id = tab.id;
                    tab.active_pane_id = target_pid;
                    ws.active_tab_id = Some(tab_id);
                    self.active_workspace_id = ws_id;
                    self.sync_pane_focus();
                    return true;
                }
            }
        }
        false
    }

    // -----------------------------------------------------------------------
    // View-model builders for Titlebar, Sidebar, Statusbar & Command Palette
    // -----------------------------------------------------------------------

    fn profile_summaries(&self) -> Vec<ProfileSummary> {
        self.config
            .profiles
            .iter()
            .map(|p| ProfileSummary {
                id: p.id.clone(),
                name: p.name.clone(),
                shell_kind: p.shell_kind,
            })
            .collect()
    }

    fn workspace_summaries(&self) -> Vec<WorkspaceSummary> {
        self.workspaces
            .iter()
            .map(|ws| WorkspaceSummary {
                id: ws.id,
                name: ws.name.clone(),
                tab_count: ws.tabs.len(),
                active: ws.id == self.active_workspace_id,
            })
            .collect()
    }

    fn resolve_tab_title(&self, tab: &TabRecord) -> String {
        if let Some(ref custom) = tab.custom_title
            && !custom.trim().is_empty()
        {
            return custom.clone();
        }
        let pid = tab.active_pane_id;
        let fallback_name = self
            .panes
            .get(&pid)
            .map(|pane| {
                pane.override_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|ov| clean_shell_osc_title(ov, &pane.profile_name))
                    .unwrap_or_else(|| pane.profile_name.clone())
            })
            .unwrap_or_else(|| "终端".into());
        if let Some(title) = self
            .sessions
            .get(&pid)
            .and_then(|s| s.title())
            .filter(|t| !t.trim().is_empty())
        {
            return clean_shell_osc_title(&title, &fallback_name);
        }
        fallback_name
    }

    fn build_titlebar_view(&self, ui: &Ui<'_>) -> TitlebarView {
        let active_ws_name = self
            .active_workspace()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| "默认工作区".into());
        let active_tab = self.active_tab();
        let active_title = active_tab
            .map(|t| {
                let base = self.resolve_tab_title(t);
                if let Some(cwd) = self
                    .sessions
                    .get(&t.active_pane_id)
                    .and_then(|s| s.cwd())
                    .or_else(|| {
                        self.panes
                            .get(&t.active_pane_id)
                            .and_then(|p| p.fallback_cwd.clone())
                    })
                    && let Some(leaf) = short_cwd_leaf(&cwd)
                    && !base.contains(&leaf)
                {
                    return format!("{base} · {leaf}");
                }
                base
            })
            .unwrap_or_else(|| "LovelyShell".into());

        TitlebarView {
            sidebar_visible: self.config.appearance.sidebar_visible,
            workspaces: self.workspace_summaries(),
            active_workspace_name: active_ws_name,
            active_title,
            profiles: self.profile_summaries(),
            broadcast_active: active_tab.is_some_and(|t| t.broadcast_active),
            zoom_active: active_tab.is_some_and(|t| t.zoomed_pane.is_some()),
            window_maximized: ui.window_maximized(),
            show_window_controls: true,
        }
    }

    fn build_sidebar_tabs(&self) -> Vec<SidebarTabSummary> {
        let Some(ws) = self.active_workspace() else {
            return Vec::new();
        };
        ws.tabs
            .iter()
            .map(|tab| {
                let pid = tab.active_pane_id;
                let pane = self.panes.get(&pid);
                let cwd_short = self
                    .sessions
                    .get(&pid)
                    .and_then(|s| s.cwd())
                    .or_else(|| pane.and_then(|p| p.fallback_cwd.clone()))
                    .and_then(|c| short_cwd_leaf(&c));
                let status = match pane.and_then(|p| p.last_command.as_ref()) {
                    Some(cmd) if cmd.running => TabStatusDot::Running,
                    Some(cmd) => match cmd.exit_code {
                        Some(0) => TabStatusDot::Success,
                        Some(_) => TabStatusDot::Error,
                        None => TabStatusDot::Idle,
                    },
                    None => TabStatusDot::Idle,
                };
                SidebarTabSummary {
                    id: tab.id,
                    title: self.resolve_tab_title(tab),
                    cwd_short,
                    shell_kind: pane.map(|p| p.shell_kind).unwrap_or(ShellKind::Pwsh),
                    active: ws.active_tab_id == Some(tab.id),
                    pinned: tab.pinned,
                    pane_count: tab.split_root.pane_count(),
                    status,
                    has_unread_bell: pane.is_some_and(|p| p.has_unread_bell),
                }
            })
            .collect()
    }

    fn build_statusbar_view(&self) -> StatusbarView {
        let active_tab = self.active_tab();
        let pid = active_tab.map(|t| t.active_pane_id);
        let pane = pid.and_then(|id| self.panes.get(&id));
        let session = pid.and_then(|id| self.sessions.get(&id));

        let cwd = session
            .and_then(|s| s.cwd())
            .or_else(|| pane.and_then(|p| p.fallback_cwd.clone()));
        let git = pid
            .and_then(|id| self.git_monitor.as_ref().and_then(|m| m.get(id)))
            .or_else(|| self.demo_git_status.clone());
        let (cols, rows) = pane
            .map(|p| (p.last_cols, p.last_rows))
            .unwrap_or((DEFAULT_COLS, DEFAULT_ROWS));

        StatusbarView {
            cwd,
            git,
            profile_id: pane
                .map(|p| p.profile_id.clone())
                .unwrap_or_default(),
            profile_name: pane
                .map(|p| p.profile_name.clone())
                .unwrap_or_else(|| "PowerShell".into()),
            shell_kind: pane.map(|p| p.shell_kind).unwrap_or(ShellKind::Pwsh),
            profiles: self.profile_summaries(),
            last_command: pane.and_then(|p| p.last_command.clone()),
            broadcast_active: active_tab.is_some_and(|t| t.broadcast_active),
            zoom_active: active_tab.is_some_and(|t| t.zoomed_pane.is_some()),
            log_highlight_active: self.config.terminal.log_highlight_enabled,
            cols,
            rows,
            encoding: "UTF-8".into(),
            toast_text: self.toast.as_ref().map(|t| t.message.clone()),
        }
    }

    fn build_palette_items(&self) -> Vec<PaletteItem> {
        let mut items = Vec::new();
        for &action in KeyAction::ALL {
            if action.tab_index().is_some() {
                continue;
            }
            let badge = self.keymap.shortcut_badge(action);
            items.push(PaletteItem::for_action(action, badge));
        }
        for theme in builtin_themes() {
            items.push(PaletteItem::for_theme(theme.id, theme.name));
        }
        for prof in &self.config.profiles {
            items.push(PaletteItem::for_profile(prof.id.clone(), prof.name.clone()));
        }
        if let Some(ws) = self.active_workspace() {
            for tab in &ws.tabs {
                items.push(PaletteItem::for_tab(
                    tab.id.to_string(),
                    self.resolve_tab_title(tab),
                ));
            }
        }
        for snip in &self.cached_snippets {
            items.push(PaletteItem::for_snippet(
                snip.id.to_string(),
                snip.name.clone(),
                snip.command.clone(),
            ));
        }
        for host in &self.cached_ssh {
            items.push(PaletteItem::for_ssh(
                host.id.clone(),
                host.alias.clone(),
                host.host_name.clone(),
            ));
        }
        items
    }

    // -----------------------------------------------------------------------
    // Action handlers (global shortcuts, titlebar, sidebar, split, pane, overlays)
    // -----------------------------------------------------------------------

    fn active_pane_alt_screen(&mut self) -> bool {
        let Some(pid) = self.active_pane_id() else {
            return false;
        };
        let Some(session) = self.sessions.get(&pid) else {
            return false;
        };
        if let Some(vs) = self.view_states.get_mut(&pid) {
            vs.get_or_refresh_snapshot(session).mode.alt_screen
        } else {
            session.snapshot().mode.alt_screen
        }
    }

    fn handle_global_shortcuts(&mut self, ui: &mut Ui<'_>, active_alt_screen: bool) -> bool {
        let shortcuts: Vec<Shortcut> = ui.input().shortcuts.clone();
        if shortcuts.is_empty() {
            return false;
        }

        let overlay_open = self.palette_state.open
            || self.settings_state.open
            || self.update_modal.open
            || self.ai_inline_state.open
            || self.search_state.open;

        for sc in shortcuts {
            // Smart Ctrl+C: copy if active pane has a non-empty text selection, else pass `\x03` to shell.
            if !overlay_open
                && sc.mods.ctrl
                && !sc.mods.shift
                && !sc.mods.alt
                && sc.key == CpuiKeyCode::Char('c')
                && let Some(pid) = self.active_pane_id()
                && let Some(session) = self.sessions.get(&pid)
                && let Some(selected) = session.selection_to_string()
                && !selected.is_empty()
            {
                ui.copy_text(selected);
                session.clear_selection();
                self.show_toast("已复制", ToastTone::Success);
                return true;
            }

            // Full-screen Alt-Screen TUI passthrough: hand single-Ctrl & Alt+Arrow shortcuts
            // directly to tmux/nvim/lazygit/fzf/AI CLIs while keeping Ctrl+Shift+* & Ctrl+,.
            if !overlay_open
                && active_alt_screen
                && self.config.terminal.tui_passthrough_shortcuts
                && should_passthrough_shortcut_in_alt_screen(sc)
            {
                continue;
            }

            let Some(chord) = cpui_shortcut_to_chord(sc) else {
                continue;
            };
            let Some(action) = self.keymap.match_chord(&chord) else {
                continue;
            };

            // When an overlay modal/input is open, only allow overlay toggles through.
            if overlay_open
                && !matches!(
                    action,
                    KeyAction::OpenCommandPalette
                        | KeyAction::OpenSettings
                        | KeyAction::OpenSearch
                        | KeyAction::OpenAiInline
                )
            {
                continue;
            }

            if matches!(action, KeyAction::NextTab | KeyAction::PrevTab) {
                ui.take_key(Key::Tab);
            }

            self.dispatch_key_action(ui, action);
            return true;
        }

        false
    }

    fn dispatch_key_action(&mut self, ui: &mut Ui<'_>, action: KeyAction) {
        if let Some(tab_idx) = action.tab_index() {
            self.switch_tab_index(tab_idx);
            return;
        }

        match action {
            KeyAction::NewTab => {
                self.spawn_tab_in_active_workspace(None, None);
            }
            KeyAction::ClosePaneOrTab => {
                if let Some(pid) = self.active_pane_id() {
                    self.close_pane(pid);
                }
            }
            KeyAction::NextTab => self.switch_tab_relative(1),
            KeyAction::PrevTab => self.switch_tab_relative(-1),
            KeyAction::SplitHorizontal => {
                if let Some(pid) = self.active_pane_id() {
                    self.split_pane(pid, SplitAxis::Horizontal);
                }
            }
            KeyAction::SplitVertical => {
                if let Some(pid) = self.active_pane_id() {
                    self.split_pane(pid, SplitAxis::Vertical);
                }
            }
            KeyAction::FocusPaneLeft => self.focus_pane_in_direction(FocusDirection::Left),
            KeyAction::FocusPaneRight => self.focus_pane_in_direction(FocusDirection::Right),
            KeyAction::FocusPaneUp => self.focus_pane_in_direction(FocusDirection::Up),
            KeyAction::FocusPaneDown => self.focus_pane_in_direction(FocusDirection::Down),
            KeyAction::ToggleZoomPane => self.toggle_zoom(),
            KeyAction::ToggleBroadcast => self.toggle_broadcast(),
            KeyAction::ToggleSidebar => {
                let mut cfg = self.config.clone();
                cfg.appearance.sidebar_visible = !cfg.appearance.sidebar_visible;
                self.apply_config_update(cfg, true);
            }
            KeyAction::OpenCommandPalette => {
                self.settings_state.close();
                self.gutter_menu_state.close();
                self.update_modal.close();
                self.palette_state.toggle();
            }
            KeyAction::OpenSearch => {
                if self.search_state.open {
                    self.search_state.close();
                    self.apply_search_to_active_pane();
                } else {
                    if self.ai_inline_state.open {
                        self.cancel_active_ai();
                        self.ai_inline_state.close();
                    }
                    self.search_state.open();
                    self.apply_search_to_active_pane();
                }
            }
            KeyAction::OpenAiInline => {
                if self.ai_inline_state.open {
                    self.cancel_active_ai();
                    self.ai_inline_state.close();
                } else {
                    if self.search_state.open {
                        self.search_state.close();
                        self.apply_search_to_active_pane();
                    }
                    self.ai_inline_state.open(InlineAiMode::Generate);
                }
            }
            KeyAction::OpenSettings => {
                if self.settings_state.open {
                    self.settings_state.close();
                } else {
                    self.palette_state.close();
                    self.gutter_menu_state.close();
                    self.update_modal.close();
                    self.settings_state.open_with(&self.config);
                }
            }
            KeyAction::Copy => {
                if let Some(pid) = self.active_pane_id()
                    && let Some(session) = self.sessions.get(&pid)
                    && let Some(text) = session.selection_to_string()
                    && !text.is_empty()
                {
                    ui.copy_text(text);
                    self.show_toast("已复制", ToastTone::Success);
                }
            }
            KeyAction::Paste => {
                if let Some(text) = ui.clipboard_text() {
                    self.paste_to_active_or_broadcast(&text);
                }
            }
            KeyAction::PrevCommand => {
                if let Some(pid) = self.active_pane_id()
                    && let Some(session) = self.sessions.get(&pid)
                {
                    session.jump_to_prev_command();
                    if let Some(vs) = self.view_states.get_mut(&pid) {
                        vs.bump_revision();
                    }
                }
            }
            KeyAction::NextCommand => {
                if let Some(pid) = self.active_pane_id()
                    && let Some(session) = self.sessions.get(&pid)
                {
                    session.jump_to_next_command();
                    if let Some(vs) = self.view_states.get_mut(&pid) {
                        vs.bump_revision();
                    }
                }
            }
            KeyAction::ZoomIn => {
                let mut cfg = self.config.clone();
                cfg.appearance.font_size = (cfg.appearance.font_size + 1.0).min(28.0);
                self.apply_config_update(cfg, true);
            }
            KeyAction::ZoomOut => {
                let mut cfg = self.config.clone();
                cfg.appearance.font_size = (cfg.appearance.font_size - 1.0).max(9.0);
                self.apply_config_update(cfg, true);
            }
            KeyAction::ZoomReset => {
                let mut cfg = self.config.clone();
                cfg.appearance.font_size = 13.5;
                self.apply_config_update(cfg, true);
            }
            KeyAction::ToggleLogHighlight => {
                let mut cfg = self.config.clone();
                cfg.terminal.log_highlight_enabled = !cfg.terminal.log_highlight_enabled;
                self.apply_config_update(cfg, true);
            }
            KeyAction::ClearTerminal => {
                self.write_to_active_or_broadcast(b"\x0c");
            }
            KeyAction::NewWorkspace => {
                let idx = self.workspaces.len() + 1;
                self.create_workspace(format!("工作区 {idx}"));
            }
            KeyAction::ToggleQuake
            | KeyAction::SwitchTab1
            | KeyAction::SwitchTab2
            | KeyAction::SwitchTab3
            | KeyAction::SwitchTab4
            | KeyAction::SwitchTab5
            | KeyAction::SwitchTab6
            | KeyAction::SwitchTab7
            | KeyAction::SwitchTab8
            | KeyAction::SwitchTab9 => {}
        }
    }

    fn create_workspace(&mut self, name: String) {
        let trimmed = name.trim();
        let label = if trimmed.is_empty() {
            format!("工作区 {}", self.workspaces.len() + 1)
        } else {
            trimmed.to_string()
        };
        let ws_id = Uuid::new_v4();
        self.workspaces.push(WorkspaceRecord {
            id: ws_id,
            name: label,
            tabs: Vec::new(),
            active_tab_id: None,
        });
        self.active_workspace_id = ws_id;
        self.spawn_tab_in_active_workspace(None, None);
    }

    fn handle_titlebar_actions(&mut self, ui: &mut Ui<'_>, actions: Vec<TitlebarAction>) {
        for act in actions {
            match act {
                TitlebarAction::ToggleSidebar => {
                    self.dispatch_key_action(ui, KeyAction::ToggleSidebar);
                }
                TitlebarAction::SwitchWorkspace(id) => {
                    if self.workspaces.iter().any(|w| w.id == id) {
                        self.active_workspace_id = id;
                        self.sync_pane_focus();
                    }
                }
                TitlebarAction::CreateWorkspace(name) => self.create_workspace(name),
                TitlebarAction::NewTab(profile_id) => {
                    self.spawn_tab_in_active_workspace(profile_id.as_deref(), None);
                }
                TitlebarAction::OpenCommandPalette => {
                    self.dispatch_key_action(ui, KeyAction::OpenCommandPalette);
                }
                TitlebarAction::OpenAiInline => {
                    self.dispatch_key_action(ui, KeyAction::OpenAiInline);
                }
                TitlebarAction::SplitHorizontal => {
                    self.dispatch_key_action(ui, KeyAction::SplitHorizontal);
                }
                TitlebarAction::SplitVertical => {
                    self.dispatch_key_action(ui, KeyAction::SplitVertical);
                }
                TitlebarAction::ToggleBroadcast => self.toggle_broadcast(),
                TitlebarAction::ToggleZoom => self.toggle_zoom(),
                TitlebarAction::OpenSettings => {
                    self.dispatch_key_action(ui, KeyAction::OpenSettings);
                }
                TitlebarAction::MinimizeWindow => ui.minimize_window(),
                TitlebarAction::ToggleMaximizeWindow => {
                    ui.set_window_maximized(!ui.window_maximized());
                }
                TitlebarAction::CloseWindow => ui.request_close(),
            }
        }
    }

    fn handle_sidebar_actions(&mut self, ui: &mut Ui<'_>, actions: Vec<SidebarAction>) {
        for act in actions {
            match act {
                SidebarAction::SwitchSection(sec) => {
                    self.sidebar_state.section = sec;
                }
                SidebarAction::ResizeWidth(w) => {
                    self.config.appearance.sidebar_width = w.clamp(180.0, 360.0);
                }
                SidebarAction::SwitchWorkspace(id) => {
                    if self.workspaces.iter().any(|w| w.id == id) {
                        self.active_workspace_id = id;
                        self.sync_pane_focus();
                    }
                }
                SidebarAction::CreateWorkspace(name) => self.create_workspace(name),
                SidebarAction::RenameWorkspace { id, name } => {
                    let trimmed = name.trim();
                    if !trimmed.is_empty()
                        && let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == id)
                    {
                        ws.name = trimmed.to_string();
                    }
                }
                SidebarAction::DeleteWorkspace(id) => {
                    if self.workspaces.len() > 1
                        && let Some(pos) = self.workspaces.iter().position(|w| w.id == id)
                    {
                        let removed = self.workspaces.remove(pos);
                        for tab in removed.tabs {
                            for pid in tab.split_root.pane_ids() {
                                self.close_pane_resources(pid);
                            }
                        }
                        if self.active_workspace_id == id {
                            self.active_workspace_id = self.workspaces[0].id;
                        }
                        self.sync_pane_focus();
                    }
                }
                SidebarAction::SelectTab(id) => {
                    if let Some(ws) = self.active_workspace_mut()
                        && ws.tabs.iter().any(|t| t.id == id)
                    {
                        ws.active_tab_id = Some(id);
                    }
                    self.sync_pane_focus();
                }
                SidebarAction::PinTab { id, pinned } => {
                    if let Some(ws) = self.active_workspace_mut()
                        && let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == id)
                    {
                        tab.pinned = pinned;
                    }
                }
                SidebarAction::RenameTab { id, title } => {
                    if let Some(ws) = self.active_workspace_mut()
                        && let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == id)
                    {
                        tab.custom_title = title.filter(|t| !t.trim().is_empty());
                    }
                }
                SidebarAction::DuplicateTab(id) => self.duplicate_tab(id),
                SidebarAction::CloseTab(id) => self.close_tab(id),
                SidebarAction::CloseOtherTabs(id) => self.close_other_tabs(id),
                SidebarAction::NewTab(profile_id) => {
                    self.spawn_tab_in_active_workspace(profile_id.as_deref(), None);
                }
                SidebarAction::SnippetInsert(cmd) => self.insert_command_text(&cmd, false),
                SidebarAction::SnippetRun(cmd) => self.insert_command_text(&cmd, true),
                SidebarAction::SnippetSave(entry) => {
                    if let Some(ref mut store) = self.snippet_store {
                        if !store.update(entry.clone()) {
                            store.add(entry);
                        }
                        let _ = store.save();
                        self.cached_snippets = store.entries().to_vec();
                    } else if let Some(existing) =
                        self.cached_snippets.iter_mut().find(|s| s.id == entry.id)
                    {
                        *existing = entry;
                    } else {
                        self.cached_snippets.push(entry);
                    }
                    self.show_toast("已保存片段", ToastTone::Success);
                }
                SidebarAction::SnippetDelete(id) => {
                    if let Some(ref mut store) = self.snippet_store {
                        store.remove(id);
                        let _ = store.save();
                        self.cached_snippets = store.entries().to_vec();
                    } else {
                        self.cached_snippets.retain(|s| s.id != id);
                    }
                }
                SidebarAction::HistoryInsert(cmd) => self.insert_command_text(&cmd, false),
                SidebarAction::HistoryRun(cmd) => self.insert_command_text(&cmd, true),
                SidebarAction::HistoryDelete(id) => {
                    if let Some(ref mut store) = self.history_store {
                        store.remove(id);
                        let _ = store.save();
                        self.cached_history = store.entries().to_vec();
                    } else {
                        self.cached_history.retain(|h| h.id != id);
                    }
                }
                SidebarAction::HistoryClear => {
                    if let Some(ref mut store) = self.history_store {
                        store.clear();
                        let _ = store.save();
                    }
                    self.cached_history.clear();
                }
                SidebarAction::SshConnect(host) => self.spawn_ssh_tab(&host),
                SidebarAction::SshSave(host) => {
                    if let Some(ref mut store) = self.ssh_store {
                        store.upsert(host);
                        let _ = store.save();
                        self.cached_ssh = store.merged_with_discovered(&self.discovered_ssh);
                    } else if let Some(existing) =
                        self.cached_ssh.iter_mut().find(|h| h.id == host.id)
                    {
                        *existing = host;
                    } else {
                        self.cached_ssh.push(host);
                    }
                    self.show_toast("已保存主机", ToastTone::Success);
                }
                SidebarAction::SshDelete(id) => {
                    if let Some(ref mut store) = self.ssh_store {
                        store.remove(&id);
                        let _ = store.save();
                        self.cached_ssh = store.merged_with_discovered(&self.discovered_ssh);
                    } else {
                        self.cached_ssh.retain(|h| h.id != id);
                    }
                }
                SidebarAction::SshToggleFavorite(id) => {
                    if let Some(ref mut store) = self.ssh_store {
                        store.toggle_favorite(&id);
                        let _ = store.save();
                        self.cached_ssh = store.merged_with_discovered(&self.discovered_ssh);
                    } else if let Some(host) = self.cached_ssh.iter_mut().find(|h| h.id == id) {
                        host.favorite = !host.favorite;
                    }
                }
                SidebarAction::AiSend(prompt) => self.start_sidebar_ai_chat(prompt),
                SidebarAction::AiCancel => self.cancel_active_ai(),
                SidebarAction::AiToggleContext(on) => {
                    let mut cfg = self.config.clone();
                    cfg.ai.include_terminal_context = on;
                    self.apply_config_update(cfg, true);
                }
                SidebarAction::AiClearChat => {
                    self.cancel_active_ai();
                    self.ai_messages.clear();
                    self.ai_error = None;
                }
                SidebarAction::AiCodeCopy(code) => {
                    ui.copy_text(code);
                    self.show_toast("已复制", ToastTone::Success);
                }
                SidebarAction::AiCodeInsert(code) => self.insert_command_text(&code, false),
                SidebarAction::AiCodeRun(code) => self.insert_command_text(&code, true),
            }
        }
    }

    fn handle_split_actions(&mut self, actions: Vec<SplitViewAction>) {
        for act in actions {
            match act {
                SplitViewAction::FocusPane(pid) => {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.active_pane_id = pid;
                    }
                    self.sync_pane_focus();
                }
                SplitViewAction::DragSplitter { path, ratio } => {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.split_root.set_ratio(&path, ratio);
                    }
                }
                SplitViewAction::ToggleZoom(pid) => {
                    if let Some(tab) = self.active_tab_mut() {
                        if tab.zoomed_pane == Some(pid) {
                            tab.zoomed_pane = None;
                        } else {
                            tab.zoomed_pane = Some(pid);
                        }
                    }
                }
            }
        }
    }

    fn handle_pane_actions(&mut self, ui: &mut Ui<'_>, actions: Vec<TerminalPaneAction>) {
        let broadcast = self.active_tab().is_some_and(|t| t.broadcast_active);
        let tab_panes: Vec<PaneId> = self
            .active_tab()
            .map(|t| t.split_root.pane_ids())
            .unwrap_or_default();

        for act in actions {
            match act {
                TerminalPaneAction::Focus(pid) => {
                    let changed = self.active_pane_id() != Some(pid);
                    if let Some(tab) = self.active_tab_mut() {
                        tab.active_pane_id = pid;
                    }
                    if changed {
                        self.sync_pane_focus();
                    }
                }
                TerminalPaneAction::SendBytes { pane_id, bytes } => {
                    if broadcast {
                        for pid in &tab_panes {
                            if let Some(s) = self.sessions.get(pid) {
                                s.write_bytes(&bytes);
                            }
                        }
                    } else if let Some(s) = self.sessions.get(&pane_id) {
                        s.write_bytes(&bytes);
                    }
                }
                TerminalPaneAction::SendPaste { pane_id, text } => {
                    if broadcast {
                        for pid in &tab_panes {
                            if let Some(s) = self.sessions.get(pid) {
                                s.send_paste(&text);
                            }
                        }
                    } else if let Some(s) = self.sessions.get(&pane_id) {
                        s.send_paste(&text);
                    }
                }
                TerminalPaneAction::Resize {
                    pane_id,
                    cols,
                    rows,
                } => {
                    if let Some(s) = self.sessions.get(&pane_id) {
                        s.resize(cols, rows);
                    }
                    if let Some(pane) = self.panes.get_mut(&pane_id) {
                        pane.last_cols = cols;
                        pane.last_rows = rows;
                    }
                }
                TerminalPaneAction::ScrollDelta { pane_id, lines } => {
                    if let Some(s) = self.sessions.get(&pane_id)
                        && s.scroll_display(lines)
                    {
                        if let Some(vs) = self.view_states.get_mut(&pane_id) {
                            vs.bump_revision();
                        }
                        ui.request_repaint();
                    }
                }
                TerminalPaneAction::StartSelection {
                    pane_id,
                    col,
                    row,
                    side,
                    ty,
                } => {
                    if let Some(s) = self.sessions.get(&pane_id) {
                        s.start_selection(row, col, ty, side);
                        if let Some(vs) = self.view_states.get_mut(&pane_id) {
                            vs.bump_revision();
                        }
                        ui.request_repaint();
                    }
                }
                TerminalPaneAction::UpdateSelection {
                    pane_id,
                    col,
                    row,
                    side,
                } => {
                    if let Some(s) = self.sessions.get(&pane_id) {
                        s.update_selection(row, col, side);
                        if let Some(vs) = self.view_states.get_mut(&pane_id) {
                            vs.bump_revision();
                        }
                        ui.request_repaint();
                    }
                }
                TerminalPaneAction::FinishSelection {
                    pane_id,
                    copy_to_clipboard,
                } => {
                    if copy_to_clipboard
                        && let Some(s) = self.sessions.get(&pane_id)
                        && let Some(text) = s.selection_to_string()
                        && !text.is_empty()
                    {
                        ui.copy_text(text);
                        self.show_toast("已复制", ToastTone::Success);
                    }
                    if let Some(vs) = self.view_states.get_mut(&pane_id) {
                        vs.bump_revision();
                    }
                    ui.request_repaint();
                }
                TerminalPaneAction::ClearSelection(pane_id) => {
                    if let Some(s) = self.sessions.get(&pane_id) {
                        s.clear_selection();
                        if let Some(vs) = self.view_states.get_mut(&pane_id) {
                            vs.bump_revision();
                        }
                        ui.request_repaint();
                    }
                }
                TerminalPaneAction::CopySelection(pane_id) => {
                    if let Some(s) = self.sessions.get(&pane_id)
                        && let Some(text) = s.selection_to_string()
                        && !text.is_empty()
                    {
                        ui.copy_text(text);
                        self.show_toast("已复制", ToastTone::Success);
                    }
                }
                TerminalPaneAction::OpenLink { link, .. } => {
                    self.open_detected_link(&link);
                }
                TerminalPaneAction::OpenGutterMenu {
                    pane_id,
                    mark,
                    anchor,
                } => {
                    let has_output = self
                        .sessions
                        .get(&pane_id)
                        .and_then(|s| s.copy_command_output(mark.command_id))
                        .is_some_and(|o| !o.trim().is_empty());
                    let cmd_text = mark.command_text.clone();
                    self.gutter_menu_state
                        .open(pane_id, mark, anchor, cmd_text, has_output);
                }
                TerminalPaneAction::ContextMenuPaste(pane_id) => {
                    if let Some(text) = ui.clipboard_text() {
                        if broadcast {
                            self.paste_to_active_or_broadcast(&text);
                        } else if let Some(s) = self.sessions.get(&pane_id) {
                            s.send_paste(&text);
                        }
                    }
                }
                TerminalPaneAction::SplitPane { pane_id, axis } => {
                    self.split_pane(pane_id, axis);
                }
                TerminalPaneAction::ClosePane(pane_id) => self.close_pane(pane_id),
                TerminalPaneAction::ClearPane(pane_id) => {
                    if let Some(s) = self.sessions.get(&pane_id) {
                        s.write_bytes(b"\x0c");
                    }
                }
                TerminalPaneAction::RequestRepaint => ui.request_repaint(),
            }
        }
    }

    fn open_detected_link(&mut self, link: &DetectedLink) {
        if self.is_headless {
            self.show_toast("已打开链接", ToastTone::Info);
            return;
        }
        let target = link.windows_open_target();
        let res = match &link.target {
            LinkTarget::Url(url) => open_url_or_path(url),
            LinkTarget::FilePath { line, col, .. } | LinkTarget::WslPath { line, col, .. } => {
                open_file_in_editor(Path::new(&target), *line, *col, None)
            }
        };
        if let Err(err) = res {
            tracing::debug!(error = %err, target = %target, "failed to open link");
            self.show_toast("打开失败", ToastTone::Error);
        }
    }

    fn handle_statusbar_actions(&mut self, ui: &mut Ui<'_>, actions: Vec<StatusbarAction>) {
        for act in actions {
            match act {
                StatusbarAction::CopyCwd(cwd) => {
                    ui.copy_text(cwd);
                    self.show_toast("已复制路径", ToastTone::Success);
                }
                StatusbarAction::RevealCwdInExplorer(cwd) => {
                    if !self.is_headless {
                        let _ = reveal_in_explorer(Path::new(&cwd));
                    }
                }
                StatusbarAction::DiagnoseLastError(cmd_id) => {
                    if let Some(pid) = self.active_pane_id() {
                        self.start_diagnose_command(pid, cmd_id);
                    }
                }
                StatusbarAction::ToggleBroadcast => self.toggle_broadcast(),
                StatusbarAction::ToggleZoom => self.toggle_zoom(),
                StatusbarAction::ToggleLogHighlight => {
                    self.dispatch_key_action(ui, KeyAction::ToggleLogHighlight);
                }
                StatusbarAction::OpenSettings => {
                    self.dispatch_key_action(ui, KeyAction::OpenSettings);
                }
                StatusbarAction::SwitchProfile(profile_id) => {
                    self.spawn_tab_in_active_workspace(Some(&profile_id), None);
                }
            }
        }
    }

    fn handle_overlay_actions(&mut self, ui: &mut Ui<'_>, actions: Vec<OverlayAction>) {
        for act in actions {
            match act {
                OverlayAction::SearchQueryChanged {
                    query,
                    regex_enabled,
                    case_sensitive,
                } => {
                    self.search_state.query = query;
                    self.search_state.regex_enabled = regex_enabled;
                    self.search_state.case_sensitive = case_sensitive;
                    self.apply_search_to_active_pane();
                }
                OverlayAction::SearchNext => {
                    if let Some(pid) = self.active_pane_id()
                        && let Some(s) = self.sessions.get(&pid)
                    {
                        s.search_next();
                        let (cur, total, _, _) = s.search_status();
                        self.search_state.current_match = cur.unwrap_or(0);
                        self.search_state.match_count = total;
                        if let Some(vs) = self.view_states.get_mut(&pid) {
                            vs.bump_revision();
                        }
                    }
                }
                OverlayAction::SearchPrev => {
                    if let Some(pid) = self.active_pane_id()
                        && let Some(s) = self.sessions.get(&pid)
                    {
                        s.search_prev();
                        let (cur, total, _, _) = s.search_status();
                        self.search_state.current_match = cur.unwrap_or(0);
                        self.search_state.match_count = total;
                        if let Some(vs) = self.view_states.get_mut(&pid) {
                            vs.bump_revision();
                        }
                    }
                }
                OverlayAction::SearchClose => {
                    self.search_state.close();
                    self.apply_search_to_active_pane();
                }
                OverlayAction::AiInlineModeChanged(mode) => {
                    self.ai_inline_state.mode = mode;
                }
                OverlayAction::AiInlineSubmit { mode, prompt } => {
                    self.start_inline_ai(mode, prompt);
                }
                OverlayAction::AiInlineCancel => self.cancel_active_ai(),
                OverlayAction::AiInlineExecute(cmd) => {
                    self.insert_command_text(&cmd, true);
                    self.ai_inline_state.close();
                }
                OverlayAction::AiInlineInsert(cmd) => {
                    self.insert_command_text(&cmd, false);
                    self.ai_inline_state.close();
                }
                OverlayAction::AiInlineCopy(cmd) => {
                    ui.copy_text(cmd);
                    self.show_toast("已复制", ToastTone::Success);
                }
                OverlayAction::AiInlineClose => {
                    self.cancel_active_ai();
                    self.ai_inline_state.close();
                }
                OverlayAction::GutterCopyCommand {
                    pane_id,
                    command_id,
                } => {
                    if let Some(rec) = self
                        .sessions
                        .get(&pane_id)
                        .and_then(|s| s.command_records().into_iter().find(|r| r.id == command_id))
                    {
                        ui.copy_text(rec.command_text);
                        self.show_toast("已复制命令", ToastTone::Success);
                    }
                    self.gutter_menu_state.close();
                }
                OverlayAction::GutterCopyOutput {
                    pane_id,
                    command_id,
                } => {
                    if let Some(output) = self
                        .sessions
                        .get(&pane_id)
                        .and_then(|s| s.copy_command_output(command_id))
                    {
                        ui.copy_text(output);
                        self.show_toast("已复制输出", ToastTone::Success);
                    }
                    self.gutter_menu_state.close();
                }
                OverlayAction::GutterRerun {
                    pane_id,
                    command_id,
                } => {
                    if let Some(rec) = self
                        .sessions
                        .get(&pane_id)
                        .and_then(|s| s.command_records().into_iter().find(|r| r.id == command_id))
                        && let Some(s) = self.sessions.get(&pane_id)
                    {
                        let mut bytes = rec.command_text.into_bytes();
                        bytes.push(b'\r');
                        s.write_bytes(&bytes);
                    }
                    self.gutter_menu_state.close();
                }
                OverlayAction::GutterAiDiagnose {
                    pane_id,
                    command_id,
                } => {
                    self.gutter_menu_state.close();
                    self.start_diagnose_command(pane_id, command_id);
                }
                OverlayAction::GutterClose => {
                    self.gutter_menu_state.close();
                }
            }
        }
    }

    fn handle_palette_selection(&mut self, ui: &mut Ui<'_>, sel: PaletteSelection) {
        if let Some(action) = sel.action {
            self.dispatch_key_action(ui, action);
            return;
        }
        match sel.category {
            PaletteCategory::Theme => {
                if let Some(theme_id) = sel.id.strip_prefix("theme:") {
                    let mut cfg = self.config.clone();
                    cfg.appearance.theme_id = theme_id.to_string();
                    self.apply_config_update(cfg, true);
                    self.settings_state.sync_from_config(&self.config);
                }
            }
            PaletteCategory::Profile => {
                if let Some(pid) = sel.id.strip_prefix("profile:") {
                    self.spawn_tab_in_active_workspace(Some(pid), None);
                }
            }
            PaletteCategory::Tab => {
                if let Some(raw_id) = sel.id.strip_prefix("tab:")
                    && let Ok(tab_id) = Uuid::parse_str(raw_id)
                {
                    if let Some(ws) = self.active_workspace_mut()
                        && ws.tabs.iter().any(|t| t.id == tab_id)
                    {
                        ws.active_tab_id = Some(tab_id);
                    }
                    self.sync_pane_focus();
                }
            }
            PaletteCategory::Snippet => {
                if let Some(raw_id) = sel.id.strip_prefix("snippet:")
                    && let Ok(snip_id) = Uuid::parse_str(raw_id)
                    && let Some(snip) = self.cached_snippets.iter().find(|s| s.id == snip_id).cloned()
                {
                    self.insert_command_text(&snip.command, snip.auto_run);
                }
            }
            PaletteCategory::Ssh => {
                if let Some(host_id) = sel.id.strip_prefix("ssh:")
                    && let Some(host) = self.cached_ssh.iter().find(|h| h.id == host_id).cloned()
                {
                    self.spawn_ssh_tab(&host);
                }
            }
            PaletteCategory::Action => {}
        }
    }

    fn handle_settings_action(&mut self, act: SettingsAction) {
        match act {
            SettingsAction::Save(cfg) => {
                self.apply_config_update(cfg, true);
            }
            SettingsAction::OpenConfigFile => {
                if !self.is_headless
                    && let Some(ref mgr) = self.config_mgr
                {
                    let path = mgr.paths().config_file();
                    let _ = open_file_in_editor(&path, None, None, None);
                }
            }
            SettingsAction::ReloadConfig => {
                if let Some(ref mut mgr) = self.config_mgr {
                    match mgr.reload_from_disk() {
                        Ok(cfg) => {
                            self.apply_config_update(cfg, false);
                            self.settings_state.sync_from_config(&self.config);
                            self.show_toast("配置已重载", ToastTone::Success);
                        }
                        Err(_) => {
                            self.show_toast("配置语法错误", ToastTone::Error);
                        }
                    }
                }
            }
            SettingsAction::Close => {
                self.settings_state.close();
            }
        }
    }

    // -----------------------------------------------------------------------
    // Deterministic headless demo data seeding
    // -----------------------------------------------------------------------

    fn populate_demo_workspaces(&mut self) {
        let ws1_id = Uuid::new_v4();
        let ws2_id = Uuid::new_v4();

        let pwsh_prof = self.resolve_profile(Some("pwsh"));
        let wsl_prof = self.resolve_profile(Some("wsl-ubuntu"));

        // Tab 1: Pinned 2-pane horizontal split (left: OSC 133 + TrueColor + CJK + URL/path + failed cmd; right: live logs + box drawing)
        let left_pid = PaneId::new();
        let right_pid = PaneId::new();
        let opts = self.current_session_options();

        let left_sess = TerminalSession::new_headless_with_options(
            left_pid,
            62,
            34,
            opts.clone(),
            None,
        );
        let left_stream =
            build_demo_powerline_stream(self.palette.is_dark, &self.config.terminal.prompt);
        left_sess.feed_bytes(left_stream.as_bytes());
        self.demo_primary_pane = Some(left_pid);

        let right_sess = TerminalSession::new_headless_with_options(
            right_pid,
            48,
            34,
            opts.clone(),
            None,
        );
        let right_stream = concat!(
            "\x1b]7;file://localhost/E:/LovelyShell\x07",
            "┌──────── 服务运行状态 ────────┐\r\n",
            "│ 节点 127.0.0.1:8080  12ms    │\r\n",
            "│ 状态 运行中          UTF-8   │\r\n",
            "└──────────────────────────────┘\r\n",
            "2026-12-30T13:30:01Z INFO  127.0.0.1:8080\r\n",
            "2026-12-30T13:30:02Z DEBUG 主题 薄雾暮色\r\n",
            "2026-12-30T13:30:03Z WARN  缓存命中率 72%\r\n",
            "2026-12-30T13:30:05Z ERROR HTTP/1.1 503 超时\r\n"
        );
        right_sess.feed_bytes(right_stream.as_bytes());

        let left_tag = self.allocate_tag();
        let right_tag = self.allocate_tag();
        let left_last = left_sess.last_finished_command().map(|r| LastCommandStatus {
            command_id: r.id,
            command_text: r.command_text,
            running: false,
            exit_code: r.exit_code,
            duration_ms: Some(1_840),
        });

        self.panes.insert(
            left_pid,
            PaneRecord {
                custom_area_tag: left_tag,
                profile_id: pwsh_prof.id.clone(),
                profile_name: pwsh_prof.name.clone(),
                shell_kind: ShellKind::Pwsh,
                wsl_distro: None,
                fallback_cwd: Some("E:\\LovelyShell".into()),
                override_title: None,
                has_unread_bell: false,
                last_git_cwd: Some("E:\\LovelyShell".into()),
                last_command: left_last,
                last_cols: 62,
                last_rows: 34,
            },
        );
        self.sessions.insert(left_pid, left_sess);
        self.view_states.insert(left_pid, TerminalViewState::new());

        self.panes.insert(
            right_pid,
            PaneRecord {
                custom_area_tag: right_tag,
                profile_id: pwsh_prof.id.clone(),
                profile_name: pwsh_prof.name.clone(),
                shell_kind: ShellKind::Pwsh,
                wsl_distro: None,
                fallback_cwd: Some("E:\\LovelyShell".into()),
                override_title: Some("日志监视".into()),
                has_unread_bell: false,
                last_git_cwd: Some("E:\\LovelyShell".into()),
                last_command: None,
                last_cols: 48,
                last_rows: 34,
            },
        );
        self.sessions.insert(right_pid, right_sess);
        self.view_states.insert(right_pid, TerminalViewState::new());

        let tab1_id = Uuid::new_v4();
        let tab1 = TabRecord {
            id: tab1_id,
            custom_title: Some("PowerShell 7".into()),
            pinned: true,
            split_root: SplitNode::Split {
                axis: SplitAxis::Horizontal,
                ratio: 0.56,
                first: Box::new(SplitNode::leaf(left_pid)),
                second: Box::new(SplitNode::leaf(right_pid)),
            },
            active_pane_id: left_pid,
            zoomed_pane: None,
            broadcast_active: false,
            split_drag: SplitDragState::new(),
        };

        // Tab 2: WSL · Ubuntu
        let wsl_pid = self.create_pane_session(&wsl_prof, Some("/home/dev/lovelyshell".into()), Some("WSL · Ubuntu".into()));
        let tab2_id = Uuid::new_v4();
        let tab2 = TabRecord {
            id: tab2_id,
            custom_title: Some("WSL · Ubuntu".into()),
            pinned: false,
            split_root: SplitNode::leaf(wsl_pid),
            active_pane_id: wsl_pid,
            zoomed_pane: None,
            broadcast_active: false,
            split_drag: SplitDragState::new(),
        };

        // Tab 3: SSH · prod-api
        let ssh_pid = self.create_pane_session(&pwsh_prof, None, Some("SSH · prod-api".into()));
        if let Some(p) = self.panes.get_mut(&ssh_pid) {
            p.shell_kind = ShellKind::Custom;
        }
        let tab3_id = Uuid::new_v4();
        let tab3 = TabRecord {
            id: tab3_id,
            custom_title: Some("SSH · prod-api".into()),
            pinned: false,
            split_root: SplitNode::leaf(ssh_pid),
            active_pane_id: ssh_pid,
            zoomed_pane: None,
            broadcast_active: false,
            split_drag: SplitDragState::new(),
        };

        // Workspace 2: 生产运维
        let ops_pid = self.create_pane_session(&pwsh_prof, Some("C:\\Ops".into()), Some("运维控制台".into()));
        let ops_tab_id = Uuid::new_v4();

        self.workspaces = vec![
            WorkspaceRecord {
                id: ws1_id,
                name: "默认工作区".into(),
                tabs: vec![tab1, tab2, tab3],
                active_tab_id: Some(tab1_id),
            },
            WorkspaceRecord {
                id: ws2_id,
                name: "生产运维".into(),
                tabs: vec![TabRecord {
                    id: ops_tab_id,
                    custom_title: Some("运维控制台".into()),
                    pinned: false,
                    split_root: SplitNode::leaf(ops_pid),
                    active_pane_id: ops_pid,
                    zoomed_pane: None,
                    broadcast_active: false,
                    split_drag: SplitDragState::new(),
                }],
                active_tab_id: Some(ops_tab_id),
            },
        ];
        self.active_workspace_id = ws1_id;
    }
}

impl App for LovelyApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        let waker = app.waker();
        let _ = self.waker_slot.set(waker.clone());
        self.wake_pending.store(false, Ordering::Release);

        if !self.is_headless {
            self.init_desktop_on_main(waker);

            if self.desktop.hide_requested {
                self.desktop.hide_requested = false;
                app.hide_window(Window::MAIN);
            }

            if let Some(ref single) = self.desktop.single_instance {
                let activations = single.poll_activations();
                for act in activations {
                    if is_com_handoff_invocation(&act.args) {
                        app.focus_window_with_token(Window::MAIN, act.activation_token.as_deref());
                        continue;
                    }
                    let parsed = parse_launch_args(&act.args);
                    let cwd_arg = parsed
                        .cwd
                        .filter(|p| p.is_dir())
                        .or_else(|| act.cwd.is_dir().then(|| act.cwd.clone()))
                        .map(|p| p.to_string_lossy().into_owned());
                    self.spawn_tab_in_active_workspace(None, cwd_arg);
                    app.focus_window_with_token(Window::MAIN, act.activation_token.as_deref());
                }
            }

            if let Some(ref tray) = self.desktop.tray {
                for ev in tray.poll_events() {
                    match ev {
                        TrayEvent::ToggleWindow => {
                            toggle_window_visibility(app, Window::MAIN);
                        }
                        TrayEvent::NewTab => {
                            app.focus_window(Window::MAIN);
                            self.spawn_tab_in_active_workspace(None, None);
                        }
                        TrayEvent::OpenSettings => {
                            app.focus_window(Window::MAIN);
                            self.settings_state.open_with(&self.config);
                        }
                        TrayEvent::Quit => {
                            self.save_session_state();
                            self.force_quit = true;
                            if let Some(ref notif) = self.desktop.notifications {
                                notif.clear();
                            }
                            for s in self.sessions.values() {
                                s.kill();
                            }
                            app.quit();
                            return;
                        }
                    }
                }
            }

            if let Some(ref mut hk) = self.desktop.hotkeys {
                for ev in hk.poll_events() {
                    if ev == HotkeyEvent::QuakeToggle {
                        toggle_window_visibility(app, Window::MAIN);
                    }
                }
            }

            if let Some(ref notif) = self.desktop.notifications {
                for click in notif.poll_clicked() {
                    app.focus_window(Window::MAIN);
                    if let Some(raw) = click.pane_id
                        && let Ok(uuid) = Uuid::parse_str(&raw)
                    {
                        self.focus_pane_globally(PaneId(uuid));
                    }
                }
            }
        }

        self.drain_config_events();
        self.drain_font_discovery();
        self.drain_terminal_events();
        self.drain_ai_stream();
        let _ = self.drain_updater_events();
        let _ = self.drain_default_terminal_events();
        let had_handoff = self.drain_handoff_events();

        if !self.is_headless && (had_handoff || self.pending_focus_window) {
            self.pending_focus_window = false;
            app.focus_window(Window::MAIN);
        }

        if app.windows().is_empty()
            && (self.force_quit
                || self.is_headless
                || !self.config.window.minimize_to_tray
                || self.desktop.tray.is_none())
        {
            self.save_session_state();
            app.quit();
        }
    }

    fn close_requested(&mut self, _window: Window) -> bool {
        self.save_session_state();
        if !self.is_headless
            && !self.force_quit
            && self.config.window.minimize_to_tray
            && self.desktop.tray.is_some()
        {
            self.desktop.hide_requested = true;
            if let Some(w) = self.waker_slot.get() {
                w.wake();
            }
            return false;
        }
        for session in self.sessions.values() {
            session.kill();
        }
        true
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        // Poll background channels first so theme/font/wallpaper/updater/handoff changes take effect this frame.
        self.drain_config_events();
        self.drain_font_discovery();
        self.drain_terminal_events();
        self.drain_ai_stream();
        if self.drain_updater_events() {
            ui.request_repaint();
        }
        if self.drain_default_terminal_events() {
            ui.request_repaint();
        }
        if self.drain_handoff_events() {
            ui.request_repaint();
        }
        if self.update_check_rx.is_some()
            || self.update_download_rx.is_some()
            || self.default_terminal_rx.is_some()
        {
            ui.request_repaint_after(Duration::from_millis(80));
        }

        // DEC Mode 2026 synchronized-output 150ms safety flush: flush expired blocks or schedule wakeup.
        let mut earliest_sync_deadline: Option<Instant> = None;
        for (&pid, session) in &self.sessions {
            if session.flush_sync_timeout() {
                if let Some(vs) = self.view_states.get_mut(&pid) {
                    vs.bump_revision();
                }
                ui.request_repaint();
            } else if let Some(deadline) = session.sync_flush_deadline() {
                earliest_sync_deadline = Some(match earliest_sync_deadline {
                    Some(cur) => cur.min(deadline),
                    None => deadline,
                });
            }
        }
        if let Some(deadline) = earliest_sync_deadline {
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(16));
            ui.request_repaint_after(wait);
        }

        // Sync live runtime font changes (arbitrary Windows system fonts) before measuring layout.
        self.sync_runtime_fonts(ui);

        let wp_cfg = self.config.appearance.wallpaper.clone();
        let has_wp = wp_cfg.is_active() && self.wallpaper_cache.has_image();
        let window_wp = has_wp && wp_cfg.scope == WallpaperScope::Window;
        let terminal_wp = has_wp && wp_cfg.scope == WallpaperScope::Terminal;
        let frame_tokens = self.compute_frame_tokens(window_wp);

        // Keep CPUI theme synced atomically with active LovelyShell palette (disable
        // `MotionEffect::Feedback` theme crossfade so built-in CPUI buttons never desync
        // from `UiTokens` on dark <-> light switches).
        ui.set_theme(
            frame_tokens
                .to_cpui_theme()
                .with_motion_effect(MotionEffect::Feedback, false),
        );
        self.window_focused = ui.window_focused();

        // Flush clipboard writes triggered by OSC 52.
        if let Some(text) = self.pending_clipboard_copy.take() {
            ui.copy_text(text);
        }

        // Apply Win11 DWM rounded corners, dark titlebar, backdrop material & opacity.
        self.apply_dwm_if_needed(ui);

        // Expire transient toast cleanly.
        if let Some(ref toast) = self.toast {
            if toast.is_expired() {
                self.toast = None;
            } else {
                ui.request_repaint_after(Duration::from_millis(200));
            }
        }

        // Sample native CPU/Memory resource metrics every 2s only while the Workspaces sidebar is visible.
        if !self.is_headless
            && self.config.appearance.sidebar_visible
            && self.sidebar_state.section == SidebarSection::Workspaces
        {
            const SYSMON_INTERVAL: Duration = Duration::from_secs(2);
            let elapsed = self
                .last_sysmon_sample
                .map(|ts| ts.elapsed())
                .unwrap_or(SYSMON_INTERVAL);
            if elapsed >= SYSMON_INTERVAL {
                self.cached_sysmon = self.sysmon_sampler.sample();
                self.last_sysmon_sample = Some(Instant::now());
                ui.request_repaint_after(SYSMON_INTERVAL);
            } else {
                ui.request_repaint_after(
                    SYSMON_INTERVAL
                        .saturating_sub(elapsed)
                        .max(Duration::from_millis(50)),
                );
            }
        }

        let active_alt_screen = self.active_pane_alt_screen();
        let shortcut_consumed = self.handle_global_shortcuts(ui, active_alt_screen);
        let overlay_blocks_terminal = self.palette_state.open
            || self.settings_state.open
            || self.update_modal.open
            || self.ai_inline_state.open
            || self.search_state.open
            || self.gutter_menu_state.open
            || self.titlebar_state.workspace_menu_open
            || self.titlebar_state.profile_menu_open;
        let terminal_input_blocked = overlay_blocks_terminal || shortcut_consumed;

        // Pre-render cached software wallpaper for this frame's physical viewport dimensions.
        self.wallpaper_window_job = None;
        self.wallpaper_viewport_job = None;
        let (win_w, win_h) = ui.window_size();
        let scale = ui.scale_factor().max(0.5);
        let mut scrim_alpha = wallpaper_scrim_alpha(wp_cfg.opacity, self.palette.is_dark);
        if active_alt_screen && self.config.terminal.tui_enhance_contrast {
            scrim_alpha = (scrim_alpha.max(0.0) + 0.22).clamp(0.82, 0.94);
        }
        let term_tint = with_alpha(self.tokens.terminal_bg, scrim_alpha);
        let transparent_tint = Color::hex(0).alpha(0.0);

        let mut terminal_backdrop: Option<WallpaperBackdrop> = None;
        if window_wp {
            let wp_w = (win_w * scale).round().max(1.0) as u32;
            let wp_h = (win_h * scale).round().max(1.0) as u32;
            if let Some(rendered) = self
                .wallpaper_cache
                .render_for_viewport(wp_w, wp_h, wp_cfg.fit, wp_cfg.blur, self.palette.terminal_bg)
                .cloned()
            {
                self.wallpaper_window_job = Some(WallpaperPaintJob {
                    rendered,
                    origin_logical: (0.0, 0.0),
                    scale,
                    overlay_tint: transparent_tint,
                });
            }
            if let Some(tinted) = self
                .wallpaper_cache
                .render_for_viewport_tinted(
                    wp_w,
                    wp_h,
                    wp_cfg.fit,
                    wp_cfg.blur,
                    self.palette.terminal_bg,
                    term_tint,
                )
                .cloned()
            {
                terminal_backdrop = Some(WallpaperBackdrop {
                    rgba: Arc::clone(&tinted.rgba),
                    width_px: tinted.width_px,
                    height_px: tinted.height_px,
                    origin_logical: (0.0, 0.0),
                    scale,
                    tint: transparent_tint,
                    revision: tinted.revision,
                });
            }
        } else if terminal_wp {
            let fallback_x = if self.config.appearance.sidebar_visible {
                self.config.appearance.sidebar_width
            } else {
                0.0
            };
            let fallback_y = frame_tokens.titlebar_height;
            let fallback_w = (win_w - fallback_x).max(1.0);
            let fallback_h = (win_h - frame_tokens.titlebar_height - frame_tokens.statusbar_height)
                .max(1.0);
            let vp_rect = if self.last_viewport_rect.w > 1.0 && self.last_viewport_rect.h > 1.0 {
                self.last_viewport_rect
            } else {
                Rect::new(fallback_x, fallback_y, fallback_w, fallback_h)
            };
            let wp_w = (vp_rect.w * scale).round().max(1.0) as u32;
            let wp_h = (vp_rect.h * scale).round().max(1.0) as u32;
            if let Some(tinted) = self
                .wallpaper_cache
                .render_for_viewport_tinted(
                    wp_w,
                    wp_h,
                    wp_cfg.fit,
                    wp_cfg.blur,
                    self.palette.terminal_bg,
                    term_tint,
                )
                .cloned()
            {
                terminal_backdrop = Some(WallpaperBackdrop {
                    rgba: Arc::clone(&tinted.rgba),
                    width_px: tinted.width_px,
                    height_px: tinted.height_px,
                    origin_logical: (vp_rect.x, vp_rect.y),
                    scale,
                    tint: transparent_tint,
                    revision: tinted.revision,
                });
                self.wallpaper_viewport_job = Some(WallpaperPaintJob {
                    rendered: tinted,
                    origin_logical: (vp_rect.x, vp_rect.y),
                    scale,
                    overlay_tint: transparent_tint,
                });
            }
        }

        // Build per-frame view models.
        let titlebar_view = self.build_titlebar_view(ui);
        let sidebar_tabs = self.build_sidebar_tabs();
        let workspace_summaries = self.workspace_summaries();
        let profile_summaries = self.profile_summaries();
        let snippet_tags = collect_snippet_tags(&self.cached_snippets);
        let statusbar_view = self.build_statusbar_view();
        let version_badge = StatusbarVersionBadge {
            current_version: CURRENT_VERSION.to_string(),
            available_version: self.latest_release.as_ref().map(|r| r.version.clone()),
            checking: self.update_check_rx.is_some(),
        };

        let mut titlebar_actions = Vec::new();
        let mut sidebar_actions = Vec::new();
        let mut split_actions = Vec::new();
        let mut pane_actions = Vec::new();
        let mut statusbar_actions = Vec::new();
        let mut open_update_clicked = false;
        let mut measured_vp_rect: Option<Rect> = None;

        self.paint_jobs.clear();

        let transparent = Color::hex(0).alpha(0.0);
        let root_bg = if self.wallpaper_window_job.is_some() {
            transparent
        } else {
            frame_tokens.chrome_bg
        };
        let middle_bg = if self.wallpaper_window_job.is_some() {
            transparent
        } else {
            frame_tokens.surface_bg
        };
        let wp_window_rev = self
            .wallpaper_window_job
            .as_ref()
            .map(WallpaperPaintJob::revision);
        let wp_viewport_rev = self
            .wallpaper_viewport_job
            .as_ref()
            .map(WallpaperPaintJob::revision);

        // Root layout: optional full-window wallpaper beneath Titlebar -> (Sidebar | Main Split Viewport) -> Statusbar
        ui.stack().fill().children(|ui| {
            if let Some(wp_rev) = wp_window_rev {
                ui.custom_area(WALLPAPER_WINDOW_TAG, Sizing::FILL, Sizing::FILL)
                    .opaque()
                    .pointer_events_none()
                    .revision(wp_rev);
            }

            ui.column().fill().bg(root_bg).children(|ui| {
                titlebar_actions = render_titlebar(
                    ui,
                    &titlebar_view,
                    &mut self.titlebar_state,
                    &frame_tokens,
                );

                ui.row()
                    .w_fill()
                    .h(Sizing::FILL)
                    .bg(middle_bg)
                    .children(|ui| {
                        if self.config.appearance.sidebar_visible {
                            let ai_streaming = matches!(
                                self.active_ai.as_ref().map(|a| &a.target),
                                Some(AiStreamTarget::SidebarChat { .. })
                            );
                            let sb_view = SidebarView {
                                width: self.config.appearance.sidebar_width,
                                workspaces: &workspace_summaries,
                                active_workspace_id: Some(self.active_workspace_id),
                                tabs: &sidebar_tabs,
                                profiles: &profile_summaries,
                                snippets: &self.cached_snippets,
                                snippet_tags: &snippet_tags,
                                history: &self.cached_history,
                                ssh_hosts: &self.cached_ssh,
                                ai_messages: &self.ai_messages,
                                ai_streaming,
                                ai_include_context: self.config.ai.include_terminal_context,
                                ai_model_name: &self.config.ai.model,
                                ai_error: self.ai_error.as_deref(),
                            };
                            sidebar_actions = render_sidebar_with_metrics(
                                ui,
                                &sb_view,
                                &mut self.sidebar_state,
                                &frame_tokens,
                                Some(self.cached_sysmon),
                            );
                        }

                        // Main recursive split-pane terminal viewport
                        let vp_bg = if wp_window_rev.is_some() || wp_viewport_rev.is_some() {
                            transparent
                        } else {
                            frame_tokens.surface_bg
                        };
                        let (_, vp_resp) = ui
                            .stack()
                            .w(Sizing::FILL)
                            .h_fill()
                            .bg(vp_bg)
                            .children_with_response(|ui| {
                                if let Some(vp_rev) = wp_viewport_rev {
                                    ui.custom_area(
                                        WALLPAPER_VIEWPORT_TAG,
                                        Sizing::FILL,
                                        Sizing::FILL,
                                    )
                                    .opaque()
                                    .pointer_events_none()
                                    .revision(vp_rev);
                                }

                                ui.column()
                                    .fill()
                                    .p(4)
                                    .bg(if wp_window_rev.is_some() {
                                        frame_tokens.surface_bg
                                    } else {
                                        transparent
                                    })
                                    .children(|ui| {
                                        if let Some(active_ws_pos) = self
                                            .workspaces
                                            .iter()
                                            .position(|w| w.id == self.active_workspace_id)
                                            && let Some(active_tab_pos) = self.workspaces
                                                [active_ws_pos]
                                                .active_tab_id
                                                .and_then(|tid| {
                                                    self.workspaces[active_ws_pos]
                                                        .tabs
                                                        .iter()
                                                        .position(|t| t.id == tid)
                                                })
                                                .or_else(|| {
                                                    (!self.workspaces[active_ws_pos]
                                                        .tabs
                                                        .is_empty())
                                                    .then_some(0)
                                                })
                                        {
                                            let tab = &mut self.workspaces[active_ws_pos].tabs
                                                [active_tab_pos];
                                            let active_pid = tab.active_pane_id;
                                            let pane_ids = tab.split_root.pane_ids();
                                            let mut metas = HashMap::with_capacity(pane_ids.len());
                                            for pid in pane_ids {
                                                if let Some(pane) = self.panes.get(&pid) {
                                                    let rev = self
                                                        .sessions
                                                        .get(&pid)
                                                        .map(|s| s.revision())
                                                        .unwrap_or(1);
                                                    let cwd = self
                                                        .sessions
                                                        .get(&pid)
                                                        .and_then(|s| s.cwd())
                                                        .or_else(|| pane.fallback_cwd.clone());
                                                    metas.insert(
                                                        pid,
                                                        TerminalPaneMeta {
                                                            pane_id: pid,
                                                            custom_area_tag: pane.custom_area_tag,
                                                            focused: pid == active_pid,
                                                            revision: rev,
                                                            title: pane.profile_name.clone(),
                                                            cwd,
                                                            wsl_distro: pane.wsl_distro.clone(),
                                                            font_family: self
                                                                .config
                                                                .appearance
                                                                .font_family
                                                                .clone(),
                                                            font_size: self
                                                                .config
                                                                .appearance
                                                                .font_size,
                                                            line_height: self
                                                                .config
                                                                .appearance
                                                                .line_height,
                                                            cursor_blink: self
                                                                .config
                                                                .terminal
                                                                .cursor_blink,
                                                            inactive_dim: if self.palette.is_dark {
                                                                self.config
                                                                    .appearance
                                                                    .inactive_pane_dim
                                                            } else {
                                                                self.config
                                                                    .appearance
                                                                    .inactive_pane_dim
                                                                    * 0.45
                                                            },
                                                            copy_on_select: self
                                                                .config
                                                                .terminal
                                                                .copy_on_select,
                                                            right_click_paste: self
                                                                .config
                                                                .terminal
                                                                .right_click_paste,
                                                            padding_x: self
                                                                .config
                                                                .appearance
                                                                .padding_x,
                                                            padding_y: self
                                                                .config
                                                                .appearance
                                                                .padding_y,
                                                        },
                                                    );
                                                }
                                            }

                                            let res = render_split_tree_with_wallpaper(
                                                ui,
                                                &tab.split_root,
                                                tab.zoomed_pane,
                                                tab.broadcast_active,
                                                &mut tab.split_drag,
                                                &metas,
                                                &self.sessions,
                                                &mut self.view_states,
                                                &frame_tokens,
                                                &self.palette,
                                                self.config.terminal.cursor_style,
                                                terminal_input_blocked,
                                                terminal_backdrop.as_ref(),
                                            );
                                            split_actions = res.actions;
                                            pane_actions = res.pane_actions;
                                            for job in res.paint_jobs {
                                                self.paint_jobs.insert(job.tag, job);
                                            }
                                        }
                                    });
                            });
                        measured_vp_rect = Some(vp_resp.rect());
                    });

                let (sb_acts, open_upd) = render_statusbar_with_version(
                    ui,
                    &statusbar_view,
                    Some(&version_badge),
                    &frame_tokens,
                );
                statusbar_actions = sb_acts;
                open_update_clicked = open_upd;
            });
        });

        if let Some(r) = measured_vp_rect
            && r.w > 1.0
            && r.h > 1.0
        {
            self.last_viewport_rect = r;
        }

        // Floating overlays (Z-ordered: search -> AI inline -> gutter menu -> toast -> palette -> settings)
        // Use opaque/crisp `self.tokens` for elevated modals and cards so overlays remain crystal clear.
        let mut overlay_actions = Vec::new();
        overlay_actions.extend(render_search_bar(ui, &mut self.search_state, &self.tokens));
        overlay_actions.extend(render_ai_inline_overlay_in_rect(
            ui,
            &mut self.ai_inline_state,
            &self.tokens,
            (self.last_viewport_rect.w > 0.0).then_some(self.last_viewport_rect),
        ));
        overlay_actions.extend(render_gutter_menu(ui, &self.gutter_menu_state, &self.tokens));
        if let Some(ref toast) = self.toast {
            render_toast(ui, toast, &self.tokens);
        }

        let palette_selection = if self.palette_state.open {
            let items = self.build_palette_items();
            render_command_palette(ui, &mut self.palette_state, &items, &self.tokens)
        } else {
            None
        };

        let settings_ctx = SettingsViewContext {
            wallpaper_thumb: self.wallpaper_cache.thumbnail(),
            wallpaper_error: self.wallpaper_cache.error(),
        };
        let settings_action = render_settings_modal_with_context(
            ui,
            &mut self.settings_state,
            &self.tokens,
            settings_ctx,
        );
        let update_modal_action = render_update_modal(ui, &mut self.update_modal, &self.tokens);

        let before_theme_id = self.config.appearance.theme_id.clone();
        let before_font_key = font_key_for(&self.config);
        let before_wp_cfg = self.config.appearance.wallpaper.clone();
        let before_backdrop = self.config.appearance.backdrop;
        let before_opacity_bucket =
            (self.config.appearance.window_opacity * 100.0).round() as u8;
        let before_dim_bucket =
            (self.config.appearance.inactive_pane_dim * 100.0).round() as u8;
        let settings_saved = matches!(settings_action, Some(SettingsAction::Save(_)));

        // Apply all collected actions cleanly after layout declaration.
        self.handle_titlebar_actions(ui, titlebar_actions);
        self.handle_sidebar_actions(ui, sidebar_actions);
        self.handle_split_actions(split_actions);
        self.handle_pane_actions(ui, pane_actions);
        self.handle_statusbar_actions(ui, statusbar_actions);
        self.handle_overlay_actions(ui, overlay_actions);
        if let Some(sel) = palette_selection {
            self.handle_palette_selection(ui, sel);
        }
        if let Some(act) = settings_action {
            self.handle_settings_action(act);
        }
        if let Some(ai_cmd) = self.settings_state.take_pending_ai_command() {
            let wake = Some(self.make_wake_fn());
            match ai_cmd {
                SettingsAiCommand::FetchModels(ai_cfg) => {
                    self.pending_ai_models_rx = Some(self.ai_client.fetch_models(&ai_cfg, wake));
                }
                SettingsAiCommand::TestConnection(ai_cfg) => {
                    self.pending_ai_test_rx = Some(self.ai_client.test_connection(&ai_cfg, wake));
                }
            }
        }
        if open_update_clicked || self.settings_state.take_check_updates_requested() {
            self.open_update_dialog();
            ui.request_repaint();
        }
        if let Some(dt_act) = self.settings_state.take_default_terminal_action() {
            self.run_default_terminal_action(dt_act);
            ui.request_repaint();
        }
        if self.settings_state.open {
            if !self.is_headless
                && self.settings_state.active_tab == SettingsTab::Desktop
                && (!self.default_terminal_status_loaded
                    || self.last_settings_tab != SettingsTab::Desktop)
            {
                self.default_terminal_status_loaded = true;
                self.refresh_default_terminal_status_async();
            }
            self.last_settings_tab = self.settings_state.active_tab;
        } else {
            self.default_terminal_status_loaded = false;
        }
        if let Some(upd_act) = update_modal_action {
            self.handle_update_modal_action(ui, upd_act);
            ui.request_repaint();
        }

        // If any action updated theme, fonts, wallpaper, backdrop material, opacity, pane dim,
        // or saved settings, sync immediately and schedule a fresh frame so CPUI and Win11 DWM
        // reflect every single consecutive click with zero lag!
        let theme_changed = self.config.appearance.theme_id != before_theme_id;
        let font_changed = font_key_for(&self.config) != before_font_key;
        let wp_changed = self.config.appearance.wallpaper != before_wp_cfg;
        let backdrop_changed = self.config.appearance.backdrop != before_backdrop;
        let opacity_changed =
            (self.config.appearance.window_opacity * 100.0).round() as u8 != before_opacity_bucket;
        let dim_changed =
            (self.config.appearance.inactive_pane_dim * 100.0).round() as u8 != before_dim_bucket;
        if theme_changed
            || font_changed
            || wp_changed
            || backdrop_changed
            || opacity_changed
            || dim_changed
            || settings_saved
        {
            self.sync_runtime_fonts(ui);
            let now_has_wp =
                self.config.appearance.wallpaper.is_active() && self.wallpaper_cache.has_image();
            let now_window_wp =
                now_has_wp && self.config.appearance.wallpaper.scope == WallpaperScope::Window;
            let next_tokens = self.compute_frame_tokens(now_window_wp);
            ui.set_theme(
                next_tokens
                    .to_cpui_theme()
                    .with_motion_effect(MotionEffect::Feedback, false),
            );
            self.apply_dwm_if_needed(ui);
            ui.request_repaint();
            if let Some(waker) = self.waker_slot.get() {
                waker.wake();
            }
        }
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == WALLPAPER_WINDOW_TAG {
            if let Some(ref job) = self.wallpaper_window_job {
                paint_wallpaper_rect(
                    frame,
                    rect,
                    &job.rendered,
                    job.origin_logical,
                    job.scale,
                    job.overlay_tint,
                );
            }
            return;
        }
        if tag == WALLPAPER_VIEWPORT_TAG {
            if let Some(ref job) = self.wallpaper_viewport_job {
                paint_wallpaper_rect(
                    frame,
                    rect,
                    &job.rendered,
                    job.origin_logical,
                    job.scale,
                    job.overlay_tint,
                );
            }
            return;
        }
        if let Some(job) = self.paint_jobs.get(&tag) {
            paint_terminal_pane(frame, rect, job);
        }
    }
}

// ---------------------------------------------------------------------------
// Utility & conversion helpers
// ---------------------------------------------------------------------------

/// Normalize raw Windows executable path OSC 0/2 shell titles (such as
/// `C:\Program Files\WindowsApps\...\pwsh.exe`, `C:\Windows\system32\cmd.exe`,
/// `Select C:\...\cmd.exe`, or `Administrator: C:\...\pwsh.exe`) into clean
/// profile labels while preserving meaningful custom titles like `nvim app.rs` or `cargo test`.
pub fn clean_shell_osc_title(raw: &str, profile_name: &str) -> String {
    let mut trimmed = raw.trim();
    if trimmed.is_empty() {
        return profile_name.to_string();
    }

    // Strip ConHost/ConPTY selection prefixes ("Select " / "选择 ") if present.
    if let Some(after) = strip_prefix_ignore_ascii_case(trimmed, "select ")
        .or_else(|| trimmed.strip_prefix("选择 "))
    {
        trimmed = after.trim();
    }

    let (is_admin, rest) = if let Some(after) = strip_prefix_ignore_ascii_case(trimmed, "administrator:")
    {
        (true, after.trim())
    } else if let Some(after) = trimmed
        .strip_prefix("管理员:")
        .or_else(|| trimmed.strip_prefix("管理员："))
    {
        (true, after.trim())
    } else {
        (false, trimmed)
    };

    if rest.is_empty() {
        return if is_admin {
            format!("管理员 · {profile_name}")
        } else {
            profile_name.to_string()
        };
    }

    // Handle `C:\Windows\System32\cmd.exe - <running command>` cleanly.
    if let Some((exe_part, cmd_part)) = rest.split_once(" - ")
        && is_raw_shell_exe_title(exe_part.trim())
    {
        let cmd = cmd_part.trim();
        let clean = if cmd.is_empty() { profile_name } else { cmd };
        return if is_admin {
            format!("管理员 · {clean}")
        } else {
            clean.to_string()
        };
    }

    if is_raw_shell_exe_title(rest) {
        return if is_admin {
            format!("管理员 · {profile_name}")
        } else {
            profile_name.to_string()
        };
    }

    if is_admin {
        format!("管理员 · {rest}")
    } else {
        rest.to_string()
    }
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() < prefix.len() || !s.is_char_boundary(prefix.len()) {
        return None;
    }
    if s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn is_raw_shell_exe_title(s: &str) -> bool {
    let trimmed = s.trim().trim_matches('"');
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        if lower.contains('\\') || lower.contains('/') || lower.contains(':') {
            return true;
        }
        return matches!(
            lower.as_str(),
            "pwsh.exe"
                | "powershell.exe"
                | "cmd.exe"
                | "bash.exe"
                | "wsl.exe"
                | "nu.exe"
                | "sh.exe"
                | "zsh.exe"
        );
    }

    // Also catch Windows drive-rooted executable invocations with CLI arguments
    // (e.g. `C:\Program Files\PowerShell\7\pwsh.exe -NoLogo`).
    let starts_with_win_path = (lower.len() >= 3
        && lower.as_bytes()[0].is_ascii_alphabetic()
        && lower.as_bytes()[1] == b':'
        && matches!(lower.as_bytes()[2], b'\\' | b'/'))
        || lower.starts_with(r"\\?\");
    starts_with_win_path && (lower.contains(".exe ") || lower.contains(".exe\""))
}

/// Parsed CLI launch arguments shared between cold-start (`main.rs`) and warm single-instance
/// activations (`SingleInstanceGuard::poll_activations`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchArgs {
    pub elevate: bool,
    pub cwd: Option<PathBuf>,
}

/// Parse LovelyShell CLI flags (`--elevate`, `--cwd <dir>`, `--cwd=<dir>`, `-d <dir>`,
/// `--startingDirectory <dir>`, `--startingDirectory=<dir>`, or a bare directory path),
/// normalizing Windows Explorer quote-swallowed paths via [`sanitize_explorer_dir_arg`].
pub fn parse_launch_args<I, S>(args: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let mut out = LaunchArgs::default();
    let mut explicit_cwd: Option<PathBuf> = None;
    let mut positional_cwd: Option<PathBuf> = None;

    let mut iter = args.into_iter().skip(1);
    while let Some(raw_os) = iter.next() {
        let arg = raw_os.as_ref().to_string_lossy();
        let trimmed = arg.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("--elevate") {
            out.elevate = true;
            continue;
        }
        if trimmed.eq_ignore_ascii_case("--cwd")
            || trimmed.eq_ignore_ascii_case("-d")
            || trimmed.eq_ignore_ascii_case("--startingDirectory")
        {
            if let Some(next_os) = iter.next() {
                let next_s = next_os.as_ref().to_string_lossy();
                let cleaned = sanitize_explorer_dir_arg(&next_s);
                if !cleaned.as_os_str().is_empty() {
                    explicit_cwd = Some(cleaned);
                }
            }
            continue;
        }
        if let Some(val) = strip_prefix_ignore_ascii_case(trimmed, "--cwd=")
            .or_else(|| strip_prefix_ignore_ascii_case(trimmed, "--startingDirectory="))
        {
            let cleaned = sanitize_explorer_dir_arg(val);
            if !cleaned.as_os_str().is_empty() {
                explicit_cwd = Some(cleaned);
            }
            continue;
        }
        if !trimmed.starts_with('-') && positional_cwd.is_none() {
            let cleaned = sanitize_explorer_dir_arg(trimmed);
            if cleaned.is_dir() {
                positional_cwd = Some(cleaned);
            }
        }
    }

    out.cwd = explicit_cwd.or(positional_cwd);
    out
}

fn should_passthrough_shortcut_in_alt_screen(sc: Shortcut) -> bool {
    // Keep Shift-modified LovelyShell shortcuts (`Ctrl+Shift+*`) and `Ctrl+,` for the host app.
    if sc.mods.shift || sc.mods.cmd {
        return false;
    }
    if sc.mods.ctrl && !sc.mods.alt {
        return matches!(
            sc.key,
            CpuiKeyCode::Char(
                'b' | 'B'
                    | 'k'
                    | 'K'
                    | 'f'
                    | 'F'
                    | 'w'
                    | 'W'
                    | 't'
                    | 'T'
                    | '0'..='9'
                    | '='
                    | '+'
                    | '-'
            ) | CpuiKeyCode::Named(Key::Up | Key::Down)
        );
    }
    if sc.mods.alt && !sc.mods.ctrl {
        return matches!(
            sc.key,
            CpuiKeyCode::Named(Key::Left | Key::Right | Key::Up | Key::Down)
        );
    }
    false
}

fn clean_default_terminal_error(err: &lovely_win::WinError) -> String {
    let raw = err.to_string();
    let trimmed = raw
        .strip_prefix("默认终端操作失败: ")
        .or_else(|| raw.strip_prefix("默认终端操作失败："))
        .or_else(|| raw.strip_prefix("无法打开目标: "))
        .unwrap_or(&raw)
        .trim();
    if trimmed.is_empty() {
        "操作失败".into()
    } else {
        trimmed.to_string()
    }
}

fn font_key_for(config: &AppConfig) -> (String, String, String) {
    (
        config.appearance.font_family.clone(),
        config.appearance.cjk_font_family.clone(),
        config.appearance.ui_font_family.clone(),
    )
}

fn wallpaper_scrim_alpha(opacity: f32, is_dark: bool) -> f32 {
    let op = opacity.clamp(0.05, 1.0);
    if is_dark {
        (1.0 - op * 0.82).clamp(0.14, 0.96)
    } else {
        (1.0 - op * 0.52).clamp(0.32, 0.96)
    }
}

fn build_coalesced_wake_fn(
    waker_slot: Arc<OnceLock<Waker>>,
    wake_pending: Arc<AtomicBool>,
) -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(move || {
        if !wake_pending.swap(true, Ordering::AcqRel)
            && let Some(waker) = waker_slot.get()
        {
            waker.wake();
        }
    })
}

fn short_cwd_leaf(cwd: &str) -> Option<String> {
    let trimmed = cwd.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn collect_snippet_tags(snippets: &[SnippetEntry]) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    for s in snippets {
        for tag in &s.tags {
            let t = tag.trim();
            if !t.is_empty() {
                set.insert(t.to_string());
            }
        }
    }
    set.into_iter().collect()
}

fn cpui_shortcut_to_chord(sc: Shortcut) -> Option<KeyChord> {
    let mods = ConfigModifiers {
        ctrl: sc.mods.ctrl || sc.mods.cmd,
        shift: sc.mods.shift,
        alt: sc.mods.alt,
        super_key: false,
    };
    let key = match sc.key {
        CpuiKeyCode::Char(c) => match c {
            'a'..='z' | 'A'..='Z' => ConfigKeyCode::Letter(c.to_ascii_uppercase()),
            '0'..='9' => ConfigKeyCode::Digit((c as u8) - b'0'),
            '+' => ConfigKeyCode::Plus,
            '-' => ConfigKeyCode::Minus,
            '=' => ConfigKeyCode::Equals,
            ',' => ConfigKeyCode::Comma,
            '.' => ConfigKeyCode::Period,
            '/' => ConfigKeyCode::Slash,
            '\\' => ConfigKeyCode::Backslash,
            '`' => ConfigKeyCode::Backtick,
            ';' => ConfigKeyCode::Semicolon,
            '\'' => ConfigKeyCode::Quote,
            '[' => ConfigKeyCode::LeftBracket,
            ']' => ConfigKeyCode::RightBracket,
            _ => return None,
        },
        CpuiKeyCode::Named(named) => match named {
            Key::Tab => ConfigKeyCode::Tab,
            Key::Enter => ConfigKeyCode::Enter,
            Key::Escape => ConfigKeyCode::Escape,
            Key::Backspace => ConfigKeyCode::Backspace,
            Key::Delete => ConfigKeyCode::Delete,
            Key::Insert => ConfigKeyCode::Insert,
            Key::Space => ConfigKeyCode::Space,
            Key::Home => ConfigKeyCode::Home,
            Key::End => ConfigKeyCode::End,
            Key::PageUp => ConfigKeyCode::PageUp,
            Key::PageDown => ConfigKeyCode::PageDown,
            Key::Up => ConfigKeyCode::Up,
            Key::Down => ConfigKeyCode::Down,
            Key::Left => ConfigKeyCode::Left,
            Key::Right => ConfigKeyCode::Right,
            Key::F1 => ConfigKeyCode::F(1),
            Key::F2 => ConfigKeyCode::F(2),
            Key::F3 => ConfigKeyCode::F(3),
            Key::F4 => ConfigKeyCode::F(4),
            Key::F5 => ConfigKeyCode::F(5),
            Key::F6 => ConfigKeyCode::F(6),
            Key::F7 => ConfigKeyCode::F(7),
            Key::F8 => ConfigKeyCode::F(8),
            Key::F9 => ConfigKeyCode::F(9),
            Key::F10 => ConfigKeyCode::F(10),
            Key::F11 => ConfigKeyCode::F(11),
            Key::F12 => ConfigKeyCode::F(12),
            _ => return None,
        },
    };
    Some(KeyChord::new(mods, key))
}

fn build_demo_powerline_stream(is_dark: bool, prompt: &PromptConfig) -> String {
    // Matches the exact dark/light Win11 TrueColor Powerline palettes emitted by `lovely-term`.
    let (bg_path, fg_path, bg_git, fg_git, bg_dur, fg_dur, bg_err, fg_err) = if is_dark {
        (
            "49;72;115",
            "241;245;255",
            "86;65;122",
            "245;238;255",
            "138;96;36",
            "255;247;230",
            "158;59;74",
            "255;241;243",
        )
    } else {
        (
            "220;232;252",
            "27;58;107",
            "232;223;251",
            "72;40;120",
            "252;236;201",
            "110;68;9",
            "250;220;224",
            "140;29;44",
        )
    };
    let (chev_ok, chev_err, green, cyan) = if is_dark {
        ("93;211;158", "248;113;113", "115;201;145", "125;207;255")
    } else {
        ("21;128;61", "200;35;51", "21;128;61", "29;86;184")
    };

    let custom_prefix = PromptConfig::sanitize_prefix(&prompt.prefix);
    let path_label = if !custom_prefix.is_empty() {
        format!("{custom_prefix} ~/LovelyShell")
    } else if prompt.nerd_icons {
        "\u{F07C} ~/LovelyShell".to_string()
    } else {
        "~/LovelyShell".to_string()
    };
    let clock_prefix = if prompt.nerd_icons { "\u{F017} " } else { "" };

    let p1 = format!(
        "\x1b[38;2;{bg_path}m\u{E0B6}\x1b[1;38;2;{fg_path};48;2;{bg_path}m {path_label} \
         \x1b[0;38;2;{bg_path};48;2;{bg_git}m\u{E0B0}\x1b[1;38;2;{fg_git};48;2;{bg_git}m \u{E0A0} main * \
         \x1b[0m\x1b[38;2;{bg_git}m\u{E0B4}\x1b[0m \x1b[1;38;2;{chev_ok}m\u{276F}\x1b[0m "
    );
    let p2 = format!(
        "\x1b[38;2;{bg_path}m\u{E0B6}\x1b[1;38;2;{fg_path};48;2;{bg_path}m {path_label} \
         \x1b[0;38;2;{bg_path};48;2;{bg_git}m\u{E0B0}\x1b[1;38;2;{fg_git};48;2;{bg_git}m \u{E0A0} main * \
         \x1b[0;38;2;{bg_git};48;2;{bg_dur}m\u{E0B0}\x1b[1;38;2;{fg_dur};48;2;{bg_dur}m {clock_prefix}1.4s \
         \x1b[0m\x1b[38;2;{bg_dur}m\u{E0B4}\x1b[0m \x1b[1;38;2;{chev_ok}m\u{276F}\x1b[0m "
    );
    let p3 = format!(
        "\x1b[38;2;{bg_path}m\u{E0B6}\x1b[1;38;2;{fg_path};48;2;{bg_path}m {path_label} \
         \x1b[0;38;2;{bg_path};48;2;{bg_git}m\u{E0B0}\x1b[1;38;2;{fg_git};48;2;{bg_git}m \u{E0A0} main * \
         \x1b[0;38;2;{bg_git};48;2;{bg_dur}m\u{E0B0}\x1b[1;38;2;{fg_dur};48;2;{bg_dur}m {clock_prefix}1.8s \
         \x1b[0;38;2;{bg_dur};48;2;{bg_err}m\u{E0B0}\x1b[1;38;2;{fg_err};48;2;{bg_err}m \u{2717} 1 \
         \x1b[0m\x1b[38;2;{bg_err}m\u{E0B4}\x1b[0m \x1b[1;38;2;{chev_err}m\u{276F}\x1b[0m "
    );

    format!(
        "\x1b]7;file://localhost/E:/LovelyShell\x07\
         \x1b]133;A\x07{p1}\x1b]133;B\x07cargo test --workspace\r\n\
         \x1b]633;E;cargo test --workspace\x07\x1b]133;C\x07\
            \x1b[1;38;2;{green}mCompiling\x1b[0m lovely-ui v{CURRENT_VERSION}\r\n\
             \x1b[1;38;2;{green}mFinished\x1b[0m `test` profile in 1.42s\r\n\
              \x1b[38;2;{cyan}mRunning\x1b[0m 75 tests · 全部通过\r\n\
              路径: crates/lovely-ui/src/app.rs:42:5\r\n\
              文档: https://docs.rs/cpui/0.4.3\r\n\
         \x1b]133;D;0\x07\
         \x1b]133;A\x07{p2}\x1b]133;B\x07cargo clippy --tests\r\n\
         \x1b]633;E;cargo clippy --tests\x07\x1b]133;C\x07\
         2026-12-30T13:30:04Z ERROR 端口占用 127.0.0.1:8080\r\n\
         2026-12-30T13:30:04Z WARN  后台残留 (status=503)\r\n\
         \x1b]133;D;1\x07\
         \x1b]133;A\x07{p3}\x1b]133;B\x07"
    )
}

fn demo_profiles() -> Vec<ShellProfile> {
    vec![
        ShellProfile {
            id: "pwsh".into(),
            name: "PowerShell 7".into(),
            shell_kind: ShellKind::Pwsh,
            program: "pwsh.exe".into(),
            ..ShellProfile::default()
        },
        ShellProfile {
            id: "wsl-ubuntu".into(),
            name: "WSL · Ubuntu".into(),
            shell_kind: ShellKind::Wsl,
            program: "wsl.exe".into(),
            args: vec!["-d".into(), "Ubuntu".into()],
            wsl_distro: Some("Ubuntu".into()),
            ..ShellProfile::default()
        },
        ShellProfile {
            id: "git-bash".into(),
            name: "Git Bash".into(),
            shell_kind: ShellKind::GitBash,
            program: "bash.exe".into(),
            ..ShellProfile::default()
        },
        ShellProfile {
            id: "cmd".into(),
            name: "命令提示符".into(),
            shell_kind: ShellKind::Cmd,
            program: "cmd.exe".into(),
            shell_integration: false,
            ..ShellProfile::default()
        },
    ]
}

fn demo_snippets() -> Vec<SnippetEntry> {
    let mut s1 = SnippetEntry::new("检查工作区", "cargo check --workspace");
    s1.tags = vec!["rust".into()];
    let mut s2 = SnippetEntry::new("运行全部测试", "cargo test --workspace");
    s2.tags = vec!["rust".into(), "test".into()];
    let mut s3 = SnippetEntry::new("查看端口占用", "netstat -ano | findstr :8080");
    s3.tags = vec!["网络".into()];
    let mut s4 = SnippetEntry::new("最近提交日志", "git log --oneline -n 10");
    s4.tags = vec!["git".into()];
    vec![s1, s2, s3, s4]
}

fn demo_history() -> Vec<HistoryEntry> {
    let now = chrono::Utc::now();
    vec![
        HistoryEntry {
            id: Uuid::new_v4(),
            command: "cargo test --workspace".into(),
            cwd: Some("E:\\LovelyShell".into()),
            shell: "PowerShell 7".into(),
            exit_code: Some(0),
            duration_ms: Some(1_420),
            timestamp: now,
            run_count: 5,
        },
        HistoryEntry {
            id: Uuid::new_v4(),
            command: "cargo clippy --all-targets".into(),
            cwd: Some("E:\\LovelyShell".into()),
            shell: "PowerShell 7".into(),
            exit_code: Some(1),
            duration_ms: Some(1_840),
            timestamp: now,
            run_count: 2,
        },
        HistoryEntry {
            id: Uuid::new_v4(),
            command: "git status -sb".into(),
            cwd: Some("E:\\LovelyShell".into()),
            shell: "PowerShell 7".into(),
            exit_code: Some(0),
            duration_ms: Some(38),
            timestamp: now,
            run_count: 14,
        },
        HistoryEntry {
            id: Uuid::new_v4(),
            command: "docker compose ps".into(),
            cwd: Some("/home/dev/lovelyshell".into()),
            shell: "WSL · Ubuntu".into(),
            exit_code: Some(0),
            duration_ms: Some(210),
            timestamp: now,
            run_count: 3,
        },
    ]
}

fn demo_ssh_hosts() -> Vec<SshHostEntry> {
    vec![
        SshHostEntry {
            id: "prod-api".into(),
            alias: "prod-api".into(),
            host_name: "10.0.12.8".into(),
            user: Some("deploy".into()),
            port: 22,
            favorite: true,
            from_ssh_config: true,
            ..SshHostEntry::default()
        },
        SshHostEntry {
            id: "staging-db".into(),
            alias: "staging-db".into(),
            host_name: "10.0.12.24".into(),
            user: Some("ops".into()),
            port: 2222,
            favorite: false,
            from_ssh_config: false,
            ..SshHostEntry::default()
        },
        SshHostEntry {
            id: "dev-box".into(),
            alias: "dev-box".into(),
            host_name: "192.168.1.50".into(),
            user: Some("dev".into()),
            port: 22,
            favorite: false,
            from_ssh_config: true,
            ..SshHostEntry::default()
        },
    ]
}

fn demo_ai_messages() -> Vec<ChatMessage> {
    vec![
        ChatMessage::user("如何查看占用 8080 端口的进程并结束它？"),
        ChatMessage::assistant(
            "使用以下 PowerShell 命令定位并终止占用 8080 端口的进程：\n```powershell\nGet-NetTCPConnection -LocalPort 8080 | Select-Object -ExpandProperty OwningProcess -Unique | ForEach-Object { Stop-Process -Id $_ -Force }\n```\n如需先确认进程名，可运行 `Get-Process -Id <PID>`。",
        ),
    ]
}
