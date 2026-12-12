//! A component's modes and their keys, read with vim's grammar.
//!
//! A component declares its modes ([`Keymaps`]): each a name, the word
//! shown for it (`NORMAL`), the line its pane's border is drawn with,
//! whether it takes counts and whether it takes text, and its keys
//! ([`Bind`]): a sequence of chords (`zg`, `Ctrl+d`), the action it
//! names, what it does, and its role: an action, a motion, or an
//! operator that waits for a motion.
//!
//! [`Reader`] turns keys into what they mean ([`Step`]): a count before
//! an action repeats it (`5j`; `0` is a motion while no count is
//! pending), a prefix waits for the rest of its sequence (`g` then `g`),
//! an operator waits for a motion (`dw` hides the column, `d3w` three,
//! the operator twice, `dd`, is its line), and Esc cancels what is
//! pending. In a mode that takes text, a printable key no sequence names
//! is typed.

use std::fmt;

use crate::keys::{Chord, Key};

/// The motion an operator pressed twice stands for (`dd`, `yy`): the
/// line, a row.
pub const LINE: &str = "line";

/// What a key's action is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// It acts at once.
    Act,
    /// It moves, alone or after an operator.
    Motion,
    /// It waits for a motion, then acts on what the motion covers.
    Operator,
}

/// The navigation's short titles, by action.
const NAVIGATION_TITLES: [(&str, &str); 17] = [
    ("row-down", "Down"),
    ("row-up", "Up"),
    ("first", "Top"),
    ("last", "Bottom"),
    ("half-down", "Half page down"),
    ("half-up", "Half page up"),
    ("page-down", "Page down"),
    ("page-up", "Page up"),
    ("column-left", "Left"),
    ("column-right", "Right"),
    ("column-first", "First column"),
    ("column-last", "Last column"),
    ("view-down", "Scroll down"),
    ("view-up", "Scroll up"),
    ("place-top", "Row to top"),
    ("place-middle", "Row to middle"),
    ("place-bottom", "Row to bottom"),
];

/// The navigation every pane answers to the same way, its motions by
/// their names (`row-down`, `first`, `page-down`, `column-left`): rows
/// with `j` `k` and the arrows, the ends with `gg` `G` and Home End,
/// half a page with Ctrl+d Ctrl+u, a page with Ctrl+f Ctrl+b and Page
/// Down and Page Up, sideways with `h` `l` and the arrows. A component's default
/// mode starts from these and adds its own; `gt` `gT` (tabs) are ctm's.
#[must_use]
pub fn navigation() -> Vec<Bind> {
    [
        ("j", "row-down", "the row below"),
        ("Down", "row-down", "the row below"),
        ("k", "row-up", "the row above"),
        ("Up", "row-up", "the row above"),
        ("gg", "first", "the first row"),
        ("Home", "first", "the first row"),
        ("G", "last", "the last row (a count: that row)"),
        ("End", "last", "the last row"),
        ("Ctrl+d", "half-down", "half a page down"),
        ("Ctrl+u", "half-up", "half a page up"),
        ("Ctrl+f", "page-down", "a page down"),
        ("PageDown", "page-down", "a page down"),
        ("Ctrl+b", "page-up", "a page up"),
        ("PageUp", "page-up", "a page up"),
        ("h", "column-left", "the column left"),
        ("Left", "column-left", "the column left"),
        ("l", "column-right", "the column right"),
        ("Right", "column-right", "the column right"),
    ]
    .into_iter()
    .map(|(keys, action, help)| Bind::motion(keys, action, help))
    .collect()
}

/// The navigation through rows alone, [`navigation`] without its
/// sideways keys: for a pane whose `h` and `l` close and open (a tree,
/// a list of options). Read with [`Move::of`].
#[must_use]
pub fn row_navigation() -> Vec<Bind> {
    navigation()
        .into_iter()
        .filter(|bind| !bind.action.starts_with("column-"))
        .collect()
}

/// Where a motion of [`navigation`] goes, in rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// That many rows on (back when negative).
    By(isize),
    /// The first row.
    First,
    /// The last row.
    Last,
}

