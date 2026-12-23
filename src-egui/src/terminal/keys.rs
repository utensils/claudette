//! egui keys → Ghostty key-encoder keys.
//!
//! egui reports logical keys (`Key::A` is whatever produces "a" on the
//! active layout), which matches the W3C-style codes Ghostty's encoder
//! expects closely enough for terminal use. `unshifted` is the codepoint
//! the key produces without Shift; the Kitty protocol reports it and the
//! legacy encoder uses it to build Ctrl/Alt sequences.

use egui::Key as E;
use libghostty_vt::key::{Key as G, Mods};

/// `(ghostty key, unshifted codepoint)` for an egui key.
pub fn map_key(key: E) -> Option<(G, Option<char>)> {
    let letter = |g: G, c: char| Some((g, Some(c)));
    Some(match key {
        E::ArrowDown => (G::ArrowDown, None),
        E::ArrowLeft => (G::ArrowLeft, None),
        E::ArrowRight => (G::ArrowRight, None),
        E::ArrowUp => (G::ArrowUp, None),
        E::Escape => (G::Escape, None),
        E::Tab => (G::Tab, Some('\t')),
        E::Backspace => (G::Backspace, None),
        E::Enter => (G::Enter, Some('\r')),
        E::Space => (G::Space, Some(' ')),
        E::Insert => (G::Insert, None),
        E::Delete => (G::Delete, None),
        E::Home => (G::Home, None),
        E::End => (G::End, None),
        E::PageUp => (G::PageUp, None),
        E::PageDown => (G::PageDown, None),
        E::Comma => (G::Comma, Some(',')),
        E::Backslash | E::Pipe => (G::Backslash, Some('\\')),
        E::Slash | E::Questionmark => (G::Slash, Some('/')),
        E::OpenBracket | E::OpenCurlyBracket => (G::BracketLeft, Some('[')),
        E::CloseBracket | E::CloseCurlyBracket => (G::BracketRight, Some(']')),
        E::Backtick => (G::Backquote, Some('`')),
        E::Minus => (G::Minus, Some('-')),
        E::Period => (G::Period, Some('.')),
        E::Plus | E::Equals => (G::Equal, Some('=')),
        E::Semicolon | E::Colon => (G::Semicolon, Some(';')),
        E::Quote => (G::Quote, Some('\'')),
        E::Exclamationmark => (G::Digit1, Some('1')),
        E::Num0 => (G::Digit0, Some('0')),
        E::Num1 => (G::Digit1, Some('1')),
        E::Num2 => (G::Digit2, Some('2')),
        E::Num3 => (G::Digit3, Some('3')),
        E::Num4 => (G::Digit4, Some('4')),
        E::Num5 => (G::Digit5, Some('5')),
        E::Num6 => (G::Digit6, Some('6')),
        E::Num7 => (G::Digit7, Some('7')),
        E::Num8 => (G::Digit8, Some('8')),
        E::Num9 => (G::Digit9, Some('9')),
        E::A => return letter(G::A, 'a'),
        E::B => return letter(G::B, 'b'),
        E::C => return letter(G::C, 'c'),
        E::D => return letter(G::D, 'd'),
        E::E => return letter(G::E, 'e'),
        E::F => return letter(G::F, 'f'),
        E::G => return letter(G::G, 'g'),
        E::H => return letter(G::H, 'h'),
        E::I => return letter(G::I, 'i'),
        E::J => return letter(G::J, 'j'),
        E::K => return letter(G::K, 'k'),
        E::L => return letter(G::L, 'l'),
        E::M => return letter(G::M, 'm'),
        E::N => return letter(G::N, 'n'),
        E::O => return letter(G::O, 'o'),
        E::P => return letter(G::P, 'p'),
        E::Q => return letter(G::Q, 'q'),
        E::R => return letter(G::R, 'r'),
        E::S => return letter(G::S, 's'),
        E::T => return letter(G::T, 't'),
        E::U => return letter(G::U, 'u'),
        E::V => return letter(G::V, 'v'),
        E::W => return letter(G::W, 'w'),
        E::X => return letter(G::X, 'x'),
        E::Y => return letter(G::Y, 'y'),
        E::Z => return letter(G::Z, 'z'),
        E::F1 => (G::F1, None),
        E::F2 => (G::F2, None),
        E::F3 => (G::F3, None),
        E::F4 => (G::F4, None),
        E::F5 => (G::F5, None),
        E::F6 => (G::F6, None),
        E::F7 => (G::F7, None),
        E::F8 => (G::F8, None),
        E::F9 => (G::F9, None),
        E::F10 => (G::F10, None),
        E::F11 => (G::F11, None),
        E::F12 => (G::F12, None),
        E::F13 => (G::F13, None),
        E::F14 => (G::F14, None),
        E::F15 => (G::F15, None),
        E::F16 => (G::F16, None),
        E::F17 => (G::F17, None),
        E::F18 => (G::F18, None),
        E::F19 => (G::F19, None),
        E::F20 => (G::F20, None),
        E::F21 => (G::F21, None),
        E::F22 => (G::F22, None),
        E::F23 => (G::F23, None),
        E::F24 => (G::F24, None),
        _ => return None,
    })
}

