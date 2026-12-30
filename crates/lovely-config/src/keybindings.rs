//! Keybinding actions, chord parser/formatter, and overrideable Windows Terminal / VS Code keymap.

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::error::{ConfigError, Result};

/// All user-bindable actions in LovelyShell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    NewTab,
    ClosePaneOrTab,
    NextTab,
    PrevTab,
    SwitchTab1,
    SwitchTab2,
    SwitchTab3,
    SwitchTab4,
    SwitchTab5,
    SwitchTab6,
    SwitchTab7,
    SwitchTab8,
    SwitchTab9,
    SplitHorizontal,
    SplitVertical,
    FocusPaneLeft,
    FocusPaneRight,
    FocusPaneUp,
    FocusPaneDown,
    ToggleZoomPane,
    ToggleBroadcast,
    ToggleSidebar,
    OpenCommandPalette,
    OpenSearch,
    OpenAiInline,
    OpenSettings,
    Copy,
    Paste,
    PrevCommand,
    NextCommand,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ToggleQuake,
    ToggleLogHighlight,
    ClearTerminal,
    NewWorkspace,
}

impl KeyAction {
    /// Complete ordered list of bindable actions.
    pub const ALL: &'static [KeyAction] = &[
        Self::NewTab,
        Self::ClosePaneOrTab,
        Self::NextTab,
        Self::PrevTab,
        Self::SwitchTab1,
        Self::SwitchTab2,
        Self::SwitchTab3,
        Self::SwitchTab4,
        Self::SwitchTab5,
        Self::SwitchTab6,
        Self::SwitchTab7,
        Self::SwitchTab8,
        Self::SwitchTab9,
        Self::SplitHorizontal,
        Self::SplitVertical,
        Self::FocusPaneLeft,
        Self::FocusPaneRight,
        Self::FocusPaneUp,
        Self::FocusPaneDown,
        Self::ToggleZoomPane,
        Self::ToggleBroadcast,
        Self::ToggleSidebar,
        Self::OpenCommandPalette,
        Self::OpenSearch,
        Self::OpenAiInline,
        Self::OpenSettings,
        Self::Copy,
        Self::Paste,
        Self::PrevCommand,
        Self::NextCommand,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
        Self::ToggleQuake,
        Self::ToggleLogHighlight,
        Self::ClearTerminal,
        Self::NewWorkspace,
    ];

    /// Concise Simplified Chinese UI label (strictly no subtitles or disclaimers).
    pub const fn label(self) -> &'static str {
        match self {
            Self::NewTab => "新建标签",
            Self::ClosePaneOrTab => "关闭窗格",
            Self::NextTab => "下一个标签",
            Self::PrevTab => "上一个标签",
            Self::SwitchTab1 => "切换至标签 1",
            Self::SwitchTab2 => "切换至标签 2",
            Self::SwitchTab3 => "切换至标签 3",
            Self::SwitchTab4 => "切换至标签 4",
            Self::SwitchTab5 => "切换至标签 5",
            Self::SwitchTab6 => "切换至标签 6",
            Self::SwitchTab7 => "切换至标签 7",
            Self::SwitchTab8 => "切换至标签 8",
            Self::SwitchTab9 => "切换至标签 9",
            Self::SplitHorizontal => "左右分屏",
            Self::SplitVertical => "上下分屏",
            Self::FocusPaneLeft => "向左切换窗格",
            Self::FocusPaneRight => "向右切换窗格",
            Self::FocusPaneUp => "向上切换窗格",
            Self::FocusPaneDown => "向下切换窗格",
            Self::ToggleZoomPane => "缩放窗格",
            Self::ToggleBroadcast => "广播输入",
            Self::ToggleSidebar => "切换侧栏",
            Self::OpenCommandPalette => "命令面板",
            Self::OpenSearch => "搜索",
            Self::OpenAiInline => "AI 快捷命令",
            Self::OpenSettings => "设置",
            Self::Copy => "复制",
            Self::Paste => "粘贴",
            Self::PrevCommand => "上一条命令",
            Self::NextCommand => "下一条命令",
            Self::ZoomIn => "放大字号",
            Self::ZoomOut => "缩小字号",
            Self::ZoomReset => "重置字号",
            Self::ToggleQuake => "唤出终端",
            Self::ToggleLogHighlight => "日志高亮",
            Self::ClearTerminal => "清屏",
            Self::NewWorkspace => "新建工作区",
        }
    }

    /// Return 0-based tab index if this action is `SwitchTab1`..=`SwitchTab9`.
    pub const fn tab_index(self) -> Option<usize> {
        match self {
            Self::SwitchTab1 => Some(0),
            Self::SwitchTab2 => Some(1),
            Self::SwitchTab3 => Some(2),
            Self::SwitchTab4 => Some(3),
            Self::SwitchTab5 => Some(4),
            Self::SwitchTab6 => Some(5),
            Self::SwitchTab7 => Some(6),
            Self::SwitchTab8 => Some(7),
            Self::SwitchTab9 => Some(8),
            _ => None,
        }
    }

    /// Build a `SwitchTabN` action from a 1-based tab number (`1..=9`).
    pub const fn switch_tab(one_based: u8) -> Option<Self> {
        match one_based {
            1 => Some(Self::SwitchTab1),
            2 => Some(Self::SwitchTab2),
            3 => Some(Self::SwitchTab3),
            4 => Some(Self::SwitchTab4),
            5 => Some(Self::SwitchTab5),
            6 => Some(Self::SwitchTab6),
            7 => Some(Self::SwitchTab7),
            8 => Some(Self::SwitchTab8),
            9 => Some(Self::SwitchTab9),
            _ => None,
        }
    }
}

