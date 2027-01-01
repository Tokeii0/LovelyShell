//! Comprehensive unit & live Windows ConPTY integration tests for `lovely-term`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lovely_config::{
    PromptConfig, PromptStyle, ShellKind, ShellProfile, default_log_highlight_rules,
};
use lovely_term::{
    BASH_INIT_SCRIPT, ClosePaneResult, FocusDirection, GutterCommandStatus, InputModifiers,
    KeypadKey, LeafPersistInfo, LinkTarget, LogHighlighter, MouseAction, MouseButton, OscEvent,
    OscInterceptor, PTY_SIGNAL_RESIZE_WINDOW, PTY_SIGNAL_SHOWHIDE_WINDOW, PWSH_INIT_SCRIPT, PaneId,
    RectF, SearchState, SelectionType, SessionOptions, Side, SplitAxis, SplitNode, SplitterPath,
    TermColor, TermKey, TermModeFlags, TermWakeupEvent, TerminalSession, ZSH_RC_SCRIPT,
    build_cmd_prompt_env, detect_link_at, detect_links_in_line, encode_alternate_scroll,
    encode_focus, encode_key, encode_mouse_sgr, encode_paste, encode_prompt_prefix_hex,
    encode_pty_signal_resize, encode_pty_signal_showhide, parse_osc7_cwd, parse_porcelain_v2,
    prepare_launch_in_dir, prepare_launch_in_dir_with_prompt, query_git_status,
    sync_prompt_env_file_in_dir, truncate_tail_utf8, unescape_osc633_e,
};
#[cfg(windows)]
use lovely_term::{
    AttachedConPtyHandles, ConPtySource, LEGACY_PIPE_FALLBACK_BANNER,
    build_unicode_env_block_from, build_windows_command_line, detect_conpty_source,
};
use uuid::Uuid;

#[test]
fn osc_interceptor_chunk_boundaries_and_cjk_utf8_safety() {
    // Common Chinese characters whose UTF-8 encodings contain 0x9C (`本` E6 9C AC, `机` E6 9C BA,
    // `未` E6 9C AA) and 0x9D (`来` E6 9D A5, `条` E6 9D A1).
    let cjk = "本机未来条件测试";
    assert!(cjk.as_bytes().contains(&0x9C));
    assert!(cjk.as_bytes().contains(&0x9D));

    let stream = format!(
        "{cjk}\x1b]0;WindowTitle\x07\
         \x1b]7;file://MYPC/C:/Users/my%20dir/%E9%A1%B9%E7%9B%AE\x07\
         \x1b]133;A\x07PS> \x1b]133;B\x07\
         \x1b]633;E;echo a\\x3bb\\\\c\x1b\\\
         \x1b]133;C\x07output {cjk}\r\n\
         \x1b]133;D;42\x1b\\"
    );

    // Whole-buffer run
    let mut whole_bytes = Vec::new();
    let mut whole_events = Vec::new();
    let mut whole_parser = OscInterceptor::new();
    whole_parser.feed(
        stream.as_bytes(),
        |b| whole_bytes.extend_from_slice(b),
        |e| whole_events.push(e),
    );

    // Worst-case 1-byte-at-a-time chunk boundary run
    let mut byte_bytes = Vec::new();
    let mut byte_events = Vec::new();
    let mut byte_parser = OscInterceptor::new();
    for b in stream.as_bytes() {
        byte_parser.feed(
            std::slice::from_ref(b),
            |s| byte_bytes.extend_from_slice(s),
            |e| byte_events.push(e),
        );
    }

    assert_eq!(whole_bytes, byte_bytes);
    assert_eq!(whole_events, byte_events);

    let passthrough = String::from_utf8(whole_bytes).expect("valid UTF-8 passthrough");
    assert!(passthrough.contains(cjk));
    assert!(passthrough.contains("\x1b]0;WindowTitle\x07"));
    assert!(passthrough.contains("PS> "));
    assert!(passthrough.contains(&format!("output {cjk}\r\n")));

    assert_eq!(
        whole_events,
        vec![
            OscEvent::Cwd(r"C:\Users\my dir\项目".to_string()),
            OscEvent::PromptStart,
            OscEvent::PromptEnd,
            OscEvent::CommandLine(r"echo a;b\c".to_string()),
            OscEvent::CommandStart,
            OscEvent::CommandEnd {
                exit_code: Some(42)
            },
        ]
    );
}