impl Move {
    /// Motion `action` with `count`, in a pane showing `page` rows: none
    /// when it is not one of the navigation's row motions.
    #[must_use]
    pub fn of(action: &str, count: Option<usize>, page: usize) -> Option<Self> {
        let times = isize::try_from(count.unwrap_or(1)).unwrap_or(isize::MAX);
        let page = isize::try_from(page.max(1)).unwrap_or(isize::MAX);
        let half = (page / 2).max(1);
        Some(match action {
            "row-down" => Self::By(times),
            "row-up" => Self::By(times.saturating_neg()),
            "half-down" => Self::By(half.saturating_mul(times)),
            "half-up" => Self::By(half.saturating_mul(times).saturating_neg()),
            "page-down" => Self::By(page.saturating_mul(times)),
            "page-up" => Self::By(page.saturating_mul(times).saturating_neg()),
            "first" => Self::First,
            "last" => Self::Last,
            _ => return None,
        })
    }
}

/// The navigation's motions by name, which every component's default
/// mode must have: what the lint holds each to.
pub const NAVIGATION: [&str; 8] = [
    "row-down",
    "row-up",
    "first",
    "last",
    "half-down",
    "half-up",
    "page-down",
    "page-up",
];

/// One key sequence of a mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bind {
    /// The chords, in order.
    pub keys: Vec<Chord>,
    /// The action's name (`row-down`), as `map` names it.
    pub action: String,
    /// What it does, for help.
    pub help: String,
    /// What it is.
    pub role: Role,
    /// The mode it puts the pane in (`visual`, by its [`ModeMap`]'s name),
    /// if any: the leader's panel lists it under Modes, the menu under
    /// that mode.
    pub enters: Option<String>,
    /// Its short title, a word or two (`Sort`), for the menu; none: made
    /// from its action's name ([`Bind::title`]).
    pub title: Option<String>,
}

impl Bind {
    /// The sequence written `keys` (as [`keys_of`] reads it) for
    /// `action`, an [`Role::Act`].
    ///
    /// # Panics
    ///
    /// Never for keys a component writes in its source: a sequence that
    /// does not read is a bug the component's own tests catch.
    #[must_use]
    pub fn act(keys: &str, action: &str, help: &str) -> Self {
        Self::new(keys, action, help, Role::Act)
    }

    /// The sequence `keys` for the motion `action`.
    #[must_use]
    pub fn motion(keys: &str, action: &str, help: &str) -> Self {
        Self::new(keys, action, help, Role::Motion)
    }

    /// The sequence `keys` for the operator `action`.
    #[must_use]
    pub fn operator(keys: &str, action: &str, help: &str) -> Self {
        Self::new(keys, action, help, Role::Operator)
    }

    fn new(keys: &str, action: &str, help: &str, role: Role) -> Self {
        Self {
            keys: keys_of(keys).unwrap_or_default(),
            action: action.to_owned(),
            help: help.to_owned(),
            role,
            enters: None,
            title: None,
        }
    }

    /// This bind, as one that puts the pane in mode `mode` (its
    /// [`ModeMap`]'s name: `visual`).
    #[must_use]
    pub fn enters_mode(mut self, mode: &str) -> Self {
        self.enters = Some(mode.to_owned());
        self
    }

    /// This key with its short title (`Edit`), for the menu.
    #[must_use]
    pub fn titled(mut self, title: &str) -> Self {
        self.title = Some(title.to_owned());
        self
    }

    /// Its short title: its own, the navigation's, or its action's name
    /// in words (`close-detail`: `Close detail`).
    #[must_use]
    pub fn title(&self) -> String {
        if let Some(title) = &self.title {
            return title.clone();
        }
        if let Some((_, title)) = NAVIGATION_TITLES
            .iter()
            .find(|(action, _)| *action == self.action)
        {
            return (*title).to_owned();
        }
        let words = self.action.replace('-', " ");
        let mut chars = words.chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        })
    }

    /// The sequence as help writes it.
    #[must_use]
    pub fn keys_text(&self) -> String {
        text_of(&self.keys)
    }
}

/// A sequence of chords as help writes it: letters run together (`zg`),
/// a named key or a chord with a modifier in its own word (`Ctrl+d`).
#[must_use]
pub fn text_of(keys: &[Chord]) -> String {
    let mut out = String::new();
    for (at, chord) in keys.iter().enumerate() {
        let plain_char =
            matches!(chord.key, Key::Char(_)) && !chord.ctrl && !chord.alt && !chord.modifier;
        let text = if plain_char && chord.shift {
            chord.key.to_string().to_uppercase()
        } else {
            chord.to_string()
        };
        if at > 0 && !(plain_char && keys.get(at - 1).is_some_and(is_plain_char)) {
            out.push(' ');
        }
        out.push_str(&text);
    }
    out
}

