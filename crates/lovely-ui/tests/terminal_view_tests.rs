//! Headless `cpui-test` render & interaction tests for `terminal_view` and `split_view`.

use std::collections::HashMap;
use std::sync::Arc;

use cpui::{App, Frame, Key, Rect, Shortcut, Ui};
use cpui_test::{Harness, Setup};
use lovely_config::{
    AppConfig, AppearanceConfig, CursorStyle, ThemePalette, default_log_highlight_rules,
};
use lovely_term::{
    PaneId, SessionOptions, SplitAxis, SplitNode, TerminalSession,
};
use lovely_ui::model::{SplitViewAction, TerminalPaneAction, TerminalPaneMeta};
use lovely_ui::split_view::{
    SplitDragState, render_split_tree, render_split_tree_with_wallpaper,
};
use lovely_ui::terminal_view::{
    PanePaintJob, TerminalViewState, WallpaperBackdrop, compute_scrollbar_geometry,
    compute_wheel_lines_down, detect_osc8_link_at, paint_terminal_pane,
    render_terminal_pane_slot,
};
use lovely_ui::theme_bridge::{UiTokens, apply_runtime_fonts, build_font_set};

fn make_meta(pane_id: PaneId, tag: u32, focused: bool) -> TerminalPaneMeta {
    TerminalPaneMeta {
        pane_id,
        custom_area_tag: tag,
        focused,
        revision: 1,
        title: "PowerShell 7".into(),
        cwd: Some(r"E:\LovelyShell".into()),
        wsl_distro: None,
        font_family: "Cascadia Mono".into(),
        font_size: 13.5,
        line_height: 1.28,
        cursor_blink: false,
        inactive_dim: 0.12,
        copy_on_select: false,
        right_click_paste: true,
        padding_x: 10.0,
        padding_y: 8.0,
    }
}

struct SinglePaneApp {
    meta: TerminalPaneMeta,
    session: TerminalSession,
    state: TerminalViewState,
    tokens: UiTokens,
    palette: Arc<ThemePalette>,
    paint_job: Option<PanePaintJob>,
    actions: Vec<TerminalPaneAction>,
    input_blocked: bool,
    wallpaper: Option<WallpaperBackdrop>,
    pending_font_swap: Option<AppearanceConfig>,
    last_font_swap_ok: Option<bool>,
}

impl App for SinglePaneApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        if let Some(appearance) = self.pending_font_swap.take() {
            let ok = apply_runtime_fonts(ui, &appearance);
            self.last_font_swap_ok = Some(ok);
            self.meta.font_family = appearance.font_family;
        }
        let (acts, job) = render_terminal_pane_slot(
            ui,
            &self.meta,
            &self.session,
            &mut self.state,
            &self.tokens,
            &self.palette,
            CursorStyle::Bar,
            self.input_blocked,
            self.wallpaper.as_ref(),
        );
        for act in &acts {
            match act {
                TerminalPaneAction::Resize { cols, rows, .. } => {
                    self.session.resize(*cols, *rows);
                }
                TerminalPaneAction::Focus(_) => {
                    self.session.send_focus(true);
                }
                _ => {}
            }
        }
        self.actions.extend(acts);
        self.paint_job = Some(job);
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if let Some(ref job) = self.paint_job
            && job.tag == tag
        {
            paint_terminal_pane(frame, rect, job);
        }
    }
}

#[test]
fn cpui_test_single_terminal_pane_renders_truecolor_cjk_box_osc133_highlight_search() {
    let cfg = AppConfig::default();
    let palette = Arc::new(cfg.theme());
    let tokens = UiTokens::from_palette(&palette);

    let pane_id = PaneId::new();
    let opts = SessionOptions {
        log_highlights: default_log_highlight_rules(),
        log_highlight_enabled: true,
        theme: (*palette).clone(),
        ..SessionOptions::default()
    };
    let session = TerminalSession::new_headless_with_options(pane_id, 90, 24, opts, None);

    // Rich terminal frame: OSC 133 success + failed commands, TrueColor ANSI, CJK wide chars,
    // box-drawing borders, log highlights (ERROR/WARN/IPv4/timestamp), and clickable URL.
    session.feed_bytes(
        concat!(
            "\x1b]7;file://PC/E:/LovelyShell\x07",
            "\x1b]133;A\x07\x1b[38;2;110;168;254mPS E:\\LovelyShell>\x1b[0m \x1b]133;B\x07",
            "\x1b]633;E;cargo check\x07cargo check\r\n",
            "\x1b]133;C\x07",
            "┌──────────────┬────────────────────────┐\r\n",
            "│ 模块状态     │ 简体中文终端渲染测试   │\r\n",
            "└──────────────┴────────────────────────┘\r\n",
            "2026-12-30T12:00:00Z INFO Listening on 127.0.0.1:8080\r\n",
            "https://rust-lang.org/learn\r\n",
            "\x1b]133;D;0\x07",
            "\x1b]133;A\x07PS E:\\LovelyShell> \x1b]133;B\x07",
            "\x1b]633;E;cargo test\x07cargo test\r\n",
            "\x1b]133;C\x07",
            "ERROR 连接超时 WARN 重试中\r\n",
            "\x1b]133;D;1\x07",
            "\x1b]133;A\x07PS E:\\LovelyShell> \x1b]133;B\x07"
        )
        .as_bytes(),
    );
    session.set_search("ERROR", false, true);

    let mut state = TerminalViewState::new();
    state.wants_focus = true;

    let app = SinglePaneApp {
        meta: make_meta(pane_id, 1, true),
        session,
        state,
        tokens,
        palette,
        paint_job: None,
        actions: Vec::new(),
        input_blocked: false,
        wallpaper: None,
        pending_font_swap: None,
        last_font_swap_ok: None,
    };

    let setup = Setup::new()
        .size(920, 560)
        .theme(tokens.to_cpui_theme())
        .fonts(build_font_set())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h.frame(); // second frame settles layout-driven resize

    // Verify rendered pixels are non-empty and non-uniform (text, colors, gutter dots painted).
    let pixels = &h.snapshot().pixels;
    assert!(!pixels.is_empty());
    let first = pixels[0];
    let distinct = pixels.iter().filter(|&&p| p != first).count();
    assert!(
        distinct > 500,
        "expected rich terminal content pixels, got only {distinct} non-bg pixels"
    );

    // Verify gutter marks and search highlights made it into the paint job.
    let job = h.app.paint_job.as_ref().expect("paint job produced");
    assert!(job.snapshot.gutter_marks.len() >= 2);
    assert!(job.snapshot.cells.iter().any(|c| c.search_current));
    assert!(job.snapshot.cells.iter().any(|c| c.highlight.is_some()));

    // Verify Tab is captured (sent to shell, NOT stolen by focus traversal) & text input works.
    h.app.actions.clear();
    h.click_at((200.0, 200.0));
    h.key(Key::Tab);
    assert!(h.app.actions.iter().any(|a| matches!(
        a,
        TerminalPaneAction::SendBytes { bytes, .. } if bytes == b"\t"
    )));

    // Verify Ctrl+C encodes ETX 0x03.
    h.app.actions.clear();
    h.shortcut(Shortcut::new('c').ctrl());
    assert!(h.app.actions.iter().any(|a| matches!(
        a,
        TerminalPaneAction::SendBytes { bytes, .. } if bytes.as_slice() == [0x03]
    )));

    // Verify IME preedit renders cleanly without panicking.
    h.compose("zhongwen");
    h.frame();
    assert_eq!(h.app.state.ime_preedit, "zhongwen");
}