#[test]
fn osc7_and_osc633_helpers() {
    assert_eq!(
        parse_osc7_cwd("file://HOST/E:/LovelyShell/").as_deref(),
        Some(r"E:\LovelyShell")
    );
    assert_eq!(
        parse_osc7_cwd("file:///c:/").as_deref(),
        Some(r"C:\")
    );
    assert_eq!(
        parse_osc7_cwd("file://ubuntu/home/user/my%20repo/").as_deref(),
        Some("/home/user/my repo")
    );
    assert_eq!(parse_osc7_cwd("中文中文中文"), None);
    assert_eq!(
        unescape_osc633_e(r"git commit -m \x22hi\x3b\\n\x22"),
        "git commit -m \"hi;\\n\""
    );

    let chinese = "中文输出日志".repeat(20);
    let truncated = truncate_tail_utf8(&chinese, 17);
    assert!(truncated.len() <= 17);
    assert!(chinese.ends_with(&truncated));
}

#[test]
fn headless_session_osc133_tracking_scrollback_gutter_and_alt_screen() {
    let session = TerminalSession::new_headless(80, 6);

    // Command 1 (exit 0)
    session.feed_bytes(
        b"\x1b]7;file://PC/E:/LovelyShell\x07\
          \x1b]133;A\x07PS> \x1b]133;B\x07echo hello\r\n\
          \x1b]133;C\x07hello line 1\r\nhello line 2\r\n\
          \x1b]133;D;0\x07",
    );

    // Command 2 (exit 1, pushes Command 1 into scrollback on a 6-row screen)
    session.feed_bytes(
        b"\x1b]133;A\x07PS> \x1b]133;B\x07\x1b]633;E;cargo test\x07cargo test\r\n\
          \x1b]133;C\x07line A\r\nline B\r\nline C\r\nline D\r\nERR failed\r\n\
          \x1b]133;D;1\x07\
          \x1b]133;A\x07PS> \x1b]133;B\x07",
    );

    assert_eq!(session.cwd().as_deref(), Some(r"E:\LovelyShell"));
    assert!(session.shell_integration_active());

    let records = session.command_records();
    assert_eq!(records.len(), 3);

    assert_eq!(records[0].command_text, "echo hello");
    assert_eq!(records[0].exit_code, Some(0));
    assert!(!records[0].running);
    assert!(records[0].output_text.contains("hello line 1"));
    assert!(records[0].output_text.contains("hello line 2"));

    assert_eq!(records[1].command_text, "cargo test");
    assert_eq!(records[1].exit_code, Some(1));
    assert!(records[1].output_text.contains("ERR failed"));
    assert_eq!(
        session.copy_command_output(records[1].id).as_deref(),
        Some(records[1].output_text.as_str())
    );

    // Jump up to previous command in scrollback
    assert!(session.jump_to_prev_command());
    let snap_scrolled = session.snapshot();
    assert!(snap_scrolled.display_offset > 0);
    assert!(!snap_scrolled.gutter_marks.is_empty());

    // Jump back down
    assert!(session.jump_to_next_command());

    // Scroll up 1 line so Command 2's prompt (at Line(-1) on a 6-row screen) is at viewport row 0
    session.scroll_to_bottom();
    session.scroll_display(1);
    let snap_primary = session.snapshot();
    assert!(!snap_primary.mode.alt_screen);
    assert!(snap_primary.gutter_marks.iter().any(|m| {
        m.command_id == records[1].id
            && m.viewport_row == 0
            && m.status == GutterCommandStatus::Failed(1)
    }));
    session.scroll_to_bottom();

    // Enter alt-screen (TUI): gutter marks must vanish cleanly
    session.feed_bytes(b"\x1b[?1049hTUI Screen");
    let snap_alt = session.snapshot();
    assert!(snap_alt.mode.alt_screen);
    assert!(snap_alt.gutter_marks.is_empty());

    // Leave alt-screen
    session.feed_bytes(b"\x1b[?1049l");
    assert!(!session.is_alt_screen());
}

#[test]
fn saturated_scrollback_anchor_keeps_command_positions_accurate() {
    let opts = SessionOptions {
        scrollback_lines: 10,
        ..SessionOptions::default()
    };
    let session = TerminalSession::new_headless_with_options(PaneId::new(), 40, 5, opts, None);

    // Overflow the 10-line scrollback buffer significantly.
    for i in 0..25 {
        session.feed_bytes(format!("filler row {i:02}\r\n").as_bytes());
    }

    // Now run an OSC 133 command while scrollback is completely saturated.
    session.feed_bytes(
        b"\x1b]133;A\x07$ \x1b]133;B\x07\x1b]633;E;ls\x07ls\r\n\
          \x1b]133;C\x07alpha.rs\r\nbeta.rs\r\n\
          \x1b]133;D;0\x07",
    );

    let rec = session.last_finished_command().expect("finished record");
    assert_eq!(rec.command_text, "ls");
    assert_eq!(rec.exit_code, Some(0));
    assert!(rec.output_text.contains("alpha.rs"));
    assert!(rec.output_text.contains("beta.rs"));

    // Scroll 2 more lines while saturated (pushes `$ ls` to Line(-1) on a 5-row screen).
    // Scroll up 1 line and verify the gutter mark shifted to exact viewport row 0!
    session.feed_bytes(b"extra1\r\nextra2\r\n");
    session.scroll_display(1);
    let snap = session.snapshot();
    assert!(snap
        .gutter_marks
        .iter()
        .any(|m| m.command_id == rec.id && m.viewport_row == 0));
}

#[test]
fn search_overrides_smart_case_and_supports_regex_and_navigation() {
    let session = TerminalSession::new_headless(60, 8);
    session.feed_bytes(b"Alpha beta ALPHA\r\nerror 404\r\nERROR 500\r\n");

    // Case-insensitive search even though query contains uppercase `ALPHA`
    session.set_search("ALPHA", false, false);
    let (cur, total, err, label) = session.search_status();
    assert!(err.is_none());
    assert_eq!(total, 2);
    assert_eq!(cur, Some(1));
    assert_eq!(label, "2/2");

    // Case-sensitive search even though query is all lowercase `error`
    session.set_search("error", false, true);
    let (_, total, _, _) = session.search_status();
    assert_eq!(total, 1);

    // Regex search matching both 404 & 500
    session.set_search(r"\b[45]\d{2}\b", true, false);
    let (_, total, err, _) = session.search_status();
    assert!(err.is_none());
    assert_eq!(total, 2);

    let m1 = session.search_next().expect("wrap to first");
    let m2 = session.search_next().expect("move to second");
    assert_ne!(m1, m2);
    let m_back = session.search_prev().expect("back to first");
    assert_eq!(m_back, m1);

    // Snapshot flags search cells properly
    let snap = session.snapshot();
    let matched_cells = snap.cells.iter().filter(|c| c.search_match).count();
    let current_cells = snap.cells.iter().filter(|c| c.search_current).count();
    assert_eq!(matched_cells, 6); // "404" (3) + "500" (3)
    assert_eq!(current_cells, 3);

    // Invalid regex records error gracefully
    session.set_search("[unclosed", true, false);
    let (_, total, err, _) = session.search_status();
    assert_eq!(total, 0);
    assert!(err.is_some());

    // Direct SearchState sanity check
    let mut s = SearchState::new();
    s.query = "abc".into();
    s.case_sensitive = true;
    assert_eq!(s.effective_pattern(), "(?-i)abc");
    s.case_sensitive = false;
    assert_eq!(s.effective_pattern(), "(?i)abc");
}

#[test]
fn log_highlighter_colors_cjk_lines_and_pauses_on_alt_screen() {
    let rules = default_log_highlight_rules();
    let hl = LogHighlighter::new(&rules);
    assert!(!hl.is_empty());

    // CJK prefix ("中文 " = 2 + 2 + 1 = 5 display columns) before "ERROR"
    let spans = hl.highlight_line("中文 ERROR 2026-12-30T12:00:00Z 127.0.0.1:8080");
    assert!(spans.iter().any(|s| s.start_col == 5 && s.end_col == 10 && s.style.bold));
    assert!(spans.len() >= 3); // ERROR, timestamp, IPv4

    // Integrated into TerminalSession snapshot
    let opts = SessionOptions {
        log_highlights: rules,
        log_highlight_enabled: true,
        ..SessionOptions::default()
    };
    let session = TerminalSession::new_headless_with_options(PaneId::new(), 60, 4, opts, None);
    session.feed_bytes("中文 ERROR 失败\r\n".as_bytes());
    let snap = session.snapshot();
    assert!(snap.cell(0, 5).unwrap().highlight.is_some()); // 'E'
    assert!(snap.cell(0, 9).unwrap().highlight.is_some()); // 'R'
    assert!(snap.cell(0, 0).unwrap().highlight.is_none()); // '中'

    // Alt-screen MUST disable log highlights
    session.feed_bytes(b"\x1b[?1049hERROR inside vim");
    let alt_snap = session.snapshot();
    assert!(alt_snap.mode.alt_screen);
    assert!(alt_snap.cells.iter().all(|c| c.highlight.is_none()));
}

#[test]
fn scroll_to_display_offset_and_boundary_noops_avoid_spurious_revision_bumps() {
    let session = TerminalSession::new_headless(40, 5);
    for i in 0..25 {
        session.feed_bytes(format!("line {i:02}\r\n").as_bytes());
    }

    let snap = session.snapshot();
    let history = snap.history_size;
    assert!(history >= 15, "expected substantial scrollback, got {history}");
    assert_eq!(snap.display_offset, 0);

    // At bottom (offset 0), scrolling down or jumping to 0 must be a no-op with no revision bump.
    let rev0 = session.revision();
    assert!(!session.scroll_display(0));
    assert!(!session.scroll_display(-3));
    assert!(!session.scroll_to_display_offset(0));
    assert_eq!(session.revision(), rev0);

    // Jump into the middle of scrollback.
    assert!(session.scroll_to_display_offset(7));
    let rev1 = session.revision();
    assert!(rev1 > rev0);
    assert_eq!(session.snapshot().display_offset, 7);

    // Calling again with same offset is a no-op.
    assert!(!session.scroll_to_display_offset(7));
    assert_eq!(session.revision(), rev1);

    // Clamping above `history_size` lands exactly at `history_size` (top).
    assert!(session.scroll_to_display_offset(history + 999));
    let rev2 = session.revision();
    assert!(rev2 > rev1);
    assert_eq!(session.snapshot().display_offset, history);

    // Scrolling further up past top returns `false` without bumping revision.
    assert!(!session.scroll_display(5));
    assert!(!session.scroll_to_display_offset(history + 50));
    assert_eq!(session.revision(), rev2);

    // Jump directly back to bottom (0).
    assert!(session.scroll_to_display_offset(0));
    assert_eq!(session.snapshot().display_offset, 0);
}

#[test]
fn log_highlighter_scratch_buffer_blank_rows_and_prefilter_equivalence() {
    let mut rules = default_log_highlight_rules();
    // Add a custom arbitrary regex rule (non-prefilterable) + a plain-literal custom rule
    // to verify zero false negatives across both pre-filtered and fallback rules.
    rules.push(lovely_config::LogHighlightRule {
        id: "custom-bracket".into(),
        name: "方括号标签".into(),
        pattern: r"\[[A-Z]{2,4}\]".into(),
        enabled: true,
        fg: Some("#C678DD".into()),
        bg: None,
        bold: false,
        whole_line: false,
    });
    rules.push(lovely_config::LogHighlightRule {
        id: "custom-literal".into(),
        name: "超时".into(),
        pattern: r"(?i)timeout".into(),
        enabled: true,
        fg: Some("#FF9E64".into()),
        bg: None,
        bold: true,
        whole_line: false,
    });

    let hl = LogHighlighter::new(&rules);
    let make_row = |s: &str, width: usize| -> Vec<lovely_term::RenderCell> {
        let mut cells = vec![lovely_term::RenderCell::default(); width];
        for (i, ch) in s.chars().enumerate().take(width) {
            cells[i].c = ch;
        }
        cells
    };

    let sample_rows = [
        "",
        "     \t   ",
        "plain shell output with no matches at all",
        "2026-12-30T12:34:56Z ERROR HTTP/1.1 503 from 10.0.0.1:443",
        "WARN status=404 [API] Timeout occurred",
        "INFO DEBUG ok trace",
    ];

    let mut line_buf = String::new();
    let mut col_map = Vec::new();
    for &sample in &sample_rows {
        let mut via_alloc = make_row(sample, 80);
        let mut via_scratch = make_row(sample, 80);
        hl.highlight_row_cells(&mut via_alloc);
        hl.highlight_row_cells_with_scratch(&mut via_scratch, &mut line_buf, &mut col_map);
        assert_eq!(
            via_alloc, via_scratch,
            "scratch path must match allocating path bit-for-bit on `{sample}`"
        );
    }

    // Verify blank & plain rows stay completely unhighlighted, while all rule types matched.
    let mut blank = make_row("   ", 40);
    hl.highlight_row_cells_with_scratch(&mut blank, &mut line_buf, &mut col_map);
    assert!(blank.iter().all(|c| c.highlight.is_none()));

    let mut rich = make_row("2026-12-30T12:34:56Z ERROR HTTP/1.1 503 10.0.0.1 [API] Timeout", 80);
    hl.highlight_row_cells_with_scratch(&mut rich, &mut line_buf, &mut col_map);
    assert!(rich[0].highlight.is_some()); // timestamp
    assert!(rich[21].highlight.is_some()); // ERROR
    assert!(rich[27].highlight.is_some()); // HTTP/1.1 503
    assert!(rich[40].highlight.is_some()); // 10.0.0.1
    assert!(rich[49].highlight.is_some()); // [API]
    assert!(rich[55].highlight.is_some()); // Timeout
}

#[test]
fn links_detection_handles_urls_win_paths_wsl_paths_relative_and_cjk() {
    let line = "访问 https://rust-lang.org/learn. 或 E:\\LovelyShell\\src\\main.rs:42:10";
    let links = detect_links_in_line(line, None, None);
    assert_eq!(links.len(), 2);

    // "访问 " = 2 + 2 + 1 = 5 display cols
    assert_eq!(links[0].start_col, 5);
    assert_eq!(
        links[0].target,
        LinkTarget::Url("https://rust-lang.org/learn".to_string())
    );
    assert_eq!(
        links[1].target,
        LinkTarget::FilePath {
            path: r"E:\LovelyShell\src\main.rs".to_string(),
            line: Some(42),
            col: Some(10),
        }
    );

    // Hit test at column inside URL
    let hit = detect_link_at(line, 10, None, None).expect("hit url");
    assert_eq!(hit.target, links[0].target);

    // WSL path + distro mapping
    let wsl_line = "at /home/dev/app/src/lib.rs:99:4";
    let wsl_links = detect_links_in_line(wsl_line, Some("/home/dev/app"), Some("Ubuntu"));
    assert_eq!(wsl_links.len(), 1);
    assert_eq!(
        wsl_links[0].target,
        LinkTarget::WslPath {
            distro: Some("Ubuntu".to_string()),
            path: "/home/dev/app/src/lib.rs".to_string(),
            line: Some(99),
            col: Some(4),
        }
    );
    assert_eq!(
        wsl_links[0].windows_open_target(),
        r"\\wsl.localhost\Ubuntu\home\dev\app\src\lib.rs"
    );

    // MSVC `(line,col)` + relative path
    let rel_line = "  --> crates/lovely-term/src/lib.rs:15:3";
    let rel_links = detect_links_in_line(rel_line, Some(r"E:\LovelyShell"), None);
    assert_eq!(rel_links.len(), 1);
    match &rel_links[0].target {
        LinkTarget::FilePath { path, line, col } => {
            assert!(path.ends_with("lib.rs"));
            assert_eq!(*line, Some(15));
            assert_eq!(*col, Some(3));
        }
        other => panic!("expected FilePath, got {other:?}"),
    }
}

#[test]
fn key_and_mouse_vt_encoding_matches_xterm_spec() {
    let normal = TermModeFlags::default();
    let app = TermModeFlags {
        app_cursor: true,
        ..Default::default()
    };

    // Arrows normal vs APP_CURSOR vs modified
    assert_eq!(encode_key(TermKey::Up, InputModifiers::NONE, normal), Some(b"\x1b[A".to_vec()));
    assert_eq!(encode_key(TermKey::Up, InputModifiers::NONE, app), Some(b"\x1bOA".to_vec()));
    assert_eq!(
        encode_key(
            TermKey::Right,
            InputModifiers { shift: false, ctrl: true, alt: false },
            app
        ),
        Some(b"\x1b[1;5C".to_vec())
    );

    // Home / End / Ins / Del / PgUp / PgDn
    assert_eq!(encode_key(TermKey::Home, InputModifiers::NONE, normal), Some(b"\x1b[H".to_vec()));
    assert_eq!(encode_key(TermKey::End, InputModifiers::NONE, app), Some(b"\x1bOF".to_vec()));
    assert_eq!(encode_key(TermKey::Insert, InputModifiers::NONE, normal), Some(b"\x1b[2~".to_vec()));
    assert_eq!(
        encode_key(
            TermKey::Delete,
            InputModifiers { shift: false, ctrl: true, alt: false },
            normal
        ),
        Some(b"\x1b[3;5~".to_vec())
    );
    assert_eq!(encode_key(TermKey::PageUp, InputModifiers::NONE, normal), Some(b"\x1b[5~".to_vec()));
    assert_eq!(encode_key(TermKey::PageDown, InputModifiers::NONE, normal), Some(b"\x1b[6~".to_vec()));

    // F1..F12 with VT220 gaps
    assert_eq!(encode_key(TermKey::F(1), InputModifiers::NONE, normal), Some(b"\x1bOP".to_vec()));
    assert_eq!(encode_key(TermKey::F(4), InputModifiers::NONE, normal), Some(b"\x1bOS".to_vec()));
    assert_eq!(encode_key(TermKey::F(5), InputModifiers::NONE, normal), Some(b"\x1b[15~".to_vec()));
    assert_eq!(encode_key(TermKey::F(6), InputModifiers::NONE, normal), Some(b"\x1b[17~".to_vec()));
    assert_eq!(encode_key(TermKey::F(10), InputModifiers::NONE, normal), Some(b"\x1b[21~".to_vec()));
    assert_eq!(encode_key(TermKey::F(11), InputModifiers::NONE, normal), Some(b"\x1b[23~".to_vec()));
    assert_eq!(encode_key(TermKey::F(12), InputModifiers::NONE, normal), Some(b"\x1b[24~".to_vec()));

    // Basic editing, Shift+Tab, Ctrl, Alt
    assert_eq!(encode_key(TermKey::Enter, InputModifiers::NONE, normal), Some(b"\r".to_vec()));
    assert_eq!(encode_key(TermKey::Backspace, InputModifiers::NONE, normal), Some(vec![0x7F]));
    assert_eq!(
        encode_key(
            TermKey::Backspace,
            InputModifiers { shift: false, ctrl: true, alt: false },
            normal
        ),
        Some(vec![0x08])
    );
    assert_eq!(
        encode_key(
            TermKey::Tab,
            InputModifiers { shift: true, ctrl: false, alt: false },
            normal
        ),
        Some(b"\x1b[Z".to_vec())
    );
    assert_eq!(
        encode_key(
            TermKey::Char('c'),
            InputModifiers { shift: false, ctrl: true, alt: false },
            normal
        ),
        Some(vec![0x03])
    );
    assert_eq!(
        encode_key(
            TermKey::Char(' '),
            InputModifiers { shift: false, ctrl: true, alt: false },
            normal
        ),
        Some(vec![0x00])
    );
    assert_eq!(
        encode_key(
            TermKey::Char('x'),
            InputModifiers { shift: false, ctrl: false, alt: true },
            normal
        ),
        Some(b"\x1bx".to_vec())
    );

    // Bracketed paste + breakout sanitization
    assert_eq!(
        encode_paste("echo hi\x1b[201~evil\r\n", true),
        b"\x1b[200~echo hievil\r\x1b[201~"
    );
    assert_eq!(encode_paste("a\r\nb\n", false), b"a\rb\r");

    // Focus reporting
    let focus_mode = TermModeFlags {
        focus_in_out: true,
        ..Default::default()
    };
    assert_eq!(encode_focus(true, focus_mode), Some(&b"\x1b[I"[..]));
    assert_eq!(encode_focus(false, focus_mode), Some(&b"\x1b[O"[..]));
    assert_eq!(encode_focus(true, normal), None);

    // SGR 1006 mouse events
    let sgr_mode = TermModeFlags {
        mouse_drag: true,
        sgr_mouse: true,
        ..Default::default()
    };
    assert_eq!(
        encode_mouse_sgr(MouseButton::Left, MouseAction::Press, 10, 5, InputModifiers::NONE, sgr_mode),
        Some(b"\x1b[<0;11;6M".to_vec())
    );
    assert_eq!(
        encode_mouse_sgr(MouseButton::Left, MouseAction::Release, 10, 5, InputModifiers::NONE, sgr_mode),
        Some(b"\x1b[<0;11;6m".to_vec())
    );
    assert_eq!(
        encode_mouse_sgr(MouseButton::Left, MouseAction::Move, 11, 5, InputModifiers::NONE, sgr_mode),
        Some(b"\x1b[<32;12;6M".to_vec())
    );
    assert_eq!(
        encode_mouse_sgr(MouseButton::WheelUp, MouseAction::Press, 0, 0, InputModifiers::NONE, sgr_mode),
        Some(b"\x1b[<64;1;1M".to_vec())
    );
    // Buttonless move ignored in MOUSE_DRAG (1002)
    assert_eq!(
        encode_mouse_sgr(MouseButton::None, MouseAction::Move, 1, 1, InputModifiers::NONE, sgr_mode),
        None
    );

    // Alternate scroll on alt-screen
    let alt_scroll = TermModeFlags {
        alt_screen: true,
        alternate_scroll: true,
        app_cursor: true,
        ..Default::default()
    };
    assert_eq!(encode_alternate_scroll(2, alt_scroll), Some(b"\x1bOA\x1bOA".to_vec()));
    assert_eq!(encode_alternate_scroll(-1, alt_scroll), Some(b"\x1bOB".to_vec()));
}

#[test]
fn shell_integration_prepares_zero_invasive_temp_scripts_with_lf_only_posix() {
    let dir = std::env::temp_dir().join(format!("lovelyshell-test-{}", Uuid::new_v4()));

    // PowerShell 7
    let pwsh = ShellProfile {
        id: "pwsh".into(),
        name: "PowerShell 7".into(),
        shell_kind: ShellKind::Pwsh,
        program: "pwsh.exe".into(),
        args: vec![],
        working_dir: None,
        env: BTreeMap::new(),
        shell_integration: true,
        icon: "terminal".into(),
        wsl_distro: None,
        auto_discovered: true,
    };
    let spec = prepare_launch_in_dir(&pwsh, &dir);
    assert!(spec.integration_injected);
    assert!(spec.args.iter().any(|a| a == "-NoExit"));
    assert!(!spec.args.iter().any(|a| a.eq_ignore_ascii_case("-NoProfile")));
    assert!(!spec.args.iter().any(|a| a.eq_ignore_ascii_case("-ExecutionPolicy")));
    assert!(dir.join("pwsh.ps1").is_file());

    // Git Bash
    let git_bash = ShellProfile {
        shell_kind: ShellKind::GitBash,
        program: r"C:\Program Files\Git\bin\bash.exe".into(),
        args: vec!["--login".into()],
        ..pwsh.clone()
    };
    let bash_spec = prepare_launch_in_dir(&git_bash, &dir);
    assert!(bash_spec.integration_injected);
    assert!(!bash_spec.args.iter().any(|a| a == "--login"));
    assert!(bash_spec.args.iter().any(|a| a == "--init-file"));
    let bash_bytes = std::fs::read(dir.join("bash.sh")).expect("bash.sh written");
    assert!(!bash_bytes.contains(&b'\r'), "bash.sh must use LF-only line endings");

    // WSL2 (bash & zsh)
    let wsl = ShellProfile {
        shell_kind: ShellKind::Wsl,
        program: "wsl.exe".into(),
        wsl_distro: Some("Ubuntu".into()),
        ..pwsh.clone()
    };
    let wsl_spec = prepare_launch_in_dir(&wsl, &dir);
    assert!(wsl_spec.integration_injected);
    assert_eq!(wsl_spec.env.get("WSL_UTF8").map(String::as_str), Some("1"));
    assert!(
        wsl_spec
            .env
            .get("WSLENV")
            .is_some_and(|v| v.contains("LOVELYSHELL_INIT_DIR/p"))
    );
    assert!(wsl_spec.args.windows(2).any(|w| w == ["-d", "Ubuntu"]));
    let zshrc_bytes = std::fs::read(dir.join("zsh").join(".zshrc")).expect(".zshrc written");
    assert!(!zshrc_bytes.contains(&b'\r'), ".zshrc must use LF-only line endings");

    // CMD fallback
    let cmd = ShellProfile {
        shell_kind: ShellKind::Cmd,
        program: "cmd.exe".into(),
        ..pwsh.clone()
    };
    let cmd_spec = prepare_launch_in_dir(&cmd, &dir);
    assert!(!cmd_spec.integration_injected);
    assert!(cmd_spec.args.is_empty());

    // Per-profile toggle off
    let disabled = ShellProfile {
        shell_integration: false,
        ..pwsh
    };
    assert!(!prepare_launch_in_dir(&disabled, &dir).integration_injected);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn git_porcelain_v2_parsing_and_repo_query() {
    let sample = "\
# branch.oid 1234567890abcdef
# branch.head main
# branch.upstream origin/main
# branch.ab +2 -1
1 M. N... 100644 100644 100644 a b src/lib.rs
1 .M N... 100644 100644 100644 a b src/main.rs
? untracked.txt
";
    let info = parse_porcelain_v2(sample).expect("parsed git status");
    assert_eq!(info.branch, "main");
    assert!(info.dirty);
    assert_eq!(info.staged, 1);
    assert_eq!(info.unstaged, 1);
    assert_eq!(info.untracked, 1);
    assert_eq!(info.ahead, 2);
    assert_eq!(info.behind, 1);
    assert_eq!(info.badge(), "main * ↑2 ↓1");

    let detached = "# branch.oid abcdef1234567890\n# branch.head (detached)\n";
    let det = parse_porcelain_v2(detached).expect("detached");
    assert_eq!(det.branch, "@abcdef1");
    assert!(!det.dirty);
    assert_eq!(det.badge(), "@abcdef1");

    // Live query on workspace repo with CREATE_NO_WINDOW
    let repo_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let live = query_git_status(repo_dir).expect("workspace is a git repo");
    assert!(!live.branch.is_empty());
}

#[test]
fn split_tree_layout_navigation_close_and_state_roundtrip() {
    let p1 = PaneId::new();
    let p2 = PaneId::new();
    let p3 = PaneId::new();

    let mut root = SplitNode::leaf(p1);
    assert!(root.split_pane(p1, SplitAxis::Horizontal, p2));
    assert!(root.split_pane(p2, SplitAxis::Vertical, p3));
    assert_eq!(root.pane_count(), 3);
    assert_eq!(root.pane_ids(), vec![p1, p2, p3]);

    // Clamped ratio update + NaN guard on root splitter
    assert!(root.set_ratio(&SplitterPath(vec![]), f32::NAN));
    let nan_layout = root.layout(RectF::new(0.0, 0.0, 1004.0, 604.0), 4.0);
    assert!((nan_layout.panes[0].1.width - 500.0).abs() <= 1.0);

    assert!(root.set_ratio(&SplitterPath(vec![]), 0.99));
    let bounds = RectF::new(0.0, 0.0, 1004.0, 604.0);
    let layout = root.layout(bounds, 4.0);
    assert_eq!(layout.panes.len(), 3);
    assert_eq!(layout.splitters.len(), 2);
    // Clamped to MAX_SPLIT_RATIO = 0.85 -> 850px
    assert!((layout.panes[0].1.width - 850.0).abs() <= 1.0);

    // Reset to 0.5 and verify geometric neighbor navigation
    assert!(root.set_ratio(&SplitterPath(vec![]), 0.5));
    assert_eq!(root.neighbor_in_direction(p1, FocusDirection::Right, bounds, 4.0), Some(p2));
    assert_eq!(root.neighbor_in_direction(p2, FocusDirection::Left, bounds, 4.0), Some(p1));
    assert_eq!(root.neighbor_in_direction(p2, FocusDirection::Down, bounds, 4.0), Some(p3));
    assert_eq!(root.neighbor_in_direction(p3, FocusDirection::Up, bounds, 4.0), Some(p2));
    assert_eq!(root.neighbor_in_direction(p1, FocusDirection::Left, bounds, 4.0), None);

    // Persist to lovely_config::SplitNodeState and restore
    let state = root.to_state(&|id| LeafPersistInfo {
        profile_id: format!("prof-{}", id.0),
        cwd: Some(r"E:\LovelyShell".into()),
        title: Some("sh".into()),
    });
    let mut restored_leaves = Vec::new();
    let restored = SplitNode::from_state(&state, &mut |id, prof, cwd, title| {
        restored_leaves.push((id, prof.to_string(), cwd.map(str::to_string), title.map(str::to_string)));
    });
    assert_eq!(restored, root);
    assert_eq!(restored_leaves.len(), 3);

    // Close panes cleanly
    assert_eq!(
        root.close_pane(p2),
        ClosePaneResult::Closed { replacement_focus: p3 }
    );
    assert_eq!(root.pane_ids(), vec![p1, p3]);
    assert_eq!(
        root.close_pane(p3),
        ClosePaneResult::Closed { replacement_focus: p1 }
    );
    assert_eq!(root.close_pane(p1), ClosePaneResult::ClosedLastPane);
}

#[test]
fn selection_and_paste_work_on_headless_session() {
    let session = TerminalSession::new_headless(40, 4);
    session.feed_bytes(b"hello world from lovelyshell\r\n");

    session.start_selection(0, 6, SelectionType::Simple, Side::Left);
    session.update_selection(0, 10, Side::Right);
    assert_eq!(session.selection_to_string().as_deref(), Some("world"));

    // Enable bracketed paste and verify send_paste wraps output
    session.feed_bytes(b"\x1b[?2004h");
    session.send_paste("abc\r\ndef");
    assert_eq!(
        session.take_headless_written(),
        b"\x1b[200~abc\rdef\x1b[201~"
    );
}

#[test]
fn live_windows_conpty_smoke_test_output_and_clean_close() {
    let saw_output = Arc::new(AtomicBool::new(false));
    let saw_output_cb = Arc::clone(&saw_output);

    let profile = ShellProfile {
        id: "cmd-smoke".into(),
        name: "CMD".into(),
        shell_kind: ShellKind::Cmd,
        program: r"C:\Windows\System32\cmd.exe".into(),
        args: vec!["/Q".into()],
        working_dir: Some(env!("CARGO_MANIFEST_DIR").to_string()),
        env: BTreeMap::new(),
        shell_integration: false,
        icon: "terminal".into(),
        wsl_distro: None,
        auto_discovered: false,
    };

    let session = TerminalSession::spawn(
        &profile,
        100,
        24,
        SessionOptions::default(),
        Arc::new(move |ev| {
            if matches!(ev, TermWakeupEvent::Output(_)) {
                saw_output_cb.store(true, Ordering::Release);
            }
        }),
    )
    .expect("spawn cmd.exe on Windows ConPTY");

    session.write_bytes(b"echo LOVELYSHELL_CONPTY_OK\r");

    let deadline = Instant::now() + Duration::from_secs(6);
    let mut found = false;
    while Instant::now() < deadline {
        let snap = session.snapshot();
        for row in 0..snap.rows {
            if snap.line_text(row).contains("LOVELYSHELL_CONPTY_OK") {
                found = true;
                break;
            }
        }
        if found {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }

    assert!(saw_output.load(Ordering::Acquire), "expected PTY output wakeup");
    assert!(found, "expected echo marker in ConPTY snapshot");

    // Verify clean no-hang teardown!
    let t0 = Instant::now();
    session.kill_and_wait();
    assert!(
        t0.elapsed() < Duration::from_secs(4),
        "ConPTY teardown took too long: {:?}",
        t0.elapsed()
    );
}

/// Serializes live Windows PowerShell 5.1 ConPTY tests so cold CI runners (4 vCPU) do not
/// launch three .NET 4.8 CLR + AMSI + PSReadLine instances concurrently or race on the shared
/// default `%TEMP%\lovelyshell-init\v1\prompt.env`.
static PS_LIVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn live_powershell_conpty_zero_invasive_osc_integration_and_clean_close() {
    let _ps_guard = PS_LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saw_cwd = Arc::new(AtomicBool::new(false));
    let saw_cwd_cb = Arc::clone(&saw_cwd);

    let profile = ShellProfile {
        id: "ps5-osc-smoke".into(),
        name: "Windows PowerShell".into(),
        shell_kind: ShellKind::PowerShell5,
        program: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into(),
        args: vec!["-NoProfile".into()],
        working_dir: Some(env!("CARGO_MANIFEST_DIR").to_string()),
        env: BTreeMap::new(),
        shell_integration: true,
        icon: "terminal".into(),
        wsl_distro: None,
        auto_discovered: false,
    };

    let session = TerminalSession::spawn(
        &profile,
        100,
        24,
        SessionOptions::default(),
        Arc::new(move |ev| {
            if matches!(ev, TermWakeupEvent::CwdChanged(_, _)) {
                saw_cwd_cb.store(true, Ordering::Release);
            }
        }),
    )
    .expect("spawn powershell.exe on Windows ConPTY");

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if session.shell_integration_active() && session.cwd().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    assert!(
        session.shell_integration_active(),
        "expected OSC 133 prompt markers from PowerShell init script"
    );
    assert!(
        session.cwd().is_some() || saw_cwd.load(Ordering::Acquire),
        "expected OSC 7 CWD from PowerShell init script"
    );

    // Execute a command and confirm clean teardown
    session.write_bytes(b"Write-Output 'PS_OSC_VERIFIED'\r");
    let out_deadline = Instant::now() + Duration::from_secs(15);
    let mut saw_marker = false;
    while Instant::now() < out_deadline {
        let snap = session.snapshot();
        if (0..snap.rows).any(|r| snap.line_text(r).contains("PS_OSC_VERIFIED")) {
            saw_marker = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(saw_marker, "expected PowerShell command output on ConPTY");

    let t0 = Instant::now();
    session.kill_and_wait();
    assert!(
        t0.elapsed() < Duration::from_secs(4),
        "PowerShell ConPTY teardown took too long: {:?}",
        t0.elapsed()
    );
}

#[test]
fn prompt_env_sync_script_hygiene_and_cmd_prompt_generation() {
    let dir = std::env::temp_dir().join(format!("lovelyshell-prompt-test-{}", Uuid::new_v4()));

    // 1. Atomic LF-only `prompt.env` serialization, threshold clamping & UTF-8 hex prefix.
    let cfg = PromptConfig {
        style: PromptStyle::Starship,
        show_git: true,
        show_duration: false,
        show_exit_code: true,
        nerd_icons: true,
        duration_threshold_ms: 42, // clamped to 100
        prefix: "  小爱\r\n  ".into(),
    };
    assert_eq!(encode_prompt_prefix_hex("✦"), "e29ca6");
    assert_eq!(encode_prompt_prefix_hex("小爱"), "e5b08fe788b1");
    let env_path = sync_prompt_env_file_in_dir(&dir, &cfg, false).expect("sync prompt.env");
    let raw = std::fs::read(&env_path).expect("read prompt.env");
    assert!(!raw.contains(&b'\r'), "prompt.env must be strictly LF-only");
    let text = String::from_utf8(raw).expect("valid utf-8");
    assert!(text.contains("LOVELYSHELL_PROMPT_STYLE=starship\n"));
    assert!(text.contains("LOVELYSHELL_PROMPT_GIT=1\n"));
    assert!(text.contains("LOVELYSHELL_PROMPT_DURATION=0\n"));
    assert!(text.contains("LOVELYSHELL_PROMPT_EXIT=1\n"));
    assert!(text.contains("LOVELYSHELL_PROMPT_NERD=1\n"));
    assert!(text.contains("LOVELYSHELL_PROMPT_THRESHOLD_MS=100\n"));
    assert!(text.contains("LOVELYSHELL_PROMPT_DARK=0\n"));
    assert!(text.contains("LOVELYSHELL_PROMPT_PREFIX_HEX=e5b08fe788b1\n"));

    // 2. Script hygiene: PS 5.1 compatibility (no PS7-only `` `e ``) & LF-only POSIX scripts.
    assert!(
        !PWSH_INIT_SCRIPT.contains("`e"),
        "PWSH_INIT_SCRIPT must never use PS7-only backtick-e escape"
    );
    assert!(PWSH_INIT_SCRIPT.contains("[char]0x1b"));
    assert!(PWSH_INIT_SCRIPT.contains("[char]0xE0B6"));
    assert!(PWSH_INIT_SCRIPT.contains("[char]0xE0B0"));
    assert!(PWSH_INIT_SCRIPT.contains("[char]0xE0B4"));
    assert!(PWSH_INIT_SCRIPT.contains("[char]0xE0A0"));
    assert!(PWSH_INIT_SCRIPT.contains("System.Diagnostics.Stopwatch"));
    assert!(!BASH_INIT_SCRIPT.contains('\r'), "BASH_INIT_SCRIPT must be LF-only");
    assert!(BASH_INIT_SCRIPT.contains("\\[${esc}["));
    assert!(!ZSH_RC_SCRIPT.contains('\r'), "ZSH_RC_SCRIPT must be LF-only");
    assert!(ZSH_RC_SCRIPT.contains("%{${esc}["));

    // 3. CMD `PROMPT` env generation for all 4 styles & dark/light modes.
    let pl_dark = build_cmd_prompt_env(&PromptConfig::default(), true).expect("powerline dark");
    assert!(pl_dark.contains("$E[38;2;"));
    assert!(pl_dark.contains('\u{E0B6}'));
    assert!(pl_dark.contains('\u{E0B4}'));
    assert!(pl_dark.contains('\u{276F}'));
    assert!(pl_dark.contains("$P"));

    let pl_light = build_cmd_prompt_env(&PromptConfig::default(), false).expect("powerline light");
    assert_ne!(pl_dark, pl_light, "dark & light CMD prompts must adapt palette");

    let star = build_cmd_prompt_env(
        &PromptConfig {
            style: PromptStyle::Starship,
            ..PromptConfig::default()
        },
        true,
    )
    .expect("starship");
    assert!(star.contains("$P") && star.contains('\u{276F}') && !star.contains('\u{E0B6}'));

    let minimal = build_cmd_prompt_env(
        &PromptConfig {
            style: PromptStyle::Minimal,
            ..PromptConfig::default()
        },
        true,
    )
    .expect("minimal");
    assert!(minimal.contains("$P") && minimal.contains('\u{276F}'));

    let off = build_cmd_prompt_env(
        &PromptConfig {
            style: PromptStyle::Off,
            ..PromptConfig::default()
        },
        true,
    );
    assert!(off.is_none(), "PromptStyle::Off must not override CMD PROMPT");

    // 3b. CMD `PROMPT` with custom prefix (`✦`, `小爱`, `$` escaping) overrides nerd folder icon.
    let cmd_star_prefix = build_cmd_prompt_env(
        &PromptConfig {
            style: PromptStyle::Powerline,
            nerd_icons: true,
            prefix: "✦".into(),
            ..PromptConfig::default()
        },
        true,
    )
    .expect("cmd custom prefix");
    assert!(cmd_star_prefix.contains(" ✦ $P "));
    assert!(!cmd_star_prefix.contains('\u{F07C}'));

    let cmd_cjk_dollar = build_cmd_prompt_env(
        &PromptConfig {
            style: PromptStyle::Minimal,
            prefix: "小爱$1".into(),
            ..PromptConfig::default()
        },
        true,
    )
    .expect("cmd cjk + dollar");
    assert!(cmd_cjk_dollar.contains("小爱$$1 $P"));

    // 4. `prepare_launch_in_dir_with_prompt` propagates prompt.env, WSLENV, and CMD PROMPT.
    let base_prof = ShellProfile {
        id: "wsl-test".into(),
        name: "WSL".into(),
        shell_kind: ShellKind::Wsl,
        program: "wsl.exe".into(),
        args: vec![],
        working_dir: None,
        env: BTreeMap::new(),
        shell_integration: true,
        icon: "terminal".into(),
        wsl_distro: Some("Ubuntu".into()),
        auto_discovered: true,
    };
    let wsl_spec = prepare_launch_in_dir_with_prompt(&base_prof, &dir, &PromptConfig::default(), true);
    assert!(wsl_spec.env.contains_key("LOVELYSHELL_PROMPT_FILE"));
    assert_eq!(
        wsl_spec.env.get("LOVELYSHELL_PROMPT_STYLE").map(String::as_str),
        Some("powerline")
    );
    let wslenv = wsl_spec.env.get("WSLENV").expect("WSLENV present");
    assert!(wslenv.contains("LOVELYSHELL_PROMPT_FILE/p"));
    assert!(wslenv.contains("LOVELYSHELL_PROMPT_STYLE"));
    assert!(wslenv.contains("LOVELYSHELL_PROMPT_PREFIX_HEX"));

    let cmd_prof = ShellProfile {
        shell_kind: ShellKind::Cmd,
        program: "cmd.exe".into(),
        shell_integration: false,
        ..base_prof.clone()
    };
    let cmd_spec = prepare_launch_in_dir_with_prompt(&cmd_prof, &dir, &PromptConfig::default(), true);
    assert!(!cmd_spec.integration_injected);
    assert!(cmd_spec.env.get("PROMPT").is_some_and(|p| p.contains('\u{E0B6}')));
    let cmd_off = prepare_launch_in_dir_with_prompt(
        &cmd_prof,
        &dir,
        &PromptConfig {
            style: PromptStyle::Off,
            ..PromptConfig::default()
        },
        true,
    );
    assert!(!cmd_off.env.contains_key("PROMPT"));

    // 5. If Git Bash is installed on this Windows host, syntax-check `bash.sh` via `bash -n`
    //    and dry-run `__ls_build_ps1` across powerline/starship/minimal/off!
    let git_bash_exe = Path::new(r"C:\Program Files\Git\bin\bash.exe");
    if git_bash_exe.is_file() {
        let bash_script = dir.join("bash.sh");
        assert!(bash_script.is_file());
        let syntax = std::process::Command::new(git_bash_exe)
            .arg("-n")
            .arg(&bash_script)
            .output()
            .expect("run git bash -n");
        assert!(
            syntax.status.success(),
            "bash -n failed: {}",
            String::from_utf8_lossy(&syntax.stderr)
        );

        let script_posix = bash_script.to_string_lossy().replace('\\', "/");
        let hex_cjk = encode_prompt_prefix_hex("小爱");
        let hex_star = encode_prompt_prefix_hex("✦");
        let hex_meta = encode_prompt_prefix_hex("$`\\");
        let dry_run = std::process::Command::new(git_bash_exe)
            .args([
                "-c",
                &format!(
                    "PS1='$ '; source '{script_posix}'; LOVELYSHELL_PROMPT_FILE=''; \
                     LOVELYSHELL_PROMPT_PREFIX_HEX='{hex_star}' LOVELYSHELL_PROMPT_STYLE=powerline __ls_build_ps1; printf 'P1=%s\\n' \"$PS1\"; \
                     LOVELYSHELL_PROMPT_PREFIX_HEX='{hex_cjk}' LOVELYSHELL_PROMPT_STYLE=starship __ls_build_ps1; printf 'P2=%s\\n' \"$PS1\"; \
                     LOVELYSHELL_PROMPT_PREFIX_HEX='{hex_meta}' LOVELYSHELL_PROMPT_STYLE=minimal __ls_build_ps1; printf 'P3=%s\\n' \"$PS1\"; \
                     LOVELYSHELL_PROMPT_PREFIX_HEX='' LOVELYSHELL_PROMPT_STYLE=off __ls_build_ps1; printf 'P4=%s\\n' \"$PS1\""
                ),
            ])
            .output()
            .expect("run git bash dry-run");
        assert!(
            dry_run.status.success(),
            "git bash prompt dry-run failed ({:?}): {}",
            dry_run.status.code(),
            String::from_utf8_lossy(&dry_run.stderr)
        );
        let out = String::from_utf8_lossy(&dry_run.stdout);
        let p1 = out.lines().find(|l| l.starts_with("P1=")).expect("P1 line");
        let p2 = out.lines().find(|l| l.starts_with("P2=")).expect("P2 line");
        let p3 = out.lines().find(|l| l.starts_with("P3=")).expect("P3 line");
        let p4 = out.lines().find(|l| l.starts_with("P4=")).expect("P4 line");
        assert!(p1.contains("133;A") && p1.contains('\u{E0B6}') && p1.contains("✦ "), "P1={p1}");
        assert!(p2.contains('\u{276F}') && p2.contains("小爱 "), "P2={p2}");
        assert!(p3.contains('\u{276F}') && p3.contains(r"\$\`\\ "), "P3={p3}");
        assert!(p4.contains("$ "), "P4={p4}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn live_powershell_conpty_default_powerline_prompt_emits_truecolor_glyphs_and_osc() {
    let _ps_guard = PS_LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Use a test-private `prompt.env` so parallel tests never race on the shared temp file,
    // and we can verify live hot-reload from `powerline` -> `starship` on the next Enter!
    let hot_dir = std::env::temp_dir().join(format!("lovelyshell-ps5-hot-{}", Uuid::new_v4()));
    let hot_env_file = sync_prompt_env_file_in_dir(&hot_dir, &PromptConfig::default(), true)
        .expect("write initial prompt.env");

    let mut env = BTreeMap::new();
    env.insert(
        "LOVELYSHELL_PROMPT_FILE".to_string(),
        hot_env_file.to_string_lossy().into_owned(),
    );

    let profile = ShellProfile {
        id: "ps5-powerline-live".into(),
        name: "Windows PowerShell".into(),
        shell_kind: ShellKind::PowerShell5,
        program: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into(),
        args: vec!["-NoProfile".into()],
        working_dir: Some(env!("CARGO_MANIFEST_DIR").to_string()),
        env,
        shell_integration: true,
        icon: "terminal".into(),
        wsl_distro: None,
        auto_discovered: false,
    };

    let session = TerminalSession::spawn_with_prompt(
        &profile,
        120,
        24,
        SessionOptions::default(),
        &PromptConfig::default(),
        Arc::new(|_| {}),
    )
    .expect("spawn powershell.exe with powerline prompt");

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut found_glyphs = false;
    let mut found_git_glyph = false;
    let mut found_truecolor = false;
    while Instant::now() < deadline {
        if session.shell_integration_active() && session.cwd().is_some() {
            let snap = session.snapshot();
            let all_text: String = (0..snap.rows)
                .map(|r| snap.line_text(r))
                .collect::<Vec<_>>()
                .join("\n");
            let has_pl_l = all_text.contains('\u{E0B6}');
            let has_pl_a = all_text.contains('\u{E0B0}');
            let has_pl_r = all_text.contains('\u{E0B4}');
            let has_git = all_text.contains('\u{E0A0}');
            let has_chev = all_text.contains('\u{276F}');
            let has_rgb = snap
                .cells
                .iter()
                .any(|c| matches!(c.fg, TermColor::Rgb(_, _, _)) || matches!(c.bg, TermColor::Rgb(_, _, _)));
            if has_pl_l && has_pl_r && has_chev && has_rgb {
                found_glyphs = true;
                found_git_glyph = has_pl_a && has_git;
                found_truecolor = true;
                if found_git_glyph {
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let debug_dump: String = {
        let snap = session.snapshot();
        (0..snap.rows)
            .map(|r| snap.line_text(r))
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" | ")
    };

    assert!(
        session.shell_integration_active(),
        "expected OSC 133 active; screen: {debug_dump}"
    );
    assert!(
        session.cwd().is_some(),
        "expected OSC 7 CWD; screen: {debug_dump}"
    );
    assert!(
        found_glyphs,
        "expected Powerline glyphs U+E0B6/U+E0B4/U+276F in live PS 5.1 prompt; screen: {debug_dump}"
    );
    assert!(
        found_git_glyph,
        "expected Git branch glyph U+E0A0 + arrow U+E0B0 inside workspace git repo; screen: {debug_dump}"
    );
    assert!(
        found_truecolor,
        "expected TrueColor RGB cells in live PS 5.1 Powerline prompt; screen: {debug_dump}"
    );

    // Hot-reload test: switch `prompt.env` to `Starship` (light mode) and press Enter on the
    // ALREADY-OPEN PowerShell 5.1 session — next prompt must render without U+E0B6 pills!
    sync_prompt_env_file_in_dir(
        &hot_dir,
        &PromptConfig {
            style: PromptStyle::Starship,
            ..PromptConfig::default()
        },
        false,
    )
    .expect("update prompt.env to starship");
    session.write_bytes(b"Write-Output 'HOT_RELOAD_CHECK'\r");

    let hot_deadline = Instant::now() + Duration::from_secs(15);
    let mut saw_starship_prompt = false;
    while Instant::now() < hot_deadline {
        let snap = session.snapshot();
        let lines: Vec<String> = (0..snap.rows).map(|r| snap.line_text(r)).collect();
        if let Some(marker_row) = lines.iter().position(|l| l.contains("HOT_RELOAD_CHECK"))
            && lines[(marker_row + 1)..].iter().any(|l| {
                l.contains('\u{276F}') && !l.contains('\u{E0B6}') && !l.contains('\u{E0B4}')
            })
        {
            saw_starship_prompt = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        saw_starship_prompt,
        "expected live hot-reloaded Starship prompt (no U+E0B6/U+E0B4) after updating prompt.env"
    );

    let t0 = Instant::now();
    session.kill_and_wait();
    let _ = std::fs::remove_dir_all(&hot_dir);
    assert!(
        t0.elapsed() < Duration::from_secs(4),
        "PowerShell ConPTY teardown took too long: {:?}",
        t0.elapsed()
    );
}

#[test]
fn live_powershell_conpty_custom_prefix_and_live_hot_reload() {
    let _ps_guard = PS_LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let hot_dir = std::env::temp_dir().join(format!("lovelyshell-ps5-prefix-{}", Uuid::new_v4()));
    let initial_prompt = PromptConfig {
        style: PromptStyle::Powerline,
        prefix: "✦".into(),
        ..PromptConfig::default()
    };
    let hot_env_file = sync_prompt_env_file_in_dir(&hot_dir, &initial_prompt, true)
        .expect("write initial custom-prefix prompt.env");

    let mut env = BTreeMap::new();
    env.insert(
        "LOVELYSHELL_PROMPT_FILE".to_string(),
        hot_env_file.to_string_lossy().into_owned(),
    );

    let profile = ShellProfile {
        id: "ps5-prefix-live".into(),
        name: "Windows PowerShell".into(),
        shell_kind: ShellKind::PowerShell5,
        program: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into(),
        args: vec!["-NoProfile".into()],
        working_dir: Some(env!("CARGO_MANIFEST_DIR").to_string()),
        env,
        shell_integration: true,
        icon: "terminal".into(),
        wsl_distro: None,
        auto_discovered: false,
    };

    let session = TerminalSession::spawn_with_prompt(
        &profile,
        120,
        24,
        SessionOptions::default(),
        &initial_prompt,
        Arc::new(|_| {}),
    )
    .expect("spawn powershell.exe with custom prefix");

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut saw_star_prefix = false;
    while Instant::now() < deadline {
        if session.shell_integration_active() && session.cwd().is_some() {
            let snap = session.snapshot();
            if (0..snap.rows).any(|r| {
                let l = snap.line_text(r);
                l.contains('\u{E0B6}') && l.contains("✦ ")
            }) {
                saw_star_prefix = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        saw_star_prefix,
        "expected custom '✦ ' prefix inside live PS 5.1 Powerline prompt"
    );

    // Hot-reload custom prefix from `✦` -> `小爱` via `sync_prompt_env_file_in_dir` and press Enter!
    sync_prompt_env_file_in_dir(
        &hot_dir,
        &PromptConfig {
            style: PromptStyle::Powerline,
            prefix: "小爱".into(),
            ..PromptConfig::default()
        },
        true,
    )
    .expect("update prompt.env prefix to 小爱");
    session.write_bytes(b"Write-Output 'PREFIX_HOT_RELOAD'\r");

    let hot_deadline = Instant::now() + Duration::from_secs(15);
    let mut saw_cjk_prefix = false;
    while Instant::now() < hot_deadline {
        let snap = session.snapshot();
        let lines: Vec<String> = (0..snap.rows).map(|r| snap.line_text(r)).collect();
        if let Some(marker_row) = lines.iter().position(|l| l.contains("PREFIX_HOT_RELOAD"))
            && lines[(marker_row + 1)..]
                .iter()
                .any(|l| l.contains('\u{E0B6}') && l.contains("小爱 "))
        {
            saw_cjk_prefix = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        saw_cjk_prefix,
        "expected live hot-reloaded '小爱 ' prefix on next Enter in PS 5.1 ConPTY"
    );

    let t0 = Instant::now();
    session.kill_and_wait();
    let _ = std::fs::remove_dir_all(&hot_dir);
    assert!(
        t0.elapsed() < Duration::from_secs(4),
        "PowerShell ConPTY teardown took too long: {:?}",
        t0.elapsed()
    );
}

#[cfg(windows)]
fn create_win32_anonymous_pipe() -> (std::fs::File, std::fs::File) {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Pipes::CreatePipe;

    let mut read_h: HANDLE = std::ptr::null_mut();
    let mut write_h: HANDLE = std::ptr::null_mut();
    // SAFETY: Valid writable out-pointers; default security attributes; 64 KiB pipe buffer.
    let ok = unsafe { CreatePipe(&mut read_h, &mut write_h, std::ptr::null(), 65536) };
    assert_ne!(
        ok,
        0,
        "CreatePipe failed: {}",
        std::io::Error::last_os_error()
    );
    // SAFETY: Both pipe handles are freshly created and uniquely owned.
    let read_file = unsafe { std::fs::File::from_raw_handle(read_h as _) };
    let write_file = unsafe { std::fs::File::from_raw_handle(write_h as _) };
    (read_file, write_file)
}

#[cfg(windows)]
#[test]
fn attached_conpty_signal_packets_vt_loopback_osc_and_deadlock_free_teardown() {
    use std::io::{Read, Write};
    use std::os::windows::io::OwnedHandle;
    use std::sync::Mutex;

    // Pure wire-format assertions first.
    assert_eq!(PTY_SIGNAL_SHOWHIDE_WINDOW, 1);
    assert_eq!(PTY_SIGNAL_RESIZE_WINDOW, 8);
    assert_eq!(encode_pty_signal_showhide(true), [1, 0, 1, 0]);
    assert_eq!(encode_pty_signal_showhide(false), [1, 0, 0, 0]);
    assert_eq!(
        encode_pty_signal_resize(0x0123, 0x0456),
        [8, 0, 0x23, 0x01, 0x56, 0x04]
    );

    let (mut term_in_read, term_in_write) = create_win32_anonymous_pipe();
    let (term_out_read, mut term_out_write) = create_win32_anonymous_pipe();
    let (mut signal_read, signal_write) = create_win32_anonymous_pipe();
    let (mut ref_read, ref_write) = create_win32_anonymous_pipe();

    let events: Arc<Mutex<Vec<TermWakeupEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_cb = Arc::clone(&events);
    let pane_id = PaneId::new();

    let session = TerminalSession::attach_handoff_with_id(
        pane_id,
        AttachedConPtyHandles {
            term_in_write,
            term_out_read,
            signal_write,
            reference: OwnedHandle::from(ref_write),
            server_proc: None,
            client_proc: None,
            title: Some("Windows Command Prompt".to_string()),
            initial_cols: 96,
            initial_rows: 28,
        },
        SessionOptions::default(),
        Arc::new(move |ev| {
            events_cb.lock().expect("events lock").push(ev);
        }),
    )
    .expect("attach_handoff_with_id should succeed");

    assert_eq!(session.pane_id(), pane_id);
    assert_eq!(session.title().as_deref(), Some("Windows Command Prompt"));
    let init_snap = session.snapshot();
    assert_eq!(init_snap.cols, 96);
    assert_eq!(init_snap.rows, 28);
    assert_eq!(init_snap.title.as_deref(), Some("Windows Command Prompt"));

    // 1. Verify initial SHOWHIDE (4 bytes) + RESIZE (6 bytes) packets in exact little-endian order.
    let mut show_pkt = [0u8; 4];
    signal_read
        .read_exact(&mut show_pkt)
        .expect("read initial SHOWHIDE signal");
    assert_eq!(show_pkt, [1, 0, 1, 0]);

    let mut init_resize_pkt = [0u8; 6];
    signal_read
        .read_exact(&mut init_resize_pkt)
        .expect("read initial RESIZE signal");
    assert_eq!(init_resize_pkt, encode_pty_signal_resize(96, 28));

    // 2. Verify subsequent `resize()` sends exact 6-byte LE packet and skips no-op duplicates.
    session.resize(132, 42);
    session.resize(132, 42); // no-op: must not emit a duplicate packet
    session.resize(100, 30);

    let mut resize1 = [0u8; 6];
    signal_read
        .read_exact(&mut resize1)
        .expect("read first resize packet");
    assert_eq!(resize1, encode_pty_signal_resize(132, 42));

    let mut resize2 = [0u8; 6];
    signal_read
        .read_exact(&mut resize2)
        .expect("read second resize packet");
    assert_eq!(resize2, encode_pty_signal_resize(100, 30));

    // 3. Verify VT output -> Term + OSC 7 / OSC 2 / OSC 133 + `Event::PtyWrite` (`\x1b[6n`) loopback.
    term_out_write
        .write_all(
            b"\x1b]2;Attached PowerShell\x07\
              \x1b]7;file://LOCAL/E:/LovelyShell\x07\
              \x1b]133;A\x07PS> \x1b]133;B\x07HANDOFF_VT_OK\r\n\
              \x1b[6n",
        )
        .expect("write VT/OSC stream to term_out_write");
    term_out_write.flush().expect("flush term_out_write");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let snap = session.snapshot();
        if snap.title.as_deref() == Some("Attached PowerShell")
            && snap.cwd.as_deref() == Some(r"E:\LovelyShell")
            && (0..snap.rows).any(|r| snap.line_text(r).contains("HANDOFF_VT_OK"))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let snap = session.snapshot();
    assert_eq!(snap.title.as_deref(), Some("Attached PowerShell"));
    assert_eq!(snap.cwd.as_deref(), Some(r"E:\LovelyShell"));
    assert!(session.shell_integration_active());
    assert!(
        (0..snap.rows).any(|r| snap.line_text(r).contains("HANDOFF_VT_OK")),
        "expected VT payload rendered in snapshot"
    );

    // Read the automatic `\x1b[6n` DSR cursor-position reply (`\x1b[2;1R`) + explicit user input.
    session.write_bytes(b"USER_KEYSTROKES\r");
    let mut in_buf = Vec::new();
    let mut tmp = [0u8; 64];
    let in_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < in_deadline {
        let n = term_in_read
            .read(&mut tmp)
            .expect("read loopback bytes from term_in_read");
        assert!(n > 0, "unexpected EOF on term_in_read");
        in_buf.extend_from_slice(&tmp[..n]);
        if String::from_utf8_lossy(&in_buf).contains("USER_KEYSTROKES\r") {
            break;
        }
    }
    let in_str = String::from_utf8_lossy(&in_buf);
    assert!(
        in_str.contains("\x1b[") && in_str.contains('R'),
        "expected Event::PtyWrite DSR cursor report on term_in_read, got: {in_str:?}"
    );
    assert!(
        in_str.contains("USER_KEYSTROKES\r"),
        "expected write_bytes payload on term_in_read, got: {in_str:?}"
    );

    // 4. Verify deadlock-free teardown order:
    //    `term_in_write` closes -> `reference` closes -> `signal_write` closes ->
    //    mock OpenConsole writes final output WHILE reader is STILL draining -> drops `term_out_write`.
    let mock_openconsole = std::thread::spawn(move || {
        let mut drain = [0u8; 16];
        // Wait for `term_in_write` to close.
        while matches!(term_in_read.read(&mut drain), Ok(n) if n > 0) {}
        // Wait for `reference` to close.
        while matches!(ref_read.read(&mut drain), Ok(n) if n > 0) {}
        // Wait for `signal_write` to close.
        while matches!(signal_read.read(&mut drain), Ok(n) if n > 0) {}
        // Write final flush AFTER all control/input pipes closed (must not deadlock!).
        let _ = term_out_write.write_all(b"FINAL_DRAIN_OK\r\n");
        let _ = term_out_write.flush();
        drop(term_out_write);
    });

    let t0 = Instant::now();
    session.kill_and_wait();
    mock_openconsole.join().expect("mock OpenConsole thread exited");
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "attached ConPTY teardown took too long: {:?}",
        t0.elapsed()
    );

    assert!(session.is_exited());
    let final_snap = session.snapshot();
    assert!(final_snap.exited);
    assert!(
        (0..final_snap.rows).any(|r| final_snap.line_text(r).contains("FINAL_DRAIN_OK")),
        "reader thread must drain remaining output during teardown"
    );
    assert!(
        events
            .lock()
            .expect("events lock")
            .iter()
            .any(|ev| matches!(ev, TermWakeupEvent::Exited { pane_id: id, .. } if *id == pane_id)),
        "expected TermWakeupEvent::Exited after teardown"
    );
}

#[cfg(windows)]
#[test]
fn attached_conpty_default_dims_client_exit_code_and_force_terminate_on_drop() {
    use std::io::Read;
    use std::os::windows::io::{AsRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // Part A: Zero initial_cols/rows fallback (120x30), blank title normalization, and real
    // `client_proc` exit code (42) collection via `WaitForSingleObject` + `GetExitCodeProcess`.
    let (mut term_in_read, term_in_write) = create_win32_anonymous_pipe();
    let (term_out_read, term_out_write) = create_win32_anonymous_pipe();
    let (mut signal_read, signal_write) = create_win32_anonymous_pipe();
    let (_ref_read, ref_write) = create_win32_anonymous_pipe();

    let mut exited_child = Command::new(r"C:\Windows\System32\cmd.exe")
        .args(["/C", "exit", "42"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn cmd /C exit 42");
    let status = exited_child.wait().expect("wait cmd /C exit 42");
    assert_eq!(status.code(), Some(42));
    let client_handle = OwnedHandle::from(exited_child);

    let exited_code_ev: Arc<Mutex<Option<Option<u32>>>> = Arc::new(Mutex::new(None));
    let exited_code_cb = Arc::clone(&exited_code_ev);

    let session = TerminalSession::attach_handoff(
        AttachedConPtyHandles {
            term_in_write,
            term_out_read,
            signal_write,
            reference: OwnedHandle::from(ref_write),
            server_proc: None,
            client_proc: Some(client_handle),
            title: Some("   ".to_string()),
            initial_cols: 0,
            initial_rows: 0,
        },
        SessionOptions::default(),
        Arc::new(move |ev| {
            if let TermWakeupEvent::Exited { exit_code, .. } = ev {
                *exited_code_cb.lock().expect("lock") = Some(exit_code);
            }
        }),
    )
    .expect("attach_handoff with default dims");

    // Verify 120x30 default dimensions & blank title -> None.
    assert_eq!(session.title(), None);
    let snap = session.snapshot();
    assert_eq!(snap.cols, 120);
    assert_eq!(snap.rows, 30);

    let mut show_pkt = [0u8; 4];
    signal_read.read_exact(&mut show_pkt).expect("read show");
    assert_eq!(show_pkt, [1, 0, 1, 0]);
    let mut resize_pkt = [0u8; 6];
    signal_read.read_exact(&mut resize_pkt).expect("read default resize");
    assert_eq!(resize_pkt, encode_pty_signal_resize(120, 30));

    // Close `term_out_write` to signal natural ConPTY EOF.
    drop(term_out_write);

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !session.is_exited() {
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(session.is_exited());
    assert_eq!(session.exit_code(), Some(42));
    assert_eq!(*exited_code_ev.lock().expect("lock"), Some(Some(42)));

    let t0 = Instant::now();
    drop(session);
    // Confirm `term_in_read` reached EOF cleanly after drop.
    let mut b = [0u8; 4];
    assert_eq!(term_in_read.read(&mut b).unwrap_or(0), 0);
    assert!(t0.elapsed() < Duration::from_secs(2));

    // Part B: Dropping an attached session with a still-running external client terminates it
    // cleanly on force-close without hanging.
    let (_in_r2, in_w2) = create_win32_anonymous_pipe();
    let (out_r2, out_w2) = create_win32_anonymous_pipe();
    let (mut sig_r2, sig_w2) = create_win32_anonymous_pipe();
    let (_ref_r2, ref_w2) = create_win32_anonymous_pipe();

    let sleeping = Command::new(r"C:\Windows\System32\PING.EXE")
        .args(["-n", "30", "127.0.0.1"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ping sleeper");
    let sleeping_handle = OwnedHandle::from(sleeping);
    let sleeping_check = sleeping_handle
        .try_clone()
        .expect("duplicate handle to observe termination");

    let session2 = TerminalSession::attach_handoff(
        AttachedConPtyHandles {
            term_in_write: in_w2,
            term_out_read: out_r2,
            signal_write: sig_w2,
            reference: OwnedHandle::from(ref_w2),
            server_proc: None,
            client_proc: Some(sleeping_handle),
            title: Some("ping".to_string()),
            initial_cols: 80,
            initial_rows: 24,
        },
        SessionOptions::default(),
        Arc::new(|_| {}),
    )
    .expect("attach_handoff sleeper");

    let closer = std::thread::spawn(move || {
        let mut buf = [0u8; 32];
        while matches!(sig_r2.read(&mut buf), Ok(n) if n > 0) {}
        drop(out_w2);
    });

    let t1 = Instant::now();
    drop(session2);
    closer.join().expect("closer thread exited");
    assert!(
        t1.elapsed() < Duration::from_secs(3),
        "force-close teardown took too long: {:?}",
        t1.elapsed()
    );

    // SAFETY: `sleeping_check` is a valid duplicated process handle.
    let wait = unsafe { WaitForSingleObject(sleeping_check.as_raw_handle() as HANDLE, 2000) };
    assert_eq!(
        wait, WAIT_OBJECT_0,
        "expected still-running client_proc to be terminated cleanly on drop"
    );
}

#[test]
fn kitty_keyboard_protocol_handshake_csi_u_encoding_and_pop_restore() {
    let session = TerminalSession::new_headless(80, 24);
    let shift = InputModifiers {
        shift: true,
        ctrl: false,
        alt: false,
    };
    let ctrl = InputModifiers {
        shift: false,
        ctrl: true,
        alt: false,
    };
    let alt = InputModifiers {
        shift: false,
        ctrl: false,
        alt: true,
    };
    let ctrl_shift = InputModifiers {
        shift: true,
        ctrl: true,
        alt: false,
    };

    // 1. Initial Kitty query `CSI ? u` must reply `\x1b[?0u`, and legacy encoding stays compatible.
    session.feed_bytes(b"\x1b[?u");
    assert_eq!(session.take_headless_written(), b"\x1b[?0u");
    let legacy_mode = session.mode_flags();
    assert!(!legacy_mode.kitty_keyboard_active());
    assert_eq!(legacy_mode.kitty_flags_bits(), 0);
    // Legacy shell safety: Shift+Enter stays `\r` (never emits raw CSI u garbage into CMD/PSReadLine).
    assert_eq!(encode_key(TermKey::Enter, shift, legacy_mode), Some(b"\r".to_vec()));
    assert_eq!(encode_key(TermKey::Char('i'), ctrl, legacy_mode), Some(vec![0x09]));
    assert_eq!(encode_key(TermKey::Escape, InputModifiers::NONE, legacy_mode), Some(vec![0x1B]));

    // 2. Push Kitty flag 1 (`DISAMBIGUATE_ESC_CODES`: `CSI > 1 u`) + query `CSI ? u`.
    session.feed_bytes(b"\x1b[>1u\x1b[?u");
    assert_eq!(session.take_headless_written(), b"\x1b[?1u");
    let kitty1 = session.mode_flags();
    assert!(kitty1.kitty_disambiguate_esc_codes);
    assert!(kitty1.kitty_keyboard_active());
    assert_eq!(kitty1.kitty_flags_bits(), 1);

    // Core Kitty CSI u disambiguation (Claude Code / Codex / Neovim / Helix / Zellij).
    assert_eq!(encode_key(TermKey::Enter, InputModifiers::NONE, kitty1), Some(b"\r".to_vec()));
    assert_eq!(encode_key(TermKey::Enter, shift, kitty1), Some(b"\x1b[13;2u".to_vec()));
    assert_eq!(encode_key(TermKey::Enter, ctrl, kitty1), Some(b"\x1b[13;5u".to_vec()));
    assert_eq!(encode_key(TermKey::Enter, ctrl_shift, kitty1), Some(b"\x1b[13;6u".to_vec()));
    assert_eq!(encode_key(TermKey::Enter, alt, kitty1), Some(b"\x1b[13;3u".to_vec()));

    assert_eq!(encode_key(TermKey::Tab, InputModifiers::NONE, kitty1), Some(b"\t".to_vec()));
    assert_eq!(encode_key(TermKey::Tab, shift, kitty1), Some(b"\x1b[9;2u".to_vec()));
    assert_eq!(encode_key(TermKey::Tab, ctrl, kitty1), Some(b"\x1b[9;5u".to_vec()));
    assert_eq!(encode_key(TermKey::Char('i'), ctrl, kitty1), Some(b"\x1b[105;5u".to_vec()));
    assert_eq!(encode_key(TermKey::Char('I'), ctrl, kitty1), Some(b"\x1b[105;5u".to_vec()));
    assert_eq!(encode_key(TermKey::Char('i'), ctrl_shift, kitty1), Some(b"\x1b[105;6u".to_vec()));
    assert_eq!(encode_key(TermKey::Char('m'), ctrl, kitty1), Some(b"\x1b[109;5u".to_vec()));
    assert_eq!(encode_key(TermKey::Char('['), ctrl, kitty1), Some(b"\x1b[91;5u".to_vec()));
    assert_eq!(encode_key(TermKey::Char(' '), shift, kitty1), Some(b"\x1b[32;2u".to_vec()));
    assert_eq!(encode_key(TermKey::Char(' '), ctrl, kitty1), Some(b"\x1b[32;5u".to_vec()));
    assert_eq!(encode_key(TermKey::Char('a'), alt, kitty1), Some(b"\x1b[97;3u".to_vec()));
    assert_eq!(encode_key(TermKey::Escape, InputModifiers::NONE, kitty1), Some(b"\x1b[27u".to_vec()));
    assert_eq!(encode_key(TermKey::Backspace, InputModifiers::NONE, kitty1), Some(vec![0x7F]));
    assert_eq!(encode_key(TermKey::Backspace, ctrl, kitty1), Some(b"\x1b[127;5u".to_vec()));
    assert_eq!(encode_key(TermKey::F(3), InputModifiers::NONE, kitty1), Some(b"\x1b[13~".to_vec()));
    // Plain unmodified printable chars still pass UTF-8 directly under flag 1.
    assert_eq!(encode_key(TermKey::Char('a'), InputModifiers::NONE, kitty1), Some(b"a".to_vec()));

    // 3. Push flag 13 (`1 | 4 | 8` = disambiguate + alternate keys + report all keys as esc).
    session.feed_bytes(b"\x1b[>13u\x1b[?u");
    assert_eq!(session.take_headless_written(), b"\x1b[?13u");
    let kitty13 = session.mode_flags();
    assert!(kitty13.kitty_disambiguate_esc_codes);
    assert!(kitty13.kitty_report_alternate_keys);
    assert!(kitty13.kitty_report_all_keys_as_esc);
    assert_eq!(encode_key(TermKey::Enter, InputModifiers::NONE, kitty13), Some(b"\x1b[13u".to_vec()));
    assert_eq!(encode_key(TermKey::Tab, InputModifiers::NONE, kitty13), Some(b"\x1b[9u".to_vec()));
    assert_eq!(encode_key(TermKey::Backspace, InputModifiers::NONE, kitty13), Some(b"\x1b[127u".to_vec()));
    assert_eq!(encode_key(TermKey::Char('a'), InputModifiers::NONE, kitty13), Some(b"\x1b[97u".to_vec()));
    assert_eq!(encode_key(TermKey::Char('i'), ctrl_shift, kitty13), Some(b"\x1b[105:73;6u".to_vec()));

    // 4. Pop both pushed modes (`CSI < 2 u`) and verify full fallback to legacy xterm encoding.
    session.feed_bytes(b"\x1b[<2u\x1b[?u");
    assert_eq!(session.take_headless_written(), b"\x1b[?0u");
    let restored = session.mode_flags();
    assert!(!restored.kitty_keyboard_active());
    assert_eq!(encode_key(TermKey::Enter, shift, restored), Some(b"\r".to_vec()));
    assert_eq!(encode_key(TermKey::Char('i'), ctrl, restored), Some(vec![0x09]));
    assert_eq!(encode_key(TermKey::Escape, InputModifiers::NONE, restored), Some(vec![0x1B]));
    assert_eq!(encode_key(TermKey::Tab, shift, restored), Some(b"\x1b[Z".to_vec()));
}

#[test]
fn app_keypad_and_numeric_keypad_encoding() {
    let session = TerminalSession::new_headless(80, 24);
    assert!(!session.mode_flags().app_keypad);

    // Numeric keypad mode (`DECKPNM` default): emits plain digits/operators and Enter `\r`.
    let num_mode = session.mode_flags();
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Digit(0)), InputModifiers::NONE, num_mode), Some(b"0".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Digit(9)), InputModifiers::NONE, num_mode), Some(b"9".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Enter), InputModifiers::NONE, num_mode), Some(b"\r".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Add), InputModifiers::NONE, num_mode), Some(b"+".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Decimal), InputModifiers::NONE, num_mode), Some(b".".to_vec()));

    // Enable Application Keypad mode (`DECKPAM`: `ESC =`).
    session.feed_bytes(b"\x1b=");
    let app_kp = session.mode_flags();
    assert!(app_kp.app_keypad);
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Digit(0)), InputModifiers::NONE, app_kp), Some(b"\x1bOp".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Digit(5)), InputModifiers::NONE, app_kp), Some(b"\x1bOu".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Digit(9)), InputModifiers::NONE, app_kp), Some(b"\x1bOy".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Enter), InputModifiers::NONE, app_kp), Some(b"\x1bOM".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Decimal), InputModifiers::NONE, app_kp), Some(b"\x1bOn".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Add), InputModifiers::NONE, app_kp), Some(b"\x1bOk".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Subtract), InputModifiers::NONE, app_kp), Some(b"\x1bOm".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Multiply), InputModifiers::NONE, app_kp), Some(b"\x1bOj".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Divide), InputModifiers::NONE, app_kp), Some(b"\x1bOo".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Equal), InputModifiers::NONE, app_kp), Some(b"\x1bOX".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Comma), InputModifiers::NONE, app_kp), Some(b"\x1bOl".to_vec()));

    // Disable Application Keypad mode (`DECKPNM`: `ESC >`).
    session.feed_bytes(b"\x1b>");
    assert!(!session.mode_flags().app_keypad);

    // Kitty `REPORT_ALL_KEYS_AS_ESC` encodes keypad via Kitty PUA codepoints (57399..=57416).
    let kitty_all = TermModeFlags {
        kitty_report_all_keys_as_esc: true,
        ..Default::default()
    };
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Digit(5)), InputModifiers::NONE, kitty_all), Some(b"\x1b[57404u".to_vec()));
    assert_eq!(encode_key(TermKey::Keypad(KeypadKey::Enter), InputModifiers::NONE, kitty_all), Some(b"\x1b[57414u".to_vec()));
}

