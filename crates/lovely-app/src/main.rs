//! LovelyShell Windows native terminal entry point.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use cpui::{Locale, MotionEffect, Options};
use lovely_config::{AppPaths, ConfigManager};
use lovely_term::sync_prompt_env_file;
use lovely_ui::app::{LovelyApp, parse_launch_args};
use lovely_ui::{UiTokens, build_font_set_for};
use lovely_win::{
    ComHandoffOutcome, ComServerRegistration, HandoffPipeServer, IncomingHandoff,
    SingleInstanceGuard, SingleInstanceOutcome, app_icon_bitmap, default_handoff_pipe_name,
    discover_shells, effective_app_id, forward_handoff_to_pipe, is_com_handoff_invocation,
    is_current_process_elevated, launch_elevated_self, parse_ssh_config,
    run_com_handoff_entrypoint,
};
use tracing_subscriber::EnvFilter;

static FATAL_DIALOG_SHOWN: AtomicBool = AtomicBool::new(false);

fn fallback_log_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let mut p = PathBuf::from(appdata);
        p.push("LovelyShell");
        p.push("logs");
        p.push("lovelyshell.log");
        return p;
    }
    std::env::temp_dir().join("lovelyshell.log")
}

fn resolve_log_path_best_effort() -> PathBuf {
    let resolved = AppPaths::resolve().logs_dir().join("lovelyshell.log");
    if resolved.as_os_str().is_empty() {
        fallback_log_path()
    } else {
        resolved
    }
}

/// Format current UTC timestamp as `YYYY-MM-DDTHH:MM:SSZ` without external crate dependencies.
fn format_utc_timestamp(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn append_fatal_log(log_path: &Path, kind: &str, detail: &str) {
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let ts = format_utc_timestamp(SystemTime::now());
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(
            file,
            "[{ts}] [FATAL/{kind}] LovelyShell v{}: {detail}",
            env!("CARGO_PKG_VERSION")
        );
        let _ = file.flush();
    }
}

fn error_dialog_suppressed() -> bool {
    matches!(
        std::env::var("LOVELYSHELL_NO_ERROR_DIALOG").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE")
    )
}

#[cfg(windows)]
fn show_native_error_dialog(title: &str, message: &str) {
    if error_dialog_suppressed() {
        return;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            hwnd: isize,
            lp_text: *const u16,
            lp_caption: *const u16,
            u_type: u32,
        ) -> i32;
    }
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONERROR: u32 = 0x0000_0010;
    const MB_SETFOREGROUND: u32 = 0x0001_0000;

    let mut title_w: Vec<u16> = title
        .chars()
        .map(|c| if c == '\0' { ' ' } else { c })
        .collect::<String>()
        .encode_utf16()
        .collect();
    title_w.push(0);
    let mut msg_w: Vec<u16> = message
        .chars()
        .map(|c| if c == '\0' { ' ' } else { c })
        .collect::<String>()
        .encode_utf16()
        .collect();
    msg_w.push(0);
    unsafe {
        MessageBoxW(
            0,
            msg_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

#[cfg(not(windows))]
fn show_native_error_dialog(title: &str, message: &str) {
    if !error_dialog_suppressed() {
        eprintln!("{title}\n{message}");
    }
}

fn format_panic_summary(info: &PanicHookInfo<'_>) -> String {
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "未知内部错误".to_string()
    };
    let thread_name = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    match info.location() {
        Some(loc) => format!(
            "线程 {thread_name} 在 {}:{}:{} 触发异常：{payload}",
            loc.file(),
            loc.line(),
            loc.column()
        ),
        None => format!("线程 {thread_name} 触发异常：{payload}"),
    }
}

fn report_fatal_and_notify(kind: &str, title: &str, headline: &str, detail: &str, log_path: &Path) {
    append_fatal_log(log_path, kind, detail);
    if !FATAL_DIALOG_SHOWN.swap(true, Ordering::AcqRel) {
        let dialog_text = format!(
            "{headline}\n\n错误详情：{detail}\n\n日志文件：{}",
            log_path.display()
        );
        show_native_error_dialog(title, &dialog_text);
    }
}

fn install_panic_hook() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let summary = format_panic_summary(info);
        let log_path = resolve_log_path_best_effort();
        report_fatal_and_notify(
            "PANIC",
            "LovelyShell 发生异常",
            "LovelyShell 运行时发生异常，无法继续运行。",
            &summary,
            &log_path,
        );
        prev_hook(info);
    }));
}

