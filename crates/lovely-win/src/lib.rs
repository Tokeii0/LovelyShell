//! Windows 11 native integration for LovelyShell:
//! - DWM dark title bar, rounded corners, Mica/MicaAlt/Acrylic backdrop, and window opacity (`dwm`)
//! - Shell auto-discovery (`pwsh`, PS5, CMD, WSL2, Git Bash, NuShell) and `~/.ssh/config` parser (`discovery`)
//! - Single-instance lock, system tray + Simplified Chinese menu, and Quake global hotkeys (`desktop`)
//! - Windows toast notifications via `cpui-notify` (`notify`)
//! - External URL / editor / Explorer opening (`shell_open`)

pub mod desktop;
pub mod discovery;
pub mod dwm;
pub mod error;
pub mod notify;
pub mod shell_open;
pub mod sysmon;

/// Crate identifier.
pub const CRATE_NAME: &str = "lovely-win";

pub use desktop::{
    DEFAULT_APP_ID, GlobalHotkeyManager, HotkeyEvent, SingleInstanceActivation,
    SingleInstanceGuard, SingleInstanceOutcome, TrayEvent, TrayManager, app_icon_bitmap,
    app_icon_small_bitmap, build_tray_menu, generate_tray_icon_bitmap, generate_tray_icon_rgba,
    parse_quake_hotkey, toggle_window_visibility,
};
pub use discovery::{
    discover_shells, parse_ssh_config, parse_ssh_config_str, parse_wsl_distro_list,
};
pub use dwm::{
    MIN_WINDOW_OPACITY, OPAQUE_THRESHOLD, apply_window_appearance, dwm_backdrop_value,
    extract_hwnd, opacity_to_alpha,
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
