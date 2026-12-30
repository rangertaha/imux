//! A key as a terminal program reads it: the bytes an xterm sends.

use i3tui_tiles::{Chord, Key};
use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

/// What the terminal's modes change in how keys are sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Modes {
    /// DECCKM: the arrows, Home and End as `ESC O x` rather than `ESC [ x`.
    pub(crate) application_cursor: bool,
}

/// The xterm modifier parameter (`1 + shift + 2*alt + 4*ctrl`), or none
/// when no modifier is held.
fn modifier(chord: &Chord) -> Option<u8> {
    let n = u8::from(chord.shift) + 2 * u8::from(chord.alt) + 4 * u8::from(chord.ctrl);
    (n > 0).then_some(n + 1)
}

/// The key word `word` names, as imux names it (`Ctrl+c`) or tmux does
/// (`C-c`, `BSpace`), when it is one a terminal sends; else why not. The
/// one reader of a key word: `imux send`, `pane.keys` (MCP's
/// `press_keys` too) and a terminal's `key` command, so a word one takes
/// every other takes, and one checked before anything is sent.
pub(crate) fn key_word(word: &str) -> Result<Chord, String> {
    let name = crate::key_name(word).unwrap_or_else(|| word.to_owned());
    name.parse::<Chord>()
        .ok()
        .filter(|chord| {
            // `$mod` is imux's own: no program is sent it.
            !name.contains(char::is_whitespace)
                && !chord.modifier
                && encode(chord, Modes::default()).is_some()
        })
        .ok_or_else(|| format!("no key {word}"))
}

/// The bytes `chord` sends to a program in a terminal in `modes`; none
/// for a chord no terminal sends.
pub(crate) fn encode(chord: &Chord, modes: Modes) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    match chord.key {
        Key::Char(c) => {
            let c = if chord.shift { upper(c) } else { c };
            if chord.ctrl {
                out.push(control(c)?);
            } else {
                let mut buf = [0; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            if chord.alt {
                out.insert(0, 0x1b);
            }
        }
        Key::Space => {
            out.push(if chord.ctrl { 0 } else { b' ' });
            if chord.alt {
                out.insert(0, 0x1b);
            }
        }
        Key::Enter => {
            if chord.alt {
                out.push(0x1b);
            }
            out.push(b'\r');
        }
        Key::Tab if chord.shift => out.extend_from_slice(b"\x1b[Z"),
        // Alt is sent as ESC before the key, as on a letter.
        Key::Tab | Key::Esc => {
            if chord.alt {
                out.push(0x1b);
            }
            out.push(if chord.key == Key::Tab { b'\t' } else { 0x1b });
        }
        Key::Backspace => {
            if chord.alt {
                out.push(0x1b);
            }
            out.push(if chord.ctrl { 0x08 } else { 0x7f });
        }
        Key::Up => cursor(&mut out, b'A', chord, modes),
        Key::Down => cursor(&mut out, b'B', chord, modes),
        Key::Right => cursor(&mut out, b'C', chord, modes),
        Key::Left => cursor(&mut out, b'D', chord, modes),
        Key::Home => cursor(&mut out, b'H', chord, modes),
        Key::End => cursor(&mut out, b'F', chord, modes),
        Key::Insert => tilde(&mut out, 2, chord),
        Key::Delete => tilde(&mut out, 3, chord),
        Key::PageUp => tilde(&mut out, 5, chord),
        Key::PageDown => tilde(&mut out, 6, chord),
        Key::F(n @ 1..=4) => {
            let last = b"PQRS"[usize::from(n - 1)];
            match modifier(chord) {
                Some(m) => out.extend_from_slice(format!("\x1b[1;{m}{}", last as char).as_bytes()),
                None => out.extend_from_slice(&[0x1b, b'O', last]),
            }
        }
        Key::F(n) => {
            let code = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => return None,
            };
            tilde(&mut out, code, chord);
        }
    }
    Some(out)
}

/// `c` in upper case, as Shift types it: itself where that is more than
/// one letter (`ß`, whose upper case is `SS`).
fn upper(c: char) -> char {
    i3tui_tiles::keys::upper_of(c).unwrap_or(c)
}