#[test]
fn dec_2026_sync_update_pending_deadline_and_timeout_flush() {
    let session = TerminalSession::new_headless(60, 8);
    assert!(!session.has_pending_sync_update());
    assert!(session.sync_flush_deadline().is_none());

    // Open synchronized update (`CSI ? 2026 h`) without closing: bytes stay buffered tear-free.
    session.feed_bytes(b"\x1b[?2026hSYNC_BUFFERED_FRAME");
    assert!(session.has_pending_sync_update());
    let deadline = session
        .sync_flush_deadline()
        .expect("expected active DEC 2026 flush deadline");
    assert!(deadline > Instant::now());
    assert!(
        !session.snapshot().line_text(0).contains("SYNC_BUFFERED_FRAME"),
        "buffered DEC 2026 content must not tear onto screen before end marker"
    );

    // Closing with `CSI ? 2026 l` atomically renders and clears pending state.
    session.feed_bytes(b"\x1b[?2026l");
    assert!(!session.has_pending_sync_update());
    assert!(session.sync_flush_deadline().is_none());
    assert!(session.snapshot().line_text(0).contains("SYNC_BUFFERED_FRAME"));

    // Unclosed `CSI ? 2026 h` safety flush via `flush_sync_timeout()` after 150ms deadline.
    session.feed_bytes(b"\r\n\x1b[?2026hUNCLOSED_TIMEOUT_TEXT");
    assert!(session.has_pending_sync_update());
    assert!(!session.flush_sync_timeout(), "should not flush before 150ms deadline");
    std::thread::sleep(Duration::from_millis(175));
    assert!(session.flush_sync_timeout(), "should flush once 150ms deadline passes");
    assert!(!session.has_pending_sync_update());
    assert!(
        (0..8).any(|r| session.snapshot().line_text(r).contains("UNCLOSED_TIMEOUT_TEXT")),
        "expected unclosed DEC 2026 payload to render after timeout flush"
    );
}

