//! LovelyShell Windows native terminal entry point.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs::OpenOptions;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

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

fn main() -> Result<()> {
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