/// Modifier key flags for shortcut matching.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        ctrl: false,
        shift: false,
        alt: false,
        super_key: false,
    };
    pub const CTRL: Self = Self {
        ctrl: true,
        shift: false,
        alt: false,
        super_key: false,
    };
    pub const SHIFT: Self = Self {
        ctrl: false,
        shift: true,
        alt: false,
        super_key: false,
    };
    pub const ALT: Self = Self {
        ctrl: false,
        shift: false,
        alt: true,
        super_key: false,
    };
    pub const CTRL_SHIFT: Self = Self {
        ctrl: true,
        shift: true,
        alt: false,
        super_key: false,
    };
    pub const ALT_SHIFT: Self = Self {
        ctrl: false,
        shift: true,
        alt: true,
        super_key: false,
    };

    pub const fn new(ctrl: bool, shift: bool, alt: bool, super_key: bool) -> Self {
        Self {
            ctrl,
            shift,
            alt,
            super_key,
        }
    }

    pub const fn is_empty(self) -> bool {
        !self.ctrl && !self.shift && !self.alt && !self.super_key
    }
}

/// Logical non-modifier key code for shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// Uppercase ASCII letter `'A'..='Z'`.
    Letter(char),
    /// ASCII digit `0..=9`.
    Digit(u8),
    Plus,
    Minus,
    Equals,
    Comma,
    Period,
    Slash,
    Backslash,
    Backtick,
    Semicolon,
    Quote,
    LeftBracket,
    RightBracket,
    Tab,
    Enter,
    Escape,
    Backspace,
    Delete,
    Insert,
    Space,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    /// Function keys `F1..=F12`.
    F(u8),
}