/// The control character Ctrl+`c` sends.
fn control(c: char) -> Option<u8> {
    let byte = u8::try_from(u32::from(c)).ok()?;
    Some(match byte.to_ascii_lowercase() {
        b @ b'a'..=b'z' => b - b'a' + 1,
        b'@' | b'2' | b' ' => 0,
        b'[' | b'3' => 0x1b,
        b'\\' | b'4' => 0x1c,
        b']' | b'5' => 0x1d,
        b'^' | b'6' => 0x1e,
        b'_' | b'-' | b'7' => 0x1f,
        b'?' | b'8' => 0x7f,
        _ => return None,
    })
}

/// An arrow, Home or End: `ESC [ x`, `ESC O x` in application mode, or
/// `ESC [ 1 ; m x` with modifiers.
fn cursor(out: &mut Vec<u8>, last: u8, chord: &Chord, modes: Modes) {
    match modifier(chord) {
        Some(m) => out.extend_from_slice(format!("\x1b[1;{m}{}", last as char).as_bytes()),
        None if modes.application_cursor => out.extend_from_slice(&[0x1b, b'O', last]),
        None => out.extend_from_slice(&[0x1b, b'[', last]),
    }
}

/// A key sent as `ESC [ n ~`, or `ESC [ n ; m ~` with modifiers.
fn tilde(out: &mut Vec<u8>, code: u8, chord: &Chord) {
    match modifier(chord) {
        Some(m) => out.extend_from_slice(format!("\x1b[{code};{m}~").as_bytes()),
        None => out.extend_from_slice(format!("\x1b[{code}~").as_bytes()),
    }
}

