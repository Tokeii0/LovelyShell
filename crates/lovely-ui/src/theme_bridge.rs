//! Bridge between `lovely-config` themes/fonts and CPUI 0.4.3 `Color`, `Theme`, and `FontSet`.

use std::cell::RefCell;

use cpui::{Color, Font, FontKind, FontSet, FontSpec, Theme, Ui};
use lovely_config::{AppConfig, AppearanceConfig, ColorRgb, ColorRgba, ThemePalette};

/// Common monospace font suggestions displayed as quick presets alongside full system fonts.
pub const BUILTIN_MONO_FAMILIES: &[&str] = &[
    "Cascadia Mono",
    "Cascadia Code",
    "JetBrains Mono",
    "Consolas",
];

/// Installed OS font family metadata returned by [`list_installed_fonts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemFontEntry {
    pub name: String,
    pub aliases: Vec<String>,
    pub monospaced: bool,
}

impl From<&cpui_render::FontFamily> for SystemFontEntry {
    fn from(family: &cpui_render::FontFamily) -> Self {
        Self {
            name: family.name.clone(),
            aliases: family.aliases.clone(),
            monospaced: family.monospaced,
        }
    }
}

/// Return the cached list of installed OS font families sorted by name.
pub fn list_installed_fonts() -> Vec<SystemFontEntry> {
    cpui_render::installed_fonts()
        .iter()
        .map(SystemFontEntry::from)
        .collect()
}

/// Re-scan the OS font registry/directories and return the refreshed list.
pub fn refresh_installed_fonts() -> Vec<SystemFontEntry> {
    cpui_render::refresh_installed_fonts()
        .iter()
        .map(SystemFontEntry::from)
        .collect()
}

/// Convert an opaque `lovely_config::ColorRgb` to `cpui::Color`.
pub fn rgb_to_cpui(c: ColorRgb) -> Color {
    Color {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: 1.0,
    }
}

/// Convert a `lovely_config::ColorRgba` to `cpui::Color`.
pub fn rgba_to_cpui(c: ColorRgba) -> Color {
    Color {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: f32::from(c.a) / 255.0,
    }
}

/// Convert an opaque `ColorRgb` to `cpui::Color` with explicit opacity (`0.0..=1.0`).
pub fn rgb_alpha_to_cpui(c: ColorRgb, alpha: f32) -> Color {
    rgb_to_cpui(c).alpha(alpha.clamp(0.0, 1.0))
}

/// Override the opacity channel of a `cpui::Color`.
pub fn with_alpha(c: Color, alpha: f32) -> Color {
    c.alpha(alpha.clamp(0.0, 1.0))
}

/// Resolved design tokens used across all LovelyShell CPUI views.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiTokens {
    pub is_dark: bool,

    // Chrome & surface layers
    pub chrome_bg: Color,
    pub surface_bg: Color,
    pub elevated_bg: Color,
    pub panel_bg: Color,
    pub hover_bg: Color,
    pub active_bg: Color,
    pub border: Color,
    pub border_focus: Color,
    pub scrim: Color,

    // Typography
    pub fg_primary: Color,
    pub fg_secondary: Color,
    pub fg_muted: Color,

    // Semantic accents
    pub accent: Color,
    pub accent_fg: Color,
    pub accent_soft: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,

    // Terminal surface & highlights
    pub terminal_bg: Color,
    pub terminal_fg: Color,
    pub cursor: Color,
    pub cursor_text: Color,
    pub selection_bg: Color,
    pub search_match_bg: Color,
    pub search_current_bg: Color,
    pub gutter_running: Color,
    pub gutter_success: Color,
    pub gutter_error: Color,

    // Win11 geometry & layout constants
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
    pub gap_xs: f32,
    pub gap_sm: f32,
    pub gap_md: f32,
    pub gap_lg: f32,
    pub titlebar_height: f32,
    pub statusbar_height: f32,
}

