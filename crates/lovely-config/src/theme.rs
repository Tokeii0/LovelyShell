//! Built-in themes, RGBA/RGB color utilities, and ANSI 16/256 color resolution.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::error::{ConfigError, Result};

/// Default built-in theme identifier (`薄雾暮色`).
pub const DEFAULT_THEME_ID: &str = "mist-dusk";

/// Opaque 24-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ColorRgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl ColorRgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parse `#RGB`, `RGB`, `#RRGGBB`, or `RRGGBB`.
    pub fn from_hex(input: &str) -> Result<Self> {
        let s = input.trim().trim_start_matches('#');
        if !s.is_ascii() {
            return Err(ConfigError::InvalidColor(input.to_string()));
        }
        match s.len() {
            3 => {
                let r = parse_hex_nibble(s.as_bytes()[0], input)?;
                let g = parse_hex_nibble(s.as_bytes()[1], input)?;
                let b = parse_hex_nibble(s.as_bytes()[2], input)?;
                Ok(Self::new(r * 17, g * 17, b * 17))
            }
            6 => {
                let r = u8::from_str_radix(&s[0..2], 16)
                    .map_err(|_| ConfigError::InvalidColor(input.to_string()))?;
                let g = u8::from_str_radix(&s[2..4], 16)
                    .map_err(|_| ConfigError::InvalidColor(input.to_string()))?;
                let b = u8::from_str_radix(&s[4..6], 16)
                    .map_err(|_| ConfigError::InvalidColor(input.to_string()))?;
                Ok(Self::new(r, g, b))
            }
            _ => Err(ConfigError::InvalidColor(input.to_string())),
        }
    }

    /// Format as uppercase `#RRGGBB`.
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Attach an explicit 8-bit alpha channel.
    pub const fn with_alpha(self, a: u8) -> ColorRgba {
        ColorRgba::new(self.r, self.g, self.b, a)
    }

    /// Attach a normalized `[0.0, 1.0]` alpha channel.
    pub fn with_alpha_f32(self, a: f32) -> ColorRgba {
        let alpha = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        ColorRgba::new(self.r, self.g, self.b, alpha)
    }

    /// Normalized `[r, g, b]` in `0.0..=1.0`.
    pub fn as_f32_array(self) -> [f32; 3] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
        ]
    }

    /// Linearly blend `self` toward `other` by factor `t` (`0.0..=1.0`).
    pub fn blend(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: (f32::from(self.r) * inv + f32::from(other.r) * t).round() as u8,
            g: (f32::from(self.g) * inv + f32::from(other.g) * t).round() as u8,
            b: (f32::from(self.b) * inv + f32::from(other.b) * t).round() as u8,
        }
    }

    /// Approximate relative perceived luminance (`0.0` dark .. `1.0` bright).
    pub fn luminance(self) -> f32 {
        (0.2126 * f32::from(self.r) + 0.7152 * f32::from(self.g) + 0.0722 * f32::from(self.b))
            / 255.0
    }
}

impl fmt::Display for ColorRgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

impl Serialize for ColorRgb {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ColorRgb {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::from_hex(&s).map_err(de::Error::custom)
    }
}

