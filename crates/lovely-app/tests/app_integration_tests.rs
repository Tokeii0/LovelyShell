use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

use cpui::{Bitmap, ClipboardImage, FontSet, Key, KeyCode, Mods, Shortcut, Snapshot};
use cpui_test::{Harness, Role, Setup};
use lovely_ai::{ConnectionTestResult, InlineAiMode};
use lovely_config::{AiProvider, AppConfig, BackdropMode, PromptStyle, WallpaperFit, WallpaperScope};
use lovely_term::{encode_pty_signal_resize, encode_pty_signal_showhide};
use lovely_ui::app::{LovelyApp, clean_shell_osc_title, parse_launch_args};
use lovely_ui::model::{DefaultTerminalViewStatus, UpdateModalPhase};
use lovely_ui::settings_view::FontSlot;
use lovely_ui::wallpaper::WallpaperImage;
use lovely_ui::{SettingsTab, SidebarSection, UiTokens, build_font_set_for};
use lovely_win::{CURRENT_VERSION, IncomingHandoff, ReleaseInfo, sha256_file_hex, sha256_hex};

fn save_snapshot_png(snap: &Snapshot, path: impl AsRef<Path>) -> std::io::Result<()> {
    let rgba: Vec<u8> = snap
        .pixels
        .iter()
        .flat_map(|&p| [(p >> 16) as u8, (p >> 8) as u8, p as u8, 0xff])
        .collect();
    let bitmap =
        Bitmap::from_rgba(snap.width, snap.height, rgba).expect("valid snapshot dimensions");
    let png_bytes = ClipboardImage::from_bitmap(&bitmap)
        .expect("non-empty snapshot")
        .into_png();
    if let Some(parent) = path.as_ref().parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, png_bytes)
}

fn make_demo_harness(theme_id: &str) -> Harness<LovelyApp> {
    let mut cfg = AppConfig::default();
    cfg.appearance.theme_id = theme_id.to_string();
    let tokens = UiTokens::from_config(&cfg);
    let fonts = build_font_set_for(&cfg.appearance);
    let app = LovelyApp::new_demo_headless(cfg);
    let setup = Setup::new()
        .size(1240, 800)
        .theme(tokens.to_cpui_theme())
        .fonts(fonts)
        .motion(false);
    let mut h = Harness::with(setup, app);
    h.frame();
    h
}

/// Generate a tasteful scenic alpine-dusk gradient & mountain silhouette wallpaper (`640×400` RGBA)
/// for deterministic headless visual verification without external image files.
fn make_scenic_wallpaper(w: u32, h: u32) -> WallpaperImage {
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    let wf = w as f32;
    let hf = h as f32;

    for y in 0..h {
        let ny = y as f32 / hf;
        for x in 0..w {
            let nx = x as f32 / wf;

            // Smooth continuous twilight sky gradient (deep indigo -> slate blue -> warm dusk horizon)
            let smooth = ny * ny * (3.0 - 2.0 * ny);
            let dusk_band = (-(ny - 0.56).powi(2) / 0.045).exp();
            let mut r = 22.0 + (78.0 - 22.0) * smooth + dusk_band * 96.0
                + 18.0 * (nx * std::f32::consts::PI).sin() * (1.0 - smooth);
            let mut g = 32.0 + (98.0 - 32.0) * smooth + dusk_band * 56.0
                + 24.0 * (nx * 1.4).sin().abs() * (1.0 - smooth * 0.5);
            let mut b = 72.0 + (152.0 - 72.0) * (1.0 - (ny - 0.42).abs().min(1.0))
                + 22.0 * (1.0 - nx);

            // Warm sun/moon halo off-center right
            let dx = (nx - 0.72) * (wf / hf);
            let dy = ny - 0.36;
            let dist = (dx * dx + dy * dy).sqrt();
            let glow = (1.0 - (dist / 0.34).min(1.0)).powi(2);
            r += glow * 92.0;
            g += glow * 64.0;
            b += glow * 44.0;

            // Layered distant mountain ridges for crisp geometric wallpaper structure
            let ridge1 = 0.60 + 0.08 * (nx * 5.2 + 0.6).sin() + 0.04 * (nx * 11.3).cos();
            let ridge2 = 0.72 + 0.07 * (nx * 4.1 + 2.1).cos() + 0.03 * (nx * 9.7).sin();
            if ny > ridge1 {
                let k = 0.55;
                r = r * k + 34.0 * (1.0 - k);
                g = g * k + 46.0 * (1.0 - k);
                b = b * k + 74.0 * (1.0 - k);
            }
            if ny > ridge2 {
                let k = 0.35;
                r = r * k + 18.0 * (1.0 - k);
                g = g * k + 24.0 * (1.0 - k);
                b = b * k + 40.0 * (1.0 - k);
            }

            let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
            rgba[idx] = r.clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = 255;
        }
    }

    WallpaperImage::from_rgba(w, h, rgba).expect("valid scenic wallpaper")
}

fn distinct_color_count(snap: &Snapshot) -> usize {
    let mut set = std::collections::HashSet::new();
    for &px in snap.pixels.iter().step_by(37) {
        set.insert(px);
    }
    set.len()
}

fn pixel_at(snap: &Snapshot, x: u32, y: u32) -> u32 {
    snap.pixels[(y as usize) * (snap.width as usize) + (x as usize)]
}

#[test]
fn full_app_renders_dark_and_light_themes_cleanly() {
    let mut h = make_demo_harness("mist-dusk");
    let dark_snap = h.snapshot().pixels.clone();
    assert_eq!(h.snapshot().width, 1240);
    assert_eq!(h.snapshot().height, 800);
    assert!(distinct_color_count(h.snapshot()) > 15);
    assert_eq!(h.app.tab_count(), 3);
    assert_eq!(h.app.pane_count(), 2);

    h.app.set_theme("mist-frost");
    h.frame();
    assert!(distinct_color_count(h.snapshot()) > 15);
    assert_ne!(dark_snap, h.snapshot().pixels);
}

#[test]
fn clicking_theme_swatch_preview_canvas_switches_theme_immediately() {
    let mut h = make_demo_harness("mist-dusk");
    let before_pixels = h.snapshot().pixels.clone();

    h.app.open_settings(SettingsTab::Appearance);
    h.frame();

    // Locate the `薄雾晨霜` theme card label and click directly inside its 36px preview canvas
    // right above the label (24px above the label's top edge).
    let frost_label = h.get(Role::Label, "薄雾晨霜");
    let frost_preview_pt = (frost_label.center().0, frost_label.rect().y - 20.0);
    h.click_at(frost_preview_pt);
    assert_eq!(h.app.config().appearance.theme_id, "mist-frost");
    h.frame();

    // Now click directly inside the 36px preview canvas of `Tokyo Night`.
    let tokyo_label = h.get(Role::Label, "Tokyo Night");
    let tokyo_preview_pt = (tokyo_label.center().0, tokyo_label.rect().y - 20.0);
    h.click_at(tokyo_preview_pt);
    assert_eq!(h.app.config().appearance.theme_id, "tokyo-night");

    // Close Settings and verify the live app pixels reflect the new Tokyo Night palette.
    h.key(Key::Escape);
    assert!(!h.app.is_settings_open());
    h.frame();
    assert_ne!(before_pixels, h.snapshot().pixels);
}

#[test]
fn live_arbitrary_system_font_change_bumps_font_revision() {
    let mut h = make_demo_harness("mist-dusk");
    let rev_before = h.app.last_font_revision();

    h.app.set_fonts("Consolas", "SimSun", "Segoe UI");
    h.frame();

    let rev_after = h.app.last_font_revision();
    assert!(
        rev_after > rev_before,
        "expected FontSystem revision to bump ({rev_before} -> {rev_after})"
    );
    assert_eq!(h.app.config().appearance.font_family, "Consolas");
    assert_eq!(h.app.config().appearance.cjk_font_family, "SimSun");
    assert_eq!(h.app.config().appearance.ui_font_family, "Segoe UI");
    assert!(distinct_color_count(h.snapshot()) > 15);
}