fn is_plain_char(chord: &Chord) -> bool {
    matches!(chord.key, Key::Char(_)) && !chord.ctrl && !chord.alt && !chord.modifier
}

/// Why a key sequence does not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeysError(pub String);

impl fmt::Display for KeysError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} is no key sequence", self.0)
    }
}

impl std::error::Error for KeysError {}

/// The chords `text` writes: words split at spaces, each a chord
/// (`g g`, `Ctrl+d Enter`); one word that is a chord is that chord
/// (`Ctrl+d`, `Enter`, `Esc`); else each character is one (`zg`, `G`).
///
/// # Errors
///
/// A word is no chord, or the text is empty.
pub fn keys_of(text: &str) -> Result<Vec<Chord>, KeysError> {
    let text = text.trim();
    let refuse = || KeysError(text.to_owned());
    if text.is_empty() {
        return Err(refuse());
    }
    if text.contains(' ') {
        return text
            .split_whitespace()
            .map(|word| word.parse::<Chord>().map_err(|_| refuse()))
            .collect();
    }
    if text.chars().count() > 1
        && let Ok(chord) = text.parse::<Chord>()
    {
        return Ok(vec![chord]);
    }
    text.chars()
        .map(|c| c.to_string().parse::<Chord>().map_err(|_| refuse()))
        .collect()
}

/// The line a pane's border is drawn with: a mode is shown by it and its
/// word, never by a colour alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Border {
    /// A single line: NORMAL.
    #[default]
    Single,
    /// A double line: INPUT.
    Double,
    /// A thick line: VISUAL.
    Thick,
    /// CONFIG's line: square, as every corner is.
    Rounded,
}

/// One mode of a component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeMap {
    /// Its name, as `map` names it: `normal`.
    pub name: String,
    /// The word shown for it: `NORMAL`.
    pub word: String,
    /// The line the pane's border is drawn with.
    pub border: Border,
    /// Whether a number before an action repeats it.
    pub counts: bool,
    /// Whether a printable key no sequence names is typed.
    pub text: bool,
    /// Its keys.
    pub binds: Vec<Bind>,
}

impl ModeMap {
    /// A mode named `name`, shown as `word`, with no keys yet: no counts,
    /// no text, a single line.
    #[must_use]
    pub fn new(name: &str, word: &str) -> Self {
        Self {
            name: name.to_owned(),
            word: word.to_owned(),
            border: Border::Single,
            counts: false,
            text: false,
            binds: Vec::new(),
        }
    }

    /// This mode, drawn with `border`.
    #[must_use]
    pub const fn border(mut self, border: Border) -> Self {
        self.border = border;
        self
    }

    /// This mode, taking counts.
    #[must_use]
    pub const fn counts(mut self) -> Self {
        self.counts = true;
        self
    }

    /// This mode, taking text.
    #[must_use]
    pub const fn text(mut self) -> Self {
        self.text = true;
        self
    }

    /// This mode, with `binds`.
    #[must_use]
    pub fn binds(mut self, binds: impl IntoIterator<Item = Bind>) -> Self {
        self.binds.extend(binds);
        self
    }

    /// The person's own key for `action` in this mode (`map`): `keys`
    /// takes it, the action's own keys and anything else on `keys` go.
    pub fn remap(&mut self, keys: &[Chord], action: &str) {
        let role = self
            .binds
            .iter()
            .find(|bind| bind.action == action)
            .map_or(Role::Act, |bind| bind.role);
        let help = self
            .binds
            .iter()
            .find(|bind| bind.action == action)
            .map_or_else(String::new, |bind| bind.help.clone());
        let enters = self
            .binds
            .iter()
            .find(|bind| bind.action == action)
            .and_then(|bind| bind.enters.clone());
        self.binds
            .retain(|bind| bind.action != action && bind.keys != keys);
        self.binds.push(Bind {
            keys: keys.to_vec(),
            action: action.to_owned(),
            help,
            role,
            enters,
            title: None,
        });
    }
}

/// A component's modes, the first its default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Keymaps {
    /// The component's name for `map` (`table`).
    pub component: String,
    /// Its modes; none for a pane that takes no keys.
    pub modes: Vec<ModeMap>,
}

