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
    PanePaintJob, TerminalViewState, WallpaperBackdrop, paint_terminal_pane,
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
    palette: ThemePalette,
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
    let palette = cfg.theme();
    let tokens = UiTokens::from_palette(&palette);

    let pane_id = PaneId::new();
    let opts = SessionOptions {
        log_highlights: default_log_highlight_rules(),
        log_highlight_enabled: true,
        theme: palette.clone(),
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
    palette: ThemePalette,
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
    let palette = cfg.theme();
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
    let palette = lovely_config::resolve_theme("mist-frost");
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
    let palette = cfg.theme();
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
    let palette = cfg.theme();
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