#[cfg(windows)]
#[test]
fn attached_conpty_peek_named_pipe_coalesces_burst_writes() {
    use std::io::Write;
    use std::os::windows::io::OwnedHandle;
    use std::sync::atomic::AtomicUsize;

    let (_in_r, term_in_write) = create_win32_anonymous_pipe();
    let (term_out_read, mut term_out_write) = create_win32_anonymous_pipe();
    let (_sig_r, signal_write) = create_win32_anonymous_pipe();
    let (_ref_r, ref_write) = create_win32_anonymous_pipe();

    let output_wakeups = Arc::new(AtomicUsize::new(0));
    let wakeups_cb = Arc::clone(&output_wakeups);

    let session = TerminalSession::attach_handoff(
        AttachedConPtyHandles {
            term_in_write,
            term_out_read,
            signal_write,
            reference: OwnedHandle::from(ref_write),
            server_proc: None,
            client_proc: None,
            title: None,
            initial_cols: 80,
            initial_rows: 24,
        },
        SessionOptions::default(),
        Arc::new(move |ev| {
            if matches!(ev, TermWakeupEvent::Output(_)) {
                wakeups_cb.fetch_add(1, Ordering::AcqRel);
            }
        }),
    )
    .expect("attach_handoff for coalescing test");

    // 1. Rapidly write 8 consecutive 4 KiB chunks (32 KiB total, ending with marker) to simulate
    //    a high-frequency `btop` / AI CLI frame burst. `PeekNamedPipe` should coalesce them into
    //    dramatically fewer `TermWakeupEvent::Output` wakeups than 8!
    let chunk_body = format!("{}\r\n", "B".repeat(4094));
    assert_eq!(chunk_body.len(), 4096);
    for _ in 0..7 {
        term_out_write
            .write_all(chunk_body.as_bytes())
            .expect("write burst chunk");
    }
    term_out_write
        .write_all(b"COALESCE_BURST_END\r\n")
        .expect("write burst end marker");
    term_out_write.flush().expect("flush burst");

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let snap = session.snapshot();
        if (0..snap.rows).any(|r| snap.line_text(r).contains("COALESCE_BURST_END")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let snap = session.snapshot();
    assert!(
        (0..snap.rows).any(|r| snap.line_text(r).contains("COALESCE_BURST_END")),
        "expected coalesced burst marker in terminal snapshot"
    );
    let burst_wakeups = output_wakeups.load(Ordering::Acquire);
    assert!(
        (1..=4).contains(&burst_wakeups),
        "expected PeekNamedPipe to coalesce 8 burst writes into <= 4 wakeups, got {burst_wakeups}"
    );

    // 2. Verify a single interactive echo byte wakes promptly with zero artificial delay.
    let before = output_wakeups.load(Ordering::Acquire);
    let t_echo = Instant::now();
    term_out_write.write_all(b"X").expect("write single echo");
    term_out_write.flush().expect("flush single echo");
    while output_wakeups.load(Ordering::Acquire) == before && t_echo.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        output_wakeups.load(Ordering::Acquire) > before,
        "expected single-byte interactive wakeup"
    );
    assert!(
        t_echo.elapsed() < Duration::from_millis(200),
        "single-byte echo wakeup too slow: {:?}",
        t_echo.elapsed()
    );

    drop(term_out_write);
    session.kill_and_wait();
}

