//! Windows 11 native integration for LovelyShell:
//! - DWM dark title bar, rounded corners, Mica/MicaAlt/Acrylic backdrop, and window opacity (`dwm`)
//! - Shell auto-discovery (`pwsh`, PS5, CMD, WSL2, Git Bash, NuShell) and `~/.ssh/config` parser (`discovery`)
//! - Single-instance lock, system tray + Simplified Chinese menu, and Quake global hotkeys (`desktop`)
//! - Windows toast notifications via `cpui-notify` (`notify`)
//! - External URL / editor / Explorer opening (`shell_open`)
//! - Native Win32 CPU/memory resource sampler (`sysmon`)
//! - GitHub Releases auto-updater with SHA-256 verification (`updater`)
//! - Windows 11 Default Terminal (`ITerminalHandoff3` COM + Sparse Package + IPC) (`default_terminal`)
//! - Windows Explorer right-click context menu & UAC elevation helpers (`context_menu`)

pub mod context_menu;
pub mod default_terminal;
pub mod desktop;
pub mod dialog;
pub mod discovery;
pub mod dwm;
pub mod error;
pub mod notify;
pub mod shell_open;
pub mod sysmon;
pub mod updater;

/// Crate identifier.
pub const CRATE_NAME: &str = "lovely-win";

pub use context_menu::{
    CONTEXT_MENU_KEY_ADMIN, CONTEXT_MENU_KEY_NORMAL, CONTEXT_MENU_LABEL_ADMIN,
    CONTEXT_MENU_LABEL_NORMAL, WINDOWS_APP_EXECUTION_ALIASES_URI, build_elevated_cwd_args,
    is_context_menu_registered, is_context_menu_registered_under, launch_elevated_self,
    open_windows_app_execution_aliases_settings, register_context_menu,
    register_context_menu_under, sanitize_explorer_dir_arg, unregister_context_menu,
    unregister_context_menu_under,
};
pub use default_terminal::{
    CLSID_CONHOST_STR, CLSID_DEFAULT_DELEGATION_STR, COM_HANDOFF_ARG, ComHandoffOutcome,
    ComServerRegistration, ConsoleHostInfo, DefaultTerminalStatus, HandoffPipeServer,
    IID_ITERMINAL_HANDOFF_RAW, IID_ITERMINAL_HANDOFF_STR, IID_ITERMINAL_HANDOFF2_RAW,
    IID_ITERMINAL_HANDOFF2_STR, IID_ITERMINAL_HANDOFF3_RAW, IID_ITERMINAL_HANDOFF3_STR,
    IncomingHandoff, LOVELYSHELL_TERMINAL_CLSID_RAW, LOVELYSHELL_TERMINAL_CLSID_STR,
    OPENCONSOLE_PROXY_STUB_CLSID_RAW, OPENCONSOLE_PROXY_STUB_CLSID_STR, SPARSE_PACKAGE_NAME,
    SPARSE_PACKAGE_PUBLISHER, StartupDelegationBackup, TerminalStartupInfo,
    build_sparse_appx_manifest, default_handoff_pipe_name, discover_console_host,
    format_appx_version_quad, format_handoff_pipe_name, forward_handoff_to_pipe,
    is_com_handoff_invocation, is_lovelyshell_active_pair,
    open_windows_default_terminal_settings, parse_console_host_clsid_from_manifest,
    query_default_terminal_status, register_sparse_package, resolve_restore_delegation_values,
    restore_default_terminal, run_com_handoff_entrypoint, set_as_default_terminal,
    unregister_sparse_package,
};
pub use desktop::{
    ADMIN_APP_ID, DEFAULT_APP_ID, GlobalHotkeyManager, HotkeyEvent, SingleInstanceActivation,
    SingleInstanceGuard, SingleInstanceOutcome, TrayEvent, TrayManager, app_icon_bitmap,
    app_icon_small_bitmap, build_tray_menu, effective_app_id, generate_tray_icon_bitmap,
    generate_tray_icon_rgba, is_current_process_elevated, parse_quake_hotkey,
    toggle_window_visibility,
};
pub use dialog::{NO_ERROR_DIALOG_ENV, is_error_dialog_suppressed, show_fatal_error_dialog};
pub use discovery::{
    discover_shells, parse_ssh_config, parse_ssh_config_str, parse_wsl_distro_list,
};
pub use dwm::{
    DARK_MODE_DWM_ATTRIBUTES, DWMWA_USE_IMMERSIVE_DARK_MODE_ATTR,
    DWMWA_USE_IMMERSIVE_DARK_MODE_LEGACY_ATTR, MIN_WINDOW_OPACITY, OPAQUE_THRESHOLD,
    apply_window_appearance, dwm_backdrop_value, extract_hwnd, opacity_to_alpha,
};
pub use error::{Result, WinError};
pub use notify::{
    NotificationClick, NotificationManager, format_command_notification, parse_notification_pane_id,
};
pub use shell_open::{
    EditorKind, EditorLaunchSpec, build_editor_args, detect_editor_kind,
    format_explorer_select_arg, open_file_in_editor, open_url_or_path, resolve_editor,
    reveal_in_explorer,
};
pub use sysmon::{SystemMetrics, SystemMetricsSampler};
pub use updater::{
    CHECKSUM_ASSET_NAME, CURRENT_VERSION, GITHUB_REPO, RELEASE_ASSET_NAME, ReleaseInfo,
    UpdateCheckOutcome, UpdateDownloadEvent, UpdaterWakeup, apply_staged_update_and_relaunch,
    build_apply_update_script, check_latest_release_async, download_and_verify_async,
    is_newer_version, parse_semver, parse_sha256sums, sha256_file_hex, sha256_hex,
};
