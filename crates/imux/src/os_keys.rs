//! A client's keys read as its system's terminals send them.
//!
//! On macOS a terminal not set to send Option as Meta (Terminal.app's
//! default, iTerm2's) types Option's character instead: Option+h is `˙`,
//! Option+1 `¡`. A client on `mac` ([`crate::caps::Os`]) has them read as
//! the Alt keys they were pressed as, so `$mod` keys work with the
//! terminal as it comes, and only there: elsewhere `˙` is typed.
//!
//! The characters are the US layout's, and the ones it types at once:
//! Option+e, i, n, u and the backtick wait for the next key (an accent),
//! so they reach no terminal alone. Their accent typed alone (Option+i
//! then Space, `ˆ`) reads as the key itself: `$mod+i` (leave INPUT) is
//! Option+i Space there, or `$mod+Esc`.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::caps::Os;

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
    // The dead keys' accents, typed alone: the key itself.
    ('´', 'e'),
    ('ˆ', 'i'),
    ('˜', 'n'),
    ('¨', 'u'),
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
    ('Î', 'D'),
    ('Ï', 'F'),
    ('˝', 'G'),
    ('Ó', 'H'),
    ('Ô', 'J'),
    ('\u{f8ff}', 'K'),
    ('Ò', 'L'),
    ('Â', 'M'),
    ('Ø', 'O'),
    ('∏', 'P'),
    ('Œ', 'Q'),
    ('‰', 'R'),
    ('Í', 'S'),
    ('ˇ', 'T'),
    ('◊', 'V'),
    ('„', 'W'),
    ('˛', 'X'),
    ('Á', 'Y'),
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
    ('Ú', ':'),
    ('Æ', '"'),
    ('¯', '<'),
    ('˘', '>'),
    ('¿', '?'),
];

/// `key` as a client on `os` meant it: on `mac`, a character Option
/// types read as Alt and its key, as a terminal sending Option as Meta
/// sends it (ESC and the key: an upper-case letter with Shift too).
pub(crate) fn read(os: Os, key: KeyEvent) -> KeyEvent {
    if os != Os::Mac {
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
    let Some((_, pressed)) = MAC_OPTION.iter().find(|(option, _)| *option == typed) else {
        return key;
    };
    let mut modifiers = KeyModifiers::ALT;
    if pressed.is_ascii_uppercase() {
        modifiers |= KeyModifiers::SHIFT;
    }
    KeyEvent {
        code: KeyCode::Char(*pressed),
        modifiers,
        ..key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), modifiers)
    }

    #[test]
    fn options_characters_are_alt_keys_on_a_mac_only() {
        let alt = |c| key(c, KeyModifiers::ALT);
        assert_eq!(read(Os::Mac, key('˙', KeyModifiers::NONE)), alt('h'));
        assert_eq!(read(Os::Mac, key('∆', KeyModifiers::NONE)), alt('j'));
        assert_eq!(read(Os::Mac, key('¡', KeyModifiers::NONE)), alt('1'));
        assert_eq!(read(Os::Mac, key('ˆ', KeyModifiers::NONE)), alt('i'));
        // Shift's letter: as ESC and the capital reads, Shift too.
        assert_eq!(
            read(Os::Mac, key('Ó', KeyModifiers::SHIFT)),
            key('H', KeyModifiers::ALT | KeyModifiers::SHIFT)
        );
        assert_eq!(read(Os::Mac, key('⁄', KeyModifiers::SHIFT)), alt('!'));
        // Elsewhere, and what Option does not type, as it came.
        for os in [Os::Nix, Os::Win] {
            assert_eq!(
                read(os, key('˙', KeyModifiers::NONE)),
                key('˙', KeyModifiers::NONE)
            );
        }
        for kept in [
            key('h', KeyModifiers::NONE),
            key('h', KeyModifiers::ALT),
            key('é', KeyModifiers::NONE),
            key('˙', KeyModifiers::CONTROL),
        ] {
            assert_eq!(read(Os::Mac, kept), kept);
        }
        // One character a key: none read as two.
        let mut seen = std::collections::HashSet::new();
        for (option, _) in MAC_OPTION {
            assert!(seen.insert(option), "{option} twice");
        }
    }
}
