//! Complete xterm / VT220 key, paste, focus, and SGR 1006 / X10 mouse byte encoding.

use crate::snapshot::TermModeFlags;

/// Logical key input forwarded from CPUI to the terminal PTY.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TermKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    /// Function key F1..=F12.
    F(u8),
    Enter,
    Backspace,
    Tab,
    Escape,
    /// Printable or control-target Unicode character.
    Char(char),
}

/// Active keyboard modifier state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct InputModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl InputModifiers {
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
    };

    #[inline]
    pub const fn is_empty(self) -> bool {
        !self.shift && !self.ctrl && !self.alt
    }

    /// Standard xterm CSI modifier parameter `m` (`1` when unmodified, `2..=8` when modified).
    #[inline]
    pub const fn xterm_param(self) -> u8 {
        1 + if self.shift { 1 } else { 0 }
            + if self.alt { 2 } else { 0 }
            + if self.ctrl { 4 } else { 0 }
    }
}

/// Encode a key press into VT / xterm byte sequences for ConPTY stdin.
pub fn encode_key(key: TermKey, mods: InputModifiers, mode: TermModeFlags) -> Option<Vec<u8>> {
    let m = mods.xterm_param();

    match key {
        TermKey::Up | TermKey::Down | TermKey::Right | TermKey::Left | TermKey::Home | TermKey::End => {
            let suffix = match key {
                TermKey::Up => 'A',
                TermKey::Down => 'B',
                TermKey::Right => 'C',
                TermKey::Left => 'D',
                TermKey::Home => 'H',
                TermKey::End => 'F',
                _ => unreachable!(),
            };
            if m > 1 {
                Some(format!("\x1b[1;{m}{suffix}").into_bytes())
            } else if mode.app_cursor {
                Some(format!("\x1bO{suffix}").into_bytes())
            } else {
                Some(format!("\x1b[{suffix}").into_bytes())
            }
        }
        TermKey::Insert | TermKey::Delete | TermKey::PageUp | TermKey::PageDown => {
            let code = match key {
                TermKey::Insert => 2,
                TermKey::Delete => 3,
                TermKey::PageUp => 5,
                TermKey::PageDown => 6,
                _ => unreachable!(),
            };
            if m > 1 {
                Some(format!("\x1b[{code};{m}~").into_bytes())
            } else {
                Some(format!("\x1b[{code}~").into_bytes())
            }
        }
        TermKey::F(n) => encode_function_key(n, m),
        TermKey::Enter => {
            let mut out = Vec::with_capacity(3);
            if mods.alt {
                out.push(0x1B);
            }
            out.push(b'\r');
            if mode.line_feed_new_line {
                out.push(b'\n');
            }
            Some(out)
        }
        TermKey::Backspace => {
            let byte = if mods.ctrl { 0x08 } else { 0x7F };
            if mods.alt {
                Some(vec![0x1B, byte])
            } else {
                Some(vec![byte])
            }
        }
        TermKey::Tab => {
            if mods.shift {
                Some(b"\x1b[Z".to_vec())
            } else if mods.alt {
                Some(vec![0x1B, b'\t'])
            } else {
                Some(vec![b'\t'])
            }
        }
        TermKey::Escape => {
            if mods.alt {
                Some(vec![0x1B, 0x1B])
            } else {
                Some(vec![0x1B])
            }
        }
        TermKey::Char(ch) => encode_char(ch, mods),
    }
}

fn encode_function_key(n: u8, m: u8) -> Option<Vec<u8>> {
    match n {
        1..=4 => {
            let suffix = match n {
                1 => 'P',
                2 => 'Q',
                3 => 'R',
                4 => 'S',
                _ => unreachable!(),
            };
            if m > 1 {
                Some(format!("\x1b[1;{m}{suffix}").into_bytes())
            } else {
                Some(format!("\x1bO{suffix}").into_bytes())
            }
        }
        5..=12 => {
            // Standard VT220 numbering (note gaps at 16 and 22).
            let code = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => unreachable!(),
            };
            if m > 1 {
                Some(format!("\x1b[{code};{m}~").into_bytes())
            } else {
                Some(format!("\x1b[{code}~").into_bytes())
            }
        }
        _ => None,
    }
}