struct SplitTreeApp {
    root: SplitNode,
    zoomed_pane: Option<PaneId>,
    broadcast_active: bool,
    drag_state: SplitDragState,
    metas: HashMap<PaneId, TerminalPaneMeta>,
    sessions: HashMap<PaneId, TerminalSession>,
    view_states: HashMap<PaneId, TerminalViewState>,
    tokens: UiTokens,
    palette: Arc<ThemePalette>,
    paint_jobs: HashMap<u32, PanePaintJob>,
    split_actions: Vec<SplitViewAction>,
    wallpaper: Option<WallpaperBackdrop>,
}

impl App for SplitTreeApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        let res = if self.wallpaper.is_some() {
            render_split_tree_with_wallpaper(
                ui,
                &self.root,
                self.zoomed_pane,
                self.broadcast_active,
                &mut self.drag_state,
                &self.metas,
                &self.sessions,
                &mut self.view_states,
                &self.tokens,
                &self.palette,
                CursorStyle::Bar,
                false,
                self.wallpaper.as_ref(),
            )
        } else {
            render_split_tree(
                ui,
                &self.root,
                self.zoomed_pane,
                self.broadcast_active,
                &mut self.drag_state,
                &self.metas,
                &self.sessions,
                &mut self.view_states,
                &self.tokens,
                &self.palette,
                CursorStyle::Bar,
                false,
            )
        };
        for act in &res.actions {
            if let SplitViewAction::DragSplitter { path, ratio } = act {
                self.root.set_ratio(path, *ratio);
            }
            if let SplitViewAction::FocusPane(focused_id) = act {
                for (&id, meta) in &mut self.metas {
                    meta.focused = id == *focused_id;
                }
            }
        }
        self.split_actions.extend(res.actions);
        for act in &res.pane_actions {
            if let TerminalPaneAction::Resize { pane_id, cols, rows } = act
                && let Some(sess) = self.sessions.get(pane_id)
            {
                sess.resize(*cols, *rows);
            }
        }
        self.paint_jobs.clear();
        for job in res.paint_jobs {
            self.paint_jobs.insert(job.tag, job);
        }
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if let Some(job) = self.paint_jobs.get(&tag) {
            paint_terminal_pane(frame, rect, job);
        }
    }
}

#[test]
fn cpui_test_recursive_split_layout_and_splitter_drag() {
    let cfg = AppConfig::default();
    let palette = Arc::new(cfg.theme());
    let tokens = UiTokens::from_palette(&palette);

    let p1 = PaneId::new();
    let p2 = PaneId::new();
    let p3 = PaneId::new();

    // 3-pane recursive split: p1 | (p2 / p3)
    let mut root = SplitNode::leaf(p1);
    assert!(root.split_pane(p1, SplitAxis::Horizontal, p2));
    assert!(root.split_pane(p2, SplitAxis::Vertical, p3));

    let mut metas = HashMap::new();
    metas.insert(p1, make_meta(p1, 10, true));
    metas.insert(p2, make_meta(p2, 11, false));
    metas.insert(p3, make_meta(p3, 12, false));

    let mut sessions = HashMap::new();
    let s1 = TerminalSession::new_headless(60, 20);
    s1.feed_bytes(b"Pane 1: Left Primary\r\n");
    let s2 = TerminalSession::new_headless(60, 10);
    s2.feed_bytes(b"Pane 2: Top Right\r\n");
    let s3 = TerminalSession::new_headless(60, 10);
    s3.feed_bytes(b"Pane 3: Bottom Right\r\n");
    sessions.insert(p1, s1);
    sessions.insert(p2, s2);
    sessions.insert(p3, s3);

    let app = SplitTreeApp {
        root,
        zoomed_pane: None,
        broadcast_active: false,
        drag_state: SplitDragState::new(),
        metas,
        sessions,
        view_states: HashMap::new(),
        tokens,
        palette,
        paint_jobs: HashMap::new(),
        split_actions: Vec::new(),
        wallpaper: None,
    };

    let setup = Setup::new()
        .size(1000, 600)
        .theme(tokens.to_cpui_theme())
        .fonts(build_font_set())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h.frame();

    // All 3 panes produced paint jobs.
    assert_eq!(h.app.paint_jobs.len(), 3);
    assert!(!h.snapshot().pixels.is_empty());

    // Drag the root vertical divider (at x ~= 500, y = 300) left to x = 350 (ratio ~= 0.35).
    h.drag_at((500.0, 300.0), (350.0, 300.0));
    h.frame();

    let dragged_ratio = h.app.split_actions.iter().rev().find_map(|a| match a {
        SplitViewAction::DragSplitter { path, ratio } if path.0.is_empty() => Some(*ratio),
        _ => None,
    });
    let r = dragged_ratio.expect("expected root splitter DragSplitter action");
    assert!(
        (r - 0.35).abs() < 0.05,
        "expected root split ratio near 0.35 after drag, got {r}"
    );

    // Zoom single pane: only 1 paint job should be rendered.
    h.app.zoomed_pane = Some(p2);
    h.frame();
    assert_eq!(h.app.paint_jobs.len(), 1);
    assert!(h.app.paint_jobs.contains_key(&11));

    // Broadcast active styling renders cleanly without panicking.
    h.app.zoomed_pane = None;
    h.app.broadcast_active = true;
    h.frame();
    assert_eq!(h.app.paint_jobs.len(), 3);
}