/// egui modifiers → Ghostty modifier bits. `Cmd` maps to Super.
pub fn map_mods(m: egui::Modifiers) -> Mods {
    let mut out = Mods::empty();
    if m.shift {
        out |= Mods::SHIFT;
    }
    if m.ctrl {
        out |= Mods::CTRL;
    }
    if m.alt {
        out |= Mods::ALT;
    }
    if m.mac_cmd {
        out |= Mods::SUPER;
    }
    out
}

/// True for keys whose press produces text (and so is followed by an
/// `Event::Text` when no Ctrl/Cmd modifier is held). Those presses are
/// encoded together with the text that follows them.
pub fn produces_text(key: E) -> bool {
    !matches!(
        key,
        E::ArrowDown
            | E::ArrowLeft
            | E::ArrowRight
            | E::ArrowUp
            | E::Escape
            | E::Tab
            | E::Backspace
            | E::Enter
            | E::Insert
            | E::Delete
            | E::Home
            | E::End
            | E::PageUp
            | E::PageDown
    ) && !is_function_key(key)
}

fn is_function_key(key: E) -> bool {
    matches!(
        key,
        E::F1
            | E::F2
            | E::F3
            | E::F4
            | E::F5
            | E::F6
            | E::F7
            | E::F8
            | E::F9
            | E::F10
            | E::F11
            | E::F12
            | E::F13
            | E::F14
            | E::F15
            | E::F16
            | E::F17
            | E::F18
            | E::F19
            | E::F20
            | E::F21
            | E::F22
            | E::F23
            | E::F24
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_letters_digits_and_named_keys() {
        assert_eq!(map_key(E::A), Some((G::A, Some('a'))));
        assert_eq!(map_key(E::Num7), Some((G::Digit7, Some('7'))));
        assert_eq!(map_key(E::Enter), Some((G::Enter, Some('\r'))));
        assert_eq!(map_key(E::F12), Some((G::F12, None)));
        assert_eq!(map_key(E::Copy), None);
    }

    #[test]
    fn text_keys_wait_for_their_text_event() {
        assert!(produces_text(E::A));
        assert!(produces_text(E::Space));
        assert!(!produces_text(E::Enter));
        assert!(!produces_text(E::ArrowUp));
        assert!(!produces_text(E::F5));
    }

    #[test]
    fn command_maps_to_super() {
        let m = map_mods(egui::Modifiers {
            mac_cmd: true,
            shift: true,
            ..Default::default()
        });
        assert!(m.contains(Mods::SUPER | Mods::SHIFT));
        assert!(!m.contains(Mods::CTRL));
    }
}