fn encode_char(ch: char, mods: InputModifiers) -> Option<Vec<u8>> {
    if mods.ctrl {
        let ctrl_byte = match ch {
            'a'..='z' => Some((ch as u8) - b'a' + 1),
            'A'..='Z' => Some((ch as u8) - b'A' + 1),
            ' ' | '@' | '2' => Some(0x00),
            '[' | '3' => Some(0x1B),
            '\\' | '4' => Some(0x1C),
            ']' | '5' => Some(0x1D),
            '^' | '6' => Some(0x1E),
            '_' | '/' | '-' | '7' => Some(0x1F),
            '?' | '8' => Some(0x7F),
            _ => None,
        };
        if let Some(b) = ctrl_byte {
            return if mods.alt {
                Some(vec![0x1B, b])
            } else {
                Some(vec![b])
            };
        }
        // Windows AltGr fallback: Ctrl+Alt with non-ASCII / composed printable text.
        if mods.alt {
            let mut buf = [0u8; 4];
            return Some(ch.encode_utf8(&mut buf).as_bytes().to_vec());
        }
        return None;
    }

    let mut buf = [0u8; 4];
    let utf8 = ch.encode_utf8(&mut buf).as_bytes();
    if mods.alt {
        let mut out = Vec::with_capacity(1 + utf8.len());
        out.push(0x1B);
        out.extend_from_slice(utf8);
        Some(out)
    } else {
        Some(utf8.to_vec())
    }
}

/// Encode pasted text, honoring `TermMode::BRACKETED_PASTE` and sanitizing breakout sequences.
pub fn encode_paste(text: &str, bracketed_paste: bool) -> Vec<u8> {
    if bracketed_paste {
        // Strip embedded `\x1b[201~` (security: prevents escaping bracketed paste).
        let sanitized = text.replace("\x1b[201~", "").replace("\r\n", "\r");
        let mut out = Vec::with_capacity(sanitized.len() + 12);
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(sanitized.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
        out
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// Encode focus-in / focus-out report when `TermMode::FOCUS_IN_OUT` is active.
pub fn encode_focus(focused: bool, mode: TermModeFlags) -> Option<&'static [u8]> {
    if !mode.focus_in_out {
        return None;
    }
    Some(if focused { b"\x1b[I" } else { b"\x1b[O" })
}

/// Mouse button / wheel kind for VT mouse reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    /// Buttonless motion (mode 1003) or legacy X10 release.
    None,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

/// Mouse action kind for VT mouse reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseAction {
    Press,
    Release,
    Move,
}

/// Encode a mouse event using SGR 1006 (or legacy X10 fallback when `!sgr_mouse`).
///
/// `col` and `row` are 0-based viewport cell indices (converted to 1-based on wire).
/// Returns `None` if the active terminal mouse modes do not request this event.
pub fn encode_mouse_sgr(
    button: MouseButton,
    action: MouseAction,
    col: usize,
    row: usize,
    mods: InputModifiers,
    mode: TermModeFlags,
) -> Option<Vec<u8>> {
    if !mode.mouse_mode_active() {
        return None;
    }

    match action {
        MouseAction::Press | MouseAction::Release => {}
        MouseAction::Move => {
            if button == MouseButton::None {
                if !mode.mouse_motion {
                    return None;
                }
            } else if !mode.mouse_drag && !mode.mouse_motion {
                return None;
            }
        }
    }

    let is_wheel = matches!(
        button,
        MouseButton::WheelUp
            | MouseButton::WheelDown
            | MouseButton::WheelLeft
            | MouseButton::WheelRight
    );
    if is_wheel && action == MouseAction::Release {
        return None;
    }

    let base: u8 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::None => 3,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
        MouseButton::WheelLeft => 66,
        MouseButton::WheelRight => 67,
    };

    let mut cb = base;
    if mods.shift {
        cb |= 4;
    }
    if mods.alt {
        cb |= 8;
    }
    if mods.ctrl {
        cb |= 16;
    }
    if action == MouseAction::Move {
        cb |= 32;
    }

    if mode.sgr_mouse {
        let cx = col + 1;
        let cy = row + 1;
        let suffix = if action == MouseAction::Release {
            'm'
        } else {
            'M'
        };
        Some(format!("\x1b[<{cb};{cx};{cy}{suffix}").into_bytes())
    } else {
        // Legacy X10 / Normal encoding (clamped to 223).
        let x10_cb = if action == MouseAction::Release {
            (cb & !0b11) | 3
        } else {
            cb
        };
        let cx = (col + 1).min(223) as u8;
        let cy = (row + 1).min(223) as u8;
        Some(vec![0x1B, b'[', b'M', 32 + x10_cb, 32 + cx, 32 + cy])
    }
}

/// Encode mouse wheel steps on alt-screen when `ALTERNATE_SCROLL` is active and `!MOUSE_MODE`
/// (`delta_lines > 0` = scroll up -> Arrow Up; `delta_lines < 0` = scroll down -> Arrow Down).
pub fn encode_alternate_scroll(delta_lines: i32, mode: TermModeFlags) -> Option<Vec<u8>> {
    if !mode.alt_screen || !mode.alternate_scroll || mode.mouse_mode_active() || delta_lines == 0 {
        return None;
    }
    let key = if delta_lines > 0 {
        TermKey::Up
    } else {
        TermKey::Down
    };
    let seq = encode_key(key, InputModifiers::NONE, mode)?;
    let count = delta_lines.unsigned_abs().min(32) as usize;
    let mut out = Vec::with_capacity(seq.len() * count);
    for _ in 0..count {
        out.extend_from_slice(&seq);
    }
    Some(out)
}