impl UiTokens {
    /// Derive CPUI visual tokens directly from a `ThemePalette`.
    pub fn from_palette(palette: &ThemePalette) -> Self {
        let scrim = Color::hex(0x000000).alpha(if palette.is_dark { 0.48 } else { 0.24 });
        Self {
            is_dark: palette.is_dark,
            chrome_bg: rgba_to_cpui(palette.chrome_bg),
            surface_bg: rgba_to_cpui(palette.surface_bg),
            elevated_bg: rgba_to_cpui(palette.elevated_bg),
            panel_bg: rgba_to_cpui(palette.panel_bg),
            hover_bg: rgba_to_cpui(palette.hover_bg),
            active_bg: rgba_to_cpui(palette.active_bg),
            border: rgba_to_cpui(palette.border),
            border_focus: rgba_to_cpui(palette.border_focus),
            scrim,
            fg_primary: rgba_to_cpui(palette.fg_primary),
            fg_secondary: rgba_to_cpui(palette.fg_secondary),
            fg_muted: rgba_to_cpui(palette.fg_muted),
            accent: rgba_to_cpui(palette.accent),
            accent_fg: rgba_to_cpui(palette.accent_fg),
            accent_soft: rgba_to_cpui(palette.accent_soft),
            success: rgba_to_cpui(palette.success),
            warning: rgba_to_cpui(palette.warning),
            error: rgba_to_cpui(palette.error),
            terminal_bg: rgb_to_cpui(palette.terminal_bg),
            terminal_fg: rgb_to_cpui(palette.terminal_fg),
            cursor: rgb_to_cpui(palette.cursor),
            cursor_text: rgb_to_cpui(palette.cursor_text),
            selection_bg: rgba_to_cpui(palette.selection_bg),
            search_match_bg: rgba_to_cpui(palette.search_match_bg),
            search_current_bg: rgba_to_cpui(palette.search_current_bg),
            gutter_running: rgba_to_cpui(palette.gutter_running),
            gutter_success: rgba_to_cpui(palette.gutter_success),
            gutter_error: rgba_to_cpui(palette.gutter_error),
            radius_sm: 4.0,
            radius_md: 6.0,
            radius_lg: 10.0,
            gap_xs: 4.0,
            gap_sm: 8.0,
            gap_md: 12.0,
            gap_lg: 16.0,
            titlebar_height: 34.0,
            statusbar_height: 26.0,
        }
    }

    /// Derive visual tokens from `AppConfig`.
    pub fn from_config(config: &AppConfig) -> Self {
        let palette = config.theme();
        Self::from_palette(&palette)
    }

    /// Return translucent Win11 frosted surface tokens for full-window wallpaper mode while
    /// keeping elevated modals/overlays crisp and text contrast high in both dark & light themes.
    pub fn with_window_wallpaper(&self) -> Self {
        let (chrome_a, surface_a, panel_a, elevated_a) = if self.is_dark {
            (0.78, 0.58, 0.76, 0.94)
        } else {
            (0.82, 0.64, 0.80, 0.95)
        };
        Self {
            chrome_bg: with_alpha(self.chrome_bg, chrome_a),
            surface_bg: with_alpha(self.surface_bg, surface_a),
            panel_bg: with_alpha(self.panel_bg, panel_a),
            elevated_bg: with_alpha(self.elevated_bg, elevated_a),
            terminal_bg: with_alpha(self.terminal_bg, surface_a),
            ..*self
        }
    }