/// 32-bit RGBA color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ColorRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn opaque(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Parse `#RGB`, `#RRGGBB`, or `#RRGGBBAA` (with optional leading `#`).
    pub fn from_hex(input: &str) -> Result<Self> {
        let s = input.trim().trim_start_matches('#');
        if !s.is_ascii() {
            return Err(ConfigError::InvalidColor(input.to_string()));
        }
        match s.len() {
            3 | 6 => Ok(ColorRgb::from_hex(input)?.with_alpha(255)),
            8 => {
                let rgb = ColorRgb::from_hex(&s[0..6])?;
                let a = u8::from_str_radix(&s[6..8], 16)
                    .map_err(|_| ConfigError::InvalidColor(input.to_string()))?;
                Ok(rgb.with_alpha(a))
            }
            _ => Err(ConfigError::InvalidColor(input.to_string())),
        }
    }

    /// Format as `#RRGGBB` when opaque or `#RRGGBBAA` when translucent.
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub const fn rgb(self) -> ColorRgb {
        ColorRgb::new(self.r, self.g, self.b)
    }

    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    pub fn with_alpha_f32(self, a: f32) -> Self {
        let alpha = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self { a: alpha, ..self }
    }

    pub const fn as_u8_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub fn as_f32_array(self) -> [f32; 4] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
            f32::from(self.a) / 255.0,
        ]
    }

    /// Alpha-composite `self` over an opaque `bg` color.
    pub fn blend_over(self, bg: ColorRgb) -> ColorRgb {
        let alpha = f32::from(self.a) / 255.0;
        bg.blend(self.rgb(), alpha)
    }

    /// Linearly interpolate all four channels toward `other`.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: (f32::from(self.r) * inv + f32::from(other.r) * t).round() as u8,
            g: (f32::from(self.g) * inv + f32::from(other.g) * t).round() as u8,
            b: (f32::from(self.b) * inv + f32::from(other.b) * t).round() as u8,
            a: (f32::from(self.a) * inv + f32::from(other.a) * t).round() as u8,
        }
    }
}

impl From<ColorRgb> for ColorRgba {
    fn from(value: ColorRgb) -> Self {
        value.with_alpha(255)
    }
}

impl fmt::Display for ColorRgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for ColorRgba {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ColorRgba {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::from_hex(&s).map_err(de::Error::custom)
    }
}

fn parse_hex_nibble(byte: u8, original: &str) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(ConfigError::InvalidColor(original.to_string())),
    }
}

/// Standard 16-color ANSI terminal palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnsiPalette {
    pub black: ColorRgb,
    pub red: ColorRgb,
    pub green: ColorRgb,
    pub yellow: ColorRgb,
    pub blue: ColorRgb,
    pub magenta: ColorRgb,
    pub cyan: ColorRgb,
    pub white: ColorRgb,
    pub bright_black: ColorRgb,
    pub bright_red: ColorRgb,
    pub bright_green: ColorRgb,
    pub bright_yellow: ColorRgb,
    pub bright_blue: ColorRgb,
    pub bright_magenta: ColorRgb,
    pub bright_cyan: ColorRgb,
    pub bright_white: ColorRgb,
}

impl AnsiPalette {
    /// Return ANSI palette colors as an ordered 16-element array (indices `0..16`).
    pub const fn as_array(&self) -> [ColorRgb; 16] {
        [
            self.black,
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
            self.white,
            self.bright_black,
            self.bright_red,
            self.bright_green,
            self.bright_yellow,
            self.bright_blue,
            self.bright_magenta,
            self.bright_cyan,
            self.bright_white,
        ]
    }

    /// Look up ANSI color by index (`0..=15`).
    pub const fn get(&self, index: u8) -> Option<ColorRgb> {
        let arr = self.as_array();
        if (index as usize) < arr.len() {
            Some(arr[index as usize])
        } else {
            None
        }
    }

    /// Resolve any xterm 256-color index (`0..=255`) using this ANSI 16 palette.
    pub fn resolve_256(&self, index: u8) -> ColorRgb {
        if let Some(base) = self.get(index) {
            return base;
        }
        if (16..=231).contains(&index) {
            const LEVELS: [u8; 6] = [0x00, 0x5F, 0x87, 0xAF, 0xD7, 0xFF];
            let n = index - 16;
            let r = LEVELS[(n / 36) as usize];
            let g = LEVELS[((n / 6) % 6) as usize];
            let b = LEVELS[(n % 6) as usize];
            return ColorRgb::new(r, g, b);
        }
        let gray = 8 + (index - 232) * 10;
        ColorRgb::new(gray, gray, gray)
    }
}

