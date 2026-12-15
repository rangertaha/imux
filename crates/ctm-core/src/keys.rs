//! Keys: a [`Chord`] is one key with its modifiers, as a binding names it
//! and as the terminal sends it.
//!
//! A binding is written as i3 writes it: `$mod+Shift+h`, `$mod+Return`,
//! `Escape`. `$mod` is the modifier every tree command hangs on
//! ([`ModKey`]): a key held (Alt), or a prefix chord pressed first
//! (`Ctrl+a`, as tmux has it), for the terminals and desktops that keep
//! Alt for themselves.
//!
//! A terminal sends characters, not keys, so a chord is normalised when
//! it is read from an event (`input.rs`): an upper-case letter is the
//! letter with Shift, and with `$mod` the characters a US keyboard has
//! over the digits (`!` … `)`) are the digits with Shift.

use std::fmt;
use std::str::FromStr;

/// A key, without its modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Key {
    /// A character key, lower case for a letter.
    Char(char),
    /// Return.
    Enter,
    /// Escape.
    Esc,
    /// Tab.
    Tab,
    /// The space bar.
    Space,
    /// Backspace.
    Backspace,
    /// Delete.
    Delete,
    /// Insert.
    Insert,
    /// The left arrow.
    Left,
    /// The right arrow.
    Right,
    /// The up arrow.
    Up,
    /// The down arrow.
    Down,
    /// Home.
    Home,
    /// End.
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// A function key.
    F(u8),
}

/// `c`'s one lower-case letter, where Shift on it types `c` again (`H`
/// → `h`, `h` → `h`); none for a letter whose lower case is more than
/// one (`İ`) or that Shift does not make (titlecase `ǅ`): a key read
/// from a terminal, a config and a call alike.
#[must_use]
pub fn lower_of(c: char) -> Option<char> {
    let mut lower = c.to_lowercase();
    let (Some(l), None) = (lower.next(), lower.next()) else {
        return None;
    };
    (l == c || upper_of(l) == Some(c)).then_some(l)
}

/// `c`'s one upper-case letter, as Shift types it: none where it is more
/// than one (`ß` → `SS`).
#[must_use]
pub fn upper_of(c: char) -> Option<char> {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) => Some(u),
        _ => None,
    }
}

/// The names a config may give a key that is not written as itself: i3's
/// (X11's) and the plain ones.
const NAMES: &[(&str, Key)] = &[
    ("return", Key::Enter),
    ("enter", Key::Enter),
    ("escape", Key::Esc),
    ("esc", Key::Esc),
    ("tab", Key::Tab),
    ("space", Key::Space),
    ("backspace", Key::Backspace),
    ("delete", Key::Delete),
    ("insert", Key::Insert),
    ("left", Key::Left),
    ("right", Key::Right),
    ("up", Key::Up),
    ("down", Key::Down),
    ("home", Key::Home),
    ("end", Key::End),
    ("prior", Key::PageUp),
    ("pageup", Key::PageUp),
    ("next", Key::PageDown),
    ("pagedown", Key::PageDown),
    ("comma", Key::Char(',')),
    ("period", Key::Char('.')),
    ("colon", Key::Char(':')),
    ("semicolon", Key::Char(';')),
    ("question", Key::Char('?')),
    ("slash", Key::Char('/')),
    ("plus", Key::Char('+')),
    ("minus", Key::Char('-')),
    ("equal", Key::Char('=')),
    ("bracketleft", Key::Char('[')),
    ("bracketright", Key::Char(']')),
    ("backslash", Key::Char('\\')),
    ("bar", Key::Char('|')),
    ("grave", Key::Char('`')),
    // The rest of X11's names for what Shift makes, as i3 users write
    // them (`bindsym percent`).
    ("exclam", Key::Char('!')),
    ("at", Key::Char('@')),
    ("numbersign", Key::Char('#')),
    ("dollar", Key::Char('$')),
    ("percent", Key::Char('%')),
    ("asciicircum", Key::Char('^')),
    ("ampersand", Key::Char('&')),
    ("asterisk", Key::Char('*')),
    ("parenleft", Key::Char('(')),
    ("parenright", Key::Char(')')),
    ("underscore", Key::Char('_')),
    ("braceleft", Key::Char('{')),
    ("braceright", Key::Char('}')),
    ("quotedbl", Key::Char('"')),
    ("apostrophe", Key::Char('\'')),
    ("asciitilde", Key::Char('~')),
    ("less", Key::Char('<')),
    ("greater", Key::Char('>')),
];