impl Keymaps {
    /// The mode named `name`.
    #[must_use]
    pub fn mode(&self, name: &str) -> Option<&ModeMap> {
        self.modes.iter().find(|mode| mode.name == name)
    }

    /// The default mode's name.
    #[must_use]
    pub fn default_mode(&self) -> Option<&str> {
        self.modes.first().map(|mode| mode.name.as_str())
    }
}

/// A motion, as an operator is handed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Motion {
    /// The motion's action, or [`LINE`] for the operator twice.
    pub action: String,
    /// The count typed before the motion.
    pub count: Option<usize>,
}

/// What a component is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Act {
    /// The action's name.
    pub action: String,
    /// The count typed before it.
    pub count: Option<usize>,
    /// For an operator, the motion that followed it.
    pub motion: Option<Motion>,
    /// For a key typed in a mode that takes text, the character.
    pub text: Option<char>,
}

impl Act {
    /// The action `action`, with no count, motion or text.
    #[must_use]
    pub fn named(action: &str) -> Self {
        Self {
            action: action.to_owned(),
            count: None,
            motion: None,
            text: None,
        }
    }

    /// How many times to do it: the count, else once.
    #[must_use]
    pub fn times(&self) -> usize {
        self.count.unwrap_or(1).max(1)
    }
}

/// What a key came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// More is to come: a prefix, a count, or an operator's motion.
    Pending,
    /// An action to do.
    Act(Act),
    /// Nothing is bound to the keys pressed: as written.
    Unbound(String),
    /// In a mode taking text, keys that began a sequence going no
    /// further, typed: the first, then each after it that begins none
    /// (one that does is pending again), as vim types a mapping's start.
    Typed(String),
    /// What was pending was cancelled (Esc).
    Cancelled,
}

/// The most a count goes to.
const MAX_COUNT: usize = 99_999;

/// The keys of one pane read so far: a sequence's start, a count, an
/// operator waiting for its motion.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reader {
    pending: Vec<Chord>,
    count: Option<usize>,
    /// An operator waiting for its motion, with the count before it and
    /// its keys, which pressed again stand for the line.
    operator: Option<(String, Option<usize>, Vec<Chord>)>,
}

/// The digit a plain key is, if it is one.
fn digit(chord: &Chord) -> Option<usize> {
    match chord.key {
        Key::Char(c) if !chord.ctrl && !chord.alt && !chord.modifier && !chord.shift => {
            c.to_digit(10).and_then(|digit| usize::try_from(digit).ok())
        }
        _ => None,
    }
}

/// The character a printable key types, if it types one.
impl Reader {
    /// In a mode taking text, the keys pending (more than one, each
    /// printable) that go no further typed: the first, then the rest read
    /// again, each typed unless it begins a sequence (pending again then,
    /// with what follows it). None where that is not so.
    fn broken_typed(&mut self, mode: &ModeMap) -> Option<Step> {
        if !mode.text || self.pending.len() < 2 || self.count.is_some() || self.operator.is_some() {
            return None;
        }
        let chars: Vec<char> = self.pending.iter().map(typed).collect::<Option<_>>()?;
        let keys = std::mem::take(&mut self.pending);
        let mut text = String::new();
        text.push(chars[0]);
        for at in 1..keys.len() {
            let rest = &keys[at..];
            if mode
                .binds
                .iter()
                .any(|bind| bind.keys.len() > rest.len() && bind.keys.starts_with(rest))
            {
                self.pending = rest.to_vec();
                break;
            }
            text.push(chars[at]);
        }
        Some(Step::Typed(text))
    }
}

fn typed(chord: &Chord) -> Option<char> {
    match chord.key {
        Key::Char(c) if !chord.ctrl && !chord.alt && !chord.modifier => Some(if chord.shift {
            c.to_uppercase().next().unwrap_or(c)
        } else {
            c
        }),
        Key::Space if !chord.ctrl && !chord.alt && !chord.modifier => Some(' '),
        _ => None,
    }
}

