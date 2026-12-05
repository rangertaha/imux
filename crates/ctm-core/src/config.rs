//! The config: keys, binding modes, the leader's keys, workspace names
//! and colours, in i3's grammar.
//!
//! ```text
//! set $mod Mod1                      # Alt; or a prefix chord: Ctrl+a
//! bindsym $mod+h focus left
//! mode "resize" {
//!     bindsym h resize shrink width
//!     bindsym Escape mode "default"
//! }
//! workspace 2 mail                   # names workspace 2
//! leader f +find                     # names the group under Space f
//! leader f o picker open             # Space f o
//! client.focused #e0a030
//! bar {
//!     position bottom
//! }
//! ```
//!
//! A `#` starts a comment when it starts a line. A later line wins over an
//! earlier one for the same key, so a config read after the default one
//! changes it key by key ([`Config::extend`]). A line that does not read
//! is an error naming its number, and nothing of the text is taken.

use std::collections::BTreeMap;
use std::fmt;

use crate::command::Command;
use crate::keys::{Chord, Key, ModKey};

/// The mode keys are read in when no other was entered.
pub const DEFAULT_MODE: &str = "default";

/// COMMAND mode: `$mod` held down. Its own keys first (`Escape`, `i`,
/// the keys taken off TERM for the shells' sake); any other key is the
/// `$mod` binding of that key (`v` is `$mod+v`).
pub const COMMAND_MODE: &str = "command";

/// The config ctm starts with: every key of the default mode, the `move`
/// and `resize` modes and the leader's keys. It opens no pane.
pub const DEFAULT_CONFIG: &str = include_str!("default.config");

/// What a mode's block says of it besides its keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModeOptions {
    /// Back to the default mode when no key comes for this long
    /// (`--timeout 3s`, `500ms`, `2m`; a number alone is seconds).
    pub timeout: Option<std::time::Duration>,
    /// The bar's chip in it (`--colour #e0a030`).
    pub colour: Option<Rgb>,
}

impl ModeOptions {
    /// The options as written after a mode's name.
    fn parse(words: &[&str]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let value = words
                .next()
                .ok_or_else(|| format!("{word} takes a value"))?;
            match *word {
                "--timeout" => options.timeout = Some(duration(value)?),
                "--colour" | "--color" => {
                    options.colour = Some(value.parse::<Rgb>()?);
                }
                other => return Err(format!("no mode option {other}: --timeout, --colour")),
            }
        }
        Ok(options)
    }
}

/// `3s`, `500ms`, `2m`, or `3` (seconds).
fn duration(text: &str) -> Result<std::time::Duration, String> {
    let bad = || format!("{text}: a time, as 3s, 500ms or 2m");
    let (number, unit) = text
        .find(|c: char| !c.is_ascii_digit())
        .map_or((text, ""), |at| text.split_at(at));
    let number: u64 = number.parse().map_err(|_| bad())?;
    match unit {
        "" | "s" => Ok(std::time::Duration::from_secs(number)),
        "ms" => Ok(std::time::Duration::from_millis(number)),
        "m" => number
            .checked_mul(60)
            .map(std::time::Duration::from_secs)
            .ok_or_else(bad),
        _ => Err(bad()),
    }
}

/// A colour, as `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// The named palettes, the default first: `theme <name>` in the config,
/// `:set theme <name>`; the theme module holds their colours.
pub const THEMES: [&str; 4] = ["tron", "amber", "mono", "light"];

/// The part of the screen a colour is for: `client.<role>` in the config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// The border and title of the focused pane.
    Focused,
    /// The border and title of every other pane.
    Unfocused,
    /// The edge of the focused pane the next pane opens at.
    Indicator,
    /// The panes of the focused container, outlined as one.
    Scope,
    /// The bar and the command line.
    Bar,
    /// The ground every pane is drawn on.
    Ground,
    /// A tab line's background.
    Tabs,
    /// A table's heading row's background.
    Heading,
    /// The tint of the cursor's column.
    Column,
    /// Text.
    Text,
    /// Text that matters less: notes, hints.
    Muted,
    /// The bar's chip while a binding mode is on.
    Mode,
    /// A meaning: a refused write.
    Danger,
    /// A meaning: a failure, a conflict.
    Warning,
    /// A meaning: written.
    Ok,
    /// A meaning: a crossing, a link.
    Info,
    /// A meaning: new since seen.
    New,
    /// A target: what the person monitors.
    Target,
    /// A highlight rule's style, 1 to 4.
    Rule(u8),
    /// A chart's series, 1 to 5.
    Series(u8),
}