/// The bytes the mouse's `event` sends to a program that asked for the
/// mouse in `mode`, encoded as `encoding`: none for an event the mode
/// does not report, or a cell the encoding cannot name.
pub(crate) fn mouse(
    event: MouseEvent,
    mode: vt100::MouseProtocolMode,
    encoding: vt100::MouseProtocolEncoding,
) -> Option<Vec<u8>> {
    use vt100::MouseProtocolMode as Mode;
    let button = |button: MouseButton| match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    let (code, release) = match event.kind {
        _ if mode == Mode::None => return None,
        MouseEventKind::Down(b) => (button(b), false),
        MouseEventKind::Up(b) if mode != Mode::Press => (button(b), true),
        MouseEventKind::Drag(b) if matches!(mode, Mode::ButtonMotion | Mode::AnyMotion) => {
            (button(b) + 32, false)
        }
        MouseEventKind::Moved if mode == Mode::AnyMotion => (3 + 32, false),
        MouseEventKind::ScrollUp => (64, false),
        MouseEventKind::ScrollDown => (65, false),
        MouseEventKind::ScrollLeft => (66, false),
        MouseEventKind::ScrollRight => (67, false),
        _ => return None,
    };
    let mut code: u16 = code;
    if event.modifiers.contains(KeyModifiers::SHIFT) {
        code += 4;
    }
    if event.modifiers.contains(KeyModifiers::ALT) {
        code += 8;
    }
    if event.modifiers.contains(KeyModifiers::CONTROL) {
        code += 16;
    }
    let (col, row) = (event.column + 1, event.row + 1);
    match encoding {
        vt100::MouseProtocolEncoding::Sgr => {
            let last = if release { 'm' } else { 'M' };
            Some(format!("\x1b[<{code};{col};{row}{last}").into_bytes())
        }
        legacy => {
            // Before SGR a release names no button.
            let code = if release { 3 + (code & !3) } else { code };
            let mut out = b"\x1b[M".to_vec();
            for value in [code, col, row] {
                let value = u32::from(value) + 32;
                if legacy == vt100::MouseProtocolEncoding::Utf8 {
                    let c = char::from_u32(value).filter(|_| value < 2048)?;
                    let mut buf = [0; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                } else {
                    out.push(u8::try_from(value).ok()?);
                }
            }
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(keys: &str, modes: Modes) -> Vec<u8> {
        let Ok(chord) = keys.parse::<Chord>() else {
            panic!("{keys} is a key");
        };
        encode(&chord, modes).unwrap_or_default()
    }

    #[test]
    fn plain_and_shifted_characters() {
        assert_eq!(sent("a", Modes::default()), b"a");
        assert_eq!(sent("A", Modes::default()), b"A");
        assert_eq!(sent("é", Modes::default()), "é".as_bytes());
        // One letter, never the first of two: ß's upper case is SS.
        assert_eq!(sent("Shift+ß", Modes::default()), "ß".as_bytes());
        assert_eq!(sent("İ", Modes::default()), "İ".as_bytes());
    }

    #[test]
    fn control_and_alt() {
        assert_eq!(sent("Ctrl+c", Modes::default()), [3]);
        assert_eq!(sent("Ctrl+bracketleft", Modes::default()), [0x1b]);
        assert_eq!(sent("Ctrl+space", Modes::default()), [0]);
        let mut chord = Chord::plain(Key::Char('x'));
        chord.alt = true;
        assert_eq!(encode(&chord, Modes::default()), Some(b"\x1bx".to_vec()));
    }

    #[test]
    fn named_keys() {
        assert_eq!(sent("Return", Modes::default()), b"\r");
        assert_eq!(sent("BackSpace", Modes::default()), [0x7f]);
        assert_eq!(sent("Shift+Tab", Modes::default()), b"\x1b[Z");
        assert_eq!(sent("Delete", Modes::default()), b"\x1b[3~");
        assert_eq!(sent("Insert", Modes::default()), b"\x1b[2~");
        // Alt before Tab or Escape is ESC first, as before a letter.
        assert_eq!(sent("Tab", Modes::default()), b"\t");
        let mut chord = Chord::plain(Key::Tab);
        chord.alt = true;
        assert_eq!(encode(&chord, Modes::default()), Some(b"\x1b\t".to_vec()));
        chord.key = Key::Esc;
        assert_eq!(encode(&chord, Modes::default()), Some(b"\x1b\x1b".to_vec()));
        assert_eq!(sent("F1", Modes::default()), b"\x1bOP");
        assert_eq!(sent("F5", Modes::default()), b"\x1b[15~");
    }

    #[test]
    fn arrows_follow_the_cursor_mode_and_take_modifiers() {
        assert_eq!(sent("Up", Modes::default()), b"\x1b[A");
        let app = Modes {
            application_cursor: true,
        };
        assert_eq!(sent("Up", app), b"\x1bOA");
        assert_eq!(sent("Ctrl+Left", app), b"\x1b[1;5D");
        assert_eq!(sent("Shift+Right", Modes::default()), b"\x1b[1;2C");
    }

    fn at(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn the_mouse_as_programs_asked_for_it() {
        use vt100::{MouseProtocolEncoding as E, MouseProtocolMode as M};
        let click = at(MouseEventKind::Down(MouseButton::Left), 4, 2);
        let release = at(MouseEventKind::Up(MouseButton::Left), 4, 2);
        let drag = at(MouseEventKind::Drag(MouseButton::Left), 5, 2);
        let wheel = at(MouseEventKind::ScrollUp, 0, 0);
        assert_eq!(mouse(click, M::None, E::Sgr), None);
        assert_eq!(
            mouse(click, M::Press, E::Sgr),
            Some(b"\x1b[<0;5;3M".to_vec())
        );
        assert_eq!(mouse(release, M::Press, E::Sgr), None);
        assert_eq!(
            mouse(release, M::PressRelease, E::Sgr),
            Some(b"\x1b[<0;5;3m".to_vec())
        );
        assert_eq!(mouse(drag, M::PressRelease, E::Sgr), None);
        assert_eq!(
            mouse(drag, M::ButtonMotion, E::Sgr),
            Some(b"\x1b[<32;6;3M".to_vec())
        );
        assert_eq!(
            mouse(wheel, M::Press, E::Sgr),
            Some(b"\x1b[<64;1;1M".to_vec())
        );
        assert_eq!(
            mouse(click, M::Press, E::Default),
            Some(vec![0x1b, b'[', b'M', 32, 32 + 5, 32 + 3])
        );
        assert_eq!(
            mouse(release, M::PressRelease, E::Default),
            Some(vec![0x1b, b'[', b'M', 32 + 3, 32 + 5, 32 + 3])
        );
        // Shift adds 4, as Alt 8 and Ctrl 16.
        let mut shifted = click;
        shifted.modifiers = KeyModifiers::SHIFT;
        assert_eq!(
            mouse(shifted, M::Press, E::Sgr),
            Some(b"\x1b[<4;5;3M".to_vec())
        );
        let far = at(MouseEventKind::Down(MouseButton::Left), 300, 0);
        assert_eq!(mouse(far, M::Press, E::Default), None);
        assert!(mouse(far, M::Press, E::Utf8).is_some());
    }
}