#[test]
fn cpui_test_gutter_click_ctrl_click_link_sgr_mouse_and_light_theme() {
    let palette = Arc::new(lovely_config::resolve_theme("mist-frost"));
    let tokens = UiTokens::from_palette(&palette);
    let pane_id = PaneId::new();
    let session = TerminalSession::new_headless(80, 20);

    // Row 0: OSC 133 prompt + URL starting at col 4
    session.feed_bytes(
        b"\x1b]133;A\x07$ \x1b]133;B\x07echo https://example.com/docs\r\n\
          \x1b]133;C\x07https://example.com/docs\r\n\
          \x1b]133;D;0\x07",
    );

    let app = SinglePaneApp {
        meta: make_meta(pane_id, 77, true),
        session,
        state: TerminalViewState::new(),
        tokens,
        palette,
        paint_job: None,
        actions: Vec::new(),
        input_blocked: false,
        wallpaper: None,
        pending_font_swap: None,
        last_font_swap_ok: None,
    };

    let setup = Setup::new()
        .size(800, 480)
        .theme(tokens.to_cpui_theme())
        .fonts(build_font_set())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h.frame();

    // 1. Click OSC 133 gutter dot on row 0 (x inside padding_x=10 .. padding_x+18=28, y inside row 0).
    let row0_y = h.app.meta.padding_y + h.app.state.cell_h * 0.5;
    let gutter_x = h.app.meta.padding_x + 9.0;
    h.app.actions.clear();
    h.click_at((gutter_x, row0_y));
    assert!(
        h.app
            .actions
            .iter()
            .any(|a| matches!(a, TerminalPaneAction::OpenGutterMenu { .. })),
        "expected OpenGutterMenu when clicking OSC 133 gutter dot"
    );

    // 2. Ctrl+Click URL on row 1 ("https://example.com/docs" starts at col 0 of grid).
    let row1_y = h.app.meta.padding_y + h.app.state.cell_h * 1.5;
    let url_x = h.app.meta.padding_x + 18.0 + h.app.state.cell_w * 4.0;
    h.app.actions.clear();
    h.hold_command(true);
    h.move_to((url_x, row1_y));
    h.frame();
    assert!(h.app.state.hovered_link.is_some(), "expected Ctrl+Hover link");
    h.click_at((url_x, row1_y));
    h.hold_command(false);
    assert!(
        h.app.actions.iter().any(|a| matches!(
            a,
            TerminalPaneAction::OpenLink { link, .. }
                if matches!(&link.target, lovely_term::LinkTarget::Url(u) if u == "https://example.com/docs")
        )),
        "expected OpenLink action on Ctrl+Click"
    );

    // 3. Enable alt-screen + SGR 1006 mouse mode (?1049h + ?1000h + ?1006h) and verify click encodes SGR!
    h.app.session.feed_bytes(b"\x1b[?1049h\x1b[?1000h\x1b[?1006hTUI");
    h.frame();
    h.app.actions.clear();
    h.click_at((h.app.meta.padding_x + h.app.state.cell_w * 2.5, row0_y));
    assert!(
        h.app.actions.iter().any(|a| matches!(
            a,
            TerminalPaneAction::SendBytes { bytes, .. } if bytes.starts_with(b"\x1b[<0;")
        )),
        "expected SGR 1006 mouse press sequence on alt-screen click"
    );

    // 4. Verify DECSCUSR `\x1b[2 q` (Neovim Normal-mode block cursor) overrides default Bar cursor,
    //    and `\x1b[0 q` resets back to configured Bar (`Beam`).
    h.app.session.feed_bytes(b"\x1b[?1049l\x1b[2 q");
    h.frame();
    assert_eq!(
        h.app.paint_job.as_ref().unwrap().snapshot.cursor.shape,
        lovely_term::CursorKind::Block
    );
    h.app.session.feed_bytes(b"\x1b[0 q");
    h.frame();
    assert_eq!(
        h.app.paint_job.as_ref().unwrap().snapshot.cursor.shape,
        lovely_term::CursorKind::Beam
    );

    // 5. Verify `input_blocked` clears in-flight drag selection cleanly.
    h.app.state.dragging_selection = true;
    h.app.input_blocked = true;
    h.frame();
    assert!(!h.app.state.dragging_selection);
    assert!(h.app.state.mouse_button_down.is_none());

    // 6. Verify light theme (薄雾晨霜) painted clean non-empty pixels.
    assert!(!h.snapshot().pixels.is_empty());
}

fn make_gradient_wallpaper(
    width_px: u32,
    height_px: u32,
    origin_logical: (f32, f32),
    scale: f32,
    tint: cpui::Color,
    revision: u64,
) -> WallpaperBackdrop {
    let mut rgba = vec![0u8; (width_px as usize) * (height_px as usize) * 4];
    for y in 0..height_px {
        let fy = y as f32 / height_px.max(1) as f32;
        for x in 0..width_px {
            let fx = x as f32 / width_px.max(1) as f32;
            let idx = ((y as usize) * (width_px as usize) + (x as usize)) * 4;
            rgba[idx] = (20.0 + fx * 220.0).round() as u8;
            rgba[idx + 1] = (30.0 + fy * 190.0).round() as u8;
            rgba[idx + 2] = (230.0 - fx * 190.0).round() as u8;
            rgba[idx + 3] = 255;
        }
    }
    WallpaperBackdrop {
        rgba: Arc::from(rgba),
        width_px,
        height_px,
        origin_logical,
        scale,
        tint,
        revision,
    }
}

fn pixel_rgb(pixels: &[u32], width: usize, x: usize, y: usize) -> (u8, u8, u8) {
    let p = pixels[y * width + x];
    (((p >> 16) & 0xFF) as u8, ((p >> 8) & 0xFF) as u8, (p & 0xFF) as u8)
}

#[test]
fn cpui_test_live_runtime_font_swap_syncs_terminal_view_state() {
    let cfg = AppConfig::default();
    let palette = Arc::new(cfg.theme());
    let tokens = UiTokens::from_palette(&palette);

    let pane_id = PaneId::new();
    let session = TerminalSession::new_headless(80, 24);
    session.feed_bytes(b"Live Font Sync Test 0123456789 \xe4\xb8\xad\xe6\x96\x87\xe5\xad\x97\xe4\xbd\x93\r\n");

    let app = SinglePaneApp {
        meta: make_meta(pane_id, 91, true),
        session,
        state: TerminalViewState::new(),
        tokens,
        palette,
        paint_job: None,
        actions: Vec::new(),
        input_blocked: false,
        wallpaper: None,
        pending_font_swap: None,
        last_font_swap_ok: None,
    };

    let setup = Setup::new()
        .size(840, 480)
        .theme(tokens.to_cpui_theme())
        .fonts(build_font_set())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h.frame();

    let settled_font_rev = h.app.state.last_font_revision;
    let settled_local_rev = h.app.state.local_revision;

    // Idle frame must not spuriously bump local revision.
    h.frame();
    assert_eq!(h.app.state.last_font_revision, settled_font_rev);
    assert_eq!(h.app.state.local_revision, settled_local_rev);

    // Hot-swap system fonts at runtime via `apply_runtime_fonts`.
    h.app.pending_font_swap = Some(AppearanceConfig {
        font_family: "Consolas".into(),
        cjk_font_family: "Microsoft YaHei UI".into(),
        ui_font_family: "Segoe UI".into(),
        ..AppearanceConfig::default()
    });
    h.frame();

    assert_eq!(h.app.last_font_swap_ok, Some(true));
    assert!(
        h.app.state.last_font_revision > settled_font_rev,
        "expected last_font_revision to advance ({} -> {})",
        settled_font_rev,
        h.app.state.last_font_revision
    );
    assert!(
        h.app.state.local_revision > settled_local_rev,
        "expected local_revision to bump on font revision sync"
    );
    assert!(h.app.state.cell_w >= 4.0);
    assert!(h.app.state.cell_h >= 8.0);
    assert!(!h.snapshot().pixels.is_empty());
}