impl KeyCode {
    fn parse_token(token: &str) -> Option<Self> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "+" | "plus" | "add" => return Some(Self::Plus),
            "-" | "minus" | "subtract" => return Some(Self::Minus),
            "=" | "equals" | "equal" => return Some(Self::Equals),
            "," | "comma" => return Some(Self::Comma),
            "." | "period" | "dot" => return Some(Self::Period),
            "/" | "slash" => return Some(Self::Slash),
            "\\" | "backslash" => return Some(Self::Backslash),
            "`" | "backtick" | "grave" | "backquote" => return Some(Self::Backtick),
            ";" | "semicolon" => return Some(Self::Semicolon),
            "'" | "quote" | "apostrophe" => return Some(Self::Quote),
            "[" | "leftbracket" | "bracketleft" => return Some(Self::LeftBracket),
            "]" | "rightbracket" | "bracketright" => return Some(Self::RightBracket),
            "tab" => return Some(Self::Tab),
            "enter" | "return" => return Some(Self::Enter),
            "esc" | "escape" => return Some(Self::Escape),
            "backspace" | "bs" => return Some(Self::Backspace),
            "del" | "delete" => return Some(Self::Delete),
            "ins" | "insert" => return Some(Self::Insert),
            "space" | " " => return Some(Self::Space),
            "home" => return Some(Self::Home),
            "end" => return Some(Self::End),
            "pageup" | "pgup" => return Some(Self::PageUp),
            "pagedown" | "pgdn" => return Some(Self::PageDown),
            "up" | "arrowup" => return Some(Self::Up),
            "down" | "arrowdown" => return Some(Self::Down),
            "left" | "arrowleft" => return Some(Self::Left),
            "right" | "arrowright" => return Some(Self::Right),
            _ => {}
        }

        if let Some(rest) = lower.strip_prefix('f')
            && let Ok(num) = rest.parse::<u8>()
            && (1..=12).contains(&num)
        {
            return Some(Self::F(num));
        }

        let mut chars = trimmed.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if ch.is_ascii_alphabetic() {
                return Some(Self::Letter(ch.to_ascii_uppercase()));
            }
            if ch.is_ascii_digit() {
                return Some(Self::Digit((ch as u8) - b'0'));
            }
        }
        None
    }

    /// Canonical TOML/config token name.
    pub fn canonical_name(self) -> String {
        match self {
            Self::Letter(c) => c.to_ascii_uppercase().to_string(),
            Self::Digit(d) => d.to_string(),
            Self::Plus => "Plus".into(),
            Self::Minus => "Minus".into(),
            Self::Equals => "=".into(),
            Self::Comma => ",".into(),
            Self::Period => ".".into(),
            Self::Slash => "/".into(),
            Self::Backslash => "\\".into(),
            Self::Backtick => "`".into(),
            Self::Semicolon => ";".into(),
            Self::Quote => "'".into(),
            Self::LeftBracket => "[".into(),
            Self::RightBracket => "]".into(),
            Self::Tab => "Tab".into(),
            Self::Enter => "Enter".into(),
            Self::Escape => "Esc".into(),
            Self::Backspace => "Backspace".into(),
            Self::Delete => "Delete".into(),
            Self::Insert => "Insert".into(),
            Self::Space => "Space".into(),
            Self::Home => "Home".into(),
            Self::End => "End".into(),
            Self::PageUp => "PageUp".into(),
            Self::PageDown => "PageDown".into(),
            Self::Up => "Up".into(),
            Self::Down => "Down".into(),
            Self::Left => "Left".into(),
            Self::Right => "Right".into(),
            Self::F(n) => format!("F{n}"),
        }
    }

    /// Compact display keycap symbol for UI badges.
    pub fn badge_name(self) -> String {
        match self {
            Self::Plus => "+".into(),
            Self::Minus => "-".into(),
            Self::Up => "↑".into(),
            Self::Down => "↓".into(),
            Self::Left => "←".into(),
            Self::Right => "→".into(),
            other => other.canonical_name(),
        }
    }
}

/// Combination of modifier flags and a primary key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub modifiers: Modifiers,
    pub key: KeyCode,
}

impl KeyChord {
    pub const fn new(modifiers: Modifiers, key: KeyCode) -> Self {
        Self { modifiers, key }
    }

    /// Parse a chord string such as `"Ctrl+Shift+P"`, `"Ctrl+`"`, `"Alt+Shift+Plus"`, or `"Ctrl+,"`.
    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(ConfigError::InvalidKeyChord(input.to_string()));
        }

        // Handle trailing `++` (e.g., `Alt+Shift++`) by splitting tokens cleanly.
        let mut tokens: Vec<String> = Vec::new();
        let mut buf = String::new();
        let chars: Vec<char> = trimmed.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '+' {
                if !buf.trim().is_empty() {
                    tokens.push(buf.trim().to_string());
                    buf.clear();
                } else if i == chars.len() - 1 {
                    // Bare `+` or trailing `++` denotes the Plus key itself.
                    tokens.push("+".to_string());
                }
            } else {
                buf.push(c);
            }
            i += 1;
        }
        if !buf.trim().is_empty() {
            tokens.push(buf.trim().to_string());
        }

        if tokens.is_empty() {
            return Err(ConfigError::InvalidKeyChord(input.to_string()));
        }

        let mut modifiers = Modifiers::NONE;
        let mut key: Option<KeyCode> = None;

        let last_idx = tokens.len() - 1;
        for (idx, tok) in tokens.iter().enumerate() {
            let lower = tok.to_ascii_lowercase();
            let is_modifier = matches!(
                lower.as_str(),
                "ctrl" | "control" | "shift" | "alt" | "option" | "super" | "win" | "meta" | "cmd"
            );
            if is_modifier && idx < last_idx {
                match lower.as_str() {
                    "ctrl" | "control" => modifiers.ctrl = true,
                    "shift" => modifiers.shift = true,
                    "alt" | "option" => modifiers.alt = true,
                    "super" | "win" | "meta" | "cmd" => modifiers.super_key = true,
                    _ => {}
                }
            } else if idx == last_idx {
                key = KeyCode::parse_token(tok);
            } else {
                return Err(ConfigError::InvalidKeyChord(input.to_string()));
            }
        }

        let key = key.ok_or_else(|| ConfigError::InvalidKeyChord(input.to_string()))?;
        Ok(Self { modifiers, key })
    }

    /// Format compact badge text for UI display (e.g. `Alt+Shift++`, `Ctrl+↑`).
    pub fn display_badge(&self) -> String {
        let mut parts = Vec::with_capacity(5);
        if self.modifiers.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_string());
        }
        if self.modifiers.super_key {
            parts.push("Win".to_string());
        }
        parts.push(self.key.badge_name());
        parts.join("+")
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::with_capacity(5);
        if self.modifiers.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_string());
        }
        if self.modifiers.super_key {
            parts.push("Win".to_string());
        }
        parts.push(self.key.canonical_name());
        f.write_str(&parts.join("+"))
    }
}