    /// Build a matching `cpui::Theme` so built-in CPUI inputs, switches, sliders, and scrollbars
    /// blend seamlessly with the active LovelyShell palette.
    pub fn to_cpui_theme(&self) -> Theme {
        let base = if self.is_dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        let accent_hover = if self.is_dark {
            self.accent.mix(Color::hex(0xFFFFFF), 0.12)
        } else {
            self.accent.mix(Color::hex(0x000000), 0.10)
        };
        let accent_active = if self.is_dark {
            self.accent.mix(Color::hex(0x000000), 0.12)
        } else {
            self.accent.mix(Color::hex(0x000000), 0.18)
        };
        let danger_hover = self.error.mix(Color::hex(0x000000), 0.12);
        let danger_active = self.error.mix(Color::hex(0x000000), 0.22);

        Theme {
            background: self.surface_bg,
            foreground: self.fg_primary,
            surface: self.elevated_bg,
            muted: self.panel_bg,
            muted_foreground: self.fg_muted,
            border: self.border,
            border_strong: self.border_focus,
            accent: self.accent,
            accent_hover,
            accent_active,
            accent_foreground: self.accent_fg,
            secondary: self.panel_bg,
            secondary_foreground: self.fg_primary,
            danger: self.error,
            danger_hover,
            danger_active,
            danger_foreground: Color::hex(0xFFFFFF),
            success: self.success,
            warning: self.warning,
            ring: self.border_focus,
            scrim: self.scrim,
            tooltip: self.elevated_bg,
            tooltip_foreground: self.fg_primary,
            selection: self.selection_bg,
            font_size: 13.0,
            font_size_sm: 11.5,
            font_size_heading: 15.0,
            font_size_title: 18.0,
            radius_sm: self.radius_sm,
            radius: self.radius_md,
            radius_lg: self.radius_lg,
            control_height_sm: 26.0,
            control_height: 30.0,
            control_height_lg: 36.0,
            row_height: 30.0,
            spacing: 4.0,
            ..base
        }
    }
}

fn push_unique_font(list: &mut Vec<FontSpec>, name: &str) {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return;
    }
    let already = list.iter().any(|spec| match spec {
        FontSpec::Name(existing) => existing.eq_ignore_ascii_case(trimmed),
        _ => false,
    });
    if !already {
        list.push(FontSpec::Name(trimmed.to_string()));
    }
}

/// Build a `cpui::FontSet` tailored to `appearance`'s configured terminal, CJK fallback, and UI fonts.
pub fn build_font_set_for(appearance: &AppearanceConfig) -> FontSet {
    let mut fonts = FontSet::default();

    let mut ui_fonts = Vec::with_capacity(4);
    push_unique_font(&mut ui_fonts, &appearance.ui_font_family);
    push_unique_font(&mut ui_fonts, "Microsoft YaHei UI");
    push_unique_font(&mut ui_fonts, "Segoe UI");
    fonts.ui = ui_fonts;

    let mut mono_fonts = Vec::with_capacity(6);
    push_unique_font(&mut mono_fonts, &appearance.font_family);
    push_unique_font(&mut mono_fonts, &appearance.cjk_font_family);
    push_unique_font(&mut mono_fonts, "Cascadia Mono");
    push_unique_font(&mut mono_fonts, "Consolas");
    push_unique_font(&mut mono_fonts, "Microsoft YaHei UI");
    fonts.mono = mono_fonts;

    fonts.cjk_language = Some("zh-CN".into());
    fonts
}

/// Build the default startup `cpui::FontSet` (using [`AppearanceConfig::default`]).
pub fn build_font_set() -> FontSet {
    build_font_set_for(&AppearanceConfig::default())
}

thread_local! {
    static FONT_SWAP_RENDERER: RefCell<Option<cpui_render::Renderer>> = const { RefCell::new(None) };
}

/// Hot-reload all active UI, terminal, and CJK fallback fonts on the shared live `FontSystem`.
///
/// Returns `true` when the font set loaded cleanly and bumped `ui.font_system().revision()`.
pub fn apply_runtime_fonts(ui: &Ui<'_>, appearance: &AppearanceConfig) -> bool {
    let font_set = build_font_set_for(appearance);
    let font_system = ui.font_system().clone();
    let before = font_system.revision();

    let swapped = FONT_SWAP_RENDERER.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.is_none() {
            match cpui_render::Renderer::offscreen(
                1.0,
                1.0,
                1.0,
                cpui_render::Color::hex(0),
            ) {
                Ok(renderer) => *guard = Some(renderer),
                Err(err) => {
                    tracing::warn!(error = %err, "failed to create scratch renderer for runtime font swap");
                    return false;
                }
            }
        }
        let Some(renderer) = guard.as_mut() else {
            return false;
        };
        renderer.set_font_system(font_system.clone());
        match renderer.set_fonts(&font_set) {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(error = %err, "failed to apply runtime font set");
                false
            }
        }
    });

    swapped && ui.font_system().revision() != before
}