/// The characters a US keyboard has over its other keys' symbols, with
/// those symbols.
const SHIFTED_SYMBOLS: &[(char, char)] = &[
    ('<', ','),
    ('>', '.'),
    ('?', '/'),
    (':', ';'),
    ('"', '\''),
    ('{', '['),
    ('}', ']'),
    ('|', '\\'),
    ('_', '-'),
    ('+', '='),
    ('~', '`'),
];

/// The character Shift makes of key `c` on a US keyboard (`3` → `#`, `,`
/// → `<`), as a terminal that sends characters sends it: none for a key
/// that is no digit or symbol.
#[must_use]
pub fn shifted_char(c: char) -> Option<char> {
    SHIFTED_DIGITS
        .iter()
        .chain(SHIFTED_SYMBOLS)
        .find(|(_, under)| *under == c)
        .map(|(over, _)| *over)
}

/// The characters a US keyboard has over the digits, with their digits.
const SHIFTED_DIGITS: &[(char, char)] = &[
    ('!', '1'),
    ('@', '2'),
    ('#', '3'),
    ('$', '4'),
    ('%', '5'),
    ('^', '6'),
    ('&', '7'),
    ('*', '8'),
    ('(', '9'),
    (')', '0'),
];

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Char(c) => write!(f, "{c}"),
            Self::Enter => f.write_str("Return"),
            Self::Esc => f.write_str("Escape"),
            Self::Tab => f.write_str("Tab"),
            Self::Space => f.write_str("Space"),
            Self::Backspace => f.write_str("BackSpace"),
            Self::Delete => f.write_str("Delete"),
            Self::Insert => f.write_str("Insert"),
            Self::Left => f.write_str("Left"),
            Self::Right => f.write_str("Right"),
            Self::Up => f.write_str("Up"),
            Self::Down => f.write_str("Down"),
            Self::Home => f.write_str("Home"),
            Self::End => f.write_str("End"),
            Self::PageUp => f.write_str("PageUp"),
            Self::PageDown => f.write_str("PageDown"),
            Self::F(n) => write!(f, "F{n}"),
        }
    }
}

impl FromStr for Key {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let lower = text.to_lowercase();
        if let Some((_, key)) = NAMES.iter().find(|(name, _)| *name == lower) {
            return Ok(*key);
        }
        if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
            && (1..=12).contains(&n)
        {
            return Ok(Self::F(n));
        }
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            // The case stays: a chord reads an upper-case letter as the
            // letter with Shift, and a leader key keeps it as written.
            (Some(c), None) if !c.is_whitespace() => Ok(Self::Char(c)),
            _ => Err(KeyError(text.to_owned())),
        }
    }
}

/// A key name no key has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError(pub String);

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no key is named {:?}", self.0)
    }
}

impl std::error::Error for KeyError {}

/// One key with its modifiers.
// Four modifiers, each held or not, independently: flags are what they are.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Chord {
    /// `$mod`: held with the key, or pressed before it as the prefix.
    pub modifier: bool,
    /// Ctrl.
    pub ctrl: bool,
    /// Alt, when it is not `$mod`.
    pub alt: bool,
    /// Shift.
    pub shift: bool,
    /// The key.
    pub key: Key,
}

impl Chord {
    /// `key` alone.
    #[must_use]
    pub const fn plain(key: Key) -> Self {
        Self {
            modifier: false,
            ctrl: false,
            alt: false,
            shift: false,
            key,
        }
    }

    /// `$mod` and `key`.
    #[must_use]
    pub const fn with_mod(key: Key) -> Self {
        Self {
            modifier: true,
            ..Self::plain(key)
        }
    }

    /// This chord with Shift.
    #[must_use]
    pub const fn shifted(mut self) -> Self {
        self.shift = true;
        self
    }

    /// Whether this chord erases the character before the cursor in a
    /// line of text: Backspace, as a terminal sends it either way (DEL,
    /// or ^H, which comes as Ctrl+h), as readline takes both.
    #[must_use]
    pub fn erases(&self) -> bool {
        !self.modifier
            && !self.alt
            && match self.key {
                Key::Backspace => true,
                Key::Char('h') => self.ctrl && !self.shift,
                _ => false,
            }
    }