#[cfg(windows)]
#[test]
fn win_pty_dynamic_conpty_probe_cmdline_and_unicode_env_block() {
    use std::ffi::OsString;

    // 1. Dynamic ConPTY probe must never panic and detects kernel32/sideloaded DLL on Win10 1809+/11.
    let source = detect_conpty_source();
    assert!(
        matches!(source, Some(ConPtySource::Kernel32 | ConPtySource::SideloadedDll)),
        "expected ConPTY source on Win10 1809+/Win11, got {source:?}"
    );

    // 2. MSVC CommandLineToArgvW quoting & backslash escaping.
    let args = vec![
        "-NoExit".to_string(),
        "".to_string(),
        r"C:\foo bar\".to_string(),
        r#"echo "a\"b" c"#.to_string(),
    ];
    let cmd_u16 = build_windows_command_line(r"C:\Program Files\PowerShell\7\pwsh.exe", &args);
    assert_eq!(cmd_u16.last().copied(), Some(0));
    let cmd_str = String::from_utf16(&cmd_u16[..cmd_u16.len() - 1]).expect("valid utf-16");
    assert_eq!(
        cmd_str,
        r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoExit "" "C:\foo bar\\" "echo \"a\\\"b\" c""#
    );

    // 3. CREATE_UNICODE_ENVIRONMENT block: Windows case-insensitive override, UTF-16 sorting,
    //    Chinese values, and double-NUL termination.
    let base = vec![
        (OsString::from("Path"), OsString::from(r"C:\Windows\System32")),
        (OsString::from("Prompt"), OsString::from("$P$G")),
        (OsString::from("z_keep"), OsString::from("ok")),
    ];
    let mut overrides = BTreeMap::new();
    overrides.insert("PATH".to_string(), r"C:\Custom;C:\Windows\System32".to_string());
    overrides.insert("ALPHA".to_string(), "中文测试".to_string());
    overrides.insert("TERM".to_string(), "xterm-256color".to_string());

    let block = build_unicode_env_block_from(&base, &overrides);
    assert!(block.ends_with(&[0, 0]), "env block must end with double NUL");
    let entries: Vec<String> = block[..block.len() - 2]
        .split(|&u| u == 0)
        .map(|slice| String::from_utf16(slice).expect("valid utf-16 env entry"))
        .collect();
    assert_eq!(
        entries,
        vec![
            "ALPHA=中文测试",
            r"PATH=C:\Custom;C:\Windows\System32",
            "Prompt=$P$G",
            "TERM=xterm-256color",
            "z_keep=ok",
        ]
    );
}