#[test]
fn wallpaper_window_and_terminal_scopes_render_and_keep_chrome_clickable() {
    let mut h = make_demo_harness("mist-dusk");
    let solid_pixels = h.snapshot().pixels.clone();
    let solid_sidebar_px = pixel_at(h.snapshot(), 80, 500);

    // 1. Full-window wallpaper (`整窗`) in dark mode
    h.app
        .set_demo_wallpaper("alpine-dusk.png", make_scenic_wallpaper(640, 400));
    h.app.update_wallpaper_config(|wp| {
        wp.scope = WallpaperScope::Window;
        wp.fit = WallpaperFit::Cover;
        wp.opacity = 0.55;
        wp.blur = 0.0;
    });
    h.frame();
    let window_wp_pixels = h.snapshot().pixels.clone();
    assert_ne!(solid_pixels, window_wp_pixels);
    // Frosted sidebar over full-window wallpaper must blend with the wallpaper color!
    assert_ne!(solid_sidebar_px, pixel_at(h.snapshot(), 80, 500));

    // Verify titlebar `新建标签` (only 1 button now that sidebar hosts CPU/Memory monitor)
    // and sidebar navigation buttons remain clickable over the root wallpaper stack.
    let before_tabs = h.app.tab_count();
    let new_tab_btns: Vec<_> = h
        .all(Role::Button)
        .into_iter()
        .filter(|el| el.name() == Some("新建标签"))
        .collect();
    assert_eq!(new_tab_btns.len(), 1);
    h.click_at(new_tab_btns[0].center());
    assert_eq!(h.app.tab_count(), before_tabs + 1);

    // Clicking a sidebar `关闭标签` button over the root wallpaper stack also works cleanly.
    let close_tab_btn = h
        .all(Role::Button)
        .into_iter()
        .find(|el| el.name() == Some("关闭标签"))
        .expect("sidebar close tab button");
    h.click_at(close_tab_btn.center());
    assert_eq!(h.app.tab_count(), before_tabs);

    // 2. Full-window wallpaper in light mode (`薄雾晨霜`)
    h.app.set_theme("mist-frost");
    h.frame();
    assert_ne!(window_wp_pixels, h.snapshot().pixels);

    // 3. Terminal-only wallpaper (`仅终端`) with blur: sidebar reverts to solid theme chrome
    // while terminal pane continues showing the blurred wallpaper!
    h.app.set_theme("mist-dusk");
    h.app.update_wallpaper_config(|wp| {
        wp.scope = WallpaperScope::Terminal;
        wp.opacity = 0.50;
        wp.blur = 10.0;
    });
    h.frame();
    // Run one additional frame so `last_viewport_rect` is settled cleanly.
    h.frame();
    assert_eq!(
        solid_sidebar_px,
        pixel_at(h.snapshot(), 80, 500),
        "terminal-only wallpaper must keep left sidebar solid opaque"
    );
    assert_ne!(
        pixel_at(&Snapshot { pixels: solid_pixels, width: 1240, height: 800 }, 520, 460),
        pixel_at(h.snapshot(), 520, 460),
        "terminal viewport should display blurred wallpaper"
    );

    // 4. Changing `可见度` (opacity) in Terminal-only scope must invalidate `WALLPAPER_VIEWPORT_TAG`
    // and visibly update the 4px viewport padding ring (x=254 sits right inside the 4px viewport pad).
    let pad_px_50 = pixel_at(h.snapshot(), 254, 460);
    h.app.update_wallpaper_config(|wp| {
        wp.opacity = 0.90;
    });
    h.frame();
    let pad_px_90 = pixel_at(h.snapshot(), 254, 460);
    assert_ne!(
        pad_px_50, pad_px_90,
        "terminal-only wallpaper opacity change must re-paint viewport padding ring"
    );
}

#[test]
fn mascot_icon_in_titlebar_and_settings_prompt_controls_work() {
    let mut h = make_demo_harness("mist-dusk");

    // 1. Far top-left corner of titlebar renders the chibi mascot `Image("LovelyShell")`.
    let mascot = h.get(Role::Image, "LovelyShell");
    let rect = mascot.rect();
    assert!(rect.x < 40.0, "mascot should sit at far top-left (x={})", rect.x);
    assert!(rect.y < 34.0, "mascot should sit inside 34px titlebar (y={})", rect.y);
    assert!(rect.w >= 20.0 && rect.h >= 20.0);

    // Count distinct colors inside the rendered mascot rect to confirm non-empty pixel blit.
    let snap = h.snapshot();
    let mut colors = std::collections::HashSet::new();
    let x0 = (rect.x.floor().max(0.0) as u32).min(snap.width.saturating_sub(1));
    let y0 = (rect.y.floor().max(0.0) as u32).min(snap.height.saturating_sub(1));
    let x1 = (rect.x + rect.w).ceil().min(snap.width as f32) as u32;
    let y1 = (rect.y + rect.h).ceil().min(snap.height as f32) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            colors.insert(pixel_at(snap, x, y));
        }
    }
    assert!(
        colors.len() > 16,
        "expected rich mascot colors in titlebar icon rect, got {}",
        colors.len()
    );

    // 2. Settings `终端 -> 命令行提示符` switches PromptStyle & toggles live.
    assert_eq!(h.app.config().terminal.prompt.style, PromptStyle::Powerline);
    assert!(h.app.config().terminal.prompt.show_git);

    h.app.open_settings(SettingsTab::Terminal);
    h.frame();
    assert!(h.find(Role::Label, "命令行提示符").is_some());

    let starship_chip = h.get(Role::Label, "简约");
    h.click_at(starship_chip.center());
    assert_eq!(h.app.config().terminal.prompt.style, PromptStyle::Starship);

    let git_toggle = h.get(Role::Switch, "显示 Git 分支");
    h.click_at(git_toggle.center());
    assert!(!h.app.config().terminal.prompt.show_git);

    let off_chip = h.get(Role::Label, "原生");
    h.click_at(off_chip.center());
    assert_eq!(h.app.config().terminal.prompt.style, PromptStyle::Off);
    assert!(
        h.find(Role::Switch, "显示 Git 分支").is_none(),
        "sub-toggles should hide cleanly when PromptStyle::Off"
    );
}

fn read_mock_http_request(stream: &mut std::net::TcpStream) -> (String, String, String) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone tcp stream"));
    let mut req_line = String::new();
    reader.read_line(&mut req_line).expect("read req line");
    let mut headers = String::new();
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read header line");
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse().unwrap_or(0);
        }
        headers.push_str(&line);
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).expect("read body");
    }
    (req_line, headers, String::from_utf8_lossy(&body).to_string())
}

