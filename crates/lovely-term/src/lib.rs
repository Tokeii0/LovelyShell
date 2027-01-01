//! Terminal emulation engine (`alacritty_terminal 0.26.0` + `portable-pty 0.9.0` ConPTY),
//! OSC 133/7/633 streaming command tracker, zero-invasive Windows shell integration,
//! live regex search, log highlighting, smart link detection, key/mouse VT encoding,
//! background Git status monitoring, and recursive split-pane layout management.

pub mod git;
pub mod highlight;
pub mod input;
pub mod links;
pub mod osc;
pub mod search;
pub mod session;
pub mod shell_integration;
pub mod snapshot;
pub mod split;
#[cfg(windows)]
pub mod win_pty;

/// Crate identifier.
pub const CRATE_NAME: &str = "lovely-term";

pub use alacritty_terminal::index::Side;
pub use alacritty_terminal::selection::SelectionType;

pub use git::{GitStatusInfo, GitStatusMonitor, parse_porcelain_v2, query_git_status};
pub use highlight::{HighlightSpan, LogHighlighter};
pub use input::{
    InputModifiers, KeypadKey, MouseAction, MouseButton, TermKey, encode_alternate_scroll,
    encode_focus, encode_key, encode_mouse_sgr, encode_paste,
};
pub use links::{DetectedLink, LinkTarget, detect_link_at, detect_links_in_line, split_path_line_col};
pub use osc::{
    CommandRecord, CommandTracker, CommandTrackerUpdate, MAX_CAPTURED_OUTPUT_BYTES, OscEvent,
    OscInterceptor, OscSegment, parse_osc7_cwd, truncate_tail_utf8, unescape_osc633_e,
};
pub use search::{SearchMatch, SearchState};
#[cfg(windows)]
pub use session::AttachedConPtyHandles;
pub use session::{
    PTY_SIGNAL_RESIZE_WINDOW, PTY_SIGNAL_SHOWHIDE_WINDOW, SessionOptions, TermWakeupCallback,
    TermWakeupEvent, TerminalSession, encode_pty_signal_resize, encode_pty_signal_showhide,
};
pub use shell_integration::{
    BASH_INIT_SCRIPT, LaunchSpec, PWSH_INIT_SCRIPT, ZSH_RC_SCRIPT, build_cmd_prompt_env,
    encode_prompt_prefix_hex, format_prompt_env_file, init_scripts_dir, prepare_launch,
    prepare_launch_in_dir, prepare_launch_in_dir_with_prompt, prepare_launch_with_prompt,
    prompt_env_vars, prompt_style_env_value, standard_terminal_env, sync_prompt_env_file,
    sync_prompt_env_file_in_dir,
};
pub use snapshot::{
    CellStyleFlags, CursorKind, CursorSnapshot, GutterCommandMark, GutterCommandStatus,
    HighlightOverride, RenderCell, TermColor, TermModeFlags, TerminalSnapshot,
};
pub use split::{
    ClosePaneResult, FocusDirection, LeafPersistInfo, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneId,
    RectF, SplitAxis, SplitLayout, SplitNode, SplitterHandle, SplitterPath,
};
#[cfg(windows)]
pub use win_pty::{
    ConPtySource, LEGACY_PIPE_FALLBACK_BANNER, build_unicode_env_block,
    build_unicode_env_block_from, build_windows_command_line, detect_conpty_source,
};