impl Reader {
    /// Whether anything is pending.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.pending.is_empty() && self.count.is_none() && self.operator.is_none()
    }

    /// What is pending, as the hint shows it: `5d…`, `g…`.
    #[must_use]
    pub fn pending_text(&self) -> String {
        let mut text = String::new();
        if let Some((_, count, keys)) = &self.operator {
            if let Some(count) = count {
                text.push_str(&count.to_string());
            }
            text.push_str(&text_of(keys));
        }
        if let Some(count) = self.count {
            text.push_str(&count.to_string());
        }
        text.push_str(&text_of(&self.pending));
        text
    }

    /// The count typed so far, if any.
    #[must_use]
    pub const fn count(&self) -> Option<usize> {
        self.count
    }

    /// The operator waiting for a motion, if any.
    #[must_use]
    pub fn operator(&self) -> Option<&str> {
        self.operator.as_ref().map(|(action, ..)| action.as_str())
    }

    /// The keys of a sequence started, if any.
    #[must_use]
    pub fn pending(&self) -> &[Chord] {
        &self.pending
    }

    /// Forgets what is pending.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Reads `chord` in `mode`.
    pub fn feed(&mut self, mode: &ModeMap, chord: Chord) -> Step {
        if chord.key == Key::Esc && !chord.ctrl && !chord.alt && !self.is_idle() {
            self.reset();
            return Step::Cancelled;
        }
        // Backspace steps back through what is pending: the sequence's
        // last key, then the count, then the operator.
        if chord.key == Key::Backspace && !chord.ctrl && !chord.alt && !self.is_idle() {
            if self.pending.pop().is_none() && self.count.take().is_none() {
                self.operator = None;
            }
            return if self.is_idle() {
                Step::Cancelled
            } else {
                Step::Pending
            };
        }
        if mode.counts
            && self.pending.is_empty()
            && let Some(digit) = digit(&chord)
            && (digit != 0 || self.count.is_some())
        {
            let count = self
                .count
                .unwrap_or(0)
                .saturating_mul(10)
                .saturating_add(digit);
            self.count = Some(count.min(MAX_COUNT));
            return Step::Pending;
        }
        self.pending.push(chord);
        let exact = mode.binds.iter().find(|bind| bind.keys == self.pending);
        let longer = mode.binds.iter().any(|bind| {
            bind.keys.len() > self.pending.len() && bind.keys.starts_with(&self.pending)
        });
        if let Some(bind) = exact.filter(|_| !longer) {
            let bind = bind.clone();
            self.pending.clear();
            return self.resolve(&bind);
        }
        if longer {
            return Step::Pending;
        }
        if let Some(typed) = self.broken_typed(mode) {
            return typed;
        }
        // No sequence: a printable key typed, in a mode taking text and
        // with nothing else pending.
        if mode.text
            && self.pending.len() == 1
            && self.count.is_none()
            && self.operator.is_none()
            && let Some(c) = typed(&chord)
        {
            self.pending.clear();
            return Step::Act(Act {
                action: "type".to_owned(),
                count: None,
                motion: None,
                text: Some(c),
            });
        }
        // An operator pressed twice: its line.
        if let Some((action, count, keys)) = self.operator.clone()
            && self.pending == keys
        {
            self.reset();
            return Step::Act(Act {
                action,
                count,
                motion: Some(Motion {
                    action: LINE.to_owned(),
                    count: None,
                }),
                text: None,
            });
        }
        let written = self.pending_text();
        self.reset();
        Step::Unbound(written)
    }

    /// What the sequence `bind` comes to, given what was pending.
    fn resolve(&mut self, bind: &Bind) -> Step {
        let count = self.count.take();
        match (self.operator.take(), bind.role) {
            (None, Role::Operator) => {
                self.operator = Some((bind.action.clone(), count, bind.keys.clone()));
                Step::Pending
            }
            (Some((action, op_count, keys)), Role::Operator) if keys == bind.keys => {
                Step::Act(Act {
                    action,
                    count: op_count,
                    motion: Some(Motion {
                        action: LINE.to_owned(),
                        count,
                    }),
                    text: None,
                })
            }
            (Some((action, op_count, _)), Role::Motion) => Step::Act(Act {
                action,
                count: op_count,
                motion: Some(Motion {
                    action: bind.action.clone(),
                    count,
                }),
                text: None,
            }),
            // An operator then something that is no motion: nothing.
            (Some(_), Role::Act | Role::Operator) => Step::Unbound(bind.keys_text()),
            (None, Role::Act | Role::Motion) => Step::Act(Act {
                action: bind.action.clone(),
                count,
                motion: None,
                text: None,
            }),
        }
    }
}