/// Full UI + terminal theme palette.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePalette {
    pub id: String,
    pub name: String,
    pub is_dark: bool,

    // UI chrome & surface layers
    pub chrome_bg: ColorRgba,
    pub surface_bg: ColorRgba,
    pub elevated_bg: ColorRgba,
    pub panel_bg: ColorRgba,
    pub hover_bg: ColorRgba,
    pub active_bg: ColorRgba,
    pub border: ColorRgba,
    pub border_focus: ColorRgba,

    // UI typography
    pub fg_primary: ColorRgba,
    pub fg_secondary: ColorRgba,
    pub fg_muted: ColorRgba,

    // Semantic accents
    pub accent: ColorRgba,
    pub accent_fg: ColorRgba,
    pub accent_soft: ColorRgba,
    pub success: ColorRgba,
    pub warning: ColorRgba,
    pub error: ColorRgba,

    // Terminal surface & highlights
    pub terminal_bg: ColorRgb,
    pub terminal_fg: ColorRgb,
    pub cursor: ColorRgb,
    pub cursor_text: ColorRgb,
    pub selection_bg: ColorRgba,
    pub search_match_bg: ColorRgba,
    pub search_current_bg: ColorRgba,
    pub gutter_running: ColorRgba,
    pub gutter_success: ColorRgba,
    pub gutter_error: ColorRgba,
    pub ansi: AnsiPalette,
}

impl ThemePalette {
    /// Return terminal background color modulated by configured opacity (`0.70..=1.0`).
    pub fn terminal_bg_with_opacity(&self, opacity: f32) -> ColorRgba {
        self.terminal_bg.with_alpha_f32(opacity.clamp(0.70, 1.0))
    }
}