#[cfg(windows)]
#[test]
fn win_pty_legacy_pipe_fallback_runs_cmd_echo_and_exits_cleanly() {
    use std::sync::Mutex;

    // Part A: One-shot `cmd.exe /C echo HELLO_WIN10_PIPE` verifies banner, stdout capture,
    //         LF->CRLF normalization, exit code 0, and clean EOF without ConPTY.
    let exited_ev: Arc<Mutex<Option<Option<u32>>>> = Arc::new(Mutex::new(None));
    let exited_cb = Arc::clone(&exited_ev);

    let oneshot = ShellProfile {
        id: "cmd-legacy-oneshot".into(),
        name: "CMD Legacy".into(),
        shell_kind: ShellKind::Cmd,
        program: r"C:\Windows\System32\cmd.exe".into(),
        args: vec!["/C".into(), "echo".into(), "HELLO_WIN10_PIPE".into()],
        working_dir: Some(env!("CARGO_MANIFEST_DIR").to_string()),
        env: BTreeMap::new(),
        shell_integration: false,
        icon: "prompt".into(),
        wsl_distro: None,
        auto_discovered: false,
    };

    let session = TerminalSession::spawn_legacy_pipe(
        &oneshot,
        120,
        24,
        SessionOptions::default(),
        Arc::new(move |ev| {
            if let TermWakeupEvent::Exited { exit_code, .. } = ev {
                *exited_cb.lock().expect("lock") = Some(exit_code);
            }
        }),
    )
    .expect("spawn_legacy_pipe cmd.exe /C echo");

    assert!(session.is_legacy_pipe_fallback());

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !session.is_exited() {
        std::thread::sleep(Duration::from_millis(20));
    }

    let snap = session.snapshot();
    let full_text: String = (0..snap.rows)
        .map(|r| snap.line_text(r))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        full_text.contains("[兼容模式]") && full_text.contains("10 1809"),
        "expected Simplified Chinese compatibility banner; got:\n{full_text}"
    );
    assert!(
        LEGACY_PIPE_FALLBACK_BANNER.contains("conpty.dll"),
        "banner should mention optional conpty.dll upgrade path"
    );
    assert!(
        full_text.contains("HELLO_WIN10_PIPE"),
        "expected HELLO_WIN10_PIPE in legacy pipe output; got:\n{full_text}"
    );
    assert!(session.is_exited(), "expected cmd /C process to exit cleanly");
    assert_eq!(session.exit_code(), Some(0));
    assert_eq!(*exited_ev.lock().expect("lock"), Some(Some(0)));

    let t0 = Instant::now();
    session.kill_and_wait();
    assert!(t0.elapsed() < Duration::from_secs(2));

    // Part B: Interactive `cmd.exe /Q` over legacy pipes: `\r` translates to `\r\n`,
    //         echoes output, and tears down cleanly without hanging.
    let interactive = ShellProfile {
        id: "cmd-legacy-interactive".into(),
        args: vec!["/Q".into()],
        ..oneshot
    };
    let session2 = TerminalSession::spawn_legacy_pipe(
        &interactive,
        100,
        24,
        SessionOptions::default(),
        Arc::new(|_| {}),
    )
    .expect("spawn_legacy_pipe interactive cmd.exe");
    assert!(session2.is_legacy_pipe_fallback());

    session2.write_bytes(b"echo INTERACTIVE_PIPE_OK\r");
    let deadline2 = Instant::now() + Duration::from_secs(5);
    let mut saw_interactive = false;
    while Instant::now() < deadline2 {
        let snap2 = session2.snapshot();
        if (0..snap2.rows).any(|r| snap2.line_text(r).contains("INTERACTIVE_PIPE_OK")) {
            saw_interactive = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(saw_interactive, "expected INTERACTIVE_PIPE_OK via legacy pipe stdin/stdout");

    // Verify `resize()` is a safe no-op on the pipe backend and teardown finishes quickly.
    session2.resize(110, 28);
    assert_eq!(session2.snapshot().cols, 110);
    assert_eq!(session2.snapshot().rows, 28);

    let t1 = Instant::now();
    session2.kill_and_wait();
    assert!(
        t1.elapsed() < Duration::from_secs(3),
        "legacy pipe teardown took too long: {:?}",
        t1.elapsed()
    );
}