#[test]
fn cpui_test_wallpaper_backdrop_seamless_across_split_panes_and_preserves_ansi_bg_and_gutter() {
    let cfg = AppConfig::default();
    let palette = Arc::new(cfg.theme());
    let tokens = UiTokens::from_palette(&palette).with_window_wallpaper();

    let p1 = PaneId::new();
    let p2 = PaneId::new();
    let mut root = SplitNode::leaf(p1);
    assert!(root.split_pane(p1, SplitAxis::Horizontal, p2));

    let mut metas = HashMap::new();
    metas.insert(p1, make_meta(p1, 201, true));
    metas.insert(p2, make_meta(p2, 202, false));

    let mut sessions = HashMap::new();
    let s1 = TerminalSession::new_headless(60, 24);
    // Row 0: OSC 133 prompt + command; Row 1: bright green explicit TrueColor ANSI bg block;
    // Row 2: failed OSC 133 command; remaining rows stay blank default-bg cells.
    s1.feed_bytes(
        concat!(
            "\x1b]133;A\x07$ \x1b]133;B\x07echo ok\r\n",
            "\x1b]133;C\x07\x1b[48;2;0;230;40m\x1b[38;2;0;0;0m   ANSI GREEN BG   \x1b[0m\r\n",
            "\x1b]133;D;0\x07",
            "\x1b]133;A\x07$ \x1b]133;B\x07false\r\n",
            "\x1b]133;C\x07ERR\r\n",
            "\x1b]133;D;1\x07"
        )
        .as_bytes(),
    );
    let s2 = TerminalSession::new_headless(60, 24);
    s2.feed_bytes(b"Right pane default background text\r\n");
    sessions.insert(p1, s1);
    sessions.insert(p2, s2);

    let width = 1000u32;
    let height = 600u32;
    let wp = make_gradient_wallpaper(
        width,
        height,
        (0.0, 0.0),
        1.0,
        tokens.terminal_bg.alpha(0.32),
        1,
    );

    let app = SplitTreeApp {
        root,
        zoomed_pane: None,
        broadcast_active: false,
        drag_state: SplitDragState::new(),
        metas,
        sessions,
        view_states: HashMap::new(),
        tokens,
        palette,
        paint_jobs: HashMap::new(),
        split_actions: Vec::new(),
        wallpaper: Some(wp),
    };

    let setup = Setup::new()
        .size(width, height)
        .theme(tokens.to_cpui_theme())
        .fonts(build_font_set())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h.frame();

    assert_eq!(h.app.paint_jobs.len(), 2);
    let left_job = h.app.paint_jobs.get(&201).expect("left pane job");
    assert!(
        left_job.snapshot.gutter_marks.len() >= 2,
        "expected OSC 133 gutter marks preserved alongside wallpaper"
    );
    assert!(left_job.wallpaper.is_some());

    let snap_pixels = h.snapshot().pixels.clone();
    let w = width as usize;

    // 1. Sample horizontal band across empty default-bg rows inside left pane (x=60..420, y=380):
    //    Wallpaper gradient must be non-uniform (red increases left->right, blue decreases).
    let left_a = pixel_rgb(&snap_pixels, w, 60, 380);
    let left_b = pixel_rgb(&snap_pixels, w, 420, 380);
    assert_ne!(
        left_a, left_b,
        "expected non-uniform wallpaper gradient behind default cells in left pane"
    );
    assert!(
        left_b.0 > left_a.0 + 30 && left_a.2 > left_b.2 + 25,
        "expected left-to-right gradient progression in left pane, got {left_a:?} -> {left_b:?}"
    );

    // 2. Sample inside right pane (x=560..920, y=380): must continue the seamless gradient
    //    with higher red / lower blue than left pane (proving global origin alignment).
    let right_a = pixel_rgb(&snap_pixels, w, 560, 380);
    let right_b = pixel_rgb(&snap_pixels, w, 920, 380);
    assert_ne!(
        right_a, right_b,
        "expected non-uniform wallpaper gradient behind default cells in right pane"
    );
    assert!(
        right_b.0 > right_a.0 + 30 && right_a.0 > left_a.0 + 50,
        "expected seamless right-pane wallpaper continuation: left={left_a:?}, right={right_a:?}->{right_b:?}"
    );

    // 3. Explicit TrueColor green ANSI bg on row 1 of left pane must remain vivid green,
    //    not washed out by default-bg transparency.
    let left_state = h.app.view_states.get(&p1).expect("left pane view state");
    let ansi_row_y = (h.app.metas[&p1].padding_y + left_state.cell_h * 1.5).round() as usize;
    let ansi_col_x =
        (h.app.metas[&p1].padding_x + 18.0 + left_state.cell_w * 1.5).round() as usize;
    let ansi_px = pixel_rgb(&snap_pixels, w, ansi_col_x, ansi_row_y);
    assert!(
        ansi_px.1 > 190 && ansi_px.0 < 40 && ansi_px.2 < 80,
        "expected vivid ANSI green bg cell at ({ansi_col_x},{ansi_row_y}), got {ansi_px:?}"
    );

    // 4. Updating `WallpaperBackdrop` with a new `revision` repaints both panes immediately.
    let solid_violet = [160u8, 40, 220, 255].repeat((width * height) as usize);
    h.app.wallpaper = Some(WallpaperBackdrop {
        rgba: Arc::from(solid_violet),
        width_px: width,
        height_px: height,
        origin_logical: (0.0, 0.0),
        scale: 1.0,
        tint: tokens.terminal_bg.alpha(0.25),
        revision: 2,
    });
    h.frame();
    let updated_left = pixel_rgb(&h.snapshot().pixels, w, 60, 380);
    assert_ne!(
        updated_left, left_a,
        "expected revision bump to repaint wallpaper immediately"
    );
    assert!(
        updated_left.0 > 90 && updated_left.2 > 130,
        "expected violet wallpaper pixels after revision=2, got {updated_left:?}"
    );

    // 5. Offset `origin_logical` & scale-mismatch fallback (`pixels_scaled`) render safely
    //    with opaque theme fallback outside the wallpaper bounds.
    h.app.wallpaper = Some(make_gradient_wallpaper(
        400,
        300,
        (120.0, 80.0),
        1.5,
        tokens.terminal_bg.alpha(0.25),
        3,
    ));
    h.frame();
    assert!(!h.snapshot().pixels.is_empty());

    // 6. Degenerate / truncated RGBA wallpaper must never panic and falls back safely.
    h.app.wallpaper = Some(WallpaperBackdrop {
        rgba: Arc::from(vec![255u8; 12]),
        width_px: width,
        height_px: height,
        origin_logical: (0.0, 0.0),
        scale: 1.0,
        tint: tokens.terminal_bg.alpha(0.25),
        revision: 4,
    });
    h.frame();
    assert!(!h.snapshot().pixels.is_empty());
}

fn cell_pixel_bounds(
    meta: &TerminalPaneMeta,
    state: &TerminalViewState,
    col: usize,
    row: usize,
    scale: f32,
) -> (usize, usize, usize, usize) {
    let grid_x = meta.padding_x + lovely_ui::terminal_view::GUTTER_WIDTH;
    let grid_y = meta.padding_y;
    let x0 = ((grid_x + col as f32 * state.cell_w) * scale).round() as usize;
    let x1 = ((grid_x + (col + 1) as f32 * state.cell_w) * scale).round() as usize;
    let y0 = ((grid_y + row as f32 * state.cell_h) * scale).round() as usize;
    let y1 = ((grid_y + (row + 1) as f32 * state.cell_h) * scale).round() as usize;
    (x0, y0, x1, y1)
}

fn count_matching_pixels(
    pixels: &[u32],
    stride: usize,
    bounds: (usize, usize, usize, usize),
    pred: impl Fn((u8, u8, u8)) -> bool,
) -> usize {
    let (x0, y0, x1, y1) = bounds;
    let mut count = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            if pred(pixel_rgb(pixels, stride, x, y)) {
                count += 1;
            }
        }
    }
    count
}