#[test]
fn sidebar_sysmon_clean_osc_titles_and_live_ai_autocomplete_test() {
    // 1. Pure helper checks for raw `.exe` OSC window title normalization.
    assert_eq!(
        clean_shell_osc_title(
            r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.5.0.0_x64__8wekyb3d8bbwe\pwsh.exe",
            "PowerShell 7"
        ),
        "PowerShell 7"
    );
    assert_eq!(
        clean_shell_osc_title(
            r"Administrator: C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            "Windows PowerShell"
        ),
        "管理员 · Windows PowerShell"
    );
    assert_eq!(
        clean_shell_osc_title(r"C:\Windows\system32\cmd.exe", "命令提示符"),
        "命令提示符"
    );
    assert_eq!(
        clean_shell_osc_title(r"Select C:\Windows\system32\cmd.exe", "命令提示符"),
        "命令提示符"
    );
    assert_eq!(
        clean_shell_osc_title(
            r"选择 Administrator: C:\Program Files\WindowsApps\Microsoft.PowerShell_7.5.0.0_x64__8wekyb3d8bbwe\pwsh.exe",
            "PowerShell 7"
        ),
        "管理员 · PowerShell 7"
    );
    assert_eq!(
        clean_shell_osc_title(
            r"C:\Program Files\PowerShell\7\pwsh.exe -NoLogo",
            "PowerShell 7"
        ),
        "PowerShell 7"
    );
    assert_eq!(
        clean_shell_osc_title(r"C:\Windows\system32\cmd.exe - cargo test", "命令提示符"),
        "cargo test"
    );
    assert_eq!(clean_shell_osc_title("nvim app.rs", "PowerShell 7"), "nvim app.rs");

    // 2. Sidebar shows native CPU/Memory strip instead of duplicate `+ 新建标签`, and
    //    live OSC 0 `.exe` path title on a tab normalizes cleanly to `PowerShell 7`.
    let mut h = make_demo_harness("mist-dusk");
    assert!(h.find(Role::Label, "CPU").is_some());
    assert!(h.find(Role::Label, "内存").is_some());
    assert!(h.find(Role::Label, "18%").is_some());
    assert!(h.find(Role::Label, "46%").is_some());
    let new_tab_btns: Vec<_> = h
        .all(Role::Button)
        .into_iter()
        .filter(|el| el.name() == Some("新建标签"))
        .collect();
    assert_eq!(
        new_tab_btns.len(),
        1,
        "only titlebar `+` should exist; duplicate bottom sidebar button must be removed"
    );

    // Spawn a fresh tab (no custom_title) and feed raw pwsh.exe OSC 0 title.
    h.click_at(new_tab_btns[0].center());
    h.app.feed_active_pane_bytes(
        b"\x1b]0;C:\\Program Files\\WindowsApps\\Microsoft.PowerShell_7.5\\pwsh.exe\x07",
    );
    h.frame();
    assert_eq!(
        h.app.active_tab_display_title().as_deref(),
        Some("PowerShell 7")
    );
    h.app.feed_active_pane_bytes(b"\x1b]0;nvim app.rs\x07");
    h.frame();
    assert_eq!(
        h.app.active_tab_display_title().as_deref(),
        Some("nvim app.rs")
    );

    // 3. End-to-end Settings `AI 助手` mock TCP server flow:
    //    `获取模型` -> pick from autocomplete dropdown -> `测试连接` -> green `连接正常 · ...ms`.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock ai server");
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        // Request 1: GET /coding/v1/models
        let (mut s1, _) = listener.accept().expect("accept models");
        let (req1, headers1, _) = read_mock_http_request(&mut s1);
        assert!(req1.starts_with("GET /coding/v1/models "));
        assert!(headers1.to_ascii_lowercase().contains("authorization: bearer sk-kimi-live"));
        let models_resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n\r\n",
            "{\"data\":[{\"id\":\"k3.2-flash\"},{\"id\":\"k3.1-pro\"},{\"id\":\"kimi-for-coding\"}]}"
        );
        s1.write_all(models_resp.as_bytes()).ok();
        drop(s1);

        // Request 2: POST /coding/v1/chat/completions (connection test)
        let (mut s2, _) = listener.accept().expect("accept test conn");
        let (req2, headers2, body2) = read_mock_http_request(&mut s2);
        assert!(req2.starts_with("POST /coding/v1/chat/completions "));
        assert!(headers2.to_ascii_lowercase().contains("user-agent: lovelyshell/"));
        assert!(body2.contains("\"model\":\"kimi-for-coding\""));
        assert!(!body2.contains("\"temperature\""));
        let ok_resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n\r\n",
            "{\"choices\":[{\"message\":{\"content\":\"ok\"}}]}"
        );
        s2.write_all(ok_resp.as_bytes()).ok();
    });

    h.app.set_ai_config(|ai| {
        ai.provider = AiProvider::OpenAiCompatible;
        ai.base_url = format!("http://{addr}/coding/v1");
        ai.api_key = "sk-kimi-live".into();
        ai.model = "k".into();
        ai.auto_temperature = true;
    });
    h.app.open_settings(SettingsTab::Ai);
    h.frame();

    // Click `获取模型` and poll frames until background thread delivers models.
    h.click(Role::Button, "获取模型");
    let deadline = Instant::now() + Duration::from_secs(5);
    while h.find(Role::Label, "kimi-for-coding").is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
        h.frame();
    }
    let picked = h.get(Role::Label, "kimi-for-coding");
    h.click_at(picked.center());
    assert_eq!(h.app.config().ai.model, "kimi-for-coding");

    // Click `测试连接` and poll frames until green `连接正常 · ...ms` pill appears.
    h.click(Role::Button, "测试连接");
    let deadline2 = Instant::now() + Duration::from_secs(5);
    let mut saw_ok_pill = false;
    while Instant::now() < deadline2 {
        h.frame();
        if h.all(Role::Label)
            .iter()
            .any(|el| el.name().is_some_and(|n| n.starts_with("连接正常 · ")))
        {
            saw_ok_pill = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(saw_ok_pill, "expected green `连接正常 · ...ms` status pill");
    server.join().expect("mock ai server thread");
}

#[test]
fn consecutive_backdrop_clicks_update_config_and_chrome_every_time() {
    let mut h = make_demo_harness("mist-dusk");
    assert_eq!(h.app.config().appearance.backdrop, BackdropMode::Mica);

    // Open Settings via Ctrl+, on 外观 tab where 背景材质 chips are directly visible.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char(','),
    });
    assert!(h.app.is_settings_open());

    let chrome_px = |h: &Harness<LovelyApp>| pixel_at(h.snapshot(), 360, 17);
    let mica_px = chrome_px(&h);

    // Click 1: Mica -> Mica Alt
    let chip_mica_alt = h.get(Role::Label, "Mica Alt");
    h.click_at(chip_mica_alt.center());
    h.frame();
    assert_eq!(h.app.config().appearance.backdrop, BackdropMode::MicaAlt);
    let mica_alt_px = chrome_px(&h);
    assert_ne!(
        mica_px, mica_alt_px,
        "1st click (Mica -> Mica Alt) must visibly update chrome material"
    );

    // Click 2: Mica Alt -> 亚克力
    let chip_acrylic = h.get(Role::Label, "亚克力");
    h.click_at(chip_acrylic.center());
    h.frame();
    assert_eq!(h.app.config().appearance.backdrop, BackdropMode::Acrylic);
    let acrylic_px = chrome_px(&h);
    assert_ne!(
        mica_alt_px, acrylic_px,
        "2nd click (Mica Alt -> 亚克力) must visibly update chrome material"
    );

    // Click 3: 亚克力 -> 纯色
    let chip_none = h.get(Role::Label, "纯色");
    h.click_at(chip_none.center());
    h.frame();
    assert_eq!(h.app.config().appearance.backdrop, BackdropMode::None);
    let none_px = chrome_px(&h);
    assert_ne!(
        acrylic_px, none_px,
        "3rd click (亚克力 -> 纯色) must visibly update chrome material"
    );

    // Click 4: 纯色 -> Mica
    let chip_mica = h.get(Role::Label, "Mica");
    h.click_at(chip_mica.center());
    h.frame();
    assert_eq!(h.app.config().appearance.backdrop, BackdropMode::Mica);
    let back_mica_px = chrome_px(&h);
    assert_ne!(
        none_px, back_mica_px,
        "4th click (纯色 -> Mica) must visibly update chrome material"
    );
    assert_eq!(back_mica_px, mica_px);
}

#[test]
fn custom_prompt_prefix_and_vector_folder_icon_render_in_full_app() {
    let mut h = make_demo_harness("mist-dusk");
    let baseline_pixels = h.snapshot().pixels.clone();

    // 1. Custom symbol prefix `✦`
    h.app.set_prompt_config(|p| {
        p.prefix = "✦".into();
    });
    h.frame();
    assert_eq!(h.app.config().terminal.prompt.prefix, "✦");
    let star_pixels = h.snapshot().pixels.clone();
    assert_ne!(baseline_pixels, star_pixels);
    assert!(distinct_color_count(h.snapshot()) > 15);

    // 2. Vector folder glyph (`\u{F07C}`) + clock glyph (`nerd_icons = true`) renders crisply without panics
    h.app.set_prompt_config(|p| {
        p.prefix = "\u{F07C}".into();
        p.nerd_icons = true;
    });
    h.frame();
    assert_eq!(h.app.config().terminal.prompt.prefix, "\u{F07C}");
    let folder_pixels = h.snapshot().pixels.clone();
    assert_ne!(star_pixels, folder_pixels);
    assert_ne!(baseline_pixels, folder_pixels);
    assert!(distinct_color_count(h.snapshot()) > 15);
}

#[test]
fn sidebar_sections_and_toggle_work_end_to_end() {
    let mut h = make_demo_harness("mist-dusk");
    for section in SidebarSection::ALL {
        h.app.set_sidebar_section(*section);
        h.frame();
        assert!(distinct_color_count(h.snapshot()) > 12);
    }

    // Toggle sidebar hidden and back visible via Ctrl+B.
    assert!(h.app.config().appearance.sidebar_visible);
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    assert!(!h.app.config().appearance.sidebar_visible);

    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    assert!(h.app.config().appearance.sidebar_visible);
}