    /// The character this chord types into a line of text, when it types
    /// one: a character key or the space bar, with Shift at most.
    #[must_use]
    pub fn typed(&self) -> Option<char> {
        if self.modifier || self.ctrl || self.alt {
            return None;
        }
        match self.key {
            Key::Space => Some(' '),
            Key::Char(c) if self.shift => c.to_uppercase().next(),
            Key::Char(c) => Some(c),
            _ => None,
        }
    }

    /// The shifted-digit form of a chord whose key is the character over
    /// a digit (`!` for Shift+1), as a terminal sends it: None for any
    /// other chord.
    #[must_use]
    pub fn shifted_digit(self) -> Option<Self> {
        let Key::Char(c) = self.key else { return None };
        let (_, digit) = SHIFTED_DIGITS.iter().find(|(over, _)| *over == c)?;
        Some(Self {
            key: Key::Char(*digit),
            shift: true,
            ..self
        })
    }

    /// Whether a terminal can ever send this chord: Shift with a key that
    /// is neither a letter nor a digit arrives as the character it makes
    /// (`Shift+comma` is `<`), and `$mod` with the character over a digit
    /// arrives as `$mod+Shift+` the digit. Bound as written, either would
    /// never fire.
    #[must_use]
    pub fn can_arrive(&self) -> bool {
        let Key::Char(c) = self.key else { return true };
        let symbol_with_shift = self.shift && !c.is_alphabetic() && !c.is_ascii_digit();
        let digit_symbol_under_mod =
            self.modifier && SHIFTED_DIGITS.iter().any(|(over, _)| *over == c);
        !(symbol_with_shift || digit_symbol_under_mod)
    }

    /// This chord as typed with `$mod` let go: what under [`Self::under_mod`]
    /// it came from, a digit with Shift the character over it again
    /// (`$mod+Shift+1` was `!`). For a `$mod` key handed to a program.
    #[must_use]
    pub fn as_typed(mut self) -> Self {
        self.modifier = false;
        if self.shift
            && let Key::Char(c) = self.key
            && let Some((over, _)) = SHIFTED_DIGITS.iter().find(|(_, digit)| *digit == c)
        {
            self.key = Key::Char(*over);
            self.shift = false;
        }
        self
    }

    /// This chord as one `$mod` was held or prefixed for: a character
    /// over a digit is the digit with Shift.
    #[must_use]
    pub fn under_mod(mut self) -> Self {
        self.modifier = true;
        if let Key::Char(c) = self.key
            && let Some((_, digit)) = SHIFTED_DIGITS.iter().find(|(over, _)| *over == c)
        {
            self.key = Key::Char(*digit);
            self.shift = true;
        }
        self
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.modifier, "$mod"),
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
        ] {
            if held {
                write!(f, "{name}+")?;
            }
        }
        self.key.fmt(f)
    }
}

impl FromStr for Chord {
    type Err = KeyError;

    /// Reads `$mod+Shift+h`: modifiers, then one key, joined by `+`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (mods, key) = match text.rsplit_once('+') {
            // `$mod+plus` is the way to write the plus key; a trailing
            // `+` is the key itself.
            Some((mods, "")) => (mods.strip_suffix('+').unwrap_or(mods), "+"),
            Some((mods, key)) => (mods, key),
            None => ("", text),
        };
        let mut chord = Self::plain(key.parse()?);
        // An upper-case letter is the letter with Shift, as a terminal
        // sends it (`H` is `Shift+h`), so it never replaces the
        // lower-case binding; any letter, not only ASCII, where Shift
        // gives it back (İ is a character of its own, as the terminal's
        // key reads it).
        if let Key::Char(c) = chord.key
            && let Some(lower) = lower_of(c)
            && lower != c
        {
            chord.key = Key::Char(lower);
            chord.shift = true;
        }
        for name in mods.split('+').filter(|name| !name.is_empty()) {
            match name.to_lowercase().as_str() {
                "$mod" => chord.modifier = true,
                "ctrl" | "control" => chord.ctrl = true,
                "alt" | "mod1" => chord.alt = true,
                "shift" => chord.shift = true,
                _ => return Err(KeyError(name.to_owned())),
            }
        }
        Ok(chord)
    }
}

/// What `$mod` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModKey {
    /// Alt, held with the key: i3's `Mod1`.
    Alt,
    /// A chord pressed before the key, as tmux's prefix is.
    Prefix(Chord),
}