#[test]
fn cpui_test_native_vector_powerline_and_git_branch_glyphs_across_dpi_scales() {
    let cfg = AppConfig::default();
    let palette = Arc::new(cfg.theme());
    let tokens = UiTokens::from_palette(&palette);
    let bg_rgb = (
        palette.terminal_bg.r,
        palette.terminal_bg.g,
        palette.terminal_bg.b,
    );

    // Multi-segment TrueColor Powerline prompt + all remaining Powerline dividers on row 1.
    // Row 0 layout (col indices):
    //   0:      '\u{E0B6}' (fg=blue #3B82F6, bg=default)
    //   1..=15: " ~/LovelyShell " (fg=white, bg=blue #3B82F6)
    //   16:     '\u{E0B0}' (fg=blue #3B82F6, bg=violet #8B5CF6)
    //   17:     ' '        (fg=white, bg=violet #8B5CF6)
    //   18:     '\u{E0A0}' (fg=white #FFFFFF, bg=violet #8B5CF6)
    //   19..=26:" main * " (fg=white, bg=violet #8B5CF6)
    //   27:     '\u{E0B0}' (fg=violet #8B5CF6, bg=amber #F59E0B)
    //   28..=33:" 1.2s "   (fg=dark, bg=amber #F59E0B)
    //   34:     '\u{E0B4}' (fg=amber #F59E0B, bg=default)
    //   35..=37:" ❯ "      (fg=green, bg=default)
    let prompt_bytes = concat!(
        "\x1b[38;2;59;130;246m\u{E0B6}",
        "\x1b[48;2;59;130;246m\x1b[38;2;255;255;255m ~/LovelyShell ",
        "\x1b[38;2;59;130;246m\x1b[48;2;139;92;246m\u{E0B0}",
        "\x1b[38;2;255;255;255m \u{E0A0} main * ",
        "\x1b[38;2;139;92;246m\x1b[48;2;245;158;11m\u{E0B0}",
        "\x1b[38;2;20;20;20m 1.2s ",
        "\x1b[0m\x1b[38;2;245;158;11m\u{E0B4}",
        "\x1b[38;2;74;222;128m \u{276F} \x1b[0m\r\n",
        // Row 1: exercise every remaining Powerline chevron, thin arc, and slanted divider.
        "\x1b[38;2;96;165;250m\u{E0B1}\u{E0B2}\u{E0B3}\u{E0B5}\u{E0B7}\u{E0B8}\u{E0B9}\u{E0BA}\u{E0BB}\u{E0BC}\u{E0BD}\u{E0BE}\u{E0BF}\x1b[0m\r\n"
    )
    .as_bytes();

    for &scale in &[1.0_f32, 1.25_f32, 1.5_f32] {
        let pane_id = PaneId::new();
        let session = TerminalSession::new_headless(80, 12);
        session.feed_bytes(prompt_bytes);

        let app = SinglePaneApp {
            meta: make_meta(pane_id, 301, true),
            session,
            state: TerminalViewState::new(),
            tokens,
            palette: palette.clone(),
            paint_job: None,
            actions: Vec::new(),
            input_blocked: false,
            wallpaper: None,
            pending_font_swap: None,
            last_font_swap_ok: None,
        };

        let setup = Setup::new()
            .size(720, 260)
            .scale(scale)
            .theme(tokens.to_cpui_theme())
            .fonts(build_font_set())
            .motion(false);
        let mut h = Harness::with(setup, app);
        h.frame();
        h.frame();

        let snap = h.snapshot();
        let stride = snap.width as usize;
        let pixels = &snap.pixels;
        assert!(!pixels.is_empty());

        let is_not_bg = |rgb: (u8, u8, u8)| {
            rgb.0.abs_diff(bg_rgb.0) > 15
                || rgb.1.abs_diff(bg_rgb.1) > 15
                || rgb.2.abs_diff(bg_rgb.2) > 15
        };
        let is_blue = |rgb: (u8, u8, u8)| rgb.2 > 180 && rgb.2 > rgb.0.saturating_add(80);
        let is_violet = |rgb: (u8, u8, u8)| rgb.0 > 100 && rgb.2 > 180 && rgb.1 < 140;
        let is_amber = |rgb: (u8, u8, u8)| rgb.0 > 180 && rgb.1 > 100 && rgb.2 < 80;
        let is_white_on_violet =
            |rgb: (u8, u8, u8)| rgb.0 > 185 && rgb.1 > 160 && rgb.2 > 220;

        // 1. U+E0B6 (col 0): left half-pill cap in blue (#3B82F6) + seam-free join with col 1.
        let b_e0b6 = cell_pixel_bounds(&h.app.meta, &h.app.state, 0, 0, scale);
        let area_e0b6 = (b_e0b6.2 - b_e0b6.0) * (b_e0b6.3 - b_e0b6.1);
        let blue_e0b6 = count_matching_pixels(pixels, stride, b_e0b6, is_blue);
        assert!(
            blue_e0b6 * 3 > area_e0b6,
            "scale={scale}: expected smooth blue U+E0B6 half-pill, got {blue_e0b6}/{area_e0b6}"
        );
        for y in b_e0b6.1..b_e0b6.3 {
            let join_l = pixel_rgb(pixels, stride, b_e0b6.2 - 1, y);
            let join_r = pixel_rgb(pixels, stride, b_e0b6.2, y);
            assert!(
                is_blue(join_l) && is_blue(join_r),
                "scale={scale}: detected vertical seam at U+E0B6|seg1 y={y}: {join_l:?} | {join_r:?}"
            );
        }

        // 2. U+E0B0 (col 16): blue right-pointing solid triangle over violet bg + zero left seam.
        let b_e0b0 = cell_pixel_bounds(&h.app.meta, &h.app.state, 16, 0, scale);
        let blue_e0b0 = count_matching_pixels(pixels, stride, b_e0b0, is_blue);
        let violet_e0b0 = count_matching_pixels(pixels, stride, b_e0b0, is_violet);
        assert!(
            blue_e0b0 > 15 && violet_e0b0 > 15,
            "scale={scale}: expected blue triangle over violet bg in U+E0B0, got blue={blue_e0b0}, violet={violet_e0b0}"
        );
        for y in b_e0b0.1..b_e0b0.3 {
            let join_l = pixel_rgb(pixels, stride, b_e0b0.0 - 1, y);
            let join_r = pixel_rgb(pixels, stride, b_e0b0.0, y);
            assert!(
                is_blue(join_l) && is_blue(join_r),
                "scale={scale}: detected vertical seam at seg1|U+E0B0 y={y}: {join_l:?} | {join_r:?}"
            );
        }

        // 3. U+E0A0 (col 18): minimalist vector Git branch symbol (white glyph on violet bg).
        let b_e0a0 = cell_pixel_bounds(&h.app.meta, &h.app.state, 18, 0, scale);
        let git_fg = count_matching_pixels(pixels, stride, b_e0a0, is_white_on_violet);
        let git_bg = count_matching_pixels(pixels, stride, b_e0a0, is_violet);
        assert!(
            git_fg >= 10 && git_bg >= 15,
            "scale={scale}: expected crisp vector Git branch icon in U+E0A0, got fg={git_fg}, bg={git_bg}"
        );

        // 4. U+E0B0 (col 27): violet triangle over amber bg.
        let b_e0b0_2 = cell_pixel_bounds(&h.app.meta, &h.app.state, 27, 0, scale);
        let violet_2 = count_matching_pixels(pixels, stride, b_e0b0_2, is_violet);
        let amber_2 = count_matching_pixels(pixels, stride, b_e0b0_2, is_amber);
        assert!(
            violet_2 > 15 && amber_2 > 15,
            "scale={scale}: expected violet triangle over amber bg in second U+E0B0, got violet={violet_2}, amber={amber_2}"
        );

        // 5. U+E0B4 (col 34): right half-pill cap in amber (#F59E0B) + zero left seam.
        let b_e0b4 = cell_pixel_bounds(&h.app.meta, &h.app.state, 34, 0, scale);
        let area_e0b4 = (b_e0b4.2 - b_e0b4.0) * (b_e0b4.3 - b_e0b4.1);
        let amber_e0b4 = count_matching_pixels(pixels, stride, b_e0b4, is_amber);
        assert!(
            amber_e0b4 * 3 > area_e0b4,
            "scale={scale}: expected smooth amber U+E0B4 half-pill, got {amber_e0b4}/{area_e0b4}"
        );
        for y in b_e0b4.1..b_e0b4.3 {
            let join_l = pixel_rgb(pixels, stride, b_e0b4.0 - 1, y);
            let join_r = pixel_rgb(pixels, stride, b_e0b4.0, y);
            assert!(
                is_amber(join_l) && is_amber(join_r),
                "scale={scale}: detected vertical seam at seg3|U+E0B4 y={y}: {join_l:?} | {join_r:?}"
            );
        }

        // 6. Row 1: verify all 13 additional Powerline chevrons, thin arcs, and slanted triangles paint.
        for col in 0..13 {
            let b = cell_pixel_bounds(&h.app.meta, &h.app.state, col, 1, scale);
            let painted = count_matching_pixels(pixels, stride, b, is_not_bg);
            assert!(
                painted >= 6,
                "scale={scale}: expected non-bg vector pixels in row 1 col {col}, got {painted}"
            );
        }
    }
}