#[test]
fn split_zoom_broadcast_and_tab_shortcuts_work() {
    let mut h = make_demo_harness("mist-dusk");
    assert_eq!(h.app.pane_count(), 2);

    // Split horizontally -> 3 panes.
    h.shortcut(Shortcut {
        mods: Mods {
            alt: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('+'),
    });
    assert_eq!(h.app.pane_count(), 3);

    // Toggle zoom & broadcast via shortcuts.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('z'),
    });
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    h.frame();

    // New tab via Ctrl+Shift+T -> 4 tabs.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('t'),
    });
    assert_eq!(h.app.tab_count(), 4);

    // Close active single-pane tab via Ctrl+Shift+W -> back to 3 tabs.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('w'),
    });
    assert_eq!(h.app.tab_count(), 3);
}

#[test]
fn overlays_palette_search_ai_gutter_and_settings_flow() {
    let mut h = make_demo_harness("mist-dusk");

    // 1. Command Palette (`Ctrl+Shift+P`): filter "晨霜" and activate -> switches theme to mist-frost.
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('p'),
    });
    assert!(h.app.is_palette_open());
    h.type_text("晨霜");
    h.key(Key::Enter);
    assert!(!h.app.is_palette_open());
    assert_eq!(h.app.config().appearance.theme_id, "mist-frost");

    // 2. Live regex search (`Ctrl+Shift+F`) & mutual exclusion with AI inline (`Ctrl+K`).
    h.app.open_search("ERROR");
    h.frame();
    assert!(h.app.is_search_open());
    assert!(!h.app.is_ai_inline_open());

    // Opening AI inline automatically closes Search (no overlap).
    h.app.open_ai_inline(InlineAiMode::Generate);
    h.frame();
    assert!(h.app.is_ai_inline_open());
    assert!(!h.app.is_search_open());

    // Re-opening Search automatically closes AI inline.
    h.app.open_search("ERROR");
    h.frame();
    assert!(h.app.is_search_open());
    assert!(!h.app.is_ai_inline_open());
    h.key(Key::Escape);
    assert!(!h.app.is_search_open());

    // 4. OSC 133 Gutter menu on active pane.
    h.app.open_gutter_menu_for_active();
    h.frame();
    assert!(h.app.is_gutter_menu_open());
    h.key(Key::Escape);
    assert!(!h.app.is_gutter_menu_open());

    // 5. Settings modal (`Ctrl+,`) across all 7 tabs and close via footer "关闭" button.
    h.app.open_settings(SettingsTab::Appearance);
    for &tab in SettingsTab::ALL {
        h.app.open_settings(tab);
        h.frame();
        assert!(h.app.is_settings_open());
    }
    let close_btn = h
        .all(Role::Button)
        .into_iter()
        .filter(|el| el.name() == Some("关闭"))
        .max_by(|a, b| a.rect().y.total_cmp(&b.rect().y))
        .expect("settings footer close button");
    h.click_at(close_btn.center());
    assert!(!h.app.is_settings_open());
}

#[test]
fn end_to_end_auto_update_check_download_and_sha256_verify_flow() {
    let fake_exe: Vec<u8> = (0..4096usize)
        .map(|i| ((i.wrapping_mul(37).wrapping_add(13)) & 0xff) as u8)
        .collect();
    let expected_sha = sha256_hex(&fake_exe);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock github server");
    let addr = listener.local_addr().unwrap();
    let fake_exe_server = fake_exe.clone();
    let expected_sha_server = expected_sha.clone();

    let server = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().expect("accept updater request");
            let (req_line, _, _) = read_mock_http_request(&mut stream);
            if req_line.starts_with("GET /releases/latest ") {
                let body = format!(
                    r#"{{"tag_name":"v9.9.0","html_url":"https://github.com/Tokeii0/LovelyShell/releases/tag/v9.9.0","body":"- 滚动性能优化\n- 支持可拖拽滚动条与在线更新","assets":[{{"name":"lovelyshell-windows-x64.exe","size":{size},"browser_download_url":"http://{addr}/download/lovelyshell-windows-x64.exe"}},{{"name":"SHA256SUMS.txt","size":128,"browser_download_url":"http://{addr}/download/SHA256SUMS.txt"}}]}}"#,
                    size = fake_exe_server.len(),
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(resp.as_bytes()).ok();
            } else if req_line.starts_with("GET /download/lovelyshell-windows-x64.exe ") {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    fake_exe_server.len()
                );
                stream.write_all(header.as_bytes()).ok();
                stream.write_all(&fake_exe_server).ok();
            } else if req_line.starts_with("GET /download/SHA256SUMS.txt ") {
                let body = format!("{expected_sha_server}  lovelyshell-windows-x64.exe\n");
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(resp.as_bytes()).ok();
            } else {
                let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                stream.write_all(resp.as_bytes()).ok();
            }
        }
    });

    let mut h = make_demo_harness("mist-dusk");
    h.app
        .set_update_api_override_for_test(format!("http://{addr}/releases/latest"));

    // 1. Click bottom-right `v{CURRENT_VERSION}` badge -> opens update modal and checks mock API.
    let version_text = format!("v{CURRENT_VERSION}");
    let ver_label = h.get(Role::Label, &version_text);
    h.click_at(ver_label.center());
    h.frame();
    assert!(h.app.is_update_modal_open());

    // 2. Poll until `下载并更新` button appears with v9.9.0 release details.
    let deadline = Instant::now() + Duration::from_secs(5);
    while h.find(Role::Button, "下载并更新").is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
        h.frame();
    }
    assert!(
        h.find(Role::Button, "下载并更新").is_some(),
        "expected `下载并更新` button after mock release check"
    );

    // 3. Click `下载并更新` -> downloads mock exe + SHA256SUMS.txt and verifies SHA-256.
    h.click(Role::Button, "下载并更新");
    let dl_deadline = Instant::now() + Duration::from_secs(5);
    while h.find(Role::Button, "立即重启更新").is_none() && Instant::now() < dl_deadline {
        std::thread::sleep(Duration::from_millis(15));
        h.frame();
    }
    assert!(
        h.find(Role::Button, "立即重启更新").is_some(),
        "expected `立即重启更新` button after SHA-256 verification"
    );

    let staged = h
        .app
        .staged_update_path()
        .expect("staged update file path")
        .to_path_buf();
    assert!(staged.is_file(), "staged update exe must exist on disk");
    assert_eq!(
        sha256_file_hex(&staged).expect("hash staged exe"),
        expected_sha,
        "staged exe SHA-256 must match mock SHA256SUMS.txt"
    );

    // 4. Headless `立即重启更新` closes modal safely without spawning external processes.
    h.click(Role::Button, "立即重启更新");
    h.frame();
    assert!(!h.app.is_update_modal_open());

    let _ = std::fs::remove_file(&staged);
    server.join().expect("mock updater server thread");
}