impl FromStr for KeyChord {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl Serialize for KeyChord {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for KeyChord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(de::Error::custom)
    }
}

fn default_true() -> bool {
    true
}

/// Serializable user keybinding override entry stored in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindingEntry {
    pub action: KeyAction,
    pub keys: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl KeybindingEntry {
    pub fn new(action: KeyAction, keys: impl Into<String>) -> Self {
        Self {
            action,
            keys: keys.into(),
            enabled: true,
        }
    }
}

/// Default Windows Terminal / VS Code aligned shortcuts.
pub fn default_keybindings() -> Vec<(KeyAction, KeyChord)> {
    use KeyAction::*;
    use KeyCode::*;
    vec![
        (NewTab, KeyChord::new(Modifiers::CTRL_SHIFT, Letter('T'))),
        (
            ClosePaneOrTab,
            KeyChord::new(Modifiers::CTRL_SHIFT, Letter('W')),
        ),
        (NextTab, KeyChord::new(Modifiers::CTRL, Tab)),
        (PrevTab, KeyChord::new(Modifiers::CTRL_SHIFT, Tab)),
        (SwitchTab1, KeyChord::new(Modifiers::CTRL, Digit(1))),
        (SwitchTab2, KeyChord::new(Modifiers::CTRL, Digit(2))),
        (SwitchTab3, KeyChord::new(Modifiers::CTRL, Digit(3))),
        (SwitchTab4, KeyChord::new(Modifiers::CTRL, Digit(4))),
        (SwitchTab5, KeyChord::new(Modifiers::CTRL, Digit(5))),
        (SwitchTab6, KeyChord::new(Modifiers::CTRL, Digit(6))),
        (SwitchTab7, KeyChord::new(Modifiers::CTRL, Digit(7))),
        (SwitchTab8, KeyChord::new(Modifiers::CTRL, Digit(8))),
        (SwitchTab9, KeyChord::new(Modifiers::CTRL, Digit(9))),
        (
            SplitHorizontal,
            KeyChord::new(Modifiers::ALT_SHIFT, Plus),
        ),
        (
            SplitVertical,
            KeyChord::new(Modifiers::ALT_SHIFT, Minus),
        ),
        (FocusPaneLeft, KeyChord::new(Modifiers::ALT, Left)),
        (FocusPaneRight, KeyChord::new(Modifiers::ALT, Right)),
        (FocusPaneUp, KeyChord::new(Modifiers::ALT, Up)),
        (FocusPaneDown, KeyChord::new(Modifiers::ALT, Down)),
        (
            ToggleZoomPane,
            KeyChord::new(Modifiers::CTRL_SHIFT, Letter('Z')),
        ),
        (
            ToggleBroadcast,
            KeyChord::new(Modifiers::CTRL_SHIFT, Letter('B')),
        ),
        (ToggleSidebar, KeyChord::new(Modifiers::CTRL, Letter('B'))),
        (
            OpenCommandPalette,
            KeyChord::new(Modifiers::CTRL_SHIFT, Letter('P')),
        ),
        (
            OpenSearch,
            KeyChord::new(Modifiers::CTRL_SHIFT, Letter('F')),
        ),
        (OpenAiInline, KeyChord::new(Modifiers::CTRL, Letter('K'))),
        (OpenSettings, KeyChord::new(Modifiers::CTRL, Comma)),
        (Copy, KeyChord::new(Modifiers::CTRL_SHIFT, Letter('C'))),
        (Paste, KeyChord::new(Modifiers::CTRL_SHIFT, Letter('V'))),
        (PrevCommand, KeyChord::new(Modifiers::CTRL, Up)),
        (NextCommand, KeyChord::new(Modifiers::CTRL, Down)),
        (ZoomIn, KeyChord::new(Modifiers::CTRL, Equals)),
        (ZoomOut, KeyChord::new(Modifiers::CTRL, Minus)),
        (ZoomReset, KeyChord::new(Modifiers::CTRL, Digit(0))),
        (ToggleQuake, KeyChord::new(Modifiers::CTRL, Backtick)),
        (
            ToggleLogHighlight,
            KeyChord::new(Modifiers::CTRL_SHIFT, Letter('H')),
        ),
        (
            ClearTerminal,
            KeyChord::new(Modifiers::CTRL_SHIFT, Letter('L')),
        ),
        (
            NewWorkspace,
            KeyChord::new(Modifiers::CTRL_SHIFT, Letter('N')),
        ),
    ]
}