/// What can follow what `reader` has pending in `mode`, for the
/// which-key panel: each next key and what it does (a longer sequence's
/// key marked `+`). After an operator, the motions, each with what the
/// operator acts on (`w`: hide · the column right).
#[must_use]
pub fn continuations(mode: &ModeMap, reader: &Reader) -> Vec<(String, String)> {
    let pending = reader.pending();
    if pending.is_empty() {
        let motions = mode.binds.iter().filter(|bind| bind.role == Role::Motion);
        let operator = reader
            .operator()
            .and_then(|action| mode.binds.iter().find(|bind| bind.action == action));
        return match operator {
            Some(operator) => motions
                .map(|bind| {
                    (
                        bind.keys_text(),
                        format!("{} · {}", operator.action, bind.help),
                    )
                })
                .chain(std::iter::once((
                    operator.keys_text(),
                    format!("{} · the line", operator.action),
                )))
                .collect(),
            // A count alone: what it repeats.
            None => mode
                .binds
                .iter()
                .filter(|bind| bind.role != Role::Act || bind.keys.len() == 1)
                .map(|bind| (bind.keys_text(), bind.help.clone()))
                .collect(),
        };
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for bind in mode
        .binds
        .iter()
        .filter(|bind| bind.keys.len() > pending.len() && bind.keys.starts_with(pending))
    {
        let next = text_of(&bind.keys[pending.len()..=pending.len()]);
        let longer = bind.keys.len() > pending.len() + 1;
        let does = if longer {
            format!("+{}", text_of(&bind.keys[pending.len()..]))
        } else {
            bind.help.clone()
        };
        if !out.iter().any(|(key, _)| *key == next) {
            out.push((next, does));
        }
    }
    out
}

/// What is wrong with `mode`'s keys: a key both a whole binding and the
/// start of a longer one (it would wait; a mode taking text may start
/// sequences with printable keys), two actions on one key, an action
/// with no key, or, where digits are counts, a sequence starting with
/// one (`0` is a motion).
#[must_use]
pub fn lint(mode: &ModeMap) -> Vec<String> {
    let mut wrong = Vec::new();
    for (at, bind) in mode.binds.iter().enumerate() {
        if bind.keys.is_empty() {
            wrong.push(format!("{} has no key", bind.action));
            continue;
        }
        if mode.counts
            && bind
                .keys
                .first()
                .and_then(digit)
                .is_some_and(|digit| digit != 0)
        {
            wrong.push(format!("{}: digits are counts here", bind.keys_text()));
        }
        for other in &mode.binds[at + 1..] {
            if other.keys == bind.keys && other.action != bind.action {
                wrong.push(format!(
                    "{}: two actions, {} and {}",
                    bind.keys_text(),
                    bind.action,
                    other.action
                ));
            }
        }
        let printable = bind.keys.len() == 1 && typed(&bind.keys[0]).is_some();
        if !(mode.text && printable)
            && let Some(longer) = mode.binds.iter().find(|other| {
                other.keys.len() > bind.keys.len() && other.keys.starts_with(&bind.keys)
            })
        {
            wrong.push(format!(
                "{} is a key and starts {}: it would wait",
                bind.keys_text(),
                longer.keys_text()
            ));
        }
    }
    wrong
}

/// What is wrong with any of `keymaps`' modes, each named
/// `component.mode`.
#[must_use]
pub fn lint_keymaps(keymaps: &Keymaps) -> Vec<String> {
    keymaps
        .modes
        .iter()
        .flat_map(|mode| {
            lint(mode)
                .into_iter()
                .map(move |wrong| format!("{}.{}: {wrong}", keymaps.component, mode.name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_motion_goes_its_rows_by_the_page_shown() {
        assert_eq!(Move::of("row-down", Some(3), 20), Some(Move::By(3)));
        assert_eq!(Move::of("row-up", None, 20), Some(Move::By(-1)));
        assert_eq!(Move::of("half-down", None, 20), Some(Move::By(10)));
        assert_eq!(Move::of("page-up", Some(2), 20), Some(Move::By(-40)));
        // A page of one row, or none drawn yet, still moves.
        assert_eq!(Move::of("half-up", None, 0), Some(Move::By(-1)));
        assert_eq!(Move::of("last", Some(5), 20), Some(Move::Last));
        assert_eq!(Move::of("column-left", None, 20), None);
        assert!(
            row_navigation()
                .iter()
                .all(|bind| !bind.action.starts_with("column-"))
        );
    }

    fn chords(text: &str) -> Vec<Chord> {
        match keys_of(text) {
            Ok(keys) => keys,
            Err(err) => panic!("{err}"),
        }
    }

    fn normal() -> ModeMap {
        ModeMap::new("normal", "NORMAL").counts().binds([
            Bind::motion("j", "row-down", "the row below"),
            Bind::motion("gg", "first", "the first row"),
            Bind::motion("G", "last", "the last row"),
            Bind::motion("w", "column-right", "the column right"),
            Bind::motion("0", "column-first", "the first column"),
            Bind::act("zg", "group", "group by this column"),
            Bind::act("Ctrl+d", "half-down", "half a page down"),
            Bind::operator("d", "hide", "hide what the motion covers"),
            Bind::act("i", "input", "edit the cell"),
        ])
    }

    fn feed(reader: &mut Reader, mode: &ModeMap, text: &str) -> Vec<Step> {
        chords(text)
            .into_iter()
            .map(|chord| reader.feed(mode, chord))
            .collect()
    }

    fn last(reader: &mut Reader, mode: &ModeMap, text: &str) -> Step {
        feed(reader, mode, text).pop().unwrap_or(Step::Pending)
    }

    #[test]
    fn sequences_read_as_written() {
        assert_eq!(chords("zg").len(), 2);
        assert_eq!(chords("Ctrl+d").len(), 1);
        assert_eq!(chords("Enter"), [Chord::plain(Key::Enter)]);
        assert_eq!(chords("g g"), chords("gg"));
        let shift_g = chords("G");
        assert!(shift_g[0].shift);
        assert_eq!(text_of(&chords("zg")), "zg");
        assert_eq!(text_of(&chords("G")), "G");
        assert_eq!(text_of(&chords("Ctrl+d")), "Ctrl+d");
        assert!(keys_of("").is_err());
    }

    #[test]
    fn a_count_repeats_and_zero_is_a_motion_until_a_count_is_pending() {
        let mode = normal();
        let mut reader = Reader::default();
        let Step::Act(act) = last(&mut reader, &mode, "12j") else {
            panic!("12j acts");
        };
        assert_eq!((act.action.as_str(), act.count), ("row-down", Some(12)));
        let Step::Act(act) = last(&mut reader, &mode, "0") else {
            panic!("0 is a motion");
        };
        assert_eq!((act.action.as_str(), act.count), ("column-first", None));
        let Step::Act(act) = last(&mut reader, &mode, "10j") else {
            panic!("10j acts");
        };
        assert_eq!(act.count, Some(10));
        assert!(reader.is_idle());
    }

    #[test]
    fn a_prefix_waits_and_an_unbound_sequence_says_what_was_pressed() {
        let mode = normal();
        let mut reader = Reader::default();
        assert_eq!(reader.feed(&mode, chords("g")[0]), Step::Pending);
        assert_eq!(reader.pending_text(), "g");
        let Step::Act(act) = reader.feed(&mode, chords("g")[0]) else {
            panic!("gg acts");
        };
        assert_eq!(act.action, "first");
        assert_eq!(
            last(&mut reader, &mode, "gq"),
            Step::Unbound("gq".to_owned())
        );
        assert_eq!(last(&mut reader, &mode, "q"), Step::Unbound("q".to_owned()));
        assert!(reader.is_idle());
    }

    #[test]
    fn an_operator_takes_a_motion_with_its_count_or_itself_for_the_line() {
        let mode = normal();
        let mut reader = Reader::default();
        let Step::Act(act) = last(&mut reader, &mode, "2d3w") else {
            panic!("2d3w acts");
        };
        assert_eq!(act.action, "hide");
        assert_eq!(act.count, Some(2));
        assert_eq!(
            act.motion,
            Some(Motion {
                action: "column-right".to_owned(),
                count: Some(3)
            })
        );
        let Step::Act(act) = last(&mut reader, &mode, "dd") else {
            panic!("dd acts");
        };
        assert_eq!(
            act.motion.map(|motion| motion.action),
            Some(LINE.to_owned())
        );
        // An operator then no motion: nothing, and nothing left pending.
        assert!(matches!(last(&mut reader, &mode, "dzg"), Step::Unbound(_)));
        assert!(reader.is_idle());
        // Esc cancels what is pending.
        feed(&mut reader, &mode, "5d");
        assert_eq!(reader.pending_text(), "5d");
        assert_eq!(reader.feed(&mode, Chord::plain(Key::Esc)), Step::Cancelled);
        assert!(reader.is_idle());
    }

    #[test]
    fn a_text_mode_types_what_it_does_not_name() {
        let mode = ModeMap::new("input", "INPUT").text().binds([Bind::act(
            "Esc",
            "normal",
            "back to NORMAL",
        )]);
        let mut reader = Reader::default();
        let typed: Vec<Option<char>> = feed(&mut reader, &mode, "a B Space 1")
            .into_iter()
            .map(|step| match step {
                Step::Act(act) => act.text,
                _ => None,
            })
            .collect();
        assert_eq!(typed, [Some('a'), Some('B'), Some(' '), Some('1')]);
        let Step::Act(act) = reader.feed(&mode, Chord::plain(Key::Esc)) else {
            panic!("Esc is bound");
        };
        assert_eq!(act.action, "normal");
    }

    #[test]
    fn a_text_mode_types_a_sequence_s_start_that_goes_no_further() {
        let mode = ModeMap::new("input", "INPUT").text().binds([
            Bind::act("jk", "normal", "back to NORMAL"),
            Bind::act("gt", "tab-next", "the next tab"),
        ]);
        let mut reader = Reader::default();
        // Everything typed, in order: what began a sequence too.
        let mut text = String::new();
        for step in feed(&mut reader, &mode, "g r e g Space j o j j k") {
            match step {
                Step::Act(act) if act.action == "type" => text.extend(act.text),
                Step::Typed(typed) => text.push_str(&typed),
                Step::Act(act) => {
                    text.push('<');
                    text.push_str(&act.action);
                    text.push('>');
                }
                Step::Pending => {}
                other => panic!("{other:?}"),
            }
        }
        // j j k: the first j typed, the second with k the mapping.
        assert_eq!(text, "greg joj<normal>");
        assert!(reader.is_idle());
    }

    #[test]
    fn backspace_steps_back_through_what_is_pending() {
        let mode = normal();
        let mut reader = Reader::default();
        feed(&mut reader, &mode, "5d");
        assert_eq!(
            reader.feed(&mode, Chord::plain(Key::Backspace)),
            Step::Cancelled
        );
        assert!(reader.is_idle(), "the operator went with its count");
        feed(&mut reader, &mode, "3g");
        assert_eq!(
            reader.feed(&mode, Chord::plain(Key::Backspace)),
            Step::Pending
        );
        assert_eq!(reader.pending_text(), "3");
    }

    #[test]
    fn the_panel_lists_what_can_follow() {
        let mode = normal();
        let mut reader = Reader::default();
        feed(&mut reader, &mode, "g");
        assert_eq!(
            continuations(&mode, &reader),
            [("g".to_owned(), "the first row".to_owned())]
        );
        reader.reset();
        feed(&mut reader, &mode, "d");
        let after_d = continuations(&mode, &reader);
        assert!(after_d.contains(&("w".to_owned(), "hide · the column right".to_owned())));
        assert!(after_d.contains(&("d".to_owned(), "hide · the line".to_owned())));
    }

    #[test]
    fn the_lint_finds_a_key_that_waits_two_actions_and_digit_keys() {
        assert_eq!(lint(&normal()), Vec::<String>::new());
        let bad = ModeMap::new("normal", "NORMAL").counts().binds([
            Bind::act("g", "go", "go"),
            Bind::act("gg", "first", "first"),
            Bind::act("x", "one", "one"),
            Bind::act("x", "two", "two"),
            Bind::act("5", "five", "five"),
        ]);
        let wrong = lint(&bad);
        assert_eq!(wrong.len(), 3, "{wrong:?}");
        assert!(wrong.iter().any(|w| w.contains("starts gg")));
        assert!(wrong.iter().any(|w| w.contains("two actions")));
        assert!(wrong.iter().any(|w| w.contains("digits are counts")));
    }

    #[test]
    fn a_remap_moves_an_action_to_the_person_s_key() {
        let mut mode = normal();
        mode.remap(&chords("gh"), "column-first");
        assert!(mode.binds.iter().all(|bind| bind.keys != chords("0")));
        let mut reader = Reader::default();
        let Step::Act(act) = last(&mut reader, &mode, "gh") else {
            panic!("gh acts");
        };
        assert_eq!(act.action, "column-first");
    }
}