#[test]
fn auto_update_cancel_download_restores_available_phase_cleanly() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let release_server = Arc::new(AtomicBool::new(false));
    let release_server_clone = Arc::clone(&release_server);
    let download_connected = Arc::new(AtomicBool::new(false));
    let download_connected_clone = Arc::clone(&download_connected);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind slow mock updater");
    let addr = listener.local_addr().unwrap();

    let server = std::thread::spawn(move || {
        // Request 1: latest release JSON
        let (mut s1, _) = listener.accept().expect("accept release metadata");
        let _ = read_mock_http_request(&mut s1);
        let body = format!(
            r#"{{"tag_name":"v9.9.1","html_url":"https://github.com/Tokeii0/LovelyShell/releases/tag/v9.9.1","body":"- 取消下载回退测试","assets":[{{"name":"lovelyshell-windows-x64.exe","size":1048576,"browser_download_url":"http://{addr}/download/lovelyshell-windows-x64.exe"}}]}}"#
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        s1.write_all(resp.as_bytes()).ok();
        drop(s1);

        // Request 2: slow download stream paused until test clicks Cancel
        let (mut s2, _) = listener.accept().expect("accept slow download");
        let _ = read_mock_http_request(&mut s2);
        let header = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 1048576\r\nConnection: close\r\n\r\n";
        let _ = s2.write_all(header.as_bytes());
        let _ = s2.write_all(&[0x55u8; 1024]);
        let _ = s2.flush();
        download_connected_clone.store(true, Ordering::Release);
        let wait_deadline = Instant::now() + Duration::from_secs(5);
        while !release_server_clone.load(Ordering::Acquire) && Instant::now() < wait_deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(s2);
    });

    let mut h = make_demo_harness("mist-dusk");
    h.app
        .set_update_api_override_for_test(format!("http://{addr}/releases/latest"));

    let version_text = format!("v{CURRENT_VERSION}");
    let ver_label = h.get(Role::Label, &version_text);
    h.click_at(ver_label.center());
    h.frame();

    let deadline = Instant::now() + Duration::from_secs(5);
    while h.find(Role::Button, "下载并更新").is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
        h.frame();
    }
    assert!(h.find(Role::Button, "下载并更新").is_some());

    // Start slow download and wait until the background downloader is actively streaming bytes.
    h.click(Role::Button, "下载并更新");
    let conn_deadline = Instant::now() + Duration::from_secs(5);
    while !download_connected.load(Ordering::Acquire) && Instant::now() < conn_deadline {
        std::thread::sleep(Duration::from_millis(10));
        h.frame();
    }
    assert!(
        download_connected.load(Ordering::Acquire),
        "background download thread must connect to mock server before cancellation"
    );
    h.frame();
    assert!(
        h.find(Role::Button, "取消").is_some(),
        "expected `取消` button during active download"
    );

    // Click `取消` -> immediately returns to `Available` (`下载并更新`), NOT `下载失败` error!
    h.click(Role::Button, "取消");
    release_server.store(true, Ordering::Release);
    h.frame();
    std::thread::sleep(Duration::from_millis(60));
    h.frame();

    assert!(
        h.find(Role::Button, "下载并更新").is_some(),
        "cancelling download must restore `Available` phase with `下载并更新` button"
    );
    assert!(
        h.find(Role::Label, "下载失败").is_none(),
        "cancelling download must never show `下载失败` error"
    );
    assert!(
        h.find(Role::Button, "重试").is_none(),
        "cancelling download must not enter Error phase"
    );

    server.join().expect("slow mock server thread");
}

#[test]
fn interactive_scrollbar_thumb_drag_in_full_app() {
    let mut h = make_demo_harness("mist-dusk");
    let mut lines = String::new();
    for i in 1..=80 {
        lines.push_str(&format!("scrollback-entry-{i:03} · 终端滚动验证行\r\n"));
    }
    h.app.feed_active_pane_bytes(lines.as_bytes());
    h.frame();
    h.frame();

    let history = h.app.active_pane_history_size();
    assert!(history >= 40, "expected >=40 scrollback lines, got {history}");
    assert_eq!(h.app.active_pane_display_offset(), 0);

    // Locate the active (leftmost) terminal pane directly from CPUI accessibility geometry.
    let pane_rect = h
        .all(Role::Terminal)
        .into_iter()
        .min_by(|a, b| a.rect().x.total_cmp(&b.rect().x))
        .expect("active terminal pane")
        .rect();
    let sb_x = pane_rect.x + pane_rect.w - 5.0;
    let bottom_thumb_y = pane_rect.y + pane_rect.h - 14.0;
    let top_y = pane_rect.y + 6.0;

    // Hover and drag the scrollbar thumb upward (including horizontal exit from the 14px strip).
    h.move_to((sb_x, bottom_thumb_y));
    h.drag_at((sb_x, bottom_thumb_y), (sb_x - 80.0, top_y));
    assert_eq!(
        h.app.active_pane_display_offset(),
        history,
        "dragging active pane scrollbar thumb to top must reach history_size immediately"
    );

    // Drag thumb back down to bottom -> returns cleanly to live bottom (`0`).
    h.drag_at((sb_x, pane_rect.y + 14.0), (sb_x - 60.0, pane_rect.y + pane_rect.h - 6.0));
    assert_eq!(
        h.app.active_pane_display_offset(),
        0,
        "dragging thumb back down must return display_offset to 0"
    );
}

#[cfg(windows)]
fn create_win32_anon_pipe() -> (std::fs::File, std::fs::File) {
    use std::ffi::c_void;
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreatePipe(
            h_read_pipe: *mut *mut c_void,
            h_write_pipe: *mut *mut c_void,
            lp_pipe_attributes: *mut c_void,
            n_size: u32,
        ) -> i32;
    }

    let mut read_h: *mut c_void = std::ptr::null_mut();
    let mut write_h: *mut c_void = std::ptr::null_mut();
    let ok = unsafe { CreatePipe(&mut read_h, &mut write_h, std::ptr::null_mut(), 65536) };
    assert_ne!(ok, 0, "Win32 CreatePipe failed");
    let read_owned = unsafe { OwnedHandle::from_raw_handle(read_h as RawHandle) };
    let write_owned = unsafe { OwnedHandle::from_raw_handle(write_h as RawHandle) };
    (std::fs::File::from(read_owned), std::fs::File::from(write_owned))
}