/// Resolved bidirectional shortcut lookup map.
#[derive(Debug, Clone)]
pub struct KeybindingMap {
    chord_to_action: HashMap<KeyChord, KeyAction>,
    action_to_chord: HashMap<KeyAction, KeyChord>,
}

impl KeybindingMap {
    /// Construct the default shortcut map.
    pub fn defaults() -> Self {
        let mut chord_to_action = HashMap::new();
        let mut action_to_chord = HashMap::new();
        for (action, chord) in default_keybindings() {
            chord_to_action.insert(chord, action);
            action_to_chord.insert(action, chord);
        }
        Self {
            chord_to_action,
            action_to_chord,
        }
    }

    /// Build a resolved map by applying user TOML overrides on top of defaults.
    pub fn from_overrides(overrides: &[KeybindingEntry]) -> Self {
        let mut map = Self::defaults();
        for entry in overrides {
            // Remove existing binding for this action first.
            if let Some(old_chord) = map.action_to_chord.remove(&entry.action)
                && map.chord_to_action.get(&old_chord) == Some(&entry.action)
            {
                map.chord_to_action.remove(&old_chord);
            }

            if !entry.enabled || entry.keys.trim().is_empty() {
                continue;
            }

            match KeyChord::parse(&entry.keys) {
                Ok(chord) => {
                    // If another action previously owned this chord, detach it cleanly.
                    if let Some(prev_action) = map.chord_to_action.insert(chord, entry.action)
                        && prev_action != entry.action
                    {
                        map.action_to_chord.remove(&prev_action);
                    }
                    map.action_to_chord.insert(entry.action, chord);
                }
                Err(err) => {
                    tracing::warn!(
                        action = ?entry.action,
                        keys = %entry.keys,
                        error = %err,
                        "ignoring invalid user keybinding override"
                    );
                }
            }
        }
        map
    }

    /// Look up the action bound to `chord`.
    pub fn match_chord(&self, chord: &KeyChord) -> Option<KeyAction> {
        if let Some(&action) = self.chord_to_action.get(chord) {
            return Some(action);
        }
        // Ergonomic alias: `Alt+Shift+=` behaves the same as `Alt+Shift+Plus`,
        // and `Ctrl+Plus` behaves the same as `Ctrl+=` on US/ANSI keyboards.
        let alias = match chord.key {
            KeyCode::Equals if chord.modifiers.shift => {
                Some(KeyChord::new(chord.modifiers, KeyCode::Plus))
            }
            KeyCode::Plus if !chord.modifiers.shift => {
                Some(KeyChord::new(chord.modifiers, KeyCode::Equals))
            }
            _ => None,
        };
        alias.and_then(|c| self.chord_to_action.get(&c).copied())
    }

    /// Look up the chord bound to `action`.
    pub fn shortcut_for(&self, action: KeyAction) -> Option<&KeyChord> {
        self.action_to_chord.get(&action)
    }

    /// Format compact badge string for `action`, if bound.
    pub fn shortcut_badge(&self, action: KeyAction) -> Option<String> {
        self.action_to_chord
            .get(&action)
            .map(KeyChord::display_badge)
    }

    /// Enumerate all actions in display order with their currently active chord.
    pub fn entries(&self) -> Vec<(KeyAction, Option<KeyChord>)> {
        KeyAction::ALL
            .iter()
            .copied()
            .map(|action| (action, self.action_to_chord.get(&action).copied()))
            .collect()
    }
}

impl Default for KeybindingMap {
    fn default() -> Self {
        Self::defaults()
    }
}
