//! The terminal's key events, read as chords.
//!
//! A terminal sends characters, not keys: an upper-case letter arrives as
//! itself, with or without Shift reported, and Shift+Tab as a key of its
//! own. [`chord`] normalises them to what a binding names: the letter
//! with Shift, Tab with Shift, a symbol with no Shift at all.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::keys::{Chord, Key, lower_of, shifted_char};

/// The chord of a key event as the terminal sent it, `$mod` not yet
/// told from Alt. None for a key release, and for a key that is only
/// a modifier.
#[must_use]
pub fn chord(event: &KeyEvent) -> Option<Chord> {
    if event.kind == KeyEventKind::Release {
        return None;
    }
    let mods = event.modifiers;
    let mut shift = mods.contains(KeyModifiers::SHIFT);
    let key = match event.code {
        KeyCode::Char(' ') => Key::Space,
        // A capital is its letter with Shift, where Shift gives it back:
        // one whose lower case is more than one letter (İ), or which
        // Shift does not make (titlecase ǅ), is a character of its own.
        KeyCode::Char(c) if c.is_alphabetic() => {
            if let Some(lower) = lower_of(c) {
                shift = shift || lower != c;
                Key::Char(lower)
            } else {
                shift = false;
                Key::Char(c)
            }
        }
        // A terminal that tells keys apart (kitty's keyboard protocol)
        // reports the key under a symbol with Shift held (`3`, Shift):
        // taken as the character it makes, as every other terminal sends
        // it (`#`).
        KeyCode::Char(c) => {
            let made = if shift { shifted_char(c) } else { None };
            shift = false;
            Key::Char(made.unwrap_or(c))
        }
        KeyCode::Enter => Key::Enter,
        KeyCode::Esc => Key::Esc,
        KeyCode::Tab => Key::Tab,
        KeyCode::BackTab => {
            shift = true;
            Key::Tab
        }
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Insert => Key::Insert,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::F(n) => Key::F(n),
        _ => return None,
    };
    Some(Chord {
        modifier: false,
        ctrl: mods.contains(KeyModifiers::CONTROL),
        alt: mods.contains(KeyModifiers::ALT),
        shift,
        key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn a_digit_or_symbol_with_shift_held_is_the_character_it_makes() {
        let read = |code, mods| chord(&event(code, mods)).unwrap_or_else(|| panic!("a chord"));
        let mods = KeyModifiers::ALT | KeyModifiers::SHIFT;
        let three = read(KeyCode::Char('3'), mods);
        assert_eq!(
            (three.key, three.shift, three.alt),
            (Key::Char('#'), false, true)
        );
        assert_eq!(read(KeyCode::Char(','), mods).key, Key::Char('<'));
        // As every other terminal sends them: the same chords.
        assert_eq!(three, read(KeyCode::Char('#'), KeyModifiers::ALT));
        // Space keeps its Shift: $mod+Shift+space is not $mod+space.
        let space = read(KeyCode::Char(' '), mods);
        assert_eq!((space.key, space.shift), (Key::Space, true));
    }

    #[test]
    fn an_upper_case_letter_is_the_letter_with_shift() {
        let alt_h = chord(&event(KeyCode::Char('H'), KeyModifiers::ALT));
        assert_eq!(
            alt_h,
            Some(Chord {
                alt: true,
                shift: true,
                ..Chord::plain(Key::Char('h'))
            })
        );
        // A capital Shift cannot give back is a character of its own.
        let dotted = chord(&event(KeyCode::Char('İ'), KeyModifiers::SHIFT));
        assert_eq!(dotted, Some(Chord::plain(Key::Char('İ'))));
        let title = chord(&event(KeyCode::Char('ǅ'), KeyModifiers::NONE));
        assert_eq!(title, Some(Chord::plain(Key::Char('ǅ'))));
        let e = chord(&event(KeyCode::Char('É'), KeyModifiers::NONE));
        assert_eq!(e, Some(Chord::plain(Key::Char('é')).shifted()));
        let insert = chord(&event(KeyCode::Insert, KeyModifiers::NONE));
        assert_eq!(insert, Some(Chord::plain(Key::Insert)));
        let back_tab = chord(&event(KeyCode::BackTab, KeyModifiers::NONE));
        assert_eq!(back_tab, Some(Chord::plain(Key::Tab).shifted()));
    }

    #[test]
    fn a_symbol_carries_no_shift_until_mod_makes_it_a_digit() {
        let Some(bang) = chord(&event(KeyCode::Char('!'), KeyModifiers::SHIFT)) else {
            panic!("a character is a chord");
        };
        assert_eq!(bang, Chord::plain(Key::Char('!')));
        assert_eq!(bang.under_mod(), Chord::with_mod(Key::Char('1')).shifted());
    }

    #[test]
    fn a_release_and_a_bare_modifier_are_no_chord() {
        let mut release = event(KeyCode::Char('a'), KeyModifiers::NONE);
        release.kind = KeyEventKind::Release;
        assert_eq!(chord(&release), None);
    }
}