impl Role {
    /// The role named `name` (`focused`, `rule.2`), as `client.<name>`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, role)| *role)
    }

    /// Its name, as the config writes it after `client.`.
    #[must_use]
    pub fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, role)| *role == self)
            .map_or("", |(name, _)| name)
    }

    /// Every role, in the config's order.
    pub fn all() -> impl Iterator<Item = Self> {
        Self::ALL.iter().map(|(_, role)| *role)
    }

    const ALL: [(&'static str, Self); 27] = [
        ("focused", Self::Focused),
        ("unfocused", Self::Unfocused),
        ("indicator", Self::Indicator),
        ("scope", Self::Scope),
        ("bar", Self::Bar),
        ("ground", Self::Ground),
        ("tabs", Self::Tabs),
        ("heading", Self::Heading),
        ("column", Self::Column),
        ("text", Self::Text),
        ("muted", Self::Muted),
        ("mode", Self::Mode),
        ("danger", Self::Danger),
        ("warning", Self::Warning),
        ("ok", Self::Ok),
        ("info", Self::Info),
        ("new", Self::New),
        ("target", Self::Target),
        ("rule.1", Self::Rule(1)),
        ("rule.2", Self::Rule(2)),
        ("rule.3", Self::Rule(3)),
        ("rule.4", Self::Rule(4)),
        ("series.1", Self::Series(1)),
        ("series.2", Self::Series(2)),
        ("series.3", Self::Series(3)),
        ("series.4", Self::Series(4)),
        ("series.5", Self::Series(5)),
    ];
}

/// Where the bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BarPosition {
    /// The first line of the screen.
    #[default]
    Top,
    /// The line above the command line.
    Bottom,
}

/// What the leader does at a key: runs a command, or opens a group of
/// further keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leader {
    /// A command.
    Run(Command),
    /// A group: its name and its keys.
    Group(Option<String>, BTreeMap<Key, Leader>),
}

/// A line of a config that does not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// The line's number, from 1.
    pub line: usize,
    /// What is wrong with it.
    pub why: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config line {}: {}", self.line, self.why)
    }
}

impl std::error::Error for ConfigError {}

/// The keys of containers laid out `layout` (`tabbed`, `stacking`) are
/// kept as a mode of this name: a pane in such a container, in its first
/// mode, has them before its own.
#[must_use]
pub fn layout_mode(layout: &str) -> String {
    format!("layout:{layout}")
}

/// What a config says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// What `$mod` is.
    pub modkey: ModKey,
    /// Each mode's keys, in the order the config gives them: the order
    /// help and a mode's hint list them in.
    pub modes: BTreeMap<String, Vec<(Chord, Command)>>,
    /// What modes' blocks say of them besides their keys
    /// (`mode "launch" --timeout 3s --colour #e0a030 {`).
    pub mode_options: BTreeMap<String, ModeOptions>,
    /// The leader's keys, under Space.
    pub leader: BTreeMap<Key, Leader>,
    /// The names of workspaces.
    pub workspaces: BTreeMap<u16, String>,
    /// The palette named by `theme <name>`; `tron` when none is.
    pub theme: Option<String>,
    /// The colours set.
    pub colours: BTreeMap<Role, Rgb>,
    /// Where the bar is.
    pub bar: BarPosition,
    /// The person's own keys for components' actions, in order (`map
    /// table.normal gh column-first`).
    pub maps: Vec<Map>,
    /// How long, in milliseconds, keys pending in a pane wait before
    /// their which-key panel shows (`timeoutlen 400`, as neovim's).
    pub timeoutlen: u64,
    /// The timer's defaults.
    pub timer: TimerConfig,
    /// Whether the command line greets someone new at start with the
    /// keys to begin with, until a first `$mod` key (`hints off`).
    pub hints: bool,
}

/// The timer's defaults, from the config's `timer { … }` block (or
/// `timer duration -25m` lines): what `:timer` alone runs, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimerConfig {
    /// Its length and way (`duration -25m`): 25 minutes down by default.
    pub span: crate::command::TimerSpan,
    /// The line run when it is done (`exec ./done.sh`); none, nothing.
    pub exec: Option<String>,
    /// The one key that stops it early (`$mod+Ctrl+u` by default); none
    /// (`unlock none`), no key does: only `imux cmd timer cancel` from
    /// outside.
    pub unlock: Option<Chord>,
    /// Its digits' colour (`colour #e0a030`); none, the theme's.
    pub colour: Option<Rgb>,
    /// The text under its digits (`text "deep work"`); empty, the
    /// default, none.
    pub text: String,
}

