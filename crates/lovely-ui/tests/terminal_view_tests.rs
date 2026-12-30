//! Headless `cpui-test` render & interaction tests for `terminal_view` and `split_view`.

use std::collections::HashMap;

use cpui::{App, Frame, Key, Rect, Shortcut, Ui};
use cpui_test::{Harness, Setup};
use lovely_config::{AppConfig, CursorStyle, ThemePalette, default_log_highlight_rules};
use lovely_term::{
    PaneId, SessionOptions, SplitAxis, SplitNode, TerminalSession,
};
use lovely_ui::model::{SplitViewAction, TerminalPaneAction, TerminalPaneMeta};
use lovely_ui::split_view::{SplitDragState, render_split_tree};
use lovely_ui::terminal_view::{
    PanePaintJob, TerminalViewState, paint_terminal_pane, render_terminal_pane_slot,
};
use lovely_ui::theme_bridge::{UiTokens, build_font_set};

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
}

impl App for SinglePaneApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        let (acts, job) = render_terminal_pane_slot(
            ui,
            &self.meta,
            &self.session,
            &mut self.state,
            &self.tokens,
            &self.palette,
            CursorStyle::Bar,
            self.input_blocked,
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
}

impl App for SplitTreeApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.tokens.to_cpui_theme());
        let res = render_split_tree(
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
        );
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