impl ModKey {
    /// Its name, as help shows it: `Alt`, `Ctrl+a`.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Alt => "Alt".to_owned(),
            Self::Prefix(chord) => chord.to_string(),
        }
    }
}

impl FromStr for ModKey {
    type Err = KeyError;

    /// Reads what `set $mod` is given: `Mod1` or `Alt`, or a chord to
    /// use as the prefix (`Ctrl+a`).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.to_lowercase().as_str() {
            "mod1" | "alt" => Ok(Self::Alt),
            _ => {
                let chord: Chord = text.parse()?;
                if chord.modifier || !(chord.ctrl || chord.alt) {
                    return Err(KeyError(text.to_owned()));
                }
                Ok(Self::Prefix(chord))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backspace_erases_as_a_terminal_sends_it_either_way() {
        let erases = |text: &str| text.parse::<Chord>().is_ok_and(|chord| chord.erases());
        assert!(erases("BackSpace"));
        // ^H, as many terminals send Backspace.
        assert!(erases("Ctrl+h"));
        assert!(!erases("h"));
        assert!(!erases("$mod+Ctrl+h"));
        assert!(!erases("Ctrl+Shift+h"));
    }

    #[test]
    fn a_binding_reads_as_i3_writes_it_and_prints_back() {
        for (text, shown) in [
            ("$mod+Shift+h", "$mod+Shift+h"),
            ("$mod+Return", "$mod+Return"),
            ("$mod+comma", "$mod+,"),
            ("Escape", "Escape"),
            ("$mod+Shift+space", "$mod+Shift+Space"),
            ("question", "?"),
            ("Ctrl+a", "Ctrl+a"),
            ("$mod++", "$mod++"),
            ("F5", "F5"),
        ] {
            assert_eq!(
                text.parse::<Chord>().map(|chord| chord.to_string()),
                Ok(shown.to_owned())
            );
        }
    }

    #[test]
    fn a_capital_is_its_letter_with_shift_where_shift_gives_it_back() {
        let read = |text: &str| text.parse::<Chord>().ok();
        assert_eq!(read("H"), Some(Chord::plain(Key::Char('h')).shifted()));
        assert_eq!(read("É"), Some(Chord::plain(Key::Char('é')).shifted()));
        // As a terminal's key reads them: characters of their own.
        assert_eq!(read("İ"), Some(Chord::plain(Key::Char('İ'))));
        assert_eq!(read("\u{212a}"), Some(Chord::plain(Key::Char('\u{212a}'))));
        assert_eq!(upper_of('ß'), None);
    }

    #[test]
    fn a_name_no_key_or_modifier_has_is_refused() {
        assert_eq!(
            "$mod+nokey".parse::<Chord>(),
            Err(KeyError("nokey".to_owned()))
        );
        assert_eq!(
            "Hyper+h".parse::<Chord>(),
            Err(KeyError("Hyper".to_owned()))
        );
        assert!("".parse::<Chord>().is_err());
    }

    #[test]
    fn a_digit_typed_under_mod_with_shift_is_read_from_the_character_over_it() {
        let bang = Chord::plain(Key::Char('!'));
        assert_eq!(bang.under_mod(), Chord::with_mod(Key::Char('1')).shifted());
        assert_eq!(
            Chord::plain(Key::Char('h')).under_mod(),
            Chord::with_mod(Key::Char('h'))
        );
    }

    #[test]
    fn a_chord_types_its_character_unless_a_modifier_is_held() {
        assert_eq!(Chord::plain(Key::Char('h')).typed(), Some('h'));
        assert_eq!(Chord::plain(Key::Char('h')).shifted().typed(), Some('H'));
        assert_eq!(Chord::plain(Key::Space).typed(), Some(' '));
        assert_eq!(Chord::with_mod(Key::Char('h')).typed(), None);
        assert_eq!(Chord::plain(Key::Enter).typed(), None);
    }

    #[test]
    fn mod_is_alt_or_a_prefix_chord_with_a_modifier_of_its_own() {
        assert_eq!("Mod1".parse(), Ok(ModKey::Alt));
        assert_eq!(
            "Ctrl+a".parse(),
            Ok(ModKey::Prefix(Chord {
                ctrl: true,
                ..Chord::plain(Key::Char('a'))
            }))
        );
        assert!(
            "a".parse::<ModKey>().is_err(),
            "a plain key would take every key typed"
        );
    }
}