#[cfg(windows)]
#[test]
fn default_terminal_handoff_opens_new_tab_renders_vt_and_emits_resize_signal() {
    use std::os::windows::io::OwnedHandle;
    use std::sync::mpsc;

    // Construct harness BEFORE pipe peer handles so even on panic, `out_write` drops before `h`
    // and the PTY reader thread observes EOF immediately without blocking unwind.
    let mut h = make_demo_harness("mist-dusk");
    assert_eq!(h.app.tab_count(), 3);

    let (in_read, in_write) = create_win32_anon_pipe();
    let (out_read, mut out_write) = create_win32_anon_pipe();
    let (mut sig_read, sig_write) = create_win32_anon_pipe();
    let (ref_read, ref_write) = create_win32_anon_pipe();

    let handoff = IncomingHandoff {
        term_in_write: in_write,
        term_out_read: out_read,
        signal_write: sig_write,
        reference: OwnedHandle::from(ref_write),
        server_proc: None,
        client_proc: None,
        title: Some(r"C:\Windows\System32\cmd.exe - ping demo".into()),
        cols: 80,
        rows: 24,
    };

    let (tx, rx) = mpsc::channel();
    h.app.attach_handoff_channel(rx);
    tx.send(handoff).expect("send handoff");
    h.frame();
    h.frame();

    // 1. Handoff reuses active workspace by opening a new focused tab with cleaned title.
    assert_eq!(h.app.tab_count(), 4);
    assert_eq!(
        h.app.active_tab_display_title().as_deref(),
        Some("ping demo")
    );

    // 2. Verify initial SHOWHIDE(true) + RESIZE(80, 24) and subsequent layout RESIZE packets
    //    via a timeout-bounded pipe reader so tests can never hang on a missing packet.
    let (sig_tx, sig_rx) = mpsc::channel::<Vec<u8>>();
    let sig_reader_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        loop {
            match sig_read.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if sig_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut sig_bytes = Vec::new();
    let sig_deadline = Instant::now() + Duration::from_secs(3);
    while sig_bytes.len() < 16 && Instant::now() < sig_deadline {
        if let Ok(chunk) = sig_rx.recv_timeout(Duration::from_millis(30)) {
            sig_bytes.extend_from_slice(&chunk);
        } else {
            h.frame();
        }
    }
    assert!(
        sig_bytes.len() >= 16,
        "expected >=16 signal bytes (4B SHOWHIDE + 6B initial RESIZE + 6B layout RESIZE), got {} bytes: {:?}",
        sig_bytes.len(),
        sig_bytes
    );
    assert_eq!(&sig_bytes[0..4], &encode_pty_signal_showhide(true));
    assert_eq!(&sig_bytes[4..10], &encode_pty_signal_resize(80, 24));

    let layout_resize = &sig_bytes[10..16];
    assert_eq!(u16::from_le_bytes([layout_resize[0], layout_resize[1]]), 8);
    let resized_cols = u16::from_le_bytes([layout_resize[2], layout_resize[3]]);
    let resized_rows = u16::from_le_bytes([layout_resize[4], layout_resize[5]]);
    assert!(
        resized_cols != 80 || resized_rows != 24,
        "expected full-window tab layout resize packet differing from 80x24, got {resized_cols}x{resized_rows}"
    );

    // 3. Write VT + CJK output through the external ConPTY pipe and verify live grid & pixel render.
    let before_vt_pixels = h.snapshot().pixels.clone();
    out_write
        .write_all("\x1b[32mHANDOFF_OK\x1b[0m 默认终端接管成功\r\n".as_bytes())
        .expect("write VT bytes into handoff out pipe");
    out_write.flush().ok();

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_vt = false;
    while Instant::now() < deadline {
        h.frame();
        let recent = h.app.active_pane_recent_text(64);
        if recent.contains("HANDOFF_OK") && recent.contains("默认终端接管成功") {
            saw_vt = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(saw_vt, "expected active handoff pane to receive VT + CJK output");
    assert_ne!(
        before_vt_pixels,
        h.snapshot().pixels,
        "rendered pixels must update after external ConPTY output arrives"
    );

    // Clean teardown: drop peer handles and app cleanly without hanging.
    drop(out_write);
    drop(in_read);
    drop(ref_read);
    drop(h);
    let _ = sig_reader_thread.join();
}

#[test]
fn tui_alt_screen_shortcut_passthrough_and_wallpaper_contrast_enhancement() {
    let mut h = make_demo_harness("mist-dusk");
    assert!(h.app.config().appearance.sidebar_visible);
    assert!(h.app.config().terminal.tui_passthrough_shortcuts);
    assert!(h.app.config().terminal.tui_enhance_contrast);

    // 1. Focus active terminal pane, then enter Alt-Screen (`\x1b[?1049h`, e.g. tmux/nvim/btop).
    let active_rect = h
        .all(Role::Terminal)
        .into_iter()
        .min_by(|a, b| a.rect().x.total_cmp(&b.rect().x))
        .expect("active terminal pane")
        .rect();
    h.click_at((
        active_rect.x + active_rect.w * 0.5,
        active_rect.y + active_rect.h * 0.5,
    ));
    h.app.feed_active_pane_bytes(b"\x1b[?1049h");
    h.frame();
    let _ = h.app.active_pane_take_headless_written();

    // Ctrl+B passes `\x02` straight to the TUI (does NOT hide sidebar!).
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    assert!(
        h.app.config().appearance.sidebar_visible,
        "Ctrl+B must pass through to Alt-Screen TUI instead of hiding sidebar"
    );
    assert_eq!(h.app.active_pane_take_headless_written(), b"\x02");

    // Ctrl+K passes `\x0b` straight to the TUI (does NOT open AI inline popup!).
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char('k'),
    });
    assert!(
        !h.app.is_ai_inline_open(),
        "Ctrl+K must pass through to Alt-Screen TUI instead of opening AI bar"
    );
    assert_eq!(h.app.active_pane_take_headless_written(), b"\x0b");

    // Alt+Right passes `\x1b[1;3C` straight to the TUI (does NOT switch split focus!).
    let pane_before = h.app.active_pane_id();
    h.shortcut(Shortcut {
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
        key: KeyCode::Named(Key::Right),
    });
    assert_eq!(h.app.active_pane_id(), pane_before);
    assert_eq!(h.app.active_pane_take_headless_written(), b"\x1b[1;3C");

    // Ctrl+Shift+P and Ctrl+, STILL remain reserved for LovelyShell in Alt-Screen!
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
        key: KeyCode::Char('p'),
    });
    assert!(h.app.is_palette_open());
    h.key(Key::Escape);
    assert!(!h.app.is_palette_open());

    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char(','),
    });
    assert!(h.app.is_settings_open());
    h.key(Key::Escape);
    assert!(!h.app.is_settings_open());

    // 2. Exit Alt-Screen (`\x1b[?1049l`) -> Ctrl+B immediately resumes toggling sidebar!
    h.app.feed_active_pane_bytes(b"\x1b[?1049l");
    h.frame();
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    assert!(!h.app.config().appearance.sidebar_visible);
    h.shortcut(Shortcut {
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        key: KeyCode::Char('b'),
    });
    assert!(h.app.config().appearance.sidebar_visible);

    // 3. Alt-Screen wallpaper contrast enhancement: bright wallpaper scrim visibly deepens
    //    when entering Alt-Screen and restores when disabled or exiting Alt-Screen.
    let bright_wp = WallpaperImage::from_rgba(64, 64, [235, 220, 210, 255].repeat(64 * 64))
        .expect("bright wallpaper");
    h.app.set_demo_wallpaper("bright-test.png", bright_wp);
    h.app.update_wallpaper_config(|wp| {
        wp.scope = WallpaperScope::Terminal;
        wp.fit = WallpaperFit::Stretch;
        wp.opacity = 0.70;
        wp.blur = 0.0;
    });
    h.frame();
    h.frame();

    let sample_x = (active_rect.x + active_rect.w * 0.75) as u32;
    let sample_y = (active_rect.y + active_rect.h * 0.75) as u32;
    let luma = |px: u32| -> u32 {
        let r = (px >> 16) & 0xff;
        let g = (px >> 8) & 0xff;
        let b = px & 0xff;
        r + g + b
    };
    let primary_luma = luma(pixel_at(h.snapshot(), sample_x, sample_y));

    h.app.feed_active_pane_bytes(b"\x1b[?1049h");
    h.frame();
    let alt_enhanced_luma = luma(pixel_at(h.snapshot(), sample_x, sample_y));
    assert!(
        alt_enhanced_luma + 40 < primary_luma,
        "Alt-Screen contrast enhancement must darken bright wallpaper scrim ({primary_luma} -> {alt_enhanced_luma})"
    );

    h.app.set_terminal_config(|t| {
        t.tui_enhance_contrast = false;
    });
    h.frame();
    let alt_unenhanced_luma = luma(pixel_at(h.snapshot(), sample_x, sample_y));
    assert_eq!(
        alt_unenhanced_luma, primary_luma,
        "disabling tui_enhance_contrast must restore normal wallpaper opacity"
    );

    h.app.set_terminal_config(|t| {
        t.tui_enhance_contrast = true;
    });
    h.app.feed_active_pane_bytes(b"\x1b[?1049l");
    h.frame();
    let after_exit_luma = luma(pixel_at(h.snapshot(), sample_x, sample_y));
    assert_eq!(
        after_exit_luma, primary_luma,
        "exiting Alt-Screen must restore normal wallpaper opacity immediately"
    );
}

