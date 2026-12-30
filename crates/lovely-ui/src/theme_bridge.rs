//! Bridge between `lovely-config` themes/fonts and CPUI 0.4.3 `Color`, `Theme`, and `FontSet`.

use cpui::{Color, Font, FontKind, FontSet, FontSpec, FontStack, Theme};
use lovely_config::{AppConfig, ColorRgb, ColorRgba, ThemePalette};

/// Built-in switchable monospace font families registered in [`build_font_set`].
pub const BUILTIN_MONO_FAMILIES: &[&str] = &[
    "Cascadia Mono",
    "Cascadia Code",
    "JetBrains Mono",
    "Consolas",
];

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

/// Build the startup `cpui::FontSet` with Simplified Chinese UI/CJK fallbacks and up to 4
/// pre-registered switchable monospace stacks (`FontKind::Custom(0..=3)`).
pub fn build_font_set() -> FontSet {
    let mut fonts = FontSet::default();
    fonts.ui = vec![
        FontSpec::Name("Microsoft YaHei UI".into()),
        FontSpec::Name("Segoe UI".into()),
    ];
    fonts.mono = vec![
        FontSpec::Name("Cascadia Mono".into()),
        FontSpec::Name("Cascadia Code".into()),
        FontSpec::Name("JetBrains Mono".into()),
        FontSpec::Name("Consolas".into()),
    ];
    fonts.cjk_language = Some("zh-CN".into());

    // Register deterministic stacks matching `BUILTIN_MONO_FAMILIES` order (`Custom(0..=3)`).
    let stacks: [&[&str]; 4] = [
        &["Cascadia Mono", "Consolas", "Microsoft YaHei UI"],
        &["Cascadia Code", "Cascadia Mono", "Consolas", "Microsoft YaHei UI"],
        &["JetBrains Mono", "Cascadia Mono", "Consolas", "Microsoft YaHei UI"],
        &["Consolas", "Cascadia Mono", "Microsoft YaHei UI"],
    ];
    for list in stacks {
        let specs = list
            .iter()
            .map(|name| FontSpec::Name((*name).into()))
            .collect();
        fonts.add(FontStack::monospaced(specs));
    }

    fonts
}

/// Resolve a configured monospace font family name to its registered `FontKind`.
pub fn mono_font_kind_for(family: &str) -> FontKind {
    let trimmed = family.trim();
    for (idx, &known) in BUILTIN_MONO_FAMILIES.iter().enumerate() {
        if known.eq_ignore_ascii_case(trimmed) {
            return FontKind::Custom(idx as u8);
        }
    }
    FontKind::Mono
}

/// Construct a CPUI `Font` for the given configured monospace family and logical size.
pub fn mono_font_for(family: &str, size: f32) -> Font {
    Font::new(mono_font_kind_for(family), size.clamp(8.0, 48.0))
}