const fn rgb(hex: u32) -> ColorRgb {
    ColorRgb::new(
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

const fn rgba(hex: u32, a: u8) -> ColorRgba {
    ColorRgba::new(
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
        a,
    )
}

/// Default dark theme: `薄雾暮色` (Mist Dusk).
pub fn theme_mist_dusk() -> ThemePalette {
    ThemePalette {
        id: "mist-dusk".into(),
        name: "薄雾暮色".into(),
        is_dark: true,
        chrome_bg: rgba(0x14171C, 0xFF),
        surface_bg: rgba(0x1A1D23, 0xFF),
        elevated_bg: rgba(0x21252D, 0xFF),
        panel_bg: rgba(0x181B21, 0xFF),
        hover_bg: rgba(0xFFFFFF, 0x10),
        active_bg: rgba(0x6EA8FE, 0x22),
        border: rgba(0xFFFFFF, 0x16),
        border_focus: rgba(0x6EA8FE, 0x99),
        fg_primary: rgba(0xE2E6EE, 0xFF),
        fg_secondary: rgba(0xA4AEBF, 0xFF),
        fg_muted: rgba(0x6D7789, 0xFF),
        accent: rgba(0x6EA8FE, 0xFF),
        accent_fg: rgba(0x101318, 0xFF),
        accent_soft: rgba(0x6EA8FE, 0x26),
        success: rgba(0x73C991, 0xFF),
        warning: rgba(0xE5C07B, 0xFF),
        error: rgba(0xE57373, 0xFF),
        terminal_bg: rgb(0x1A1D23),
        terminal_fg: rgb(0xE2E6EE),
        cursor: rgb(0x6EA8FE),
        cursor_text: rgb(0x14171C),
        selection_bg: rgba(0x6EA8FE, 0x45),
        search_match_bg: rgba(0xE5C07B, 0x42),
        search_current_bg: rgba(0xE5C07B, 0xA8),
        gutter_running: rgba(0x6EA8FE, 0xE6),
        gutter_success: rgba(0x73C991, 0xCC),
        gutter_error: rgba(0xE57373, 0xE6),
        ansi: AnsiPalette {
            black: rgb(0x282C34),
            red: rgb(0xE06C75),
            green: rgb(0x73C991),
            yellow: rgb(0xE5C07B),
            blue: rgb(0x6EA8FE),
            magenta: rgb(0xC678DD),
            cyan: rgb(0x56B6C2),
            white: rgb(0xABB2BF),
            bright_black: rgb(0x5C6370),
            bright_red: rgb(0xEF8A92),
            bright_green: rgb(0x98DCAA),
            bright_yellow: rgb(0xF0D197),
            bright_blue: rgb(0x8FBDFE),
            bright_magenta: rgb(0xD69AE8),
            bright_cyan: rgb(0x7ACCD6),
            bright_white: rgb(0xE2E6EE),
        },
    }
}

/// Default light theme: `薄雾晨霜` (Mist Frost).
pub fn theme_mist_frost() -> ThemePalette {
    ThemePalette {
        id: "mist-frost".into(),
        name: "薄雾晨霜".into(),
        is_dark: false,
        chrome_bg: rgba(0xECEFF4, 0xFF),
        surface_bg: rgba(0xF6F7F9, 0xFF),
        elevated_bg: rgba(0xFFFFFF, 0xFF),
        panel_bg: rgba(0xEEF1F6, 0xFF),
        hover_bg: rgba(0x1F2328, 0x0C),
        active_bg: rgba(0x2F6FEB, 0x1A),
        border: rgba(0x1F2328, 0x1C),
        border_focus: rgba(0x2F6FEB, 0xB3),
        fg_primary: rgba(0x23272F, 0xFF),
        fg_secondary: rgba(0x57606A, 0xFF),
        fg_muted: rgba(0x8B949E, 0xFF),
        accent: rgba(0x2F6FEB, 0xFF),
        accent_fg: rgba(0xFFFFFF, 0xFF),
        accent_soft: rgba(0x2F6FEB, 0x1C),
        success: rgba(0x2DA44E, 0xFF),
        warning: rgba(0xBF8700, 0xFF),
        error: rgba(0xCF222E, 0xFF),
        terminal_bg: rgb(0xF6F7F9),
        terminal_fg: rgb(0x23272F),
        cursor: rgb(0x2F6FEB),
        cursor_text: rgb(0xFFFFFF),
        selection_bg: rgba(0x2F6FEB, 0x33),
        search_match_bg: rgba(0xD4A72C, 0x45),
        search_current_bg: rgba(0xD4A72C, 0x9E),
        gutter_running: rgba(0x2F6FEB, 0xE6),
        gutter_success: rgba(0x2DA44E, 0xCC),
        gutter_error: rgba(0xCF222E, 0xE6),
        ansi: AnsiPalette {
            black: rgb(0x24292F),
            red: rgb(0xCF222E),
            green: rgb(0x1A7F37),
            yellow: rgb(0x9A6700),
            blue: rgb(0x0969DA),
            magenta: rgb(0x8250DF),
            cyan: rgb(0x1B7C83),
            white: rgb(0x6E7781),
            bright_black: rgb(0x57606A),
            bright_red: rgb(0xE04F5A),
            bright_green: rgb(0x2DA44E),
            bright_yellow: rgb(0xBF8700),
            bright_blue: rgb(0x2F6FEB),
            bright_magenta: rgb(0x9B6CE8),
            bright_cyan: rgb(0x3192AA),
            bright_white: rgb(0x8C959F),
        },
    }
}

/// Catppuccin Mocha (dark).
pub fn theme_catppuccin_mocha() -> ThemePalette {
    ThemePalette {
        id: "catppuccin-mocha".into(),
        name: "Catppuccin Mocha".into(),
        is_dark: true,
        chrome_bg: rgba(0x181825, 0xFF),
        surface_bg: rgba(0x1E1E2E, 0xFF),
        elevated_bg: rgba(0x26263A, 0xFF),
        panel_bg: rgba(0x1B1B29, 0xFF),
        hover_bg: rgba(0xCDD6F4, 0x10),
        active_bg: rgba(0x89B4FA, 0x24),
        border: rgba(0xCDD6F4, 0x18),
        border_focus: rgba(0x89B4FA, 0xA6),
        fg_primary: rgba(0xCDD6F4, 0xFF),
        fg_secondary: rgba(0xA6ADC8, 0xFF),
        fg_muted: rgba(0x6C7086, 0xFF),
        accent: rgba(0x89B4FA, 0xFF),
        accent_fg: rgba(0x11111B, 0xFF),
        accent_soft: rgba(0x89B4FA, 0x24),
        success: rgba(0xA6E3A1, 0xFF),
        warning: rgba(0xF9E2AF, 0xFF),
        error: rgba(0xF38BA8, 0xFF),
        terminal_bg: rgb(0x1E1E2E),
        terminal_fg: rgb(0xCDD6F4),
        cursor: rgb(0xF5E0DC),
        cursor_text: rgb(0x1E1E2E),
        selection_bg: rgba(0x89B4FA, 0x42),
        search_match_bg: rgba(0xF9E2AF, 0x40),
        search_current_bg: rgba(0xF9E2AF, 0xA0),
        gutter_running: rgba(0x89B4FA, 0xE6),
        gutter_success: rgba(0xA6E3A1, 0xCC),
        gutter_error: rgba(0xF38BA8, 0xE6),
        ansi: AnsiPalette {
            black: rgb(0x45475A),
            red: rgb(0xF38BA8),
            green: rgb(0xA6E3A1),
            yellow: rgb(0xF9E2AF),
            blue: rgb(0x89B4FA),
            magenta: rgb(0xF5C2E7),
            cyan: rgb(0x94E2D5),
            white: rgb(0xBAC2DE),
            bright_black: rgb(0x585B70),
            bright_red: rgb(0xF38BA8),
            bright_green: rgb(0xA6E3A1),
            bright_yellow: rgb(0xF9E2AF),
            bright_blue: rgb(0x89B4FA),
            bright_magenta: rgb(0xF5C2E7),
            bright_cyan: rgb(0x94E2D5),
            bright_white: rgb(0xA6ADC8),
        },
    }
}

/// Catppuccin Latte (light).
pub fn theme_catppuccin_latte() -> ThemePalette {
    ThemePalette {
        id: "catppuccin-latte".into(),
        name: "Catppuccin Latte".into(),
        is_dark: false,
        chrome_bg: rgba(0xE6E9EF, 0xFF),
        surface_bg: rgba(0xEFF1F5, 0xFF),
        elevated_bg: rgba(0xFAFBFD, 0xFF),
        panel_bg: rgba(0xE8EBF1, 0xFF),
        hover_bg: rgba(0x4C4F69, 0x0E),
        active_bg: rgba(0x1E66F5, 0x1A),
        border: rgba(0x4C4F69, 0x1F),
        border_focus: rgba(0x1E66F5, 0xA6),
        fg_primary: rgba(0x4C4F69, 0xFF),
        fg_secondary: rgba(0x6C6F85, 0xFF),
        fg_muted: rgba(0x9CA0B0, 0xFF),
        accent: rgba(0x1E66F5, 0xFF),
        accent_fg: rgba(0xFFFFFF, 0xFF),
        accent_soft: rgba(0x1E66F5, 0x1A),
        success: rgba(0x40A02B, 0xFF),
        warning: rgba(0xDF8E1D, 0xFF),
        error: rgba(0xD20F39, 0xFF),
        terminal_bg: rgb(0xEFF1F5),
        terminal_fg: rgb(0x4C4F69),
        cursor: rgb(0xDC8A78),
        cursor_text: rgb(0xEFF1F5),
        selection_bg: rgba(0x1E66F5, 0x33),
        search_match_bg: rgba(0xDF8E1D, 0x42),
        search_current_bg: rgba(0xDF8E1D, 0x99),
        gutter_running: rgba(0x1E66F5, 0xE6),
        gutter_success: rgba(0x40A02B, 0xCC),
        gutter_error: rgba(0xD20F39, 0xE6),
        ansi: AnsiPalette {
            black: rgb(0x5C5F77),
            red: rgb(0xD20F39),
            green: rgb(0x40A02B),
            yellow: rgb(0xDF8E1D),
            blue: rgb(0x1E66F5),
            magenta: rgb(0xEA76CB),
            cyan: rgb(0x179299),
            white: rgb(0xACB0BE),
            bright_black: rgb(0x6C6F85),
            bright_red: rgb(0xD20F39),
            bright_green: rgb(0x40A02B),
            bright_yellow: rgb(0xDF8E1D),
            bright_blue: rgb(0x1E66F5),
            bright_magenta: rgb(0xEA76CB),
            bright_cyan: rgb(0x179299),
            bright_white: rgb(0xBCC0CC),
        },
    }
}

/// Tokyo Night (dark).
pub fn theme_tokyo_night() -> ThemePalette {
    ThemePalette {
        id: "tokyo-night".into(),
        name: "Tokyo Night".into(),
        is_dark: true,
        chrome_bg: rgba(0x16161E, 0xFF),
        surface_bg: rgba(0x1A1B26, 0xFF),
        elevated_bg: rgba(0x24283B, 0xFF),
        panel_bg: rgba(0x171822, 0xFF),
        hover_bg: rgba(0xC0CAF5, 0x10),
        active_bg: rgba(0x7AA2F7, 0x26),
        border: rgba(0xC0CAF5, 0x16),
        border_focus: rgba(0x7AA2F7, 0xA6),
        fg_primary: rgba(0xC0CAF5, 0xFF),
        fg_secondary: rgba(0x9AA5CE, 0xFF),
        fg_muted: rgba(0x565F89, 0xFF),
        accent: rgba(0x7AA2F7, 0xFF),
        accent_fg: rgba(0x15161E, 0xFF),
        accent_soft: rgba(0x7AA2F7, 0x24),
        success: rgba(0x9ECE6A, 0xFF),
        warning: rgba(0xE0AF68, 0xFF),
        error: rgba(0xF7768E, 0xFF),
        terminal_bg: rgb(0x1A1B26),
        terminal_fg: rgb(0xC0CAF5),
        cursor: rgb(0xC0CAF5),
        cursor_text: rgb(0x1A1B26),
        selection_bg: rgba(0x33467C, 0x99),
        search_match_bg: rgba(0xE0AF68, 0x42),
        search_current_bg: rgba(0xE0AF68, 0xA6),
        gutter_running: rgba(0x7AA2F7, 0xE6),
        gutter_success: rgba(0x9ECE6A, 0xCC),
        gutter_error: rgba(0xF7768E, 0xE6),
        ansi: AnsiPalette {
            black: rgb(0x15161E),
            red: rgb(0xF7768E),
            green: rgb(0x9ECE6A),
            yellow: rgb(0xE0AF68),
            blue: rgb(0x7AA2F7),
            magenta: rgb(0xBB9AF7),
            cyan: rgb(0x7DCFFF),
            white: rgb(0xA9B1D6),
            bright_black: rgb(0x414868),
            bright_red: rgb(0xF7768E),
            bright_green: rgb(0x9ECE6A),
            bright_yellow: rgb(0xE0AF68),
            bright_blue: rgb(0x7AA2F7),
            bright_magenta: rgb(0xBB9AF7),
            bright_cyan: rgb(0x7DCFFF),
            bright_white: rgb(0xC0CAF5),
        },
    }
}

/// Nord (dark).
pub fn theme_nord() -> ThemePalette {
    ThemePalette {
        id: "nord".into(),
        name: "Nord".into(),
        is_dark: true,
        chrome_bg: rgba(0x272C36, 0xFF),
        surface_bg: rgba(0x2E3440, 0xFF),
        elevated_bg: rgba(0x3B4252, 0xFF),
        panel_bg: rgba(0x2B303B, 0xFF),
        hover_bg: rgba(0xECEFF4, 0x10),
        active_bg: rgba(0x88C0D0, 0x24),
        border: rgba(0xECEFF4, 0x18),
        border_focus: rgba(0x88C0D0, 0xA6),
        fg_primary: rgba(0xECEFF4, 0xFF),
        fg_secondary: rgba(0xD8DEE9, 0xFF),
        fg_muted: rgba(0x7B88A1, 0xFF),
        accent: rgba(0x88C0D0, 0xFF),
        accent_fg: rgba(0x242933, 0xFF),
        accent_soft: rgba(0x88C0D0, 0x24),
        success: rgba(0xA3BE8C, 0xFF),
        warning: rgba(0xEBCB8B, 0xFF),
        error: rgba(0xBF616A, 0xFF),
        terminal_bg: rgb(0x2E3440),
        terminal_fg: rgb(0xD8DEE9),
        cursor: rgb(0xD8DEE9),
        cursor_text: rgb(0x2E3440),
        selection_bg: rgba(0x4C566A, 0x99),
        search_match_bg: rgba(0xEBCB8B, 0x42),
        search_current_bg: rgba(0xEBCB8B, 0xA6),
        gutter_running: rgba(0x88C0D0, 0xE6),
        gutter_success: rgba(0xA3BE8C, 0xCC),
        gutter_error: rgba(0xBF616A, 0xE6),
        ansi: AnsiPalette {
            black: rgb(0x3B4252),
            red: rgb(0xBF616A),
            green: rgb(0xA3BE8C),
            yellow: rgb(0xEBCB8B),
            blue: rgb(0x81A1C1),
            magenta: rgb(0xB48EAD),
            cyan: rgb(0x88C0D0),
            white: rgb(0xE5E9F0),
            bright_black: rgb(0x4C566A),
            bright_red: rgb(0xD0737C),
            bright_green: rgb(0xB5CF9E),
            bright_yellow: rgb(0xF3D7A0),
            bright_blue: rgb(0x95B4D4),
            bright_magenta: rgb(0xC5A1BE),
            bright_cyan: rgb(0x8FBCBB),
            bright_white: rgb(0xECEFF4),
        },
    }
}

/// Rosé Pine (dark).
pub fn theme_rose_pine() -> ThemePalette {
    ThemePalette {
        id: "rose-pine".into(),
        name: "Rosé Pine".into(),
        is_dark: true,
        chrome_bg: rgba(0x14121E, 0xFF),
        surface_bg: rgba(0x191724, 0xFF),
        elevated_bg: rgba(0x26233A, 0xFF),
        panel_bg: rgba(0x1F1D2E, 0xFF),
        hover_bg: rgba(0xE0DEF4, 0x10),
        active_bg: rgba(0xC4A7E7, 0x24),
        border: rgba(0xE0DEF4, 0x18),
        border_focus: rgba(0xC4A7E7, 0xA6),
        fg_primary: rgba(0xE0DEF4, 0xFF),
        fg_secondary: rgba(0x908CAA, 0xFF),
        fg_muted: rgba(0x6E6A86, 0xFF),
        accent: rgba(0xC4A7E7, 0xFF),
        accent_fg: rgba(0x191724, 0xFF),
        accent_soft: rgba(0xC4A7E7, 0x24),
        success: rgba(0x9CCFD8, 0xFF),
        warning: rgba(0xF6C177, 0xFF),
        error: rgba(0xEB6F92, 0xFF),
        terminal_bg: rgb(0x191724),
        terminal_fg: rgb(0xE0DEF4),
        cursor: rgb(0x524F67),
        cursor_text: rgb(0xE0DEF4),
        selection_bg: rgba(0x403D52, 0xAA),
        search_match_bg: rgba(0xF6C177, 0x42),
        search_current_bg: rgba(0xF6C177, 0xA6),
        gutter_running: rgba(0xC4A7E7, 0xE6),
        gutter_success: rgba(0x9CCFD8, 0xCC),
        gutter_error: rgba(0xEB6F92, 0xE6),
        ansi: AnsiPalette {
            black: rgb(0x26233A),
            red: rgb(0xEB6F92),
            green: rgb(0x31748F),
            yellow: rgb(0xF6C177),
            blue: rgb(0x9CCFD8),
            magenta: rgb(0xC4A7E7),
            cyan: rgb(0xEBBCBA),
            white: rgb(0xE0DEF4),
            bright_black: rgb(0x6E6A86),
            bright_red: rgb(0xEB6F92),
            bright_green: rgb(0x3E8FB0),
            bright_yellow: rgb(0xF6C177),
            bright_blue: rgb(0x9CCFD8),
            bright_magenta: rgb(0xC4A7E7),
            bright_cyan: rgb(0xEBBCBA),
            bright_white: rgb(0xE0DEF4),
        },
    }
}

/// Return all 7 built-in theme presets in display order.
pub fn builtin_themes() -> Vec<ThemePalette> {
    vec![
        theme_mist_dusk(),
        theme_mist_frost(),
        theme_catppuccin_mocha(),
        theme_catppuccin_latte(),
        theme_tokyo_night(),
        theme_nord(),
        theme_rose_pine(),
    ]
}

/// Resolve a built-in theme by ID or display name (case-insensitive), falling back to `薄雾暮色`.
pub fn resolve_theme(id: &str) -> ThemePalette {
    let needle = id.trim();
    builtin_themes()
        .into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(needle) || t.name.eq_ignore_ascii_case(needle))
        .unwrap_or_else(theme_mist_dusk)
}