#[test]
fn parse_launch_args_supports_elevate_cwd_wt_flags_and_explorer_quotes() {
    let a1 = parse_launch_args(["lovelyshell.exe", "--elevate", "--cwd", "C:\""]);
    assert!(a1.elevate);
    assert_eq!(a1.cwd.as_deref(), Some(Path::new(r"C:\")));

    let a2 = parse_launch_args(["lovelyshell.exe", "--cwd=E:\\中文 目录\\\""]);
    assert!(!a2.elevate);
    assert_eq!(a2.cwd.as_deref(), Some(Path::new(r"E:\中文 目录")));

    let a3 = parse_launch_args(["wt.exe", "-d", r"E:\LovelyShell"]);
    assert!(!a3.elevate);
    assert_eq!(a3.cwd.as_deref(), Some(Path::new(r"E:\LovelyShell")));

    let a4 = parse_launch_args([
        "wt.exe",
        "--startingDirectory=E:\\LovelyShell\\",
        "--elevate",
    ]);
    assert!(a4.elevate);
    assert_eq!(a4.cwd.as_deref(), Some(Path::new(r"E:\LovelyShell")));

    let a5 = parse_launch_args([
        "wt.exe",
        "--startingDirectory",
        r"C:\",
    ]);
    assert!(!a5.elevate);
    assert_eq!(a5.cwd.as_deref(), Some(Path::new(r"C:\")));

    let existing_dir = std::env::temp_dir();
    let a6 = parse_launch_args([
        "lovelyshell.exe".to_string(),
        existing_dir.to_string_lossy().into_owned(),
    ]);
    assert!(!a6.elevate);
    assert_eq!(a6.cwd.as_deref(), Some(existing_dir.as_path()));
}

#[test]
fn export_visual_screenshots_when_requested() {
    let Ok(dir) = std::env::var("LOVELYSHELL_SCREENSHOT_DIR") else {
        return;
    };
    let out = Path::new(&dir);
    let _ = FontSet::default();

    let mut h = make_demo_harness("mist-dusk");
    save_snapshot_png(h.snapshot(), out.join("01_main_dark.png")).expect("save 01");

    h.app.set_theme("mist-frost");
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("02_main_light.png")).expect("save 02");

    h.app.set_theme("mist-dusk");
    h.app.set_sidebar_section(SidebarSection::Ai);
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("03_sidebar_ai.png")).expect("save 03");

    h.app.set_sidebar_section(SidebarSection::Workspaces);
    h.app.open_command_palette();
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("04_command_palette.png")).expect("save 04");
    h.key(Key::Escape);

    h.app.open_settings(SettingsTab::Appearance);
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("05_settings_appearance.png")).expect("save 05");
    h.key(Key::Escape);

    h.app.open_ai_inline(InlineAiMode::Generate);
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("06_ai_inline.png")).expect("save 06");
    h.key(Key::Escape);

    h.app.open_search("ERROR");
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("07_search_bar.png")).expect("save 07");
    h.key(Key::Escape);

    h.app.open_gutter_menu_for_active();
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("08_gutter_menu.png")).expect("save 08");
    h.key(Key::Escape);

    // 09: Live switched to Tokyo Night by clicking the 36px preview canvas inside Settings!
    h.app.open_settings(SettingsTab::Appearance);
    h.frame();
    let tokyo_label = h.get(Role::Label, "Tokyo Night");
    h.click_at((tokyo_label.center().0, tokyo_label.rect().y - 20.0));
    h.key(Key::Escape);
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("09_theme_switched_tokyo.png")).expect("save 09");

    // 10: Settings 外观 showing configured wallpaper preview + expanded searchable system font picker
    h.app.set_theme("mist-dusk");
    h.app
        .set_demo_wallpaper("alpine-dusk.png", make_scenic_wallpaper(640, 400));
    h.app.update_wallpaper_config(|wp| {
        wp.scope = WallpaperScope::Window;
        wp.fit = WallpaperFit::Cover;
        wp.opacity = 0.45;
        wp.blur = 4.0;
    });
    h.app.open_settings_font_picker(FontSlot::Terminal);
    // Two frames let `scroll_into_view` settle on the newly opened picker without scrolling
    // its inner font list; then nudge outer scroll upward at the top of the right pane so the
    // full `壁纸` header, 120×68 thumbnail card, controls, and top of the font picker fit cleanly.
    h.frame();
    h.frame();
    h.scroll_at((720.0, 145.0), 0.0, -138.0);
    h.frame();
    save_snapshot_png(
        h.snapshot(),
        out.join("10_settings_fonts_and_wallpaper.png"),
    )
    .expect("save 10");
    h.key(Key::Escape);
    h.key(Key::Escape);

    // 11: Full-window wallpaper + dark theme (`薄雾暮色`)
    h.app.update_wallpaper_config(|wp| {
        wp.scope = WallpaperScope::Window;
        wp.fit = WallpaperFit::Cover;
        wp.opacity = 0.48;
        wp.blur = 2.0;
    });
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("11_wallpaper_window_dark.png")).expect("save 11");

    // 12: Full-window wallpaper + light theme (`薄雾晨霜`)
    h.app.set_theme("mist-frost");
    h.app.update_wallpaper_config(|wp| {
        wp.scope = WallpaperScope::Window;
        wp.fit = WallpaperFit::Cover;
        wp.opacity = 0.44;
        wp.blur = 2.0;
    });
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("12_wallpaper_window_light.png")).expect("save 12");

    // 13: Terminal-only wallpaper + soft blur + solid dark chrome/sidebar
    h.app.set_theme("mist-dusk");
    h.app.update_wallpaper_config(|wp| {
        wp.scope = WallpaperScope::Terminal;
        wp.fit = WallpaperFit::Cover;
        wp.opacity = 0.52;
        wp.blur = 10.0;
    });
    h.frame();
    h.frame();
    save_snapshot_png(h.snapshot(), out.join("13_wallpaper_terminal_blur.png")).expect("save 13");

    // 14: Top-left mascot icon + multi-segment vector Powerline prompt on dark theme (`薄雾暮色`)
    let mut h_dark = make_demo_harness("mist-dusk");
    h_dark.frame();
    save_snapshot_png(
        h_dark.snapshot(),
        out.join("14_mascot_and_powerline_dark.png"),
    )
    .expect("save 14");

    // 15: Top-left mascot icon + light-adapted vector Powerline prompt on light theme (`薄雾晨霜`)
    let mut h_light = make_demo_harness("mist-frost");
    h_light.frame();
    save_snapshot_png(
        h_light.snapshot(),
        out.join("15_mascot_and_powerline_light.png"),
    )
    .expect("save 15");

    // 16: Settings `终端` tab showing `命令行提示符` controls (zero subtitles/defensive copy)
    h_dark.app.open_settings(SettingsTab::Terminal);
    h_dark.frame();
    save_snapshot_png(h_dark.snapshot(), out.join("16_settings_prompt.png")).expect("save 16");
    h_dark.key(Key::Escape);

    // 17: Main dark `薄雾暮色` + top-left mascot + Powerline prompt + bottom `CPU`/`内存` monitor strip
    h_dark.frame();
    save_snapshot_png(h_dark.snapshot(), out.join("17_sidebar_sysmon.png")).expect("save 17");

    // 18: Settings `AI 助手` configured with Kimi `/coding/v1`, live resolved URL preview,
    //     expanded model autocomplete dropdown, `自动` temperature ON, and green `连接正常` pill
    h_dark.app.set_ai_config(|ai| {
        ai.provider = AiProvider::OpenAiCompatible;
        ai.base_url = "https://api.kimi.com/coding/v1".into();
        ai.api_key = "sk-kimi-demo-key".into();
        ai.model = "k".into();
        ai.auto_temperature = true;
    });
    h_dark.app.open_settings(SettingsTab::Ai);
    h_dark.app.set_demo_ai_preview(
        vec![
            "k3.2-flash".into(),
            "k3.1-pro".into(),
            "kimi-for-coding".into(),
        ],
        true,
        Some(ConnectionTestResult {
            ok: true,
            latency_ms: 128,
            message: "连接正常 · 128ms".into(),
            model_count: Some(3),
        }),
    );
    h_dark.frame();
    save_snapshot_png(
        h_dark.snapshot(),
        out.join("18_settings_ai_autocomplete.png"),
    )
    .expect("save 18");
    h_dark.key(Key::Escape);
    h_dark.key(Key::Escape);

    // 19: Dark `薄雾暮色` with custom prompt prefix `✦` + Settings `终端 -> 命令行提示符` (`路径前缀` + presets)
    h_dark.app.set_prompt_config(|p| {
        p.style = PromptStyle::Powerline;
        p.prefix = "✦".into();
    });
    h_dark.app.open_settings(SettingsTab::Terminal);
    h_dark.frame();
    save_snapshot_png(
        h_dark.snapshot(),
        out.join("19_custom_prefix_and_settings.png"),
    )
    .expect("save 19");

    // 20: Light `薄雾晨霜` switched live via consecutive clicks (`Mica Alt` -> `亚克力`) showing frosted Acrylic chrome
    let mut h_acrylic = make_demo_harness("mist-frost");
    h_acrylic.app.set_prompt_config(|p| {
        p.style = PromptStyle::Powerline;
        p.prefix = "✦".into();
    });
    h_acrylic.app.open_settings(SettingsTab::Appearance);
    h_acrylic.frame();
    let mica_alt_btn = h_acrylic.get(Role::Label, "Mica Alt");
    h_acrylic.click_at(mica_alt_btn.center());
    h_acrylic.frame();
    let acrylic_btn = h_acrylic.get(Role::Label, "亚克力");
    h_acrylic.click_at(acrylic_btn.center());
    h_acrylic.key(Key::Escape);
    h_acrylic.frame();
    save_snapshot_png(
        h_acrylic.snapshot(),
        out.join("20_backdrop_acrylic_light.png"),
    )
    .expect("save 20");

    // 21: Light `薄雾晨霜` redesigned viewport-centered `Ctrl+K` AI popup with sidebar open & unified button icons
    h_acrylic.app.open_ai_inline(InlineAiMode::Generate);
    h_acrylic.frame();
    save_snapshot_png(h_acrylic.snapshot(), out.join("21_ai_inline_light.png")).expect("save 21");

    // 22: Dark `薄雾暮色` with bottom-right `v0.2.0` update badge + centered `软件更新` modal
    let mut h_upd = make_demo_harness("mist-dusk");
    let demo_release = ReleaseInfo {
        version: "0.2.0".into(),
        tag: "v0.2.0".into(),
        notes: "- 终端滚动性能优化与快照缓存\n- 新增可拖拽右侧滚动条\n- 支持 GitHub Releases 一键检查与校验更新"
            .into(),
        html_url: "https://github.com/Tokeii0/LovelyShell/releases/tag/v0.2.0".into(),
        download_url: "https://github.com/Tokeii0/LovelyShell/releases/download/v0.2.0/lovelyshell-windows-x64.exe"
            .into(),
        download_size: 5_242_880,
        checksum_url: Some(
            "https://github.com/Tokeii0/LovelyShell/releases/download/v0.2.0/SHA256SUMS.txt".into(),
        ),
    };
    h_upd.app.set_demo_update_modal(
        true,
        Some(demo_release.clone()),
        UpdateModalPhase::Available {
            version: demo_release.version,
            notes: demo_release.notes,
            html_url: demo_release.html_url,
            size_bytes: demo_release.download_size,
        },
    );
    h_upd.frame();
    save_snapshot_png(
        h_upd.snapshot(),
        out.join("22_update_modal_and_version.png"),
    )
    .expect("save 22");

    // 23: Dark `薄雾暮色` terminal with 80 scrollback lines scrolled midway + hovered expanded right-edge scrollbar
    let mut h_sb = make_demo_harness("mist-dusk");
    let mut sb_lines = String::new();
    for i in 1..=80 {
        sb_lines.push_str(&format!(
            "2026-12-30T17:50:{sec:02}Z INFO  scroll-line-{i:03} · 流畅滚动条验证输出\r\n",
            sec = i % 60
        ));
    }
    h_sb.app.feed_active_pane_bytes(sb_lines.as_bytes());
    h_sb.frame();
    h_sb.frame();
    let hist = h_sb.app.active_pane_history_size();
    h_sb.app.scroll_active_pane_to_offset(hist / 2);
    h_sb.frame();
    let active_rect = h_sb
        .all(Role::Terminal)
        .into_iter()
        .min_by(|a, b| a.rect().x.total_cmp(&b.rect().x))
        .expect("active pane rect for screenshot 23")
        .rect();
    let sb_hover_x = active_rect.x + active_rect.w - 5.0;
    let sb_hover_y = active_rect.y + active_rect.h * 0.5;
    h_sb.move_to((sb_hover_x, sb_hover_y));
    h_sb.frame();
    save_snapshot_png(
        h_sb.snapshot(),
        out.join("23_scrollbar_hovered_active.png"),
    )
    .expect("save 23");

    // 24: Dark `薄雾暮色` Settings -> `桌面` showing `更新` and all 3 `默认终端` rows (`系统列表` + `执行别名`, `默认接管`, `右键菜单`)
    let mut h_dt = make_demo_harness("mist-dusk");
    h_dt.app.set_demo_default_terminal_status(DefaultTerminalViewStatus {
        developer_mode_enabled: true,
        console_host_available: true,
        sparse_package_registered: true,
        com_registry_registered: true,
        is_active_default: true,
        context_menu_registered: true,
        busy: false,
        feedback: None,
        feedback_is_error: false,
    });
    h_dt.app.open_settings(SettingsTab::Desktop);
    h_dt.frame();
    h_dt.scroll_at((680.0, 380.0), 0.0, 480.0);
    h_dt.frame();
    save_snapshot_png(
        h_dt.snapshot(),
        out.join("24_settings_desktop_default_terminal.png"),
    )
    .expect("save 24");

    // 25: Dark `薄雾暮色` full-screen TUI vector showcase: rounded/double boxes, btop Braille +
    //     1/8..8/8 block meters + shades, Neovim red/amber/blue/cyan undercurl/dotted/dashed/double
    //     diagnostics, and clickable OSC 8 hyperlink
    let mut h_tui = make_demo_harness("mist-dusk");
    h_tui.app.toggle_zoom();
    // Let the zoomed pane resize to full width (~122 cols) before feeding the 76-col TUI frames.
    h_tui.frame();
    h_tui.frame();
    let tui_stream = concat!(
        "\x1b[?1049h\x1b[2J\x1b[H\r\n",
        "  \x1b[38;2;125;207;255m╭─────────────────────────── btop · 系统监控 ───────────────────────────╮\x1b[0m\r\n",
        "  \x1b[38;2;125;207;255m│\x1b[0m CPU  \x1b[38;2;115;201;145m⣀⣠⣤⣶⣾⣿⣷⣶⣤⣠⣀⣠⣤⣶⣾⣿⣷⣶⣤⣠⣀⣠⣤⣶⣾⣿⣷⣶⣤⣠⣀\x1b[0m\x1b[65G18.4%\x1b[75G\x1b[38;2;125;207;255m│\x1b[0m\r\n",
        "  \x1b[38;2;125;207;255m│\x1b[0m MEM  \x1b[38;2;110;168;254m▁▂▃▄▅▆▇██▇▆▅▄▃▂▁▁▂▃▄▅▆▇██▇▆▅▄▃▂▁\x1b[0m  \x1b[38;2;148;163;184m░▒▓█\x1b[0m\x1b[65G46.2%\x1b[75G\x1b[38;2;125;207;255m│\x1b[0m\r\n",
        "  \x1b[38;2;125;207;255m│\x1b[0m NET  \x1b[38;2;245;194;107m⢀⢠⢰⢸⣿⢸⢰⢠⢀⢠⢰⢸⣿⢸⢰⢠⢀⢠⢰⢸⣿⢸⢰⢠⢀⢠⢰⢸⣿⢸⢰⢠\x1b[0m\x1b[65G4.2 MB/s\x1b[75G\x1b[38;2;125;207;255m│\x1b[0m\r\n",
        "  \x1b[38;2;125;207;255m╰───────────────────────────────────────────────────────────────────────╯\x1b[0m\r\n",
        "\r\n",
        "  \x1b[38;2;167;139;250m╔══════════════════════ Neovim · LSP 诊断与超链接 ══════════════════════╗\x1b[0m\r\n",
        "  \x1b[38;2;167;139;250m║\x1b[0m  12  let res = \x1b[4:3;58:2::248:113:113mmissing_symbol_error\x1b[0m(ctx)?;\x1b[51G\x1b[38;2;248;113;113m■ E0425 波浪下划线\x1b[0m\x1b[75G\x1b[38;2;167;139;250m║\x1b[0m\r\n",
        "  \x1b[38;2;167;139;250m║\x1b[0m  13  let val = \x1b[4:4;58:2::251:191:36munused_variable_warn\x1b[0m;\x1b[51G\x1b[38;2;251;191;36m■ W0012 点状下划线\x1b[0m\x1b[75G\x1b[38;2;167;139;250m║\x1b[0m\r\n",
        "  \x1b[38;2;167;139;250m║\x1b[0m  14  let tip = \x1b[4:5;58:2::96:165:250mclippy_dashed_hint\x1b[0m();\x1b[51G\x1b[38;2;96;165;250m■ H0008 虚线下划线\x1b[0m\x1b[75G\x1b[38;2;167;139;250m║\x1b[0m\r\n",
        "  \x1b[38;2;167;139;250m║\x1b[0m  15  let doc = \x1b[4:2;58:2::94:234:212mdouble_underline_ref\x1b[0m;\x1b[51G\x1b[38;2;94;234;212m■ I0001 双实下划线\x1b[0m\x1b[75G\x1b[38;2;167;139;250m║\x1b[0m\r\n",
        "  \x1b[38;2;167;139;250m╠═══════════════════════════════════════════════════════════════════════╣\x1b[0m\r\n",
        "  \x1b[38;2;167;139;250m║\x1b[0m  OSC 8 超链接: \x1b[38;2;110;168;254;4m\x1b]8;;https://github.com/Tokeii0/LovelyShell\x07LovelyShell GitHub 仓库\x1b]8;;\x07\x1b[0m  \x1b[38;2;148;163;184m(Ctrl+点击直达)\x1b[0m\x1b[75G\x1b[38;2;167;139;250m║\x1b[0m\r\n",
        "  \x1b[38;2;167;139;250m╚═══════════════════════════════════════════════════════════════════════╝\x1b[0m\r\n",
    );
    h_tui.app.feed_active_pane_bytes(tui_stream.as_bytes());
    h_tui.frame();
    save_snapshot_png(
        h_tui.snapshot(),
        out.join("25_tui_vector_graphics_and_undercurl.png"),
    )
    .expect("save 25");
}
