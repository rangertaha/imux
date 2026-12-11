//! A client's keys read as its system's terminals send them.
//!
//! On macOS a terminal not set to send Option as Meta (Terminal.app's
//! default, iTerm2's) types Option's character instead: Option+h is `˙`,
//! Option+1 `¡`. With `option_as_alt on`, a client on `mac`
//! ([`crate::caps::Os`]) has them read as the Alt keys they were pressed
//! as when that key is bound in the mode the keys are read in, so `$mod`
//! keys work with the terminal as it comes; a character whose key is not
//! bound is typed. Off (the default), and elsewhere, `˙` is typed: `ß`,
//! `ø`, `ç` are letters of other layouts, typed without Option.
//!
//! The characters are the US layout's. Option+e, i, n, u and the
//! backtick wait for the next key (an accent): the letters they make
//! (`Ó`, `Á`) are typed, never keys; their accent alone, the key then
//! Space (`´ ˆ ˜ ¨`), reads as Option and that key, so Option+i then
//! Space is `$mod+i`, out of INPUT. Shift+Option+e, i, n, u type the
//! same accents, so they read as the unshifted keys; the backtick's
//! accent is the backtick itself, never a key.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::caps::Os;

/// The accents Option+e, i, n, u type, followed by Space, and their key.
const MAC_ACCENTS: &[(char, char)] = &[('´', 'e'), ('ˆ', 'i'), ('˜', 'n'), ('¨', 'u')];

/// Option and a key on a US Mac keyboard, the character it types first,
/// then the key: unshifted, then with Shift.
const MAC_OPTION: &[(char, char)] = &[
    ('å', 'a'),
    ('∫', 'b'),
    ('ç', 'c'),
    ('∂', 'd'),
    ('ƒ', 'f'),
    ('©', 'g'),
    ('˙', 'h'),
    ('∆', 'j'),
    ('˚', 'k'),
    ('¬', 'l'),
    ('µ', 'm'),
    ('ø', 'o'),
    ('π', 'p'),
    ('œ', 'q'),
    ('®', 'r'),
    ('ß', 's'),
    ('†', 't'),
    ('√', 'v'),
    ('∑', 'w'),
    ('≈', 'x'),
    ('¥', 'y'),
    ('Ω', 'z'),
    ('¡', '1'),
    ('™', '2'),
    ('£', '3'),
    ('¢', '4'),
    ('∞', '5'),
    ('§', '6'),
    ('¶', '7'),
    ('•', '8'),
    ('ª', '9'),
    ('º', '0'),
    ('–', '-'),
    ('≠', '='),
    ('“', '['),
    ('‘', ']'),
    ('«', '\\'),
    ('…', ';'),
    ('æ', '\''),
    ('≤', ','),
    ('≥', '.'),
    ('÷', '/'),
    // With Shift.
    ('Å', 'A'),
    ('ı', 'B'),
    ('Ç', 'C'),
    ('˝', 'G'),
    ('\u{f8ff}', 'K'),
    ('Ø', 'O'),
    ('∏', 'P'),
    ('Œ', 'Q'),
    ('‰', 'R'),
    ('ˇ', 'T'),
    ('◊', 'V'),
    ('„', 'W'),
    ('˛', 'X'),
    ('¸', 'Z'),
    ('⁄', '!'),
    ('€', '@'),
    ('‹', '#'),
    ('›', '$'),
    ('ﬁ', '%'),
    ('ﬂ', '^'),
    ('‡', '&'),
    ('°', '*'),
    ('·', '('),
    ('‚', ')'),
    ('—', '_'),
    ('±', '+'),
    ('”', '{'),
    ('’', '}'),
    ('»', '|'),
    ('Æ', '"'),
    ('¯', '<'),
    ('˘', '>'),
    ('¿', '?'),
];