/// Resolve the terminal monospace `FontKind` (always `FontKind::Mono`, driven by `FontSet.mono`).
pub fn mono_font_kind_for(_family: &str) -> FontKind {
    FontKind::Mono
}

/// Construct a CPUI monospace `Font` at logical `size` (using the live configured `FontSet.mono`).
pub fn mono_font_for(_family: &str, size: f32) -> Font {
    Font::mono(size.clamp(8.0, 48.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::App;
    use cpui_test::{Harness, Setup};
    use lovely_config::resolve_theme;

    struct RuntimeFontTestApp {
        appearance: AppearanceConfig,
        trigger_swap: bool,
        swapped: bool,
        before_rev: u64,
        after_rev: u64,
    }

    impl App for RuntimeFontTestApp {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.trigger_swap {
                self.trigger_swap = false;
                self.before_rev = ui.font_system().revision();
                self.swapped = apply_runtime_fonts(ui, &self.appearance);
                self.after_rev = ui.font_system().revision();
                ui.request_repaint();
            }
            ui.text("字体热更新测试").mono();
        }
    }

    #[test]
    fn build_font_set_for_dedupes_and_orders_priority() {
        let appearance = AppearanceConfig {
            font_family: "Consolas".into(),
            cjk_font_family: "SimSun".into(),
            ui_font_family: "Microsoft YaHei UI".into(),
            ..AppearanceConfig::default()
        };
        let fs = build_font_set_for(&appearance);
        assert_eq!(fs.cjk_language.as_deref(), Some("zh-CN"));
        assert!(matches!(fs.ui.first(), Some(FontSpec::Name(n)) if n == "Microsoft YaHei UI"));
        assert_eq!(fs.ui.len(), 2);
        assert!(matches!(fs.mono.first(), Some(FontSpec::Name(n)) if n == "Consolas"));
        assert!(matches!(fs.mono.get(1), Some(FontSpec::Name(n)) if n == "SimSun"));
        assert_eq!(fs.mono.len(), 4);
    }

    #[test]
    fn installed_fonts_returns_system_families() {
        let fonts = list_installed_fonts();
        assert!(!fonts.is_empty());
        assert!(fonts.iter().any(|f| f.monospaced));
    }

    #[test]
    fn window_wallpaper_tokens_apply_translucent_frosted_alphas() {
        let dark = UiTokens::from_palette(&resolve_theme("mist-dusk")).with_window_wallpaper();
        assert!(dark.chrome_bg.a < 0.85 && dark.chrome_bg.a > 0.70);
        assert!(dark.surface_bg.a < 0.65 && dark.surface_bg.a > 0.50);
        assert!(dark.elevated_bg.a > 0.90);

        let light = UiTokens::from_palette(&resolve_theme("mist-frost")).with_window_wallpaper();
        assert!(light.chrome_bg.a < 0.88 && light.chrome_bg.a > 0.75);
        assert!(light.surface_bg.a < 0.70 && light.surface_bg.a > 0.55);
        assert!(light.elevated_bg.a > 0.90);
    }

    #[test]
    fn apply_runtime_fonts_bumps_revision_without_refcell_panic() {
        let appearance = AppearanceConfig {
            font_family: "Consolas".into(),
            cjk_font_family: "Microsoft YaHei UI".into(),
            ui_font_family: "Segoe UI".into(),
            ..AppearanceConfig::default()
        };
        let app = RuntimeFontTestApp {
            appearance,
            trigger_swap: true,
            swapped: false,
            before_rev: 0,
            after_rev: 0,
        };
        let setup = Setup::new()
            .size(400, 200)
            .fonts(build_font_set())
            .motion(false);
        let mut h = Harness::with(setup, app);
        h.frame();
        assert!(h.app.swapped, "apply_runtime_fonts must succeed");
        assert!(
            h.app.after_rev > h.app.before_rev,
            "FontSystem revision must increment ({} -> {})",
            h.app.before_rev,
            h.app.after_rev
        );
    }
}