fn init_logging(paths: &AppPaths) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(
            "warn,lovelyshell=info,lovely_config=info,lovely_term=info,lovely_ai=info,lovely_win=info,lovely_ui=info",
        )
    });

    let _ = paths.ensure_dirs();
    let log_path = paths.logs_dir().join("lovelyshell.log");
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_ansi(false)
            .with_writer(file)
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
    }
}

fn main() -> ExitCode {
    install_panic_hook();

    match run_main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let detail = format!("{err:#}");
            tracing::error!(error = %detail, "LovelyShell fatal startup/runtime error");
            let log_path = resolve_log_path_best_effort();
            report_fatal_and_notify(
                "ERROR",
                "LovelyShell 启动失败",
                "LovelyShell 无法启动。",
                &detail,
                &log_path,
            );
            ExitCode::FAILURE
        }
    }
}

fn run_main() -> Result<()> {
    let paths = AppPaths::resolve();
    init_logging(&paths);

    // 1. Intercept COM Default Terminal activation (`--com-handoff` / `-Embedding`) BEFORE
    //    `--elevate` and `SingleInstanceGuard::acquire(...)` so COM servers serve
    //    `EstablishPtyHandoff` instead of exiting early.
    let mut initial_handoff: Option<IncomingHandoff> = None;
    let mut com_guard: Option<ComServerRegistration> = None;
    if is_com_handoff_invocation(std::env::args()) {
        match run_com_handoff_entrypoint(None, Duration::from_secs(15)) {
            Ok(ComHandoffOutcome::ForwardedAndExit) | Ok(ComHandoffOutcome::IdleExit) => {
                return Ok(());
            }
            Ok(ComHandoffOutcome::LaunchPrimary {
                initial_handoff: handoff,
                com_guard: guard,
            }) => {
                initial_handoff = Some(handoff);
                com_guard = Some(guard);
            }
            Err(err) => {
                tracing::error!(error = %err, "COM default terminal handoff entrypoint failed");
                return Ok(());
            }
        }
    }

    // 2. Parse CLI arguments (`--elevate`, `--cwd`, `-d`, `--startingDirectory`, or bare dir).
    //    When `--elevate` is passed from Explorer's admin context menu while not yet elevated,
    //    relaunch via Win32 `ShellExecuteW(..., "runas", ...)` with zero flash and exit cleanly.
    let launch_args = parse_launch_args(std::env::args());
    if launch_args.elevate && !is_current_process_elevated() {
        let elev_cwd = launch_args.cwd.as_deref().filter(|p| p.is_dir());
        if let Err(err) = launch_elevated_self(elev_cwd) {
            tracing::warn!(error = %err, "elevated relaunch cancelled or failed");
        }
        return Ok(());
    }

    // 3. Enforce single running instance per elevation level (`effective_app_id()` isolates
    //    elevated vs standard instances); secondary launches hand CLI args/CWD (or raced
    //    cold-start COM handoffs) to primary and exit cleanly.
    let app_id = effective_app_id();
    let single_instance = match SingleInstanceGuard::acquire(app_id) {
        Ok(SingleInstanceOutcome::Primary(guard)) => Some(guard),
        Ok(SingleInstanceOutcome::ForwardedToExisting) => {
            if let Some(mut handoff) = initial_handoff.take() {
                let pipe_name = default_handoff_pipe_name();
                let deadline = Instant::now() + Duration::from_secs(2);
                loop {
                    match forward_handoff_to_pipe(&pipe_name, handoff) {
                        Ok(()) => break,
                        Err(returned) => {
                            handoff = returned;
                            if Instant::now() >= deadline {
                                tracing::warn!("timed out forwarding raced COM handoff to primary");
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
            }
            drop(com_guard);
            return Ok(());
        }
        Err(err) => {
            tracing::warn!(error = %err, "single-instance guard unavailable; continuing standalone");
            None
        }
    };

    let mut config_mgr =
        ConfigManager::load_or_init(paths).context("初始化 LovelyShell 配置失败")?;

    // Discover installed Windows shells (pwsh, PS5, CMD, WSL2, Git Bash, NuShell) and merge.
    let discovered_shells = discover_shells();
    let prev_count = config_mgr.config().profiles.len();
    let prev_default = config_mgr.config().default_profile_id.clone();
    config_mgr
        .config_mut()
        .merge_discovered_profiles(discovered_shells);
    if config_mgr.config().profiles.len() != prev_count
        || config_mgr.config().default_profile_id != prev_default
    {
        let _ = config_mgr.save();
    }

    let discovered_ssh = parse_ssh_config();
    let initial_cwd = launch_args
        .cwd
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned());

    let cfg = config_mgr.config().clone();
    let tokens = UiTokens::from_config(&cfg);
    let _ = sync_prompt_env_file(&cfg.terminal.prompt, cfg.theme().is_dark);

    let win_w = cfg.window.width.clamp(760.0, 3840.0);
    let win_h = cfg.window.height.clamp(480.0, 2160.0);

    let has_initial_handoff = initial_handoff.is_some();
    let window_title = if is_current_process_elevated() {
        "LovelyShell (管理员)"
    } else {
        "LovelyShell"
    };

    let options = Options::new(window_title)
        .app_id(app_id)
        .size(win_w, win_h)
        .min_size(760, 480)
        .centered()
        .decorations(false)
        .transparent(false)
        .maximized(cfg.window.maximized)
        .visible(has_initial_handoff || !cfg.window.start_minimized)
        .locale(Locale::zh_cn())
        .theme(
            tokens
                .to_cpui_theme()
                .with_motion_effect(MotionEffect::Feedback, false),
        )
        .fonts(build_font_set_for(&cfg.appearance))
        .icon(app_icon_bitmap());

    let mut app = LovelyApp::new_live_with_handoff(
        config_mgr,
        discovered_ssh,
        single_instance,
        initial_cwd,
        initial_handoff,
    );

    let (handoff_tx, handoff_rx) = mpsc::channel::<IncomingHandoff>();
    app.attach_handoff_channel(handoff_rx);
    let app_wake = app.wake_callback();

    if let Some(ref guard) = com_guard {
        let tx = handoff_tx.clone();
        let wake = Arc::clone(&app_wake);
        guard.set_local_sink(move |handoff| {
            if tx.send(handoff).is_ok() {
                wake();
            }
        });
    }

    let _handoff_pipe_server = match HandoffPipeServer::start(move |handoff| {
        if handoff_tx.send(handoff).is_ok() {
            app_wake();
        }
    }) {
        Ok(server) => Some(server),
        Err(err) => {
            tracing::warn!(error = %err, "default terminal handoff pipe server unavailable");
            None
        }
    };
    let _com_guard = com_guard;

    cpui::run(options, app).context("LovelyShell 主循环异常退出")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_timestamp_formats_known_epoch_dates_accurately() {
        assert_eq!(format_utc_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        // 2024-02-29T12:34:56Z (leap day) = 1_709_210_096
        let leap = UNIX_EPOCH + Duration::from_secs(1_709_210_096);
        assert_eq!(format_utc_timestamp(leap), "2024-02-29T12:34:56Z");
    }

    #[test]
    fn append_fatal_log_creates_parent_dirs_and_appends_entry() {
        let dir = std::env::temp_dir().join(format!(
            "lovelyshell-fatal-log-test-{}",
            std::process::id()
        ));
        let log_path = dir.join("logs").join("lovelyshell.log");
        let _ = fs::remove_dir_all(&dir);

        append_fatal_log(&log_path, "ERROR", "测试致命启动错误");
        let text = fs::read_to_string(&log_path).expect("read fatal log");
        assert!(text.contains("[FATAL/ERROR]"));
        assert!(text.contains("测试致命启动错误"));
        assert!(text.contains(env!("CARGO_PKG_VERSION")));

        let _ = fs::remove_dir_all(&dir);
    }
}