/// `key` as a client on `os` meant it: on `mac` with `option_as_alt`,
/// a character Option types read as Alt and its key, as a terminal
/// sending Option as Meta sends it (ESC and the key: an upper-case
/// letter with Shift too), when `bound` says that key is bound now;
/// else the character, typed.
pub(crate) fn read(
    os: Os,
    option_as_alt: bool,
    key: KeyEvent,
    bound: impl Fn(&KeyEvent) -> bool,
) -> KeyEvent {
    if os != Os::Mac || !option_as_alt {
        return key;
    }
    let KeyCode::Char(typed) = key.code else {
        return key;
    };
    // Typed alone: Option and Shift at most, never Ctrl's or Alt's own.
    if key
        .modifiers
        .intersects(!(KeyModifiers::SHIFT | KeyModifiers::NONE))
    {
        return key;
    }
    let Some((_, pressed)) = MAC_OPTION
        .iter()
        .chain(MAC_ACCENTS)
        .find(|(option, _)| *option == typed)
    else {
        return key;
    };
    let mut modifiers = KeyModifiers::ALT;
    if pressed.is_ascii_uppercase() {
        modifiers |= KeyModifiers::SHIFT;
    }
    let pressed = KeyEvent {
        code: KeyCode::Char(*pressed),
        modifiers,
        ..key
    };
    if bound(&pressed) { pressed } else { key }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), modifiers)
    }

    /// Read on a Mac with `option_as_alt` on, every key bound.
    fn on_mac(key: KeyEvent) -> KeyEvent {
        read(Os::Mac, true, key, |_| true)
    }

    #[test]
    fn options_characters_are_alt_keys_on_a_mac_only() {
        let alt = |c| key(c, KeyModifiers::ALT);
        assert_eq!(on_mac(key('˙', KeyModifiers::NONE)), alt('h'));
        assert_eq!(on_mac(key('∆', KeyModifiers::NONE)), alt('j'));
        assert_eq!(on_mac(key('¡', KeyModifiers::NONE)), alt('1'));
        // Shift's letter: as ESC and the capital reads, Shift too.
        assert_eq!(
            on_mac(key('Å', KeyModifiers::SHIFT)),
            key('A', KeyModifiers::ALT | KeyModifiers::SHIFT)
        );
        assert_eq!(on_mac(key('⁄', KeyModifiers::SHIFT)), alt('!'));
        // Elsewhere, and what Option does not type, as it came.
        for os in [Os::Nix, Os::Win] {
            assert_eq!(
                read(os, true, key('˙', KeyModifiers::NONE), |_| true),
                key('˙', KeyModifiers::NONE)
            );
        }
        for kept in [
            key('h', KeyModifiers::NONE),
            key('h', KeyModifiers::ALT),
            key('é', KeyModifiers::NONE),
            key('˙', KeyModifiers::CONTROL),
            // A dead key's letter: typed, never a key.
            key('Ó', KeyModifiers::SHIFT),
            key('Á', KeyModifiers::SHIFT),
        ] {
            assert_eq!(on_mac(kept), kept);
        }
        // An accent then Space: Option and its key, out of INPUT with ˆ.
        assert_eq!(on_mac(key('ˆ', KeyModifiers::NONE)), alt('i'));
        assert_eq!(on_mac(key('´', KeyModifiers::NONE)), alt('e'));
        // One character a key: none read as two.
        let mut seen = std::collections::HashSet::new();
        for (option, _) in MAC_OPTION.iter().chain(MAC_ACCENTS) {
            assert!(seen.insert(option), "{option} twice");
        }
    }

    #[test]
    fn letters_are_typed_unless_asked_and_their_key_bound() {
        let letters = ['ß', 'ø', 'Ó', 'ç', '•', 'å', '©', '…'];
        for c in letters {
            let typed = key(c, KeyModifiers::NONE);
            // `option_as_alt` off, the default: typed, bound or not.
            assert_eq!(read(Os::Mac, false, typed, |_| true), typed, "{c} off");
            // On, its key not bound: typed.
            assert_eq!(read(Os::Mac, true, typed, |_| false), typed, "{c} unbound");
        }
        // On, only the bound key read as one.
        let only_h = |pressed: &KeyEvent| pressed.code == KeyCode::Char('h');
        assert_eq!(
            read(Os::Mac, true, key('˙', KeyModifiers::NONE), only_h),
            key('h', KeyModifiers::ALT)
        );
        assert_eq!(
            read(Os::Mac, true, key('ß', KeyModifiers::NONE), only_h),
            key('ß', KeyModifiers::NONE)
        );
    }
}