impl Default for TimerConfig {
    fn default() -> Self {
        Self {
            span: crate::command::TimerSpan {
                up: false,
                secs: 25 * 60,
            },
            exec: None,
            unlock: "$mod+Ctrl+u".parse().ok(),
            colour: None,
            text: String::new(),
        }
    }
}

impl TimerConfig {
    /// Reads one of its lines, `duration -25m`, `exec LINE`, `unlock
    /// KEY`, `colour #rrggbb`, `text TEXT` (`text ""`: none).
    fn line(&mut self, words: &[&str]) -> Result<(), String> {
        match words {
            ["duration", span] => {
                self.span = crate::command::TimerSpan::parse(span)
                    .ok_or_else(|| format!("{span}: a time as +10m (up) or -1h30m (down)"))?;
            }
            ["exec", "none"] => self.exec = None,
            ["exec", line @ ..] if !line.is_empty() => {
                self.exec = Some(line.join(" ").trim_matches('"').to_owned());
            }
            ["unlock", "none"] => self.unlock = None,
            ["unlock", chord] => {
                self.unlock = Some(chord.parse().map_err(|err| format!("{err}"))?);
            }
            ["colour" | "color", colour] => self.colour = Some(colour_of(colour)?),
            ["text" | "label", text @ ..] => {
                text.join(" ").trim_matches('"').clone_into(&mut self.text);
            }
            _ => {
                return Err(
                    "a timer line is duration -25m, exec LINE, unlock KEY, colour #rrggbb or text TEXT"
                        .to_owned(),
                );
            }
        }
        Ok(())
    }
}

/// One `map` line: a component's mode, the keys, and the action they
/// name instead of the component's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    /// The component's name for `map` (`table`).
    pub component: String,
    /// The mode (`normal`).
    pub mode: String,
    /// The keys.
    pub keys: Vec<Chord>,
    /// The action.
    pub action: String,
}

impl Default for Config {
    /// [`DEFAULT_CONFIG`], read. A test holds that it reads; were it not
    /// to, this is a config with no key at all.
    fn default() -> Self {
        let mut config = Self::empty();
        // Refused whole or taken whole: `extend` changes nothing on an error.
        let _ = config.extend(DEFAULT_CONFIG);
        config
    }
}

/// Which block a line is in.
enum Block {
    Top,
    Mode(String),
    Bar,
    Timer,
}

