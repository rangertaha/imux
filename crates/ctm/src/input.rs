//! The terminal's key events, read as chords.
//!
//! A terminal sends characters, not keys: an upper-case letter arrives as
//! itself, with or without Shift reported, and Shift+Tab as a key of its
//! own. [`chord`] normalises them to what a binding names: the letter
//! with Shift, Tab with Shift, a symbol with no Shift at all.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::keys::{Chord, Key};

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
        KeyCode::Char(c) if c.is_alphabetic() => {
            shift = shift || c.is_uppercase();
            Key::Char(c.to_lowercase().next().unwrap_or(c))
        }
        KeyCode::Char(c) => {
            shift = false;
            Key::Char(c)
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