#[test]
fn cpui_test_native_vector_folder_and_clock_prompt_glyphs_across_dpi_scales() {
    let cfg = AppConfig::default();
    let palette = Arc::new(cfg.theme());
    let tokens = UiTokens::from_palette(&palette);
    let bg_rgb = (
        palette.terminal_bg.r,
        palette.terminal_bg.g,
        palette.terminal_bg.b,
    );

    // Row 0 layout (col indices):
    //   0:      '\u{E0B6}' (fg=slate-blue 49,72,115, bg=default)
    //   1:      ' '        (bg=slate-blue)
    //   2:      '\u{F07C}' (open folder, fg=off-white 241,245,255, bg=slate-blue)
    //   3..=5:  " ~ "      (bg=slate-blue)
    //   6:      '\u{E0B0}' (fg=slate-blue, bg=amber 138,96,36)
    //   7:      ' '        (bg=amber)
    //   8:      '\u{F017}' (clock, fg=warm-white 255,247,230, bg=amber)
    //   9..=14: " 1.2s "   (bg=amber)
    //   15:     '\u{E0B4}' (fg=amber, bg=default)
    //   16..=18:" ❯ "      (fg=mint-green, bg=default)
    // Row 1 col 0: '\u{F07B}' (closed folder, fg=off-white, bg=default)
    let prompt_bytes = concat!(
        "\x1b[38;2;49;72;115m\u{E0B6}",
        "\x1b[1;38;2;241;245;255;48;2;49;72;115m \u{F07C} ~ ",
        "\x1b[0;38;2;49;72;115;48;2;138;96;36m\u{E0B0}",
        "\x1b[1;38;2;255;247;230;48;2;138;96;36m \u{F017} 1.2s ",
        "\x1b[0;38;2;138;96;36m\u{E0B4}",
        "\x1b[1;38;2;93;211;158m \u{276F} \x1b[0m\r\n",
        "\x1b[38;2;241;245;255m\u{F07B}\x1b[0m\r\n"
    )
    .as_bytes();

    for &scale in &[1.0_f32, 1.5_f32] {
        let pane_id = PaneId::new();
        let session = TerminalSession::new_headless(60, 8);
        session.feed_bytes(prompt_bytes);

        let app = SinglePaneApp {
            meta: make_meta(pane_id, 302, true),
            session,
            state: TerminalViewState::new(),
            tokens,
            palette: palette.clone(),
            paint_job: None,
            actions: Vec::new(),
            input_blocked: false,
            wallpaper: None,
            pending_font_swap: None,
            last_font_swap_ok: None,
        };

        let setup = Setup::new()
            .size(600, 200)
            .scale(scale)
            .theme(tokens.to_cpui_theme())
            .fonts(build_font_set())
            .motion(false);
        let mut h = Harness::with(setup, app);
        h.frame();
        h.frame();

        let snap = h.snapshot();
        let stride = snap.width as usize;
        let pixels = &snap.pixels;

        let is_not_slate = |rgb: (u8, u8, u8)| {
            rgb.0.abs_diff(49) > 28 || rgb.1.abs_diff(72) > 28 || rgb.2.abs_diff(115) > 28
        };
        let is_slate = |rgb: (u8, u8, u8)| {
            rgb.0.abs_diff(49) <= 15 && rgb.1.abs_diff(72) <= 15 && rgb.2.abs_diff(115) <= 15
        };
        let is_not_amber = |rgb: (u8, u8, u8)| {
            rgb.0.abs_diff(138) > 28 || rgb.1.abs_diff(96) > 28 || rgb.2.abs_diff(36) > 28
        };
        let is_amber = |rgb: (u8, u8, u8)| {
            rgb.0.abs_diff(138) <= 15 && rgb.1.abs_diff(96) <= 15 && rgb.2.abs_diff(36) <= 15
        };
        let is_not_bg = |rgb: (u8, u8, u8)| {
            rgb.0.abs_diff(bg_rgb.0) > 20
                || rgb.1.abs_diff(bg_rgb.1) > 20
                || rgb.2.abs_diff(bg_rgb.2) > 20
        };

        // 1. U+F07C (col 2): open folder renders crisp bright foreground + slate background.
        let b_open_folder = cell_pixel_bounds(&h.app.meta, &h.app.state, 2, 0, scale);
        let folder_fg = count_matching_pixels(pixels, stride, b_open_folder, is_not_slate);
        let folder_bg = count_matching_pixels(pixels, stride, b_open_folder, is_slate);
        assert!(
            folder_fg >= 10 && folder_bg >= 15,
            "scale={scale}: expected crisp vector U+F07C open folder, got fg={folder_fg}, bg={folder_bg}"
        );

        // 2. U+F017 (col 8): clock renders crisp bright circle + hands over amber background.
        let b_clock = cell_pixel_bounds(&h.app.meta, &h.app.state, 8, 0, scale);
        let clock_fg = count_matching_pixels(pixels, stride, b_clock, is_not_amber);
        let clock_bg = count_matching_pixels(pixels, stride, b_clock, is_amber);
        assert!(
            clock_fg >= 10 && clock_bg >= 15,
            "scale={scale}: expected crisp vector U+F017 clock, got fg={clock_fg}, bg={clock_bg}"
        );

        // 3. U+F07B (row 1 col 0): closed folder renders crisp non-background foreground pixels.
        let b_closed_folder = cell_pixel_bounds(&h.app.meta, &h.app.state, 0, 1, scale);
        let closed_fg = count_matching_pixels(pixels, stride, b_closed_folder, is_not_bg);
        assert!(
            closed_fg >= 10,
            "scale={scale}: expected crisp vector U+F07B closed folder, got fg={closed_fg}"
        );
    }
}