impl Config {
    /// A config that binds nothing.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            modkey: ModKey::Alt,
            modes: BTreeMap::from([(DEFAULT_MODE.to_owned(), Vec::new())]),
            mode_options: BTreeMap::new(),
            leader: BTreeMap::new(),
            workspaces: BTreeMap::new(),
            theme: None,
            colours: BTreeMap::new(),
            bar: BarPosition::Top,
            maps: Vec::new(),
            timeoutlen: 400,
            timer: TimerConfig::default(),
            hints: true,
        }
    }

    /// The default config with `text` read over it.
    ///
    /// # Errors
    ///
    /// The first line of `text` that does not read.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let mut config = Self::default();
        config.extend(text)?;
        Ok(config)
    }

    /// Reads `text` over this config: each line adds to it, or replaces
    /// what an earlier one said for the same key. On an error nothing of
    /// `text` is taken.
    ///
    /// # Errors
    ///
    /// The first line that does not read.
    pub fn extend(&mut self, text: &str) -> Result<(), ConfigError> {
        let mut next = self.clone();
        let mut block = Block::Top;
        let mut vars: BTreeMap<String, String> = BTreeMap::new();
        let mut opened = 0;
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fail = |why: String| ConfigError {
                line: index + 1,
                why,
            };
            let line = substitute(line, &vars);
            let words: Vec<&str> = line.split_whitespace().collect();
            let was_top = matches!(block, Block::Top);
            block = next.line(block, &words, &mut vars).map_err(fail)?;
            if was_top && !matches!(block, Block::Top) {
                opened = index + 1;
            }
        }
        if !matches!(block, Block::Top) {
            return Err(ConfigError {
                line: opened,
                why: "this block is not closed with }".to_owned(),
            });
        }
        next.mod_for_alt();
        *self = next;
        Ok(())
    }

    /// Reads one line in `block`, and gives the block the next line is in.
    #[expect(clippy::too_many_lines, reason = "one arm a kind of line")]
    fn line(
        &mut self,
        block: Block,
        words: &[&str],
        vars: &mut BTreeMap<String, String>,
    ) -> Result<Block, String> {
        match (block, words) {
            (Block::Top, ["set", "$mod", value]) => {
                self.modkey = value
                    .parse()
                    .map_err(|_| format!("$mod cannot be {value:?}"))?;
                Ok(Block::Top)
            }
            (Block::Top, ["set", "$mod", ..]) => {
                Err("$mod is one key: write set $mod Alt, or set $mod Ctrl+a".to_owned())
            }
            (Block::Top, ["set", name, value @ ..])
                if name.starts_with('$') && !value.is_empty() =>
            {
                vars.insert((*name).to_owned(), value.join(" "));
                Ok(Block::Top)
            }
            (Block::Top, ["mode", name, options @ .., "{"]) => {
                let name = name.trim_matches('"').to_owned();
                let options = ModeOptions::parse(options)?;
                self.modes.entry(name.clone()).or_default();
                if options != ModeOptions::default() {
                    self.mode_options.insert(name.clone(), options);
                }
                Ok(Block::Mode(name))
            }
            (Block::Top, ["bar", "{"]) => Ok(Block::Bar),
            (Block::Top, ["timer", "{"]) => Ok(Block::Timer),
            (Block::Mode(_) | Block::Bar | Block::Timer, ["}"]) => Ok(Block::Top),
            (Block::Timer, line) => self.timer.line(line).map(|()| Block::Timer),
            (Block::Top, ["timer", line @ ..]) => self.timer.line(line).map(|()| Block::Top),
            (Block::Top, ["bindsym", chord, command @ ..]) => {
                self.bind(DEFAULT_MODE, chord, command)?;
                Ok(Block::Top)
            }
            // A container's own keys: `tabbed bindsym Left tab previous`.
            (Block::Top, [layout, "bindsym", chord, command @ ..])
                if crate::tree::Layout::ALL
                    .iter()
                    .any(|each| each.keys_word() == Some(*layout)) =>
            {
                self.bind(&layout_mode(layout), chord, command)?;
                Ok(Block::Top)
            }
            (Block::Mode(mode), ["bindsym", chord, command @ ..]) => {
                self.bind(&mode, chord, command)?;
                Ok(Block::Mode(mode))
            }
            (Block::Bar, ["position", side @ ("top" | "bottom")]) => {
                self.bar = if *side == "top" {
                    BarPosition::Top
                } else {
                    BarPosition::Bottom
                };
                Ok(Block::Bar)
            }
            (Block::Top, ["workspace", n, name @ ..]) if !name.is_empty() => {
                let n = crate::command::number_of_workspace(n).ok_or_else(|| {
                    format!(
                        "a workspace is numbered 1 to {}",
                        crate::tree::Tree::WORKSPACES
                    )
                })?;
                self.workspaces.insert(n, name.join(" "));
                Ok(Block::Top)
            }
            (Block::Top, ["hints", on @ ("on" | "off")]) => {
                self.hints = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["timeoutlen", ms]) => {
                self.timeoutlen = ms
                    .parse()
                    .map_err(|_| format!("timeoutlen is milliseconds, not {ms:?}"))?;
                Ok(Block::Top)
            }
            (Block::Top, ["map", target, keys, action]) => {
                self.map(target, keys, action)?;
                Ok(Block::Top)
            }
            (Block::Top, ["map", ..]) => Err(
                "map takes a mode, keys and an action: map table.normal gh column-first".to_owned(),
            ),
            (Block::Top, ["leader", rest @ ..]) => {
                self.lead(rest)?;
                Ok(Block::Top)
            }
            (Block::Top, ["theme", name]) => {
                if !THEMES.contains(name) {
                    return Err(format!("no theme {name}: {}", THEMES.join(", ")));
                }
                self.theme = Some((*name).to_owned());
                Ok(Block::Top)
            }
            (Block::Top, [role, colour]) if role.starts_with("client.") => {
                let role = Role::ALL
                    .iter()
                    .find(|(name, _)| role.strip_prefix("client.") == Some(name))
                    .map(|(_, role)| *role)
                    .ok_or_else(|| format!("no colour is named {role}"))?;
                self.colours.insert(role, colour_of(colour)?);
                Ok(Block::Top)
            }
            (_, words) => Err(format!("{:?} does not read here", words.join(" "))),
        }
    }

    /// Reads `map <component>.<mode> <keys> <action>`: the person's keys
    /// for a component's action.
    fn map(&mut self, target: &str, keys: &str, action: &str) -> Result<(), String> {
        let (component, mode) = target
            .split_once('.')
            .filter(|(component, mode)| !component.is_empty() && !mode.is_empty())
            .ok_or("map names a component's mode: map table.normal gh column-first")?;
        let keys = crate::keymap::keys_of(keys).map_err(|err| err.to_string())?;
        self.maps.push(Map {
            component: component.to_owned(),
            mode: mode.to_owned(),
            keys,
            action: action.to_owned(),
        });
        Ok(())
    }

    fn bind(&mut self, mode: &str, chord: &str, command: &[&str]) -> Result<(), String> {
        let chord: Chord = chord.parse().map_err(|err| format!("{err}"))?;
        if !chord.can_arrive() {
            return Err(format!(
                "no terminal sends {chord}: write the character it makes, or Shift with the digit"
            ));
        }
        let command: Command = command.join(" ").parse().map_err(|err| format!("{err}"))?;
        let keys = self.modes.entry(mode.to_owned()).or_default();
        let at = keys.iter().position(|(bound, _)| *bound == chord);
        match (at, command == Command::Nop) {
            (Some(at), true) => drop(keys.remove(at)),
            (Some(at), false) => keys[at].1 = command,
            (None, true) => {}
            (None, false) => keys.push((chord, command)),
        }
        Ok(())
    }

    /// Reads `leader <keys…> <command>` or `leader <keys…> +<name>`: the
    /// keys are the words before the first that begins what reads as a
    /// command, or the group's name.
    fn lead(&mut self, words: &[&str]) -> Result<(), String> {
        let split = (1..words.len()).find(|at| {
            words
                .get(*at)
                .is_some_and(|word| word.starts_with('+') && word.len() > 1)
                || words
                    .get(*at..)
                    .is_some_and(|rest| rest.join(" ").parse::<Command>().is_ok())
        });
        let (keys, rest) = split
            .map(|at| words.split_at(at))
            .ok_or("leader takes keys, then a command")?;
        let keys: Vec<Key> = keys
            .iter()
            .map(|key| key.parse::<Key>().map_err(|err| format!("{err}")))
            .collect::<Result<_, _>>()?;
        let (last, path) = keys
            .split_last()
            .ok_or("leader takes keys, then a command")?;
        let mut at = &mut self.leader;
        for key in path {
            let entry = at
                .entry(*key)
                .or_insert_with(|| Leader::Group(None, BTreeMap::new()));
            if matches!(entry, Leader::Run(_)) {
                *entry = Leader::Group(None, BTreeMap::new());
            }
            let Leader::Group(_, keys) = entry else {
                return Err("a leader key is both a command and a group".to_owned());
            };
            at = keys;
        }
        let text = rest.join(" ");
        if let Some(name) = text.strip_prefix('+') {
            let entry = at
                .entry(*last)
                .or_insert_with(|| Leader::Group(None, BTreeMap::new()));
            if let Leader::Group(label, _) = entry {
                *label = Some(name.to_owned());
            } else {
                *entry = Leader::Group(Some(name.to_owned()), BTreeMap::new());
            }
        } else {
            let command: Command = text.parse().map_err(|err| format!("{err}"))?;
            at.insert(*last, Leader::Run(command));
        }
        Ok(())
    }

    /// What `chord` does in `mode`. The character over a digit, as a
    /// terminal sends Shift with a digit, is also the digit with Shift.
    #[must_use]
    pub fn binding(&self, mode: &str, chord: &Chord) -> Option<&Command> {
        let keys = self.modes.get(mode)?;
        let find = |wanted: &Chord| {
            keys.iter()
                .find(|(bound, _)| bound == wanted)
                .map(|(_, command)| command)
        };
        find(chord).or_else(|| chord.shifted_digit().and_then(|digit| find(&digit)))
    }

    /// What `chord` runs in binding mode `mode`: the mode's own binding;
    /// in COMMAND mode else the `$mod` binding of the same key; in any
    /// mode a `$mod` key's default binding.
    #[must_use]
    pub fn mode_binding(&self, mode: &str, chord: &Chord) -> Option<&Command> {
        self.binding(mode, chord).or_else(|| {
            (chord.modifier || mode == COMMAND_MODE)
                .then(|| self.binding(DEFAULT_MODE, &chord.under_mod()))
                .flatten()
        })
    }

    /// With `$mod` as Alt, a binding written with `Alt+` or `Mod1+` (as
    /// i3 configs write it) is a `$mod` binding: Alt is `$mod` there, and
    /// as written it would never fire.
    fn mod_for_alt(&mut self) {
        if self.modkey != ModKey::Alt {
            return;
        }
        for keys in self.modes.values_mut() {
            for (chord, _) in keys.iter_mut() {
                if chord.alt {
                    chord.alt = false;
                    chord.modifier = true;
                }
            }
            // A key now bound twice (`$mod+z` by default, `Mod1+z` read
            // after it): the later line wins, as any binding read over
            // another does.
            let mut seen = Vec::new();
            for at in (0..keys.len()).rev() {
                if seen.contains(&keys[at].0) {
                    keys.remove(at);
                } else {
                    seen.push(keys[at].0);
                }
            }
        }
    }

    /// The chords that run `command` in the default mode, for a list that
    /// shows a command with its key.
    #[must_use]
    pub fn chords_of(&self, command: &Command) -> Vec<Chord> {
        self.chords_in(DEFAULT_MODE, command)
    }

    /// The chords mode `mode` binds to `command`, in the order bound.
    #[must_use]
    pub fn chords_in(&self, mode: &str, command: &Command) -> Vec<Chord> {
        self.modes
            .get(mode)
            .map(|keys| {
                keys.iter()
                    .filter(|(_, bound)| bound == command)
                    .map(|(chord, _)| *chord)
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// `line` with every `$name` that is a variable of `vars` replaced. A
/// name runs to the end of its letters, digits and underscores, so `$m`
/// is not read out of `$mod` nor `$term` out of `$terminal`. A name
/// that is no variable stays, `$mod` among them: a chord keeps it, and
/// what it is belongs to the config. The name a `set` line sets stays
/// too, so a variable can be set again.
fn substitute(line: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = line;
    if let Some(after) = line
        .strip_prefix("set")
        .filter(|after| after.starts_with(char::is_whitespace))
    {
        let after = after.trim_start();
        let (name, tail) = after.split_at(after.find(char::is_whitespace).unwrap_or(after.len()));
        out.push_str("set ");
        out.push_str(name);
        rest = tail;
    }
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let name_end = rest[at + 1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .map_or(rest.len(), |len| at + 1 + len);
        let name = &rest[at..name_end];
        out.push_str(vars.get(name).map_or(name, String::as_str));
        rest = &rest[name_end..];
    }
    out.push_str(rest);
    out
}

impl std::str::FromStr for Rgb {
    type Err = String;

    /// `#rrggbb`.
    fn from_str(text: &str) -> Result<Self, String> {
        colour_of(text)
    }
}

impl std::fmt::Display for Rgb {
    /// `#rrggbb`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

fn colour_of(text: &str) -> Result<Rgb, String> {
    let bad = || format!("{text:?} is not a colour: write #rrggbb");
    let hex = text
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(bad)?;
    let part = |at: usize| {
        hex.get(at..at + 2)
            .and_then(|part| u8::from_str_radix(part, 16).ok())
            .ok_or_else(bad)
    };
    Ok(Rgb(part(0)?, part(2)?, part(4)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{FocusArg, PickerTab};
    use crate::tree::Direction;

    fn chord(text: &str) -> Chord {
        text.parse().unwrap_or(Chord::plain(Key::Esc))
    }

    #[test]
    fn every_layout_with_keys_of_its_own_takes_a_bindsym() {
        for layout in crate::tree::Layout::ALL {
            let Some(word) = layout.keys_word() else {
                continue;
            };
            let config = Config::parse(&format!("{word} bindsym x focus left\n"))
                .unwrap_or_else(|err| panic!("{word}: {err:?}"));
            assert!(
                config.modes.contains_key(&layout_mode(word)),
                "{word}: {:?}",
                config.modes.keys()
            );
        }
        let defaults = Config::default();
        for word in ["tabbed-bottom", "tabbed-right"] {
            assert!(defaults.modes.contains_key(&layout_mode(word)), "{word}");
        }
    }

    #[test]
    fn the_timer_block_sets_what_timer_alone_runs() {
        let config = Config::parse(
            "timer {\n  duration +1h30m\n  exec \"./done.sh --loud\"\n  unlock Ctrl+Alt+u\n  colour #e0a030\n}\ntimer text \"deep work\"\n",
        )
        .unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(
            config.timer.span,
            crate::command::TimerSpan {
                up: true,
                secs: 5400
            }
        );
        assert_eq!(config.timer.exec.as_deref(), Some("./done.sh --loud"));
        assert_eq!(config.timer.unlock, Some(chord("Ctrl+Alt+u")));
        assert_eq!(config.timer.colour, Some(Rgb(0xe0, 0xa0, 0x30)));
        assert_eq!(config.timer.text, "deep work");
        assert_eq!(Config::default().timer, TimerConfig::default());
        assert!(
            Config::parse("timer {\n  duration 10m\n}\n").is_err(),
            "no sign"
        );
    }

    #[test]
    fn the_default_config_reads_and_binds_the_keys_the_design_names() {
        let mut config = Config::empty();
        assert_eq!(config.extend(DEFAULT_CONFIG), Ok(()));
        assert_eq!(config, Config::default());
        assert_eq!(config.modkey, ModKey::Alt);
        for (mode, keys, command) in [
            (DEFAULT_MODE, "$mod+space", "mode command"),
            (DEFAULT_MODE, "$mod+semicolon", "mode command"),
            (DEFAULT_MODE, "$mod+g", "map"),
            (DEFAULT_MODE, "colon", "pane-cmdline"),
            (DEFAULT_MODE, "space", "leader"),
            (DEFAULT_MODE, "question", "help"),
            // i3's keys are COMMAND mode's, without $mod.
            (COMMAND_MODE, "j", "focus left"),
            (COMMAND_MODE, "semicolon", "focus right"),
            (COMMAND_MODE, "Shift+Right", "move right"),
            (COMMAND_MODE, "Return", "open; mode default"),
            (COMMAND_MODE, "3", "workspace 3"),
            (COMMAND_MODE, "Shift+0", "move container to workspace 10"),
            (COMMAND_MODE, "z", "fullscreen toggle"),
            (COMMAND_MODE, "Shift+space", "floating toggle"),
        ] {
            let bound = config.binding(mode, &chord(keys)).map(ToString::to_string);
            assert_eq!(bound.as_deref(), Some(command), "{keys}");
        }
        for keys in ["$mod+h", "$mod+j", "$mod+Return", "$mod+3", "$mod+Shift+q"] {
            assert_eq!(config.binding(DEFAULT_MODE, &chord(keys)), None, "{keys}");
        }
        let in_move = config.binding("move", &chord("j"));
        assert_eq!(in_move, Some(&Command::Move(Direction::Left)));
        assert_eq!(
            config.binding("resize", &chord("Escape")),
            Some(&Command::Mode("default".to_owned()))
        );
        assert!(
            matches!(config.leader.get(&Key::Char('f')), Some(Leader::Group(Some(name), keys)) if name == "find" && keys.len() == 3)
        );
        assert_eq!(
            config.leader.get(&Key::Char('s')),
            Some(&Leader::Run(Command::Stats))
        );
        assert_eq!(
            config.leader.get(&Key::Space),
            Some(&Leader::Run(Command::Picker(PickerTab::Launch)))
        );
    }

    #[test]
    fn a_config_changes_the_default_one_key_by_key() {
        let config = Config::parse(
            "# mine\nset $mod Ctrl+a\nset $term table\nbindsym $mod+h focus right\nbindsym $mod+t open $term\n\
             bindsym $mod+g nop\nworkspace 2 mail and news\nclient.focused #E0a030\nbar {\n  position bottom\n}\n\
             mode \"pick\" {\n  bindsym q mode \"default\"\n}\nleader x kill\nleader f o map\n",
        );
        let Ok(config) = config else {
            panic!("it reads: {config:?}");
        };
        assert!(matches!(config.modkey, ModKey::Prefix(_)));
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("$mod+h")),
            Some(&Command::Focus(FocusArg::Direction(Direction::Right)))
        );
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("$mod+t")),
            Some(&Command::Open(Some("table".to_owned())))
        );
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("$mod+g")),
            None,
            "nop unbinds"
        );
        assert_eq!(
            config
                .binding(COMMAND_MODE, &chord("k"))
                .map(ToString::to_string)
                .as_deref(),
            Some("focus down"),
            "the default's other keys stay"
        );
        assert_eq!(
            config.workspaces.get(&2).map(String::as_str),
            Some("mail and news")
        );
        assert_eq!(
            config.colours.get(&Role::Focused),
            Some(&Rgb(0xe0, 0xa0, 0x30))
        );
        assert_eq!(config.bar, BarPosition::Bottom);
        assert_eq!(
            config.binding("pick", &chord("q")),
            Some(&Command::Mode("default".to_owned()))
        );
        assert_eq!(
            config.leader.get(&Key::Char('x')),
            Some(&Leader::Run(Command::Kill))
        );
        let Some(Leader::Group(_, find)) = config.leader.get(&Key::Char('f')) else {
            panic!("f is still a group");
        };
        assert_eq!(find.get(&Key::Char('o')), Some(&Leader::Run(Command::Map)));
    }

    #[test]
    fn a_variable_is_read_whole_and_can_be_set_again() {
        let config = Config::parse(
            "set $m Ctrl\nset $term table\nset $terminal chart\nset $term relations\n\
             bindsym $mod+h focus left\nbindsym $mod+t open $term\nbindsym $mod+c open $terminal\n\
             bindsym $m+x open $term $nothing\n",
        );
        let Ok(config) = config else {
            panic!("it reads: {config:?}");
        };
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("$mod+h")),
            Some(&Command::Focus(FocusArg::Direction(Direction::Left))),
            "$m is not read out of $mod"
        );
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("$mod+t")),
            Some(&Command::Open(Some("relations".to_owned()))),
            "the last value set, and not read out of $terminal"
        );
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("$mod+c")),
            Some(&Command::Open(Some("chart".to_owned())))
        );
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("Ctrl+x")),
            Some(&Command::Open(Some("relations $nothing".to_owned()))),
            "a name that is no variable stays"
        );
    }

    #[test]
    fn a_line_that_does_not_read_is_named_and_nothing_is_taken() {
        let mut config = Config::default();
        for (text, line) in [
            ("bindsym $mod+h focus left\nbindsym $mod+h fly away\n", 2),
            ("bindsym Hyper+h focus left\n", 1),
            ("set $mod h\n", 1),
            ("frobnicate\n", 1),
            // An unclosed block is named where it opens.
            ("mode \"x\" {\n  bindsym h focus left\n", 1),
            ("workspace 0 none\n", 1),
            ("client.focused red\n", 1),
            ("client.nothing #000000\n", 1),
            ("leader\n", 1),
            ("leader f\n", 1),
            ("bar {\n  position left\n}\n", 2),
            ("position top\n", 1),
        ] {
            let err = config.extend(text);
            assert_eq!(
                err.as_ref().map_err(|err| err.line),
                Err(line),
                "{text:?}: {err:?}"
            );
        }
        assert_eq!(config, Config::default());
    }

    #[test]
    fn the_chords_of_a_command_are_found_for_a_list() {
        let config = Config::default();
        let chords: Vec<String> = config
            .chords_of(&Command::Kill)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(chords, Vec::<String>::new(), "kill is COMMAND mode's");
        let in_command: Vec<String> = config
            .chords_in(COMMAND_MODE, &Command::Kill)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(in_command, ["Shift+q"]);
        assert_eq!(config.chords_of(&Command::Restore), Vec::new());
    }

    #[test]
    fn a_theme_line_is_read_and_one_not_known_is_named() {
        let Ok(config) = Config::parse("theme light\nclient.text #000000\n") else {
            panic!("it reads");
        };
        assert_eq!(config.theme.as_deref(), Some("light"));
        assert_eq!(config.colours.get(&Role::Text), Some(&Rgb(0, 0, 0)));
        let Err(err) = Config::parse("theme neon\n") else {
            panic!("no such theme");
        };
        assert!(
            err.to_string()
                .contains("no theme neon: tron, amber, mono, light"),
            "{err}"
        );
        assert_eq!(Role::named("rule.2").map(Role::name), Some("rule.2"));
        assert_eq!(
            "#00E5ff".parse::<Rgb>().map(|rgb| rgb.to_string()),
            Ok("#00e5ff".to_owned())
        );
    }

    #[test]
    fn a_modes_block_takes_a_timeout_and_a_colour() {
        let config = Config::parse(
            "mode \"launch\" --timeout 3s --colour #e0a030 {\n bindsym q mode \"default\"\n}\n",
        );
        let Ok(config) = config else {
            panic!("{config:?}");
        };
        assert_eq!(
            config.mode_options.get("launch"),
            Some(&ModeOptions {
                timeout: Some(std::time::Duration::from_secs(3)),
                colour: Some(Rgb(0xe0, 0xa0, 0x30)),
            })
        );
        for (text, timeout) in [("500ms", 500), ("2m", 120_000), ("4", 4000)] {
            assert_eq!(
                duration(text),
                Ok(std::time::Duration::from_millis(timeout))
            );
        }
        for bad in ["--timeout soon", "--timeout", "--blink 3"] {
            let text = format!("mode \"x\" {bad} {{\n}}\n");
            assert!(Config::parse(&text).is_err(), "{bad}");
        }
    }
}
