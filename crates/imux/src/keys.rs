//! A key as a terminal program reads it: the bytes an xterm sends.

use ctm::{Chord, Key};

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
        Key::Tab => out.push(b'\t'),
        Key::Esc => out.push(0x1b),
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

/// `c` in upper case, as Shift types it.
fn upper(c: char) -> char {
    c.to_uppercase().next().unwrap_or(c)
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
}