#[test]
fn cpui_test_scrollbar_drag_track_click_zero_lag_wheel_and_snapshot_cache() {
    let cfg = AppConfig::default();
    let palette = Arc::new(cfg.theme());
    let tokens = UiTokens::from_palette(&palette);

    let pane_id = PaneId::new();
    let session = TerminalSession::new_headless(80, 20);
    for i in 0..80 {
        session.feed_bytes(format!("scroll line {i:03} — lovelyshell scrollback test\r\n").as_bytes());
    }

    let app = SinglePaneApp {
        meta: make_meta(pane_id, 401, true),
        session,
        state: TerminalViewState::new(),
        tokens,
        palette,
        paint_job: None,
        actions: Vec::new(),
        input_blocked: false,
        wallpaper: None,
        pending_font_swap: None,
        last_font_swap_ok: None,
    };

    let width = 800u32;
    let height = 440u32;
    let setup = Setup::new()
        .size(width, height)
        .theme(tokens.to_cpui_theme())
        .fonts(build_font_set())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h.frame();

    let initial_snap = Arc::clone(&h.app.paint_job.as_ref().unwrap().snapshot);
    let history = initial_snap.history_size;
    assert!(history >= 40, "expected >=40 scrollback lines, got {history}");
    assert_eq!(initial_snap.display_offset, 0);

    // 1. Snapshot revision cache: moving pointer across terminal without session changes
    //    must reuse the exact same cached `Arc<TerminalSnapshot>` (`Arc::ptr_eq`).
    h.move_to((260.0, 200.0));
    h.frame();
    let after_move_snap = Arc::clone(&h.app.paint_job.as_ref().unwrap().snapshot);
    assert!(
        Arc::ptr_eq(&initial_snap, &after_move_snap),
        "pointer movement without session revision change must reuse cached Arc<TerminalSnapshot>"
    );

    // 2. Scrollbar thumb drag: grab bottom thumb and drag upward (leaving the 14px strip
    //    horizontally!) -> jumps smoothly to top (`history_size`) with ZERO text selection!
    let pane_rect = Rect::new(0.0, 0.0, width as f32, height as f32);
    let sb = compute_scrollbar_geometry(pane_rect, history, initial_snap.rows, 0)
        .expect("scrollbar geometry active");
    let thumb_cx = sb.hit_rect.x + sb.hit_rect.w * 0.5;
    let thumb_cy = sb.thumb_y + sb.thumb_h * 0.5;

    h.app.actions.clear();
    h.move_to((thumb_cx, thumb_cy));
    assert!(h.app.state.scrollbar_hovered, "hovering scrollbar strip must highlight thumb");
    h.drag_at((thumb_cx, thumb_cy), (thumb_cx - 140.0, 4.0));
    assert!(!h.app.state.scrollbar_dragging, "release must end scrollbar drag");
    assert_eq!(
        h.app.session.snapshot().display_offset,
        history,
        "dragging thumb to top must reach history_size"
    );
    assert_eq!(
        h.app.paint_job.as_ref().unwrap().snapshot.display_offset,
        history,
        "paint_job snapshot must reflect scrolled offset on the exact same frame"
    );
    assert!(
        !h.app
            .actions
            .iter()
            .any(|a| matches!(a, TerminalPaneAction::StartSelection { .. })),
        "dragging scrollbar thumb must NEVER start text selection"
    );

    // Drag thumb back down to the bottom (again horizontally outside the 14px strip).
    let sb_top = compute_scrollbar_geometry(pane_rect, history, initial_snap.rows, history)
        .expect("top scrollbar geometry");
    let top_thumb_cy = sb_top.thumb_y + sb_top.thumb_h * 0.5;
    h.drag_at((thumb_cx, top_thumb_cy), (thumb_cx - 120.0, height as f32 - 4.0));
    assert_eq!(
        h.app.session.snapshot().display_offset,
        0,
        "dragging thumb back down must return to live bottom (0)"
    );

    // 3. Scrollbar track click: click near top of scrollbar track -> jumps toward top of history!
    h.click_at((thumb_cx, sb.track_y + 6.0));
    let after_track = h.app.session.snapshot().display_offset;
    assert!(
        after_track > history * 3 / 4,
        "clicking near top of track must jump near history_size ({after_track}/{history})"
    );
    h.app.session.scroll_to_display_offset(0);
    h.frame();

    // 4. Zero-lag wheel scroll & multi-notch speed:
    //    (a) Pure helper verifies proportional scaling for 1 notch vs 4 notches.
    let mut acc = 0.0;
    let one_notch = compute_wheel_lines_down(-54.0, true, 21.0, &mut acc);
    let four_notches = compute_wheel_lines_down(-216.0, true, 21.0, &mut acc);
    assert_eq!(one_notch, -3, "1 Windows wheel notch should scroll 3 lines");
    assert!(
        four_notches <= -10,
        "4 fast wheel notches must scale proportionally (>3 lines), got {four_notches}"
    );

    //    (b) Live harness wheel scroll updates both session and paint_job in the SAME frame
    //        and emits NO duplicate `ScrollDelta` action.
    h.app.actions.clear();
    h.move_to((260.0, 200.0));
    h.scroll_at((260.0, 200.0), 0.0, -180.0);
    let scrolled_offset = h.app.session.snapshot().display_offset;
    assert!(
        scrolled_offset >= 6,
        "fast multi-line wheel scroll must advance >3 lines immediately, got {scrolled_offset}"
    );
    assert_eq!(
        h.app.paint_job.as_ref().unwrap().snapshot.display_offset,
        scrolled_offset,
        "paint_job must already hold the newly scrolled snapshot on the same frame"
    );
    assert!(
        !h.app
            .actions
            .iter()
            .any(|a| matches!(a, TerminalPaneAction::ScrollDelta { .. })),
        "synchronous scroll must not emit duplicate ScrollDelta action"
    );

    // 5. 1-pass pre-tinted opaque wallpaper fast-path (`tint.a == 0.0`, full coverage) renders cleanly!
    h.app.wallpaper = Some(make_gradient_wallpaper(
        width,
        height,
        (0.0, 0.0),
        1.0,
        cpui::Color::hex(0x000000).alpha(0.0),
        10,
    ));
    h.frame();
    let px_a = pixel_rgb(&h.snapshot().pixels, width as usize, 60, 300);
    let px_b = pixel_rgb(&h.snapshot().pixels, width as usize, 600, 300);
    assert_ne!(
        px_a, px_b,
        "1-pass opaque pre-tinted wallpaper fast-path must blit gradient cleanly"
    );
}

#[test]
fn cpui_test_tui_box_block_braille_undercurl_osc8_and_alt_mouse() {
    let cfg = AppConfig::default();
    let palette = Arc::new(cfg.theme());
    let tokens = UiTokens::from_palette(&palette);
    let pane_id = PaneId::new();
    let session = TerminalSession::new_headless_with_options(
        pane_id,
        80,
        24,
        SessionOptions {
            theme: (*palette).clone(),
            ..SessionOptions::default()
        },
        None,
    );

    // Row 0..2: seamless rounded & double boxes (`line_height = 1.28`)
    // Row 3: Block Elements (`▁▂▃▄▅▆▇█` + shades `░▒▓` + quadrants `▖▗▘▙`)
    // Row 4: Braille Patterns (`⠀⠁⠃⠇⠏⠟⠿⡿⣿`)
    // Row 5: Red UNDERCURL (`4:3`)
    // Row 6: Amber DOTTED (`4:4`)
    // Row 7: Blue DASHED (`4:5`)
    // Row 8: OSC 8 safe link (`https://github.com/Tokeii0/LovelyShell`) + unsafe (`javascript:alert(1)`)
    let stream = concat!(
        "╭────╮ ╔════╗\r\n",
        "│ OK │ ║ 2X ║\r\n",
        "╰────╯ ╚════╝\r\n",
        "▁▂▃▄▅▆▇█ ░▒▓ ▖▗▘▙\r\n",
        "⠀⠁⠃⠇⠏⠟⠿⡿⣿\r\n",
        "\x1b[4:3;58:2::248:113:113merr_undercurl\x1b[0m\r\n",
        "\x1b[4:4;58:2::251:191:36mwarn_dotted__\x1b[0m\r\n",
        "\x1b[4:5;58:2::96:165:250mhint_dashed__\x1b[0m\r\n",
        "\x1b]8;;https://github.com/Tokeii0/LovelyShell\x07LovelyShell 文档\x1b]8;;\x07 ",
        "\x1b]8;;javascript:alert(1)\x07unsafe\x1b]8;;\x07\r\n",
    );
    session.feed_bytes(stream.as_bytes());

    let app = SinglePaneApp {
        meta: make_meta(pane_id, 95, true),
        session,
        state: TerminalViewState::new(),
        tokens,
        palette: Arc::clone(&palette),
        paint_job: None,
        actions: Vec::new(),
        input_blocked: false,
        wallpaper: None,
        pending_font_swap: None,
        last_font_swap_ok: None,
    };

    let width = 800u32;
    let height = 520u32;
    let setup = Setup::new()
        .size(width, height)
        .theme(tokens.to_cpui_theme())
        .fonts(build_font_set())
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h.frame();

    let cell_w = h.app.state.cell_w;
    let line_h = h.app.state.cell_h;
    let grid_x = h.app.meta.padding_x + lovely_ui::terminal_view::GUTTER_WIDTH;
    let grid_y = h.app.meta.padding_y;
    let bg_rgb = (
        palette.terminal_bg.r,
        palette.terminal_bg.g,
        palette.terminal_bg.b,
    );

    // 1. Seamless vertical box-drawing continuity between row 0 (`╭` bottom tail) & row 1 (`│`)
    //    even with `line_height = 1.28`: check the exact boundary pixels at y = grid_y + line_h!
    let seam_y = (grid_y + line_h).round() as usize;
    let col0_x0 = grid_x.floor() as usize;
    let col0_x1 = (grid_x + cell_w).ceil() as usize;
    let row0_bot_lit = (col0_x0..col0_x1).any(|x| {
        pixel_rgb(&h.snapshot().pixels, width as usize, x, seam_y.saturating_sub(1)) != bg_rgb
    });
    let row1_top_lit = (col0_x0..col0_x1)
        .any(|x| pixel_rgb(&h.snapshot().pixels, width as usize, x, seam_y) != bg_rgb);
    assert!(
        row0_bot_lit && row1_top_lit,
        "vertical box-drawing join across line_height=1.28 must have zero gap pixels"
    );

    // 2. Braille `⠀` (col 0) is empty while `⣿` (col 8) renders crisp foreground dots.
    let braille_y0 = (grid_y + 4.0 * line_h).floor() as usize;
    let braille_y1 = (grid_y + 5.0 * line_h).ceil() as usize;
    let count_lit = |col: usize| -> usize {
        let cx0 = (grid_x + col as f32 * cell_w).floor() as usize;
        let cx1 = (grid_x + (col + 1) as f32 * cell_w).ceil() as usize;
        let mut n = 0;
        for y in braille_y0..braille_y1 {
            for x in cx0..cx1 {
                if pixel_rgb(&h.snapshot().pixels, width as usize, x, y) != bg_rgb {
                    n += 1;
                }
            }
        }
        n
    };
    assert_eq!(count_lit(0), 0, "empty Braille U+2800 must draw zero foreground pixels");
    assert!(
        count_lit(8) >= 16,
        "full 8-dot Braille U+28FF must draw crisp dot matrix pixels"
    );

    // 3. UNDERCURL (row 5), DOTTED (row 6), and DASHED (row 7) render distinct SGR 58 colored bands.
    let underline_band = |row: usize| -> Vec<(u8, u8, u8)> {
        let uy0 = (grid_y + row as f32 * line_h + h.app.state.baseline_offset + 1.0).floor() as usize;
        let uy1 = (grid_y + (row + 1) as f32 * line_h).ceil() as usize;
        let ux0 = grid_x.floor() as usize;
        let ux1 = (grid_x + 12.0 * cell_w).ceil() as usize;
        let mut out = Vec::new();
        for y in uy0..uy1 {
            for x in ux0..ux1 {
                out.push(pixel_rgb(&h.snapshot().pixels, width as usize, x, y));
            }
        }
        out
    };
    let undercurl_px = underline_band(5);
    let dotted_px = underline_band(6);
    let dashed_px = underline_band(7);
    assert!(
        undercurl_px.iter().any(|&(r, g, b)| r > 180 && g < 150 && b < 150),
        "UNDERCURL must render SGR 58 red wavy underline pixels"
    );
    assert!(
        dotted_px.iter().any(|&(r, g, b)| r > 180 && g > 130 && b < 120),
        "DOTTED must render SGR 58 amber dotted underline pixels"
    );
    assert!(
        dashed_px.iter().any(|&(r, _g, b)| b > 180 && r < 140),
        "DASHED must render SGR 58 blue dashed underline pixels"
    );
    assert_ne!(
        dotted_px.iter().filter(|&&p| p != bg_rgb).count(),
        dashed_px.iter().filter(|&&p| p != bg_rgb).count(),
        "DOTTED and DASHED underlines must have distinct coverage densities"
    );

    // 4. OSC 8 safe hyperlink detection & rejection of unsafe `javascript:` scheme.
    let snap = h.app.session.snapshot();
    let osc8 = detect_osc8_link_at(&snap, 8, 2).expect("safe OSC 8 hyperlink detected");
    assert_eq!(osc8.start_col, 0);
    assert_eq!(osc8.raw_text, "LovelyShell 文档");
    assert_eq!(
        osc8.target,
        lovely_term::LinkTarget::Url("https://github.com/Tokeii0/LovelyShell".into())
    );
    let unsafe_col = osc8.end_col + 2;
    assert!(
        detect_osc8_link_at(&snap, 8, unsafe_col).is_none(),
        "unsafe javascript: OSC 8 URI must be rejected"
    );

    // 5. Mouse Alt modifier bit (8) forwarded cleanly in SGR 1006 mouse mode.
    h.app.session.feed_bytes(b"\x1b[?1000;1006h");
    h.frame();
    h.app.actions.clear();
    h.app.state.test_alt_override = true;
    h.click_at((grid_x + cell_w * 2.5, grid_y + line_h * 1.5));
    h.app.state.test_alt_override = false;
    let alt_press = h.app.actions.iter().any(|a| match a {
        TerminalPaneAction::SendBytes { bytes, .. } => {
            std::str::from_utf8(bytes).is_ok_and(|s| s.starts_with("\x1b[<8;"))
        }
        _ => false,
    });
    assert!(
        alt_press,
        "Alt+Click in SGR 1006 mouse mode must set Alt bit (8 -> CSI <8;...M)"
    );
}
