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
//! A `#` starts a comment when it starts a line, or stands alone as a
//! word after one, outside quotes ([`uncommented`]): in the text a person
//! writes ([`Config::extend`]); a line made of a command is read as it is
//! ([`Config::extend_lines`]). A later line wins over an
//! earlier one for the same key, so a config read after the default one
//! changes it key by key ([`Config::extend`]). A line that does not read
//! is an error naming its number, and nothing of the text is taken.

use std::collections::BTreeMap;
use std::fmt;

use crate::command::Command;
use crate::keys::{Chord, Key, ModKey};

/// Config line `line` without a comment after it: a `#` alone as a
/// word (after a space, before one or the line's end), outside quotes,
/// starts one (`statusbars focused  # all, focused or off`). A colour
/// (`#00e5ff`) or a `#` in quotes (`"a # b"`, `A="x # y"`, `sh -c
/// 'echo # hi'`, `A='x # y'`) is the line's. Quotes are read as the
/// shell an `exec` line goes to reads them: in `"`, a `\` takes the
/// character after it (`"a \" # b"` is one string); in `'`, nothing
/// does, and `'it''s # x'` is two strings side by side; outside both a
/// `\` takes the next too. A `'` opens only at a word's start, after a
/// `=` or right after a string closed, so an apostrophe (`don't`) opens
/// none.
#[must_use]
pub fn uncommented(line: &str) -> &str {
    use crate::command::{DoubleQuotes, Quoting};
    // Double quotes and `\` as the chain's cut reads them, one scanner.
    let mut quotes = DoubleQuotes::default();
    let mut single = false;
    // The character before, outside quotes: what a `'` or `#` follows.
    let mut before = ' ';
    for (at, c) in line.char_indices() {
        if single {
            single = c != '\'';
            if !single {
                // A string just closed: one may open right after it.
                before = '=';
            }
            continue;
        }
        match quotes.read(c) {
            Quoting::Closes => before = '=',
            // In a string, or `\` and what it takes: its word's.
            Quoting::Held => before = '\\',
            Quoting::Plain => {
                match c {
                    '\'' if before.is_whitespace() || before == '=' => single = true,
                    '#' if before.is_whitespace() => {
                        let after = line[at + 1..].chars().next();
                        if after.is_none_or(char::is_whitespace) {
                            return line[..at].trim_end();
                        }
                    }
                    _ => {}
                }
                before = c;
            }
        }
    }
    line
}

/// COMMAND, the mode keys are read in when no other was entered: ctm's
/// keys (i3's, without `$mod`). A pane's own keys come before its plain
/// keys; a terminal's program is typed into only in INPUT. Written
/// `mode "command"` in a config, as `default` (i3's name) also is.
pub const DEFAULT_MODE: &str = "default";

/// INPUT (`i`): every key goes to the focused pane, its program's
/// typing, but the `$mod` layer's (i3's keys, bound with `$mod` in
/// COMMAND) and INPUT's own: `$mod+Escape` goes back to COMMAND
/// (`$mod+i` too, for a terminal that sends `$mod+Escape` as two
/// Escapes). Any other `$mod` key is the program's (Alt+b, Alt+f).
pub const INPUT_MODE: &str = "input";

/// `mode "home"`: not a mode, the name of whichever mode a session starts
/// in ([`Config::home`]): COMMAND with `keys i3`, INPUT with `keys simple`.
/// The other modes' way out.
pub const HOME_MODE: &str = "home";

/// VISUAL (`v`): vim's motions on the tree's nodes, `y`, `d` and `p` on
/// them, and a pane's own reading mode (a terminal's scrollback) below.
/// A pane in a mode other than its first is in VISUAL.
pub const VISUAL_MODE: &str = "visual";

/// The modes ctm has whatever a config says: COMMAND, INPUT, VISUAL.
/// Others (RESIZE) are a config's own.
pub const BUILT_IN_MODES: [&str; 3] = [DEFAULT_MODE, INPUT_MODE, VISUAL_MODE];

/// The keys of the modes ctm has built in, read before any config. The
/// default config shows them commented out, to copy and change.
pub const BUILT_IN_CONFIG: &str = include_str!("modes.config");

/// The config ctm starts with, read over [`BUILT_IN_CONFIG`]: the `$mod`
/// key, the containers' keys, the `resize` mode, the leader's keys and
/// the timer. It opens no pane.
pub const DEFAULT_CONFIG: &str = include_str!("default.config");

/// `keys tmux`: [`I3_KEYS`] (COMMAND first, i3's keys), COMMAND taking
/// tmux's letters where they differ from i3's: its letters are
/// COMMAND's, which `keys simple` never starts in.
pub const TMUX_KEYS: &str = r#"
mode "command" {
    bindsym percent split h; open
    bindsym quotedbl split v; open
    bindsym c open
    bindsym x kill
    bindsym z fullscreen toggle
    bindsym bracketleft pane scroll
    bindsym bracketright pane paste
    bindsym d host detach
    bindsym s host sessions
    bindsym comma cmdline rename workspace to 
    bindsym n workspace next
    bindsym p workspace prev
    bindsym o focus next
    bindsym semicolon focus back
    bindsym braceleft move left
    bindsym braceright move right
}
"#;

/// `keys simple`, the default: no mode to learn first. Typing goes to the
/// focused pane, as INPUT does, and stays there as the focus moves; every
/// action is a `$mod` key, `$mod+Space` the menu of all of them. The
/// shell's own Alt keys (readline's and zsh's word keys) are left to it,
/// so a key here never takes one a person types with; the arrows go
/// where `h j k l` went. The modes still there end back in INPUT (their
/// way out is `mode "home"`).
pub const SIMPLE_KEYS: &str = r#"
mode "command" {
    bindsym $mod+space leader
    bindsym $mod+x kill
    bindsym $mod+z fullscreen toggle
}
mode "input" {
    bindsym $mod+Escape nop
    bindsym $mod+i nop
}
"#;

/// The `$mod` keys `keys simple` leaves to the shell while `$mod` is
/// Alt: readline's and zsh's Alt keys (words: back, forward, delete;
/// capitalise; a line down, up, right, left in vi's way). A prefix
/// (`set $mod Ctrl+b`) clashes with none, and keeps i3's
/// ([`I3_SHELL_KEYS`]).
pub const SHELL_KEYS_LEFT: &str = r#"
mode "command" {
    bindsym $mod+b nop
    bindsym $mod+c nop
    bindsym $mod+d nop
    bindsym $mod+f nop
    bindsym $mod+h nop
    bindsym $mod+j nop
    bindsym $mod+k nop
    bindsym $mod+l nop
}
"#;

/// i3's bindings of the keys [`SHELL_KEYS_LEFT`] leaves to the shell.
pub const I3_SHELL_KEYS: &str = r#"
mode "command" {
    bindsym $mod+b split h
    bindsym $mod+c settings
    bindsym $mod+d picker launch
    bindsym $mod+f fullscreen toggle
    bindsym $mod+h focus left
    bindsym $mod+j focus down
    bindsym $mod+k focus up
    bindsym $mod+l focus right
}
"#;

/// `keys i3`: the keys [`SIMPLE_KEYS`] changes, as i3's are (the built-in
/// modes' and the default config's), and COMMAND the mode a session
/// starts in: i3's keys, and COMMAND's without `$mod`.
pub const I3_KEYS: &str = r#"
mode "command" {
    bindsym $mod+space focus mode_toggle
    bindsym $mod+x nop
    bindsym $mod+z nop
}
mode "input" {
    bindsym $mod+Escape mode "default"
    bindsym $mod+i mode "default"
}
"#;

/// A mode's name as ctm keeps it: `command`, COMMAND's name in a config
/// and on the bar, is the default mode.
#[must_use]
pub fn mode_name(name: &str) -> &str {
    if name == "command" {
        DEFAULT_MODE
    } else {
        name
    }
}

/// A mode's name as the bar's chip and the menus show it: `COMMAND` for
/// the default mode.
#[must_use]
pub fn mode_word(name: &str) -> String {
    if name == DEFAULT_MODE {
        "COMMAND".to_owned()
    } else {
        name.to_uppercase()
    }
}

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

/// A length of time, as every config line and the kernel read one
/// ([`crate::duration`]): `3s`, `500ms`, `2m`, `1.5h`, or `3` (seconds).
fn duration(text: &str) -> Result<std::time::Duration, String> {
    crate::duration::parse(text)
}

/// A colour, as `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// The named palettes, the default first: `theme <name>` in the config,
/// or chosen in Settings › Colours; the theme module holds their colours.
pub const THEMES: [&str; 4] = ["tron", "amber", "mono", "light"];

/// The part of the screen a colour is for: `client.<role>` in the config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// The border and title of the focused pane.
    Focused,
    /// The selected row of a menu, a list or a finder: the focused
    /// pane's colour unless the config gives it one.
    Selected,
    /// The border and title of every other pane.
    Unfocused,
    /// INPUT's colour: its chip, the focused pane's lines and name in it.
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

    const ALL: [(&'static str, Self); 28] = [
        ("focused", Self::Focused),
        ("selected", Self::Selected),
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

/// `cells` read as a minimum (`min_width`, `min_height` named `which`):
/// 1 to 500.
fn min_cells(which: &str, cells: &str) -> Result<u16, String> {
    let most = if which == "min_width" {
        "cells"
    } else {
        "lines"
    };
    cells
        .parse::<u16>()
        .ok()
        .filter(|n| (1..=500).contains(n))
        .ok_or_else(|| format!("{which} is a number of {most}, 1 to 500, not {cells:?}"))
}

impl Config {
    /// A kind of pane's least inside, width by height: its own
    /// (`pane "terminal" { min_width 40 }`), else the config's for
    /// every pane.
    #[must_use]
    pub fn pane_min_size(&self, component: &str) -> (u16, u16) {
        let (w, h) = self.pane_min.get(component).copied().unwrap_or_default();
        (w.unwrap_or(self.min_width), h.unwrap_or(self.min_height))
    }
}

/// The keys of a kind of pane (`pane "terminal" { bindsym ... }`) are
/// kept as a mode of this name: such a pane, focused, has them before
/// COMMAND's.
#[must_use]
pub fn pane_mode(component: &str) -> String {
    format!("pane:{component}")
}

/// The keys of containers laid out `layout` (`tabbed`, `stacking`) are
/// kept as a mode of this name: a pane in such a container, in its first
/// mode, has them before its own.
#[must_use]
pub fn layout_mode(layout: &str) -> String {
    format!("layout:{layout}")
}

/// What a config says.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a line of the config, on or off, and none depends on another"
)]
pub struct Config {
    /// What `$mod` is.
    pub modkey: ModKey,
    /// Each mode's keys, in the order the config gives them: the order
    /// help and a mode's hint list them in.
    pub modes: BTreeMap<String, Vec<(Chord, Command)>>,
    /// Each mode's key sequences (`bindsym bracketright e errors next`:
    /// `]` then `e`), as Neovim's mappings: the first key waits
    /// `timeoutlen` for the rest, and runs its own binding when another
    /// key or none comes.
    pub sequences: BTreeMap<String, Vec<(Vec<Chord>, Command)>>,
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
    /// The roles drawn on the terminal's own colour (`client.bar
    /// transparent`).
    pub clear: std::collections::BTreeSet<Role>,
    /// Where the bar is.
    pub bar: BarPosition,
    /// The person's own keys for components' actions, in order (`map
    /// list.normal J row-down`).
    pub maps: Vec<Map>,
    /// How long, in milliseconds, keys pending in a pane wait before
    /// their which-key panel shows (`timeoutlen 400`, as neovim's).
    pub timeoutlen: u64,
    /// The timer's defaults.
    pub timer: TimerConfig,
    /// Whether the command line greets someone new at start with the
    /// keys to begin with, until a first `$mod` key, and tips the slow way
    /// (`hints on`; off by default).
    pub hints: bool,
    /// Whether the person's own actions are learned from (`operator
    /// off` stops it): keys, the mouse, the menu and the command line,
    /// never what is typed into a program. Kept with the session and
    /// published (`operator.events`), for `stats`, tips and the next
    /// action's prediction.
    pub operator: bool,
    /// Whether the host may do the work of the person's likely next
    /// action early, while they pause (`speculate off` stops it): only
    /// once the operator's model has been right often enough, and only
    /// work that is thrown away unused (a shell started for a pane
    /// likely to open).
    pub speculate: bool,
    /// Whether a notice is told to the desktop too (`desktop-notices
    /// off` stops it), when no one is attached or no attached terminal
    /// has the focus: `notify-send`, or `osascript` on macOS.
    pub desktop_notices: bool,
    /// Whether what the person types and pastes into the terminals is
    /// kept (`input-history off` stops it): their lines, pastes, the
    /// commands their shells ran, the snippets they keep. Passwords
    /// typed at a prompt too: everything typed.
    pub input_history: bool,
    /// What a new pane opens as when none is named (`default_pane`): a
    /// component's name, or a way of opening one (`iterm`); none, the
    /// application's own default.
    pub default_pane: Option<String>,
    /// Whose line editor an iterm's box is (`iterm_editor`): imux's own
    /// (none, `imux`), or the shell's (`shell`), the keys going to it.
    pub iterm_editor: Option<String>,
    /// The editor notes and the scrollback (`E`) open in (`editor nvim`,
    /// `editor nano`): none, `$VISUAL`, `$EDITOR`, then the first of
    /// nvim, vim, vi and nano there is.
    pub editor: Option<String>,
    /// The host's own keywords (imux's `exec-service`, `service`): a
    /// top-level line starting with one is kept in [`Self::host_lines`],
    /// read as every line is (variables put in, a quoted word one word).
    /// A `$name` among them is a variable of the host's: each `set $name
    /// VALUE` is kept there too (imux's `$scrollback`).
    pub host_words: Vec<String>,
    /// The host's own lines read: each its line's number and its words,
    /// unquoted, for the host to take or refuse by line.
    pub host_lines: Vec<(usize, Vec<String>)>,
    /// What a pane's status line shows, left and right (`statusline mode
    /// git path | program position`).
    pub statusline: StatusLine,
    /// Which panes show their status line (`statusbars focused`).
    pub statusbars: Bars,
    /// The symbols sent a terminal that does not say (`glyphs basic`):
    /// none written, its system's ([`Os::glyphs`]).
    pub glyphs: Option<Glyphs>,
    /// The system a client that does not say its own is on (`os win`).
    pub os: Os,
    /// Whether, on a Mac, a character Option types (`˙`, `∆`) is read
    /// as the Alt key it was pressed as when that key is bound
    /// (`option_as_alt on`); off, the default, it is typed.
    pub option_as_alt: bool,
    /// Whether terminals show line numbers (`numbers on`).
    pub numbers: bool,
    /// Whether a pane's title, a tab and a container's corner show the
    /// node's place among its parent's children, the last digit `$mod`
    /// goes to it by (`node_numbers on`; off by default).
    pub node_numbers: bool,
    /// Whether closing a pane by hand (a key, the `:` line, the menu) asks
    /// first, `y` to close and `n` or Esc to keep it (`confirm_kill on`,
    /// the default). A script's or the API's `kill` never asks.
    pub confirm_kill: bool,
    /// i3's `focus_wrapping`: a focus key past the workspace's edge goes
    /// round to the far side (`yes`), or stays (`no`, the default).
    pub focus_wrapping: bool,
    /// The fewest cells across a pane's inside is given (`min_width 20`;
    /// 1 by default): a resize or a new pane that would give less is
    /// refused. A pane's own (`min_size`) or its program's, if more, wins.
    pub min_width: u16,
    /// The fewest lines down a pane's inside is given (`min_height 5`;
    /// 1 by default), as [`Config::min_width`].
    pub min_height: u16,
    /// A kind of pane's own fewest cells across and lines down, by its
    /// component's name (`pane "terminal" { min_width 40 }`): in place of
    /// [`Config::min_width`] and [`Config::min_height`] for that kind,
    /// each set or not.
    pub pane_min: BTreeMap<String, (Option<u16>, Option<u16>)>,
    /// The context channels the config defines (`channel "red" { name
    /// Red  colour #e5484d  description … }`), in the order written: the
    /// ones a session starts with when none are kept, else FDC3's eight
    /// ([`STANDARD_CHANNELS`]).
    pub channels: Vec<ChannelDef>,
    /// What to start when an intent is raised that no pane or app takes
    /// (`intent ViewChart fdc3.instrument { run "chart-cli" }`), in the
    /// order written: the first that takes the intent and context wins.
    pub intents: Vec<IntentLauncher>,
    /// How panes', finders' and floats' lines are drawn (`lines`).
    pub lines: Lines,
    /// Whether the focused pane is boxed on all four sides (`focus_border
    /// box`): the tiling's outer edges take a line too, so every tiled
    /// pane is closed all round and the focus's box is whole; or only
    /// the lines that part panes (`focus_border lines`, the default).
    pub focus_box: bool,
    /// How the focus's lines are drawn, thicker than the others'
    /// (`focus_lines heavy`, the default), as thin (`thin`) or doubled
    /// (`double`).
    pub focus_lines: FocusLines,
    /// Whether a pane's name shows on its top line, the focused one's a
    /// chip (`name_chip on`, the default), or none does (`off`).
    pub name_chip: bool,
    /// Whether each pane's top left corner shows the mode's letter (`C`,
    /// `I`, `V`, `R`), the focused pane's a chip in its colour
    /// (`mode_chip on`), or the corner its line's (`off`, the default:
    /// the mode is on the status line). A floating pane shows a blank
    /// chip there when off, the grip it is dragged by.
    pub mode_chip: bool,
    /// The mode a session starts in and a pane the focus comes to is in:
    /// INPUT with `keys simple` (typing goes to the pane), COMMAND with
    /// `keys i3`.
    pub home: String,
    /// Whether a pane too small to use is drawn compact, its name and
    /// description alone, and the part holding the focus opens up
    /// (`compact on`, the default); `off`, every pane drawn whole.
    pub compact: bool,
    /// The commands a kind of pane has of its own, by component (`pane
    /// "terminal" { command gs pane send git status\n }`): a name and the
    /// command `:name` runs while such a pane has the focus.
    pub pane_commands: BTreeMap<String, Vec<(String, Command)>>,
    /// The programs that take `$mod` keys in INPUT, each with the keys it
    /// takes, every `$mod` key when none is named (`passthrough nvim`,
    /// `passthrough vim $mod+h $mod+l`): while the focused terminal runs
    /// one, those keys are its, the way out of INPUT kept.
    pub passthrough: Vec<(String, Vec<Chord>)>,
    /// What the last text read binds twice in one mode, the later line
    /// winning: `line 12: $mod+h in COMMAND, bound on line 4 too`. Said
    /// when a config is read, and by `keys --conflicts`.
    pub doubled: Vec<String>,
    /// The `os NAME { ... }` blocks read: those of [`Self::os`] read
    /// after all the rest, so their keys win over the others'.
    pub os_blocks: Vec<OsBlock>,
    /// The texts read with [`Self::extend_lines`] (keys bound by a call
    /// or `:bind`, a script's lines), the host's own lines taken out:
    /// read after the os blocks, so theirs win over a block's, and again
    /// each time the blocks are. Each with what it is for when it is
    /// read with [`Self::extend_lines_for`] (a key of a mode): a later
    /// text for the same takes its place, so binding one key again and
    /// again keeps one line, not every one.
    pub added: Vec<(Option<String>, String)>,
    /// This config as it was before its system's blocks and the lines
    /// added were read over it: what another text, or another `os`, is
    /// read over, so a block of a system no longer this one leaves
    /// nothing behind.
    #[doc(hidden)]
    pub before_os: Option<Box<Config>>,
    /// Where the text being read is: empty once it is read.
    #[doc(hidden)]
    pub reading: Reading,
}

/// A text being read: the line it is on, and the keys bound so far in
/// it, by mode, with the line each was bound on (what tells a key bound
/// twice).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    line: usize,
    /// A `keys` preset's lines are being read: a key they bind is never
    /// said to be bound twice (by a line of the person's after it).
    preset: bool,
    bound: Vec<(String, Vec<Chord>, usize)>,
}

/// One part of a pane's status line, as lualine has its sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// The mode, in its colour: `COMMAND`, `INPUT`, `VISUAL › SCROLL`.
    Mode,
    /// The git branch of the pane's directory and its changes (`+1 ~4 -2`).
    Git,
    /// The pane's directory, home as `~`.
    Path,
    /// Where the pane is in the tiling: its workspace, then its place at
    /// each level down (`1>1>3`).
    Pane,
    /// What the pane says about itself (a list's rows, a search's matches).
    Status,
    /// The keys likely next, as the pane names its main actions.
    Keys,
    /// The pane's program or title.
    Program,
    /// The host its program is on, when not this one.
    Host,
    /// Where in it the cursor is: `12:4`, `42%`.
    Position,
    /// How far down its history the pane shows: `42%` alone.
    Percent,
    /// A segment of the host's or a plugin's own, by its name
    /// (`imux::segment("clock", |pane| ...)`): nothing while none gives it.
    Own(String),
}

impl Segment {
    /// Every segment, by its name in the config.
    pub const ALL: [(&'static str, Self); 10] = [
        ("mode", Self::Mode),
        ("git", Self::Git),
        ("path", Self::Path),
        ("pane", Self::Pane),
        ("status", Self::Status),
        ("keys", Self::Keys),
        ("program", Self::Program),
        ("host", Self::Host),
        ("position", Self::Position),
        ("percent", Self::Percent),
    ];

    /// The segment named `name`: one of ctm's, else one of a plugin's
    /// when it is a word (letters, digits, `-`, `_`, `.`).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(named, _)| *named == name)
            .map(|(_, segment)| segment.clone())
            .or_else(|| {
                (!name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')))
                .then(|| Self::Own(name.to_owned()))
            })
    }

    /// Its name in the config.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Own(name) => name,
            ours => Self::ALL
                .iter()
                .find(|(_, segment)| segment == ours)
                .map_or("", |(name, _)| name),
        }
    }
}

/// What a pane's status line shows: segments on the left, segments on
/// the right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusLine {
    /// From the left edge.
    pub left: Vec<Segment>,
    /// Up to the right edge, in order.
    pub right: Vec<Segment>,
}

impl Default for StatusLine {
    fn default() -> Self {
        Self {
            left: vec![Segment::Mode, Segment::Pane],
            right: vec![Segment::Program, Segment::Position],
        }
    }
}

impl StatusLine {
    /// Reads `mode git path | program position`: the left's segments,
    /// a bar, the right's.
    ///
    /// # Errors
    ///
    /// A word that can name no segment.
    pub fn parse(words: &[&str]) -> Result<Self, String> {
        let mut line = Self {
            left: Vec::new(),
            right: Vec::new(),
        };
        let mut right = false;
        for word in words {
            if *word == "|" {
                right = true;
                continue;
            }
            let segment = Segment::named(word).ok_or_else(|| {
                let names: Vec<&str> = Segment::ALL.iter().map(|(name, _)| *name).collect();
                format!(
                    "no segment is named {word:?}: {}, or a plugin's",
                    names.join(", ")
                )
            })?;
            if right {
                line.right.push(segment);
            } else {
                line.left.push(segment);
            }
        }
        Ok(line)
    }
}

/// How the focus's lines are drawn (`focus_lines`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusLines {
    /// Heavy box drawing (`━ ┃`): a little thicker than the others.
    #[default]
    Heavy,
    /// Thin, as every other line.
    Thin,
    /// Doubled (`═ ║`).
    Double,
}

impl FocusLines {
    /// The setting's name, as `focus_lines` writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Heavy => "heavy",
            Self::Thin => "thin",
            Self::Double => "double",
        }
    }
}

/// Which status lines show (`statusbars`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Bars {
    /// One for the screen, as nvim's `laststatus=3`: across its foot, the
    /// command line on the row below it, saying of the focused pane its
    /// mode, where it is in the tree (`1>1>3`) and the rest; no pane's
    /// own but those pinned on (`zS`). The default.
    #[default]
    Screen,
    /// Every pane its whole line.
    All,
    /// The focused pane its whole line, every other's hidden: each keeps
    /// the row, so the focus moving never resizes a program.
    Focused,
    /// None, but those pinned on (`zS`): the mode on the bar.
    Off,
}

/// How lines are drawn (`lines`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lines {
    /// Box drawing through the cells' middles, its corners rounded: the
    /// default.
    #[default]
    Rounded,
    /// Box drawing through the cells' middles, its corners square.
    Middle,
    /// At the edge of their cells: a top line on its row's top, a bottom
    /// line on its row's bottom, a side line on its column's inner side;
    /// the corners left blank.
    Edge,
}

impl Lines {
    /// Its name, as the config writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rounded => "rounded",
            Self::Middle => "middle",
            Self::Edge => "edge",
        }
    }
}

/// Which symbols a terminal is sent (`glyphs`): every one ctm and its
/// programs draw, or stand-ins a plainer font has. A client's own
/// terminal may say (`IMUX_GLYPHS`); this is for those that do not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Glyphs {
    /// Every symbol as drawn: the default.
    #[default]
    Unicode,
    /// Those of Windows' core fonts (WGL4: Consolas, Lucida Console, the
    /// console's), the rest given a stand-in among them: square corners,
    /// light lines, `►` for `▸`, `√` for `✓`.
    Basic,
    /// ASCII alone: `+`, `-`, `|`, `>`, `*`.
    Ascii,
}

impl Glyphs {
    /// Its name, as the config writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Unicode => "unicode",
            Self::Basic => "basic",
            Self::Ascii => "ascii",
        }
    }

    /// The set named `name` (`unicode`, `basic`, `ascii`).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "unicode" => Some(Self::Unicode),
            "basic" => Some(Self::Basic),
            "ascii" => Some(Self::Ascii),
            _ => None,
        }
    }
}

/// The system the person types on (`os`): what its terminals take for
/// themselves and show, for clients that do not say their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Os {
    /// Linux and the BSDs: as imux is.
    #[default]
    Nix,
    /// Windows: its console's fonts (`glyphs basic`), and Alt+Enter
    /// taken (`$mod+t` opens a pane).
    Win,
    /// macOS: Option typing its characters (`˙`, `∆`) read as Alt keys,
    /// with or without the terminal's Option as Meta.
    Mac,
}

impl Os {
    /// Its name, as the config writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nix => "nix",
            Self::Win => "win",
            Self::Mac => "mac",
        }
    }

    /// The system named `name` (`nix`, `win`, `mac`; `linux`, `windows`,
    /// `macos` too).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "nix" | "linux" | "unix" | "bsd" => Some(Self::Nix),
            "win" | "windows" => Some(Self::Win),
            "mac" | "macos" | "darwin" => Some(Self::Mac),
            _ => None,
        }
    }

    /// The symbols its terminals show, unless said otherwise.
    #[must_use]
    pub const fn glyphs(self) -> Glyphs {
        match self {
            Self::Win => Glyphs::Basic,
            Self::Nix | Self::Mac => Glyphs::Unicode,
        }
    }
}

/// A setting `:set` changes and the config keeps: its name as a config
/// line starts, its value as one would write it now, and the values it
/// takes (none listed: any, as `timeoutlen` or `editor`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    /// Its name, the config line's first word.
    pub name: &'static str,
    /// Its value now, as the config writes it.
    pub value: String,
    /// The values it takes, when they are few.
    pub choices: &'static [&'static str],
    /// What it does, a line.
    pub about: &'static str,
}

/// The words for on and off.
const ON_OFF: &[&str] = &["on", "off"];

/// The settings: each one's name (its config line's first word), the
/// values it takes (none listed: any), and what it does.
const SETTINGS: [(&str, &[&str], &str); 26] = [
    (
        "theme",
        &THEMES,
        "the colours: a built-in palette, or a theme file's",
    ),
    (
        "statusbars",
        &["screen", "all", "focused", "off"],
        "the status line: one for the screen above the command line, every pane's, the focused one's, or none",
    ),
    (
        "lines",
        &["rounded", "middle", "edge"],
        "how borders are drawn: rounded corners, square ones (middle), or at the screen's edge",
    ),
    (
        "os",
        &["nix", "win", "mac"],
        "the system you type on, for its keys (a client over SSH; IMUX_OS wins)",
    ),
    (
        "glyphs",
        &["unicode", "basic", "ascii"],
        "the symbols drawn: Unicode, the Windows console fonts' (basic), or ASCII (IMUX_GLYPHS wins)",
    ),
    (
        "option_as_alt",
        ON_OFF,
        "on a Mac, Option's characters read as the Alt keys bound",
    ),
    (
        "focus_wrapping",
        &["yes", "no"],
        "a focus key past the edge stays (no) or goes round (yes)",
    ),
    (
        "focus_border",
        &["box", "lines"],
        "the focused pane marked by its lines, or closed on all four sides (box)",
    ),
    (
        "focus_lines",
        &["heavy", "thin", "double"],
        "the focused pane's lines: heavy, thin or double",
    ),
    ("name_chip", ON_OFF, "a pane's name on its top line"),
    (
        "mode_chip",
        ON_OFF,
        "the mode's letter in a pane's top left corner",
    ),
    (
        "compact",
        ON_OFF,
        "a pane too small to use drawn compact, not whole",
    ),
    ("numbers", ON_OFF, "a terminal's line numbers"),
    (
        "node_numbers",
        ON_OFF,
        "a node's place on its title, tab and corner",
    ),
    (
        "confirm_kill",
        ON_OFF,
        "closing a pane by hand asks first: y closes, n or Esc keeps it",
    ),
    (
        "hints",
        ON_OFF,
        "the start hint and tips on the command line",
    ),
    (
        "operator",
        ON_OFF,
        "the operator: what you do, learned, to rank and suggest",
    ),
    (
        "speculate",
        ON_OFF,
        "your likely next action's work done early",
    ),
    (
        "desktop-notices",
        ON_OFF,
        "notices shown on the desktop too",
    ),
    (
        "input-history",
        ON_OFF,
        "everything typed and pasted into terminals kept, to find again",
    ),
    (
        "default_pane",
        &["terminal", "iterm"],
        "what a new pane is: a terminal, or an iterm",
    ),
    (
        "iterm_editor",
        &["imux", "shell"],
        "whose line editor an iterm's box is: imux's, or the shell's",
    ),
    (
        "timeoutlen",
        &[],
        "how long a key waits for the next of a sequence: milliseconds, or a time (400ms, 1s)",
    ),
    (
        "min_width",
        &[],
        "the fewest cells across every pane's inside, 1 to 500",
    ),
    (
        "min_height",
        &[],
        "the fewest lines down every pane's inside, 1 to 500",
    ),
    (
        "editor",
        &[],
        "the editor notes and scripts open in: a command, or none for $VISUAL, $EDITOR, then nvim, vim, vi, nano",
    ),
];

impl Config {
    /// The symbols sent a terminal that does not say: `glyphs`, else its
    /// system's.
    #[must_use]
    pub fn glyphs(&self) -> Glyphs {
        self.glyphs.unwrap_or_else(|| self.os.glyphs())
    }

    /// The settings `:set` changes, each with its value now: one config
    /// line each, at the top level ([`SETTINGS`]).
    #[must_use]
    pub fn settings(&self) -> Vec<Setting> {
        SETTINGS
            .iter()
            .map(|&(name, choices, about)| Setting {
                name,
                value: self.setting_value(name),
                choices,
                about,
            })
            .collect()
    }

    /// Setting `name`'s value now, as the config writes it.
    fn setting_value(&self, name: &str) -> String {
        let on = |on: bool| if on { "on" } else { "off" }.to_owned();
        match name {
            "theme" => self.theme.clone().unwrap_or_else(|| THEMES[0].to_owned()),
            "statusbars" => self.statusbars.name().to_owned(),
            "lines" => self.lines.name().to_owned(),
            "os" => self.os.name().to_owned(),
            "glyphs" => self.glyphs().name().to_owned(),
            "option_as_alt" => on(self.option_as_alt),
            "focus_wrapping" => if self.focus_wrapping { "yes" } else { "no" }.to_owned(),
            "focus_border" => if self.focus_box { "box" } else { "lines" }.to_owned(),
            "focus_lines" => self.focus_lines.name().to_owned(),
            "name_chip" => on(self.name_chip),
            "mode_chip" => on(self.mode_chip),
            "compact" => on(self.compact),
            "numbers" => on(self.numbers),
            "node_numbers" => on(self.node_numbers),
            "confirm_kill" => on(self.confirm_kill),
            "hints" => on(self.hints),
            "operator" => on(self.operator),
            "speculate" => on(self.speculate),
            "desktop-notices" => on(self.desktop_notices),
            "input-history" => on(self.input_history),
            "default_pane" => self
                .default_pane
                .clone()
                .unwrap_or_else(|| "terminal".to_owned()),
            "iterm_editor" => self
                .iterm_editor
                .clone()
                .unwrap_or_else(|| "imux".to_owned()),
            "timeoutlen" => self.timeoutlen.to_string(),
            "min_width" => self.min_width.to_string(),
            "min_height" => self.min_height.to_string(),
            "editor" => self.editor.clone().unwrap_or_else(|| "none".to_owned()),
            _ => String::new(),
        }
    }

    /// This config with setting `name` set to `value`, as the config line
    /// `name value` sets it.
    ///
    /// # Errors
    ///
    /// No such setting, or a value it does not take: one with a control
    /// character (a newline) among them, which would be more lines.
    pub fn with_setting(&self, name: &str, value: &str) -> Result<Self, String> {
        let names: Vec<&str> = self.settings().iter().map(|setting| setting.name).collect();
        if !names.contains(&name) {
            return Err(format!("no setting {name}: {}", names.join(", ")));
        }
        if value.contains(char::is_control) {
            return Err(format!(
                "{name}: a value is one line, no control characters"
            ));
        }
        let mut config = self.clone();
        config
            .extend(&format!("{name} {value}\n"))
            .map_err(|err| err.why)?;
        Ok(config)
    }
}

impl Bars {
    /// The setting's name, as `statusbars` writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::All => "all",
            Self::Focused => "focused",
            Self::Off => "off",
        }
    }

    /// The setting named `name` (`screen`, `all`, `focused`, `off`).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "screen" => Some(Self::Screen),
            "all" => Some(Self::All),
            "focused" => Some(Self::Focused),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// Whether a pane holds a status line's row: pinned on or off (`zS`)
    /// as pinned, else as the setting says.
    #[must_use]
    pub const fn holds(self, pinned: Option<bool>) -> bool {
        match pinned {
            Some(shown) => shown,
            None => matches!(self, Self::All | Self::Focused),
        }
    }

    /// Whether the screen has a status line of its own, across its foot
    /// above the command line.
    #[must_use]
    pub const fn screen(self) -> bool {
        matches!(self, Self::Screen)
    }

    /// Whether a pane that holds the row draws its whole line there (else
    /// none, the row left blank): when focused, or every pane's.
    #[must_use]
    pub const fn whole(self, focused: bool) -> bool {
        focused || matches!(self, Self::All)
    }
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
    fn line(&mut self, src: &str, words: &[&str]) -> Result<(), String> {
        match words {
            ["duration", span] => {
                self.span = crate::command::TimerSpan::parse(span)
                    .ok_or_else(|| format!("{span}: a time as +10m (up) or -1h30m (down)"))?;
            }
            ["exec", line @ ..] if !line.is_empty() => self.exec = command_line(src, line),
            ["unlock", "none"] => self.unlock = None,
            ["unlock", chord] => {
                let chord: Chord = chord.parse().map_err(|err| format!("{err}"))?;
                self.unlock = Some(sendable(chord)?);
            }
            ["colour" | "color", colour] => self.colour = Some(colour_of(colour)?),
            ["text" | "label", text @ ..] => {
                self.text = crate::command::text_of(src, text);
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
    /// [`BUILT_IN_CONFIG`] and [`DEFAULT_CONFIG`], read. A test holds
    /// that they read; were they not to, this is a config with no key.
    fn default() -> Self {
        let mut config = Self::empty();
        // Refused whole or taken whole: `extend` changes nothing on an error.
        let _ = config.extend(BUILT_IN_CONFIG);
        let _ = config.extend(DEFAULT_CONFIG);
        config
    }
}

/// An `os NAME { ... }` block read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsBlock {
    /// The system it is for.
    pub os: Os,
    /// The line it opened on.
    pub opened: usize,
    /// Its lines, each with its number in the text read (the comment
    /// off, variables put in): what is read over the config, the host's
    /// own lines left out.
    pub lines: Vec<(usize, String)>,
    /// The host's own lines among them ([`Config::host_lines`]), each
    /// with its number: taken once, when the block is read with the
    /// host's words, not each time the block is read over again.
    pub host: Vec<(usize, Vec<String>)>,
}

impl OsBlock {
    /// Its lines as a text, each on its own line counted from the one it
    /// opened on: an error in it, plus [`Self::opened`], is the line in
    /// the text read.
    fn text(&self) -> String {
        let mut rows: Vec<&str> = Vec::new();
        for (at, line) in &self.lines {
            while rows.len() + 1 < at.saturating_sub(self.opened) {
                rows.push("");
            }
            rows.push(line);
        }
        rows.join("\n")
    }
}

/// Whether `words` open a block of the config's own (`mode "x" {`, `bar
/// {`, `timer {`, `pane NAME {`, `channel ID {`, `intent NAME … {`): a
/// `{` ending another line (`bindsym $mod+b exec echo {`) opens none.
/// Every block [`Config::line`] opens is here, or an `os` block and a
/// `:set` would take the block's `}` for their own.
fn opens_block(words: &[&str]) -> bool {
    matches!(
        words,
        ["mode" | "intent", _, .., "{"] | ["bar" | "timer", "{"] | ["pane" | "channel", _, "{"]
    )
}

/// Whether config line `line` opens a block, as the reading tells one:
/// `os NAME {`, `mode NAME {`, `bar {`, `timer {`, `pane KIND {`,
/// `channel ID {`, `intent NAME … {`, a comment after it or not; not a line that only ends in `{`
/// (`bindsym $mod+b exec echo {`). For a writer of the config's text to
/// tell its top level ([`closes_block`] the other end).
#[must_use]
pub fn opens_a_block(line: &str) -> bool {
    let words = crate::command::words(uncommented(line.trim()));
    matches!(words.as_slice(), ["os", _, "{"]) || opens_block(&words)
}

/// Whether config line `line` closes a block: `}` alone.
#[must_use]
pub fn closes_block(line: &str) -> bool {
    uncommented(line.trim()) == "}"
}

/// `text` without the host's own lines (those starting with one of
/// `host_words`), each left a blank line: what is read again of it,
/// the host's taken once already.
fn without_host(text: &str, host_words: &[String], comment_off: fn(&str) -> &str) -> String {
    text.lines()
        .map(|raw| {
            let words = crate::command::words(comment_off(raw.trim()));
            if words
                .first()
                .is_some_and(|first| host_words.iter().any(|word| word == first))
            {
                ""
            } else {
                raw
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Which block a line is in.
enum Block {
    Top,
    Mode(String),
    /// A kind of pane's own keys and commands, by its component's name.
    Pane(String),
    /// A context channel's look, by its id (`channel "red" { … }`).
    Channel(String),
    /// What starts when nothing takes an intent, by its place in
    /// [`Config::intents`] (`intent ViewChart fdc3.instrument { … }`).
    Intent(usize),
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
            sequences: BTreeMap::new(),
            mode_options: BTreeMap::new(),
            leader: BTreeMap::new(),
            workspaces: BTreeMap::new(),
            theme: None,
            colours: BTreeMap::new(),
            clear: std::collections::BTreeSet::new(),
            bar: BarPosition::Top,
            maps: Vec::new(),
            timeoutlen: 400,
            timer: TimerConfig::default(),
            hints: false,
            operator: true,
            speculate: true,
            desktop_notices: true,
            input_history: true,
            default_pane: None,
            iterm_editor: None,
            editor: None,
            host_words: Vec::new(),
            host_lines: Vec::new(),
            statusline: StatusLine::default(),
            statusbars: Bars::Screen,
            glyphs: None,
            os: Os::Nix,
            option_as_alt: false,
            numbers: false,
            node_numbers: false,
            confirm_kill: true,
            focus_wrapping: false,
            min_width: 1,
            min_height: 1,
            pane_min: BTreeMap::new(),
            channels: Vec::new(),
            intents: Vec::new(),
            lines: Lines::Rounded,
            focus_box: false,
            focus_lines: FocusLines::Heavy,
            name_chip: true,
            mode_chip: false,
            home: DEFAULT_MODE.to_owned(),
            compact: true,
            pane_commands: BTreeMap::new(),
            passthrough: Vec::new(),
            doubled: Vec::new(),
            os_blocks: Vec::new(),
            added: Vec::new(),
            before_os: None,
            reading: Reading::default(),
        }
    }

    /// The mode `mode "NAME"` enters: NAME's, `home` the mode a session
    /// starts in ([`Config::home`]).
    #[must_use]
    pub fn entered<'a>(&'a self, name: &'a str) -> &'a str {
        if name == HOME_MODE {
            &self.home
        } else {
            mode_name(name)
        }
    }

    /// Reads a `keys` preset's `texts`, a line at a time, as lines of
    /// the config where the `keys` line is.
    fn read_preset(
        &mut self,
        texts: &[&str],
        vars: &mut BTreeMap<String, String>,
    ) -> Result<(), String> {
        self.reading.preset = true;
        let mut read = Ok(());
        let mut inner = Block::Top;
        for line in texts.iter().flat_map(|text| text.lines()).map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match self.line(inner, line, &crate::command::words(line), vars) {
                Ok(block) => inner = block,
                Err(err) => {
                    read = Err(err);
                    break;
                }
            }
        }
        self.reading.preset = false;
        read
    }

    /// The one key that runs `command` straight away from the home
    /// mode: with `keys simple` (INPUT) a `$mod` key, the fewest keys
    /// held, as every plain key is typed; with `keys i3` COMMAND's first.
    #[must_use]
    pub fn home_chord(&self, command: &Command) -> Option<Chord> {
        let chords = self.chords_of(command);
        if self.home == INPUT_MODE {
            chords
                .into_iter()
                .filter(|chord| chord.modifier)
                .min_by_key(|chord| {
                    u8::from(chord.shift) + u8::from(chord.ctrl) + u8::from(chord.alt)
                })
        } else {
            chords.first().copied()
        }
    }

    /// What a key running `mode "NAME"` does, in words: back to COMMAND
    /// (or to the home mode, for `home`), else NAME's mode.
    #[must_use]
    pub fn mode_label(&self, name: &str) -> String {
        if name == HOME_MODE || mode_name(name) == DEFAULT_MODE {
            format!("back to {}", mode_word(self.entered(name)))
        } else {
            format!("{} mode", mode_word(name))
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
        // Read over the config without its system's blocks and the lines
        // added, then they over it again: the system may be another now.
        let base = self.base();
        let fresh = base.os_blocks.len();
        *self = base.read(text, uncommented)?.with_os(fresh)?;
        Ok(())
    }

    /// As [`Self::extend`], each line read as it is: no comment after it
    /// taken off. For lines made of a command (a key bound by a call, a
    /// script's line), whose `#` is the command's (`notify build # 3`).
    /// Read after the os blocks, and kept to be read after them again
    /// ([`Self::added`]): a key bound at run time wins over a block's.
    ///
    /// # Errors
    ///
    /// The first line that does not read.
    pub fn extend_lines(&mut self, text: &str) -> Result<(), ConfigError> {
        self.extend_added(None, text)
    }

    /// As [`Self::extend_lines`], `text` for `what` (a key of a mode, as
    /// `default $mod+u`): the text kept before for the same is dropped,
    /// this one kept in its place. A key bound over and over keeps one
    /// line to read again, not one a bind.
    ///
    /// # Errors
    ///
    /// The first line that does not read.
    pub fn extend_lines_for(&mut self, what: &str, text: &str) -> Result<(), ConfigError> {
        self.extend_added(Some(what), text)
    }

    /// [`Self::extend_lines`], `text` kept for `what` when given.
    fn extend_added(&mut self, what: Option<&str>, text: &str) -> Result<(), ConfigError> {
        let mut next = self.read(text, |line| line)?;
        let mut base = self.base();
        if let Some(what) = what {
            base.added
                .retain(|(earlier, _)| earlier.as_deref() != Some(what));
        }
        base.added.push((
            what.map(str::to_owned),
            without_host(text, &self.host_words, |line| line),
        ));
        // An os block among them is read here, not kept: the lines are
        // read again, and would add it again.
        next.os_blocks.clone_from(&base.os_blocks);
        next.added.clone_from(&base.added);
        next.before_os = Some(Box::new(base));
        *self = next;
        Ok(())
    }

    /// This config as it is under its system's blocks and the lines
    /// added, with what the host sets on it to read with: its own words,
    /// the lines of them read so far.
    fn base(&self) -> Self {
        let mut base = self
            .before_os
            .as_deref()
            .cloned()
            .unwrap_or_else(|| self.clone());
        base.host_words.clone_from(&self.host_words);
        base.host_lines.clone_from(&self.host_lines);
        base
    }

    /// This config with its system's `os` blocks read over it, each in
    /// the order read, then the lines added ([`Self::added`]); it as it
    /// was kept to read over again. The host's lines of a block from
    /// `fresh` on (read with this text) are taken, once: those of one
    /// read before were taken then.
    fn with_os(self, fresh: usize) -> Result<Self, ConfigError> {
        if self.added.is_empty() && !self.os_blocks.iter().any(|block| block.os == self.os) {
            return Ok(self);
        }
        let mut applied = self.clone();
        // A block's lines are read without the host's words: its own are
        // kept apart ([`OsBlock::host`]).
        let host_words = std::mem::take(&mut applied.host_words);
        for (at, block) in self.os_blocks.iter().enumerate() {
            if block.os != self.os {
                continue;
            }
            applied = applied
                .read(&block.text(), |line| line)
                .map_err(|err| ConfigError {
                    line: block.opened + err.line,
                    why: format!("os {}: {}", block.os.name(), err.why),
                })?;
            if at >= fresh {
                applied.host_lines.extend(block.host.iter().cloned());
            }
        }
        for (_, text) in &self.added {
            // One that no longer reads over what changed under it is
            // left out, not the change refused.
            if let Ok(next) = applied.read(text, |line| line) {
                applied = next;
            }
        }
        applied.os_blocks.clone_from(&self.os_blocks);
        applied.host_words = host_words;
        applied.doubled.clone_from(&self.doubled);
        applied.before_os = Some(Box::new(self));
        Ok(applied)
    }

    /// Reads line `at` (`line`, its `words`) of os block `os`, `depth`
    /// blocks deep in it: kept in it, the host's own apart; whether it
    /// closed the block, its lines read to say one that does not read.
    fn os_line(
        &self,
        os: &mut OsBlock,
        depth: &mut usize,
        at: usize,
        line: &str,
        words: &[&str],
    ) -> Result<bool, ConfigError> {
        if words == ["}"] && *depth == 0 {
            self.read(&os.text(), |line| line)
                .map_err(|err| ConfigError {
                    line: os.opened + err.line,
                    why: format!("os {}: {}", os.os.name(), err.why),
                })?;
            return Ok(true);
        }
        if words.first() == Some(&"os") && words.last() == Some(&"{") {
            return Err(ConfigError {
                line: at,
                why: "an os block is not read inside another".to_owned(),
            });
        }
        // Only a block the config has opens one (`mode "x" {`, not
        // `bindsym $mod+b exec echo {`); none opens inside one.
        if *depth == 0 && opens_block(words) {
            *depth += 1;
        } else if *depth > 0 && words == ["}"] {
            *depth -= 1;
        }
        // The host's own line, at its top level: kept apart, taken once
        // (a variable of the host's both: a variable still).
        let ours = |word: &str| self.host_words.iter().any(|own| own == word);
        let host = *depth == 0 && words.first().is_some_and(|first| ours(first));
        let host_var = *depth == 0 && matches!(words, ["set", name, _, ..] if ours(name));
        if host || host_var {
            let unquoted = words
                .iter()
                .map(|word| crate::command::unquoted(word).to_owned());
            os.host.push((at, unquoted.collect()));
        }
        if !host {
            os.lines.push((at, line.to_owned()));
        }
        Ok(false)
    }

    /// `text` read over this config: a new one, its system's blocks not
    /// read yet ([`Self::with_os`]).
    fn read(&self, text: &str, comment_off: fn(&str) -> &str) -> Result<Self, ConfigError> {
        let mut next = self.clone();
        next.before_os = None;
        next.doubled.clear();
        next.reading = Reading::default();
        let mut block = Block::Top;
        let mut vars: BTreeMap<String, String> = BTreeMap::new();
        let mut opened = 0;
        // An `os NAME {` block being read, how deep in blocks of its own
        // it is, and its variables: the top level's as it opened, and
        // those it sets itself, which its own lines after them read.
        let mut os_block: Option<(OsBlock, usize, BTreeMap<String, String>)> = None;
        for (index, raw) in text.lines().enumerate() {
            let line = comment_off(raw.trim());
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fail = |why: String| ConfigError {
                line: index + 1,
                why: brief(why),
            };
            let scope = os_block.as_ref().map_or(&vars, |(_, _, own)| own);
            let line = substitute(line, scope).map_err(fail)?;
            let words = crate::command::words(&line);
            if let Some((os, depth, own)) = &mut os_block {
                if *depth == 0 {
                    set_var(own, &line, &words);
                }
                if next.os_line(os, depth, index + 1, &line, &words)?
                    && let Some((os, ..)) = os_block.take()
                {
                    next.os_blocks.push(os);
                }
                continue;
            }
            if let ["os", name, "{"] = words.as_slice() {
                if !matches!(block, Block::Top) {
                    return Err(fail("an os block is at the top level".to_owned()));
                }
                let os = Os::named(name)
                    .ok_or_else(|| fail(format!("os is nix, win or mac, not {name}")))?;
                os_block = Some((
                    OsBlock {
                        os,
                        opened: index + 1,
                        lines: Vec::new(),
                        host: Vec::new(),
                    },
                    0,
                    vars.clone(),
                ));
                continue;
            }
            // The host's own line: kept for it, at the top level only.
            if let Some(first) = words
                .first()
                .filter(|first| next.host_words.iter().any(|word| word == *first))
            {
                if !matches!(block, Block::Top) {
                    return Err(fail(format!(
                        "{first} is a line of its own, outside any block"
                    )));
                }
                let unquoted = words
                    .iter()
                    .map(|word| crate::command::unquoted(word).to_owned());
                next.host_lines.push((index + 1, unquoted.collect()));
                continue;
            }
            // A variable of the host's (imux's `$scrollback`): kept for it
            // as read (variables put in, unquoted), and a variable still.
            if let ["set", name, _, ..] = words.as_slice()
                && matches!(block, Block::Top)
                && next.host_words.iter().any(|word| word == name)
            {
                let unquoted = words
                    .iter()
                    .map(|word| crate::command::unquoted(word).to_owned());
                next.host_lines.push((index + 1, unquoted.collect()));
            }
            let was_top = matches!(block, Block::Top);
            next.reading.line = index + 1;
            block = next.line(block, &line, &words, &mut vars).map_err(fail)?;
            if was_top && !matches!(block, Block::Top) {
                opened = index + 1;
            }
        }
        if let Some((os, ..)) = os_block {
            return Err(ConfigError {
                line: os.opened,
                why: "this block is not closed with }".to_owned(),
            });
        }
        if !matches!(block, Block::Top) {
            return Err(ConfigError {
                line: opened,
                why: "this block is not closed with }".to_owned(),
            });
        }
        next.mod_for_alt();
        next.reading = Reading::default();
        Ok(next)
    }

    /// Reads one line in `block`, and gives the block the next line is in.
    #[expect(clippy::too_many_lines, reason = "one arm a kind of line")]
    fn line(
        &mut self,
        block: Block,
        src: &str,
        words: &[&str],
        vars: &mut BTreeMap<String, String>,
    ) -> Result<Block, String> {
        match (block, words) {
            // A preset: its lines read here, as if written in its place.
            (Block::Top, ["keys", preset @ ("simple" | "i3" | "tmux")]) => {
                let alt = self.modkey == ModKey::Alt;
                let (texts, home): (&[&str], _) = match *preset {
                    "simple" if alt => (&[SIMPLE_KEYS, SHELL_KEYS_LEFT], INPUT_MODE),
                    "simple" => (&[SIMPLE_KEYS, I3_SHELL_KEYS], INPUT_MODE),
                    "i3" => (&[I3_KEYS, I3_SHELL_KEYS], DEFAULT_MODE),
                    _ => (&[I3_KEYS, I3_SHELL_KEYS, TMUX_KEYS], DEFAULT_MODE),
                };
                self.read_preset(texts, vars)?;
                home.clone_into(&mut self.home);
                Ok(Block::Top)
            }
            (Block::Top, ["keys", preset]) => Err(format!(
                "keys {preset}: the presets are simple, i3 and tmux"
            )),
            (Block::Top, ["set", "$mod", value]) => {
                self.modkey = value
                    .parse()
                    .map_err(|_| format!("$mod cannot be {value:?}"))?;
                // `keys simple` leaves Alt's keys to the shell; a prefix
                // clashes with none of them, and keeps i3's.
                if self.home == INPUT_MODE {
                    let shell = if self.modkey == ModKey::Alt {
                        SHELL_KEYS_LEFT
                    } else {
                        I3_SHELL_KEYS
                    };
                    self.read_preset(&[shell], vars)?;
                }
                Ok(Block::Top)
            }
            (Block::Top, ["set", "$mod", ..]) => {
                Err("$mod is one key: write set $mod Alt, or set $mod Ctrl+a".to_owned())
            }
            (Block::Top, ["set", ..]) if set_var(vars, src, words) => Ok(Block::Top),
            (Block::Top, ["mode", name, options @ .., "{"]) => {
                let name = mode_name(name.trim_matches('"')).to_owned();
                if name == HOME_MODE {
                    return Err(
                        "\"home\" names the mode a session starts in: give yours another name"
                            .to_owned(),
                    );
                }
                let options = ModeOptions::parse(options)?;
                self.modes.entry(name.clone()).or_default();
                // Option by option, as a later line changes a key: an
                // option not written keeps what an earlier line gave it.
                if options != ModeOptions::default() {
                    let old = self.mode_options.get(&name).copied().unwrap_or_default();
                    self.mode_options.insert(
                        name.clone(),
                        ModeOptions {
                            timeout: options.timeout.or(old.timeout),
                            colour: options.colour.or(old.colour),
                        },
                    );
                }
                Ok(Block::Mode(name))
            }
            (Block::Top, ["bar", "{"]) => Ok(Block::Bar),
            (Block::Top, ["timer", "{"]) => Ok(Block::Timer),
            (Block::Top, ["pane", component, "{"]) => {
                Ok(Block::Pane(component.trim_matches('"').to_owned()))
            }
            (Block::Top, ["channel", id, "{"]) => {
                let id = id.trim_matches('"').to_owned();
                if id.is_empty() || id.len() > 64 || id.chars().any(char::is_control) {
                    return Err(format!("{id:?} is not a channel's id: 1 to 64 characters"));
                }
                if !self.channels.iter().any(|def| def.id == id) {
                    if self.channels.len() >= MOST_CHANNELS {
                        return Err(format!("more than {MOST_CHANNELS} channels"));
                    }
                    self.channels.push(ChannelDef::named(&id));
                }
                Ok(Block::Channel(id))
            }
            (
                Block::Channel(id),
                [
                    which @ ("name" | "colour" | "color" | "description"),
                    rest @ ..,
                ],
            ) if !rest.is_empty() => {
                let text = rest.join(" ");
                let text = text.trim_matches('"');
                let colour = if matches!(*which, "colour" | "color") {
                    Some(channel_colour(text)?)
                } else {
                    None
                };
                if let Some(def) = self.channels.iter_mut().find(|def| def.id == id) {
                    match (*which, colour) {
                        ("name", _) => text.clone_into(&mut def.name),
                        ("description", _) => text.clone_into(&mut def.description),
                        (_, Some(colour)) => def.colour = colour,
                        _ => {}
                    }
                }
                Ok(Block::Channel(id))
            }
            (Block::Top, ["intent", name, rest @ .., "{"]) => {
                let name = name.trim_matches('"');
                if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
                    return Err(format!(
                        "{name:?} is not an intent's name: 1 to 128 characters"
                    ));
                }
                if self.intents.len() >= MOST_INTENT_LAUNCHERS {
                    return Err(format!("more than {MOST_INTENT_LAUNCHERS} intent blocks"));
                }
                self.intents.push(IntentLauncher {
                    intent: name.to_owned(),
                    contexts: rest
                        .iter()
                        .map(|kind| kind.trim_matches('"').to_owned())
                        .collect(),
                    run: String::new(),
                });
                Ok(Block::Intent(self.intents.len() - 1))
            }
            (Block::Intent(at), ["run", command @ ..]) if !command.is_empty() => {
                let command = command.join(" ");
                let command = command.trim_matches('"');
                if command.is_empty() {
                    return Err("run needs a command".to_owned());
                }
                command.clone_into(&mut self.intents[at].run);
                Ok(Block::Intent(at))
            }
            (Block::Intent(at), ["}"]) => {
                if self.intents[at].run.is_empty() {
                    let gone = self.intents.remove(at);
                    return Err(format!("intent {} {{ … }} needs a run line", gone.intent));
                }
                Ok(Block::Top)
            }
            (
                Block::Mode(_) | Block::Pane(_) | Block::Channel(_) | Block::Bar | Block::Timer,
                ["}"],
            ) => Ok(Block::Top),
            (Block::Pane(component), ["bindsym", chord, command @ ..]) => {
                self.bind(&pane_mode(&component), chord, src, command)?;
                Ok(Block::Pane(component))
            }
            (Block::Pane(component), ["command", name, command @ ..]) if !command.is_empty() => {
                let command: Command = crate::command::span(src, command)
                    .parse()
                    .map_err(|err| format!("{err}"))?;
                let commands = self.pane_commands.entry(component.clone()).or_default();
                commands.retain(|(known, _)| known != name);
                commands.push(((*name).to_owned(), command));
                Ok(Block::Pane(component))
            }
            (Block::Timer, line) => self.timer.line(src, line).map(|()| Block::Timer),
            (Block::Top, ["timer", line @ ..]) => self.timer.line(src, line).map(|()| Block::Top),
            (Block::Top, ["bindsym", chord, command @ ..]) => {
                self.bind(DEFAULT_MODE, chord, src, command)?;
                Ok(Block::Top)
            }
            // A container's own keys: `tabbed bindsym Left tab previous`.
            (Block::Top, [layout, "bindsym", chord, command @ ..])
                if crate::tree::Layout::ALL
                    .iter()
                    .any(|each| each.keys_word() == Some(*layout)) =>
            {
                self.bind(&layout_mode(layout), chord, src, command)?;
                Ok(Block::Top)
            }
            (Block::Mode(mode), ["bindsym", chord, command @ ..]) => {
                self.bind(&mode, chord, src, command)?;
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
                self.workspaces
                    .insert(n, crate::command::text_of(src, name));
                Ok(Block::Top)
            }
            (Block::Top, ["hints", on @ ("on" | "off")]) => {
                self.hints = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["operator", on @ ("on" | "off")]) => {
                self.operator = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["speculate", on @ ("on" | "off")]) => {
                self.speculate = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["desktop-notices", on @ ("on" | "off")]) => {
                self.desktop_notices = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["input-history", on @ ("on" | "off")]) => {
                self.input_history = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["default_pane", kind]) => {
                self.default_pane = Some((*kind).to_owned());
                Ok(Block::Top)
            }
            (Block::Top, ["iterm_editor", editor @ ("imux" | "shell")]) => {
                self.iterm_editor = Some((*editor).to_owned());
                Ok(Block::Top)
            }
            (Block::Top, ["editor", command @ ..]) if !command.is_empty() => {
                // Read by the shell (`{editor} "$1"`): its quotes kept as
                // written, so a path with spaces is quoted
                // (`editor "/Applications/Sublime Text.app/…/subl"`) and
                // flags are words (`editor code --wait`).
                self.editor = match command {
                    ["none"] => None,
                    words => Some(crate::command::span(src, words).into_owned()),
                };
                Ok(Block::Top)
            }
            (Block::Top, ["statusline", segments @ ..]) => {
                self.statusline = StatusLine::parse(segments)?;
                Ok(Block::Top)
            }
            (Block::Top, ["statusbars", which]) => {
                self.statusbars = Bars::named(which).ok_or_else(|| {
                    format!("statusbars is screen, all, focused or off, not {which}")
                })?;
                Ok(Block::Top)
            }
            (Block::Top, ["glyphs", which]) => {
                self.glyphs =
                    Some(Glyphs::named(which).ok_or_else(|| {
                        format!("glyphs is unicode, basic or ascii, not {which}")
                    })?);
                Ok(Block::Top)
            }
            (Block::Top, ["os", which]) => {
                self.os = Os::named(which)
                    .ok_or_else(|| format!("os is nix, win or mac, not {which}"))?;
                Ok(Block::Top)
            }
            (Block::Top, ["option_as_alt", on @ ("on" | "off")]) => {
                self.option_as_alt = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["numbers", on @ ("on" | "off")]) => {
                self.numbers = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["focus_wrapping", on @ ("yes" | "no" | "on" | "off")]) => {
                self.focus_wrapping = matches!(*on, "yes" | "on");
                Ok(Block::Top)
            }
            (Block::Top, [which @ ("min_width" | "min_height"), cells]) => {
                let n = min_cells(which, cells)?;
                if *which == "min_width" {
                    self.min_width = n;
                } else {
                    self.min_height = n;
                }
                Ok(Block::Top)
            }
            (Block::Pane(component), [which @ ("min_width" | "min_height"), cells]) => {
                let n = min_cells(which, cells)?;
                let kind = self.pane_min.entry(component.clone()).or_default();
                if *which == "min_width" {
                    kind.0 = Some(n);
                } else {
                    kind.1 = Some(n);
                }
                Ok(Block::Pane(component))
            }
            (Block::Top, ["node_numbers", on @ ("on" | "off")]) => {
                self.node_numbers = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["confirm_kill", on @ ("on" | "off")]) => {
                self.confirm_kill = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["focus_border", which]) => {
                self.focus_box = match *which {
                    "box" => true,
                    "lines" => false,
                    other => return Err(format!("focus_border is box or lines, not {other}")),
                };
                Ok(Block::Top)
            }
            (Block::Top, ["focus_lines", which]) => {
                self.focus_lines = match *which {
                    "heavy" => FocusLines::Heavy,
                    "thin" => FocusLines::Thin,
                    "double" => FocusLines::Double,
                    other => {
                        return Err(format!("focus_lines is heavy, thin or double, not {other}"));
                    }
                };
                Ok(Block::Top)
            }
            (Block::Top, ["compact", on @ ("on" | "off")]) => {
                self.compact = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["mode_chip", on @ ("on" | "off")]) => {
                self.mode_chip = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["name_chip", on @ ("on" | "off")]) => {
                self.name_chip = *on == "on";
                Ok(Block::Top)
            }
            (Block::Top, ["lines", at]) => {
                self.lines = match *at {
                    "rounded" => Lines::Rounded,
                    "middle" => Lines::Middle,
                    "edge" => Lines::Edge,
                    other => {
                        return Err(format!("lines is rounded, middle or edge, not {other}"));
                    }
                };
                Ok(Block::Top)
            }
            // A bare number is milliseconds, as neovim's; a unit as any
            // time is written.
            (Block::Top, ["timeoutlen", ms]) => {
                let bare = !ms.chars().any(char::is_alphabetic);
                self.timeoutlen = if bare {
                    ms.parse::<f64>()
                        .ok()
                        .filter(|ms| ms.is_finite() && *ms >= 0.0)
                        .and_then(|ms| duration(&format!("{ms}ms")).ok())
                        .ok_or_else(|| {
                            format!("timeoutlen is milliseconds, or a time, not {ms:?}")
                        })?
                } else {
                    duration(ms).map_err(|_| {
                        format!("timeoutlen is milliseconds, or a time (400ms, 1s), not {ms:?}")
                    })?
                }
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX);
                Ok(Block::Top)
            }
            // The keys are the words between the mode and the action, as
            // bindsym's sequence is (`map list.normal Ctrl+d Enter act`),
            // quoted or not.
            (Block::Top, ["map", target, keys @ .., action]) if !keys.is_empty() => {
                let keys: Vec<&str> = keys
                    .iter()
                    .map(|key| crate::command::unquoted(key))
                    .collect();
                self.map(target, &keys.join(" "), action)?;
                Ok(Block::Top)
            }
            (Block::Top, ["map", ..]) => {
                Err("map takes a mode, keys and an action: map list.normal J row-down".to_owned())
            }
            (Block::Top, ["passthrough", program, keys @ ..]) => {
                let keys = keys
                    .iter()
                    .map(|key| {
                        let chord: Chord = key.parse().map_err(|err| format!("{err}"))?;
                        let chord = sendable(chord)?;
                        if chord.modifier || chord.alt {
                            Ok(chord)
                        } else {
                            Err(format!(
                                "passthrough takes $mod keys ({key} is the program's in INPUT already)"
                            ))
                        }
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                let program = crate::command::unquoted(program).to_owned();
                self.passthrough.retain(|(known, _)| *known != program);
                self.passthrough.push((program, keys));
                Ok(Block::Top)
            }
            (Block::Top, ["leader", rest @ ..]) => {
                self.lead(src, rest)?;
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
                // The terminal's own colour shows through.
                if matches!(*colour, "transparent" | "none" | "default") {
                    self.colours.remove(&role);
                    self.clear.insert(role);
                } else {
                    self.colours.insert(role, colour_of(colour)?);
                    self.clear.remove(&role);
                }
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
            .ok_or("map names a component's mode: map list.normal J row-down")?;
        let keys = crate::keymap::keys_of(keys).map_err(|err| err.to_string())?;
        self.maps.push(Map {
            component: component.to_owned(),
            mode: mode.to_owned(),
            keys,
            action: action.to_owned(),
        });
        Ok(())
    }

    fn bind(&mut self, mode: &str, chord: &str, src: &str, command: &[&str]) -> Result<(), String> {
        let chord_word = chord;
        let chord: Chord = chord.parse().map_err(|err| format!("{err}"))?;
        let reads = |part: &[&str]| crate::command::span(src, part).parse::<Command>();
        // A sequence: the keys before the first word that begins a
        // command (`bindsym bracketright e errors next`).
        if reads(command).is_err()
            && let Some(split) = (1..command.len()).find(|at| {
                command[..*at]
                    .iter()
                    .all(|word| word.parse::<Chord>().is_ok())
                    && reads(&command[*at..]).is_ok()
            })
        {
            let mut words = vec![chord_word];
            words.extend_from_slice(&command[..split]);
            return self.bind_sequence(mode, &words, src, &command[split..]);
        }
        sendable(chord)?;
        let command: Command = reads(command).map_err(|err| format!("{err}"))?;
        self.read_bound(mode, vec![chord], command == Command::Nop);
        let keys = self.modes.entry(mode.to_owned()).or_default();
        let at = keys.iter().position(|(bound, _)| *bound == chord);
        match (at, command == Command::Nop) {
            (Some(at), true) => drop(keys.remove(at)),
            (Some(at), false) => keys[at].1 = command,
            // An Alt key's `nop` is kept until `$mod` is known: as `$mod`
            // it takes away the `$mod` key bound before it.
            (None, true) if chord.alt => keys.push((chord, command)),
            (None, true) => {}
            (None, false) => keys.push((chord, command)),
        }
        Ok(())
    }

    /// Binds the keys `words` in turn to `command` in mode `mode`.
    fn bind_sequence(
        &mut self,
        mode: &str,
        words: &[&str],
        src: &str,
        command: &[&str],
    ) -> Result<(), String> {
        // A pane's or a container's keys are one key each: a sequence is
        // a mode's (a pane's own reads `map` lines).
        if mode.starts_with("pane:") || mode.starts_with("layout:") {
            return Err(format!(
                "{} is a sequence: a pane's or a container's keys are one key each (map binds a pane's sequences)",
                words.join(" ")
            ));
        }
        let keys = words
            .iter()
            .map(|word| {
                let chord: Chord = word.parse().map_err(|err| format!("{err}"))?;
                sendable(chord)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let command: Command = crate::command::span(src, command)
            .parse()
            .map_err(|err| format!("{err}"))?;
        self.read_bound(mode, keys.clone(), command == Command::Nop);
        let bound = self.sequences.entry(mode.to_owned()).or_default();
        let at = bound.iter().position(|(was, _)| *was == keys);
        match (at, command == Command::Nop) {
            (Some(at), true) => drop(bound.remove(at)),
            (Some(at), false) => bound[at].1 = command,
            // Kept until `$mod` is known, as a single Alt key's `nop` is.
            (None, true) if keys.iter().any(|chord| chord.alt) => bound.push((keys, command)),
            (None, true) => {}
            (None, false) => bound.push((keys, command)),
        }
        Ok(())
    }

    /// The sequences of mode `mode` that go on from `keys` (bound to
    /// more keys than these, starting with them), and the one bound to
    /// `keys` exactly, if one is.
    #[must_use]
    pub fn sequence(&self, mode: &str, keys: &[Chord]) -> (bool, Option<&Command>) {
        let Some(bound) = self.sequences.get(mode) else {
            return (false, None);
        };
        let longer = bound
            .iter()
            .any(|(seq, _)| seq.len() > keys.len() && seq.starts_with(keys));
        let exact = bound
            .iter()
            .find(|(seq, _)| seq == keys)
            .map(|(_, command)| command);
        (longer, exact)
    }

    /// Reads `leader <keys…> <command>` or `leader <keys…> +<name>`: the
    /// keys are the words before the first that begins what reads as a
    /// command, or the group's name.
    fn lead(&mut self, src: &str, words: &[&str]) -> Result<(), String> {
        let split = (1..words.len()).find(|at| {
            words
                .get(*at)
                .is_some_and(|word| word.starts_with('+') && word.len() > 1)
                || words
                    .get(*at..)
                    .is_some_and(|rest| crate::command::span(src, rest).parse::<Command>().is_ok())
        });
        let (keys, rest) = split
            .map(|at| words.split_at(at))
            .ok_or("leader takes keys, then a command")?;
        let keys: Vec<Key> = keys
            .iter()
            .map(|key| leader_key(key))
            .collect::<Result<_, _>>()?;
        if let Some(why) = unreachable_lead(&keys) {
            return Err(why);
        }
        let (last, path) = keys
            .split_last()
            .ok_or("leader takes keys, then a command")?;
        let text = crate::command::span(src, rest).into_owned();
        if text.parse::<Command>() == Ok(Command::Nop) {
            // `nop` takes the key away, as bindsym's does, and a group
            // it leaves empty with it.
            unlead(&mut self.leader, &keys);
            return Ok(());
        }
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

    /// What `chord` runs in mode `mode`: the mode's own binding; else,
    /// for a `$mod` key, the `$mod` layer's (COMMAND's `$mod` keys, i3's,
    /// the same from every mode). A `$mod` key bound in neither is no
    /// one's: in INPUT, the program's.
    #[must_use]
    pub fn mode_binding(&self, mode: &str, chord: &Chord) -> Option<&Command> {
        self.binding(mode, chord).or_else(|| {
            chord
                .modifier
                .then(|| self.binding(DEFAULT_MODE, chord))
                .flatten()
        })
    }

    /// Notes `keys` bound in `mode` by the line being read: a second
    /// binding of them in the same text is said ([`Self::doubled`]).
    /// A `nop` takes a key away rather than binding it.
    fn read_bound(&mut self, mode: &str, keys: Vec<Chord>, nop: bool) {
        if self.reading.preset {
            return;
        }
        let line = self.reading.line;
        // As they will be bound: with `$mod` as Alt, `Mod1+t` is `$mod+t`
        // ([`Self::mod_for_alt`]), the same key a line bound twice.
        let keys: Vec<Chord> = if self.modkey == ModKey::Alt {
            keys.into_iter()
                .map(|mut chord| {
                    if chord.alt {
                        chord.alt = false;
                        chord.modifier = true;
                    }
                    chord
                })
                .collect()
        } else {
            keys
        };
        if let Some((_, _, first)) = self
            .reading
            .bound
            .iter()
            .find(|(known, bound, _)| known == mode && *bound == keys)
        {
            let shown: Vec<String> = keys.iter().map(Chord::to_string).collect();
            self.doubled.push(format!(
                "line {line}: {} in {}, bound on line {first} too (this line wins)",
                shown.join(" "),
                mode_word(mode)
            ));
        }
        self.reading
            .bound
            .retain(|(known, bound, _)| !(known == mode && *bound == keys));
        if !nop {
            self.reading.bound.push((mode.to_owned(), keys, line));
        }
    }

    /// The `$mod` keys taken from the programs in INPUT that a shell or
    /// an editor binds with Alt (readline's Alt+f forward a word): each
    /// key, what it runs here, and what it is there. None where `$mod` is
    /// a prefix, which takes no Alt key.
    #[must_use]
    pub fn shadowed(&self) -> Vec<(Chord, Command, &'static str)> {
        if self.modkey != ModKey::Alt {
            return Vec::new();
        }
        let mut found = Vec::new();
        for mode in [INPUT_MODE, DEFAULT_MODE] {
            for (chord, command) in self.modes.get(mode).into_iter().flatten() {
                if !chord.modifier || found.iter().any(|(seen, _, _)| seen == chord) {
                    continue;
                }
                if let Some((_, what)) = ALT_KEYS.iter().find(|(key, _)| {
                    key.parse::<Chord>().is_ok_and(|alt| {
                        Chord {
                            alt: false,
                            modifier: true,
                            ..alt
                        } == *chord
                    })
                }) {
                    found.push((*chord, command.clone(), *what));
                }
            }
        }
        found
    }

    /// The programs' own `$mod` keys taken by `program` in INPUT
    /// (`passthrough`): every one when it names none.
    #[must_use]
    pub fn passes(&self, program: &str, chord: &Chord) -> bool {
        self.passthrough
            .iter()
            .any(|(known, keys)| known == program && (keys.is_empty() || keys.contains(chord)))
    }

    /// With `$mod` as Alt, a binding written with `Alt+` or `Mod1+` (as
    /// i3 configs write it) is a `$mod` binding: Alt is `$mod` there, and
    /// as written it would never fire.
    fn mod_for_alt(&mut self) {
        if self.modkey != ModKey::Alt {
            // An Alt key's `nop` kept for this: nothing to take away.
            for keys in self.modes.values_mut() {
                keys.retain(|(_, command)| *command != Command::Nop);
            }
            for bound in self.sequences.values_mut() {
                bound.retain(|(_, command)| *command != Command::Nop);
            }
            return;
        }
        // A sequence's Alt keys too (`bindsym Mod1+g g focus left`), the
        // later line winning and a `nop` taking away, as for one key.
        for bound in self.sequences.values_mut() {
            for (chords, _) in bound.iter_mut() {
                for chord in chords.iter_mut().filter(|chord| chord.alt) {
                    chord.alt = false;
                    chord.modifier = true;
                }
            }
            let mut seen: Vec<Vec<Chord>> = Vec::new();
            for at in (0..bound.len()).rev() {
                if seen.contains(&bound[at].0) {
                    bound.remove(at);
                } else {
                    seen.push(bound[at].0.clone());
                }
            }
            bound.retain(|(_, command)| *command != Command::Nop);
        }
        for (_, keys) in &mut self.passthrough {
            for chord in keys.iter_mut().filter(|chord| chord.alt) {
                chord.alt = false;
                chord.modifier = true;
            }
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
            // `Mod1+z nop` took `$mod+z` away above; it binds nothing.
            keys.retain(|(_, command)| *command != Command::Nop);
        }
    }

    /// `chord` as a binding made at run time takes it (`:bind`): refused
    /// when no terminal sends it, an Alt key as `$mod` where `$mod` is
    /// Alt, as the config's `bindsym` reads it.
    ///
    /// # Errors
    ///
    /// No terminal sends it.
    pub fn binding_chord(&self, chord: Chord) -> Result<Chord, String> {
        let mut chord = sendable(chord)?;
        if self.modkey == ModKey::Alt && chord.alt {
            chord.alt = false;
            chord.modifier = true;
        }
        Ok(chord)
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

/// Line `src` (its `words`) a variable's `set $name value` (`$mod` is
/// no variable: the modifier): `vars` given it, as the line has it.
/// Whether it was one.
fn set_var(vars: &mut BTreeMap<String, String>, src: &str, words: &[&str]) -> bool {
    match words {
        ["set", name, value @ ..]
            if name.starts_with('$') && *name != "$mod" && !value.is_empty() =>
        {
            vars.insert(
                (*name).to_owned(),
                crate::command::span(src, value).into_owned(),
            );
            true
        }
        _ => false,
    }
}

/// The longest a line may grow to with its variables put in: 64 KiB.
/// A variable set from itself (`set $a $a$a`) doubles a line, and
/// would fill the memory in a few dozen lines.
pub const LONGEST_LINE: usize = 64 * 1024;

/// `line` with every `$name` that is a variable of `vars` replaced. A
/// name runs to the end of its letters, digits and underscores, so `$m`
/// is not read out of `$mod` nor `$term` out of `$terminal`. A name
/// that is no variable stays, `$mod` among them: a chord keeps it, and
/// what it is belongs to the config. The name a `set` line sets stays
/// too, so a variable can be set again.
///
/// # Errors
///
/// The line grows past [`LONGEST_LINE`] (or past itself, when written
/// longer): so a variable's value, set from such a line, is no longer.
fn substitute(line: &str, vars: &BTreeMap<String, String>) -> Result<String, String> {
    let longest = LONGEST_LINE.max(line.len());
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
        let value = vars.get(name).map_or(name, String::as_str);
        if out.len() + value.len() > longest {
            return Err(format!(
                "with its variables put in, the line is over {} KiB",
                LONGEST_LINE / 1024
            ));
        }
        out.push_str(value);
        rest = &rest[name_end..];
    }
    out.push_str(rest);
    Ok(out)
}

/// `why` as an error says it, cut to about 200 characters: a line it
/// quotes may be any length.
fn brief(why: String) -> String {
    const MOST: usize = 200;
    match why.char_indices().nth(MOST) {
        Some((cut, _)) => format!("{}…", &why[..cut]),
        None => why,
    }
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

/// A leader key as written: a key, or a chord with at most Shift
/// (`W` or `Shift+w`, the upper-case letter a leader key is matched as).
fn leader_key(word: &str) -> Result<Key, String> {
    if let Ok(key) = word.parse::<Key>() {
        return Ok(key);
    }
    let chord: Chord = word.parse().map_err(|err| format!("{err}"))?;
    if chord.ctrl || chord.alt || chord.modifier {
        return Err(format!(
            "a leader key is a plain key, or one with Shift, not {word}"
        ));
    }
    // Shift with a letter is the upper-case letter; with anything else
    // it is no leader key (a digit or a sign arrives as the character it
    // makes, which is written; Shift+Tab, Shift+Up are not Tab, Up).
    match chord.key {
        Key::Char(c) if chord.shift && c.is_alphabetic() => {
            Ok(Key::Char(c.to_uppercase().next().unwrap_or(c)))
        }
        _ if chord.shift => Err(format!(
            "a leader key with Shift is a letter, not {word}: write the character a digit or sign makes"
        )),
        key => Ok(key),
    }
}

/// Why the leader's panel could never reach key path `keys`, if it could
/// not: Esc and Backspace are the panel's own at every level, and Tab
/// turns its tabs at the first.
fn unreachable_lead(keys: &[Key]) -> Option<String> {
    if keys
        .iter()
        .any(|key| matches!(key, Key::Esc | Key::Backspace))
    {
        return Some("Esc and Backspace are the leader panel's own: no leader key".to_owned());
    }
    (keys.first() == Some(&Key::Tab))
        .then(|| "Tab turns the leader panel's tabs: no first leader key".to_owned())
}

/// `chord`, when a terminal can send it: the one check of every key a
/// config or a runtime binding names (`bindsym`, `:bind`, the timer's
/// `unlock`), so a key none can press is refused, never bound.
///
/// # Errors
///
/// No terminal sends it.
fn sendable(chord: Chord) -> Result<Chord, String> {
    if chord.can_arrive() {
        Ok(chord)
    } else {
        Err(format!(
            "no terminal sends {chord}: write the character it makes, or Shift with the digit"
        ))
    }
}

/// The Alt keys shells (readline, zsh's line editor), editors (emacs,
/// nano: `passthrough nano` gives it them back) and the desktop (GNOME,
/// its terminal with tabs) bind by default: what a `$mod` key bound with
/// `$mod` as Alt takes from a program in INPUT, or never gets past the
/// desktop. vim's and tmux's defaults bind none (tmux's `M-` keys follow
/// its prefix).
const ALT_KEYS: &[(&str, &str)] = &[
    ("Alt+b", "readline: back a word"),
    ("Alt+f", "readline: forward a word"),
    ("Alt+d", "readline: delete the word after"),
    ("Alt+Backspace", "readline: delete the word before"),
    ("Alt+t", "readline: swap two words"),
    ("Alt+u", "readline: upper-case a word; nano: undo"),
    ("Alt+l", "readline: lower-case a word; nano: hard wrapping"),
    ("Alt+c", "readline: capitalise a word"),
    ("Alt+y", "readline: the yank before"),
    ("Alt+period", "readline: the last command's last word"),
    ("Alt+underscore", "readline: the last command's last word"),
    ("Alt+r", "readline: the line as it was; nano: replace"),
    (
        "Alt+n",
        "readline: search history forward; nano: line numbers",
    ),
    ("Alt+p", "readline: search history back"),
    ("Alt+less", "readline: the first line of history"),
    ("Alt+greater", "readline: the last line of history"),
    ("Alt+question", "readline: the completions"),
    ("Alt+asterisk", "readline: every completion typed in"),
    ("Alt+numbersign", "readline: comment the line out"),
    ("Alt+backslash", "readline: delete the spaces around"),
    ("Alt+h", "zsh: help on the command; nano: smart home"),
    ("Alt+q", "zsh: push the line, type another"),
    ("Alt+a", "zsh: run the line, keep it; nano: mark"),
    ("Alt+m", "zsh: copy the word before"),
    ("Alt+x", "emacs: run a command by name"),
    ("Alt+w", "emacs: copy the region; nano: find the next"),
    ("Alt+g", "emacs, nano: go to a line (bash: list a glob)"),
    ("Alt+v", "emacs: a page up"),
    ("Alt+semicolon", "emacs: comment; nano: run the macro"),
    ("Alt+percent", "emacs: replace"),
    ("Alt+slash", "emacs: complete a word (bash: a file name)"),
    ("Alt+e", "nano: redo"),
    ("Alt+i", "nano: auto-indent"),
    ("Alt+j", "nano: justify the file"),
    ("Alt+k", "nano: cut to the end"),
    ("Alt+o", "nano: tabs to spaces"),
    ("Alt+s", "nano: soft wrapping"),
    ("Alt+colon", "nano: record a macro"),
    ("Alt+space", "GNOME: the window menu (nano: back a word)"),
    ("Alt+Escape", "GNOME: the windows in turn"),
    ("Alt+Shift+Escape", "GNOME: the windows in turn, back"),
    ("Alt+1", "readline: a count; GNOME Terminal: its first tab"),
    ("Alt+2", "readline: a count; GNOME Terminal: its second tab"),
    (
        "Alt+3",
        "readline: a count; nano: comment; GNOME Terminal: a tab",
    ),
    ("Alt+4", "readline: a count; GNOME Terminal: its fourth tab"),
    ("Alt+5", "readline: a count; GNOME Terminal: its fifth tab"),
    (
        "Alt+6",
        "readline: a count; nano: copy; GNOME Terminal: a tab",
    ),
    (
        "Alt+7",
        "readline: a count; nano: a block up; GNOME Terminal: a tab",
    ),
    (
        "Alt+8",
        "readline: a count; nano: a block down; GNOME Terminal: a tab",
    ),
    (
        "Alt+9",
        "readline: a count; nano: a paragraph; GNOME Terminal: a tab",
    ),
    (
        "Alt+0",
        "readline: a count; nano: a paragraph; GNOME Terminal: a tab",
    ),
];

/// Takes away the key at `path` in `keys`, and each group it leaves
/// with no key, from the deepest up.
fn unlead(keys: &mut BTreeMap<Key, Leader>, path: &[Key]) {
    match path {
        [] => {}
        [last] => drop(keys.remove(last)),
        [first, rest @ ..] => {
            if let Some(Leader::Group(_, inner)) = keys.get_mut(first) {
                unlead(inner, rest);
                if inner.is_empty() {
                    drop(keys.remove(first));
                }
            }
        }
    }
}

/// The timer's `exec` line: one quoted whole taken off its quotes, as
/// `exec` takes it; `none` sets none.
fn command_line(src: &str, words: &[&str]) -> Option<String> {
    match words {
        ["none"] => None,
        _ => Some(crate::command::text_of(src, words)),
    }
}

/// The most context channels kept: a list drawn and looked through
/// stays short.
pub const MOST_CHANNELS: usize = 256;

/// The most `intent` blocks a config may have.
pub const MOST_INTENT_LAUNCHERS: usize = 256;

/// What to start when an intent is raised that no running pane or app
/// takes (`intent ViewChart fdc3.instrument { run "chart-cli" }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentLauncher {
    /// The intent's name (`ViewChart`).
    pub intent: String,
    /// The context types it is for: none, any.
    pub contexts: Vec<String>,
    /// The shell command run in a new pane, which declares the intent
    /// once it is up (`imux fdc3 intent add`, `fdc3.intent.add`).
    pub run: String,
}

impl IntentLauncher {
    /// Whether it is for `intent` raised with a context of type `kind`.
    #[must_use]
    pub fn takes(&self, intent: &str, kind: &str) -> bool {
        self.intent == intent
            && (self.contexts.is_empty() || self.contexts.iter().any(|taken| taken == kind))
    }
}

impl Config {
    /// The launcher for `intent` with a context of type `kind`: the
    /// first written that takes it.
    #[must_use]
    pub fn intent_launcher(&self, intent: &str, kind: &str) -> Option<&IntentLauncher> {
        self.intents
            .iter()
            .find(|launcher| launcher.takes(intent, kind))
    }
}

/// A context channel as defined: its id, name, colour and description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelDef {
    /// Its id, as panes join it (`fdc3.channel.1`, `red`).
    pub id: String,
    /// Its name, as shown.
    pub name: String,
    /// Its colour: its panes' idle lines.
    pub colour: Rgb,
    /// What it is for.
    pub description: String,
}

impl ChannelDef {
    /// A channel named by its id, grey until given a colour.
    fn named(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: id.to_owned(),
            colour: Rgb(0x88, 0x88, 0x88),
            description: String::new(),
        }
    }
}

/// FDC3's eight user channels, by their standard ids, names and
/// colours: the channels a session starts with when neither the store
/// nor the config has any.
pub const STANDARD_CHANNELS: [(&str, &str, Rgb); 8] = [
    ("fdc3.channel.1", "Red", Rgb(0xff, 0x00, 0x00)),
    ("fdc3.channel.2", "Orange", Rgb(0xff, 0x80, 0x00)),
    ("fdc3.channel.3", "Yellow", Rgb(0xff, 0xff, 0x00)),
    ("fdc3.channel.4", "Green", Rgb(0x00, 0xff, 0x00)),
    ("fdc3.channel.5", "Cyan", Rgb(0x00, 0xff, 0xff)),
    ("fdc3.channel.6", "Blue", Rgb(0x00, 0x00, 0xff)),
    ("fdc3.channel.7", "Magenta", Rgb(0xff, 0x00, 0xff)),
    ("fdc3.channel.8", "Purple", Rgb(0x80, 0x00, 0xff)),
];

impl Config {
    /// The context channels a session starts with: the config's, else
    /// FDC3's eight.
    #[must_use]
    pub fn starting_channels(&self) -> Vec<ChannelDef> {
        if !self.channels.is_empty() {
            return self.channels.clone();
        }
        STANDARD_CHANNELS
            .iter()
            .map(|(id, name, colour)| ChannelDef {
                id: (*id).to_owned(),
                name: (*name).to_owned(),
                colour: *colour,
                description: String::new(),
            })
            .collect()
    }
}

/// A channel's colour: `#rrggbb`, or one of FDC3's eight by name.
pub fn channel_colour(text: &str) -> Result<Rgb, String> {
    let named = STANDARD_CHANNELS
        .iter()
        .find(|(_, name, _)| name.eq_ignore_ascii_case(text))
        .map(|(_, _, colour)| *colour);
    named.map_or_else(
        || {
            colour_of(text).map_err(|_| {
                format!("{text:?} is not a colour: write #rrggbb or one of red, orange, yellow, green, cyan, blue, magenta, purple")
            })
        },
        Ok,
    )
}

fn colour_of(text: &str) -> Result<Rgb, String> {
    let bad = || format!("{text:?} is not a colour: write #rrggbb or transparent");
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
impl Config {
    /// The default config with `keys i3`: i3's keys, COMMAND first.
    fn i3() -> Self {
        let mut config = Self::default();
        assert_eq!(config.extend("keys i3"), Ok(()));
        config
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{FocusArg, PickerTab};
    use crate::tree::Direction;

    #[test]
    fn a_later_mode_line_changes_only_the_options_it_writes() {
        let config =
            Config::parse("mode \"x\" --timeout 3s {\n}\nmode \"x\" --colour #ffffff {\n}\n")
                .unwrap_or_else(|err| panic!("{err:?}"));
        let options = config.mode_options.get("x").copied().unwrap_or_default();
        assert_eq!(options.timeout, Some(std::time::Duration::from_secs(3)));
        assert!(options.colour.is_some());
    }

    #[test]
    fn map_and_leader_read_keys_as_bindsym_does() {
        let config = Config::parse(
            "map list.normal Ctrl+d Enter act\nmap list.normal \"g x\" other\nleader W kill\nleader Shift+w focus parent\nleader g +git\nleader g s stats\nleader g s nop\nleader x nop\n",
        )
        .unwrap_or_else(|err| panic!("{err:?}"));
        let keys =
            |text: &str| crate::keymap::keys_of(text).unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(config.maps.len(), 2);
        assert_eq!(config.maps[0].keys, keys("Ctrl+d Enter"));
        assert_eq!(config.maps[0].action, "act");
        assert_eq!(config.maps[1].keys, keys("g x"));
        assert_eq!(
            config
                .leader
                .get(&Key::Char('W'))
                .map(|run| matches!(run, Leader::Run(Command::Focus(_)))),
            Some(true),
            "Shift+w is W"
        );
        assert!(
            !config.leader.contains_key(&Key::Char('g')),
            "a group left empty goes"
        );
        assert!(!config.leader.contains_key(&Key::Char('x')));
        assert!(Config::parse("leader Ctrl+w kill\n").is_err());
        for written in ["Shift+comma", "Shift+slash", "Shift+1"] {
            assert!(
                Config::parse(&format!("leader {written} kill\n")).is_err(),
                "{written} arrives as another character"
            );
        }
        for written in ["Shift+comma", "Shift+Tab", "Shift+Up", "Shift+F1"] {
            let said = Config::parse(&format!("leader {written} kill\n"))
                .err()
                .map(|err| format!("{err:?}"));
            assert!(
                said.as_deref()
                    .is_some_and(|said| said.contains("with Shift is a letter")),
                "{written}: {said:?}"
            );
        }
        // What the panel takes for itself is no leader key.
        for written in ["Tab", "Escape", "BackSpace", "g Escape"] {
            let said = Config::parse(&format!("leader {written} kill\n"))
                .err()
                .map(|err| format!("{err:?}"));
            assert!(
                said.as_deref()
                    .is_some_and(|said| said.contains("leader panel's")),
                "{written} is the panel's: {said:?}"
            );
        }
        assert!(
            Config::parse("leader g Tab kill\n").is_ok(),
            "Tab within a group is a key"
        );
    }

    #[test]
    fn the_editor_line_is_kept_as_the_shell_reads_it() {
        let editor = |text: &str| Config::parse(text).ok().and_then(|config| config.editor);
        assert_eq!(
            editor("editor \"/opt/Sublime Text/subl\" -w"),
            Some("\"/opt/Sublime Text/subl\" -w".to_owned()),
            "a path with spaces stays one word for the shell"
        );
        assert_eq!(
            editor("editor nvim -u NONE"),
            Some("nvim -u NONE".to_owned())
        );
        assert_eq!(editor("editor nvim\neditor none"), None, "none sets none");
    }

    fn chord(text: &str) -> Chord {
        text.parse().unwrap_or(Chord::plain(Key::Esc))
    }

    #[test]
    fn a_comment_s_hash_in_quotes_is_read_as_the_shell_reads_them() {
        // An escaped `"` in `"` does not close it.
        assert_eq!(
            uncommented(r#"exec echo "a \" # b"  # c"#),
            r#"exec echo "a \" # b""#
        );
        // Two strings side by side.
        assert_eq!(
            uncommented("exec echo 'it''s # x'  # c"),
            "exec echo 'it''s # x'"
        );
        // A `'` after `=` opens.
        assert_eq!(
            uncommented("exec env A='x # y' cmd  # sets A"),
            "exec env A='x # y' cmd"
        );
        // An escaped quote outside opens none; an apostrophe neither.
        assert_eq!(uncommented(r"exec echo \' # c"), r"exec echo \'");
        assert_eq!(uncommented("notify it's # c"), "notify it's");
        // A `'` in `"` is the string's.
        assert_eq!(
            uncommented(r#"exec echo "don't # x" # c"#),
            r#"exec echo "don't # x""#
        );
    }

    #[test]
    fn a_setting_s_value_is_one_line() {
        let config = Config::default();
        for value in ["on\nbindsym $mod+x exec touch X", "on\r", "o\u{1b}n"] {
            let Err(why) = config.with_setting("hints", value) else {
                panic!("{value:?} is refused");
            };
            assert!(why.contains("control"), "{why}");
        }
        assert!(config.with_setting("hints", "on").is_ok());
    }

    #[test]
    fn a_variable_that_doubles_itself_stops_at_the_longest_line() {
        let mut text = String::from("set $a aaaaaaaaaaaaaaaa\n");
        for _ in 0..40 {
            text.push_str("set $a $a$a\n");
        }
        let mut config = Config::default();
        let Err(err) = config.extend(&text) else {
            panic!("it stops");
        };
        assert!(err.why.contains("KiB"), "{err}");
        // Eleven doublings of 16 bytes come to 32 KiB; the twelfth, on
        // line 13, would make the line over 64 KiB.
        assert_eq!(err.line, 13, "{err}");
        // A long line with no variable reads as before.
        let long = format!("workspace 2 {}\n", "x".repeat(LONGEST_LINE * 2));
        assert!(Config::default().extend(&long).is_ok());
    }

    #[test]
    fn an_error_quotes_no_more_than_a_short_line() {
        let line = format!("nosuchword {}\n", "x".repeat(100_000));
        let Err(err) = Config::default().extend(&line) else {
            panic!("it does not read");
        };
        assert!(err.why.chars().count() <= 201, "{} chars", err.why.len());
    }

    #[test]
    fn a_comment_after_a_line_is_no_part_of_it() {
        assert_eq!(
            uncommented("statusbars focused   # all, focused or off"),
            "statusbars focused"
        );
        assert_eq!(
            uncommented("client.focused #00e5ff"),
            "client.focused #00e5ff"
        );
        assert_eq!(uncommented(r#"text "a # b"  # c"#), r#"text "a # b""#);
        assert_eq!(uncommented("workspace 2 mail #"), "workspace 2 mail");
        assert_eq!(
            uncommented("bindsym $mod+m exec sh -c 'echo # hi'  # greets"),
            "bindsym $mod+m exec sh -c 'echo # hi'"
        );
        assert_eq!(uncommented("notify don't # say"), "notify don't");
        assert_eq!(
            uncommented(r#"exec env A="x # y" cmd  # sets A"#),
            r#"exec env A="x # y" cmd"#
        );
        let mut config = Config::default();
        assert!(
            config
                .extend_lines("bindsym $mod+n notify build # 3 done")
                .is_ok()
        );
        let whole: Command = "notify build # 3 done".parse().unwrap_or(Command::Nop);
        assert!(!config.chords_of(&whole).is_empty(), "a command's # kept");
        let read = Config::parse(
            "statusbars focused   # all, focused or off\nworkspace 2 mail   # names it\n",
        );
        assert!(read.is_ok(), "{read:?}");
    }

    #[test]
    fn the_tmux_preset_gives_tmux_s_letters_in_command() {
        let config = match Config::parse("keys tmux\n") {
            Ok(config) => config,
            Err(err) => panic!("the preset reads: {err}"),
        };
        let bound = |key: &str| {
            config
                .mode_binding(DEFAULT_MODE, &chord(key))
                .map(ToString::to_string)
        };
        assert_eq!(bound("x").as_deref(), Some("kill"));
        assert_eq!(bound("d").as_deref(), Some("host detach"));
        assert_eq!(bound("semicolon").as_deref(), Some("focus back"));
        // `[` is tmux's copy mode: the pane's scrollback, not the tree.
        assert_eq!(bound("bracketleft").as_deref(), Some("pane scroll"));
        assert!(Config::parse("keys emacs\n").is_err());
        // Its letters are COMMAND's: it starts there, as `keys i3` does,
        // even read over the default `keys simple`.
        assert_eq!(config.home, DEFAULT_MODE);
        let mut over = Config::default();
        assert!(over.extend("keys tmux").is_ok());
        assert_eq!(over.home, DEFAULT_MODE);
        assert_eq!(
            over.mode_binding(DEFAULT_MODE, &chord("$mod+x"))
                .map(ToString::to_string),
            None,
            "i3's keys: $mod+x is simple's"
        );
    }

    #[test]
    fn a_systems_keys_win_over_the_others_and_go_with_it() {
        let text = "bindsym $mod+t split v\n\
                    os win {\n    bindsym $mod+t open\n    mode \"command\" {\n        bindsym x kill\n    }\n}\n\
                    os mac {\n    bindsym $mod+t layout tabbed\n}\n\
                    bindsym $mod+y split h\n";
        let read = |os: &str| match Config::parse(&format!("{text}os {os}\n")) {
            Ok(config) => config,
            Err(err) => panic!("it reads: {err}"),
        };
        let bound = |config: &Config, mode: &str, key: &str| {
            config
                .mode_binding(mode, &chord(key))
                .map(ToString::to_string)
        };
        let nix = read("nix");
        assert_eq!(
            bound(&nix, DEFAULT_MODE, "$mod+t").as_deref(),
            Some("split v")
        );
        let win = read("win");
        // Read after the rest: over the line before it and the one after.
        assert_eq!(bound(&win, DEFAULT_MODE, "$mod+t").as_deref(), Some("open"));
        assert_eq!(bound(&win, DEFAULT_MODE, "x").as_deref(), Some("kill"));
        assert_eq!(
            bound(&win, DEFAULT_MODE, "$mod+y").as_deref(),
            Some("split h")
        );
        assert!(win.doubled.is_empty(), "{:?}", win.doubled);
        let mac = read("mac");
        assert_eq!(
            bound(&mac, DEFAULT_MODE, "$mod+t").as_deref(),
            Some("layout tabbed")
        );
        // Another system set: the last one's keys gone, the new one's read.
        let Ok(back) = win.with_setting("os", "nix") else {
            panic!("os nix sets")
        };
        assert_eq!(
            bound(&back, DEFAULT_MODE, "$mod+t").as_deref(),
            Some("split v")
        );
        assert_eq!(
            bound(&back, DEFAULT_MODE, "x"),
            bound(&Config::parse("").unwrap_or_default(), DEFAULT_MODE, "x")
        );
        let Ok(to_mac) = win.with_setting("os", "mac") else {
            panic!("os mac sets")
        };
        assert_eq!(
            bound(&to_mac, DEFAULT_MODE, "$mod+t").as_deref(),
            Some("layout tabbed")
        );
        // Read again over: the blocks stay what they were.
        let mut again = to_mac.clone();
        assert!(again.extend("bindsym $mod+u kill\n").is_ok());
        assert_eq!(
            bound(&again, DEFAULT_MODE, "$mod+t").as_deref(),
            Some("layout tabbed")
        );
        // The test's two, after the default config's own.
        let default = Config::parse("").map_or(0, |config| config.os_blocks.len());
        assert_eq!(again.os_blocks.len(), default + 2);
        // A line in a block that does not read is said, at its line.
        let Err(err) = Config::parse("os win {\n    bindsym $mod+t nosuchthing\n}\n") else {
            panic!("a bad line is refused")
        };
        assert_eq!(err.line, 2, "{err:?}");
        assert!(Config::parse("os dos {\n}\n").is_err());
        assert!(Config::parse("os win {\n    os mac {\n    }\n}\n").is_err());
        assert!(Config::parse("os win {\n").is_err());
    }

    #[test]
    fn an_os_blocks_host_lines_are_taken_once_and_never_read_as_its_keys() {
        let mut config = Config {
            host_words: vec!["service".to_owned(), "$scrollback".to_owned()],
            ..Config::default()
        };
        let text = "os nix {\n\n    # a service\n    service clock run --fast\n    set $scrollback 500\n    bindsym $mod+t kill\n}\n";
        assert_eq!(config.extend(text), Ok(()));
        let taken = |config: &Config| {
            config
                .host_lines
                .iter()
                .map(|(at, words)| (*at, words.join(" ")))
                .collect::<Vec<_>>()
        };
        // At their lines in the text, blank and comment lines counted.
        assert_eq!(
            taken(&config),
            [
                (4, "service clock run --fast".to_owned()),
                (5, "set $scrollback 500".to_owned())
            ]
        );
        // The session's config, the host's words gone: read over again,
        // the block's own line no error, and nothing taken again.
        config.host_words.clear();
        config.host_lines.clear();
        assert_eq!(config.extend("hints on\n"), Ok(()));
        let Ok(set) = config.with_setting("statusbars", "all") else {
            panic!("a setting sets")
        };
        assert_eq!(set.host_lines, []);
        // A line added with the host's words: its own taken, the block's not.
        config.host_words = vec!["service".to_owned()];
        assert_eq!(config.extend_lines("bindsym $mod+u kill"), Ok(()));
        assert!(config.host_lines.is_empty(), "{:?}", config.host_lines);
        assert_eq!(config.extend_lines("service other go"), Ok(()));
        assert_eq!(taken(&config), [(1, "service other go".to_owned())]);
        config.host_lines.clear();
        assert_eq!(config.extend_lines("bindsym $mod+y kill"), Ok(()));
        assert!(config.host_lines.is_empty(), "{:?}", config.host_lines);
        assert_eq!(
            config
                .mode_binding(DEFAULT_MODE, &chord("$mod+t"))
                .map(ToString::to_string)
                .as_deref(),
            Some("kill")
        );
    }

    #[test]
    fn a_key_bound_again_and_again_keeps_one_line() {
        let mut config = Config::default();
        assert_eq!(config.extend_lines("bindsym $mod+u kill"), Ok(()));
        for at in 0..10_000 {
            let command = if at % 2 == 0 {
                "kill"
            } else {
                "fullscreen toggle"
            };
            assert_eq!(
                config.extend_lines_for("default $mod+t", &format!("bindsym $mod+t {command}")),
                Ok(())
            );
        }
        assert_eq!(config.added.len(), 2, "{:?}", config.added.first());
        assert_eq!(
            config
                .mode_binding(DEFAULT_MODE, &chord("$mod+t"))
                .map(ToString::to_string)
                .as_deref(),
            Some("fullscreen toggle")
        );
        // Still read over again after what is read over them: the last kept.
        assert_eq!(config.extend("hints on\n"), Ok(()));
        assert_eq!(
            config
                .mode_binding(DEFAULT_MODE, &chord("$mod+t"))
                .map(ToString::to_string)
                .as_deref(),
            Some("fullscreen toggle")
        );
        assert_eq!(
            config
                .mode_binding(DEFAULT_MODE, &chord("$mod+u"))
                .map(ToString::to_string)
                .as_deref(),
            Some("kill")
        );
    }

    #[test]
    fn an_os_blocks_errors_are_at_their_lines_and_only_blocks_nest() {
        let Err(err) =
            Config::parse("hints on\nos win {\n\n    # keys\n    bindsym $mod+t nosuchthing\n}\n")
        else {
            panic!("a bad line is refused")
        };
        assert_eq!(err.line, 5, "{err:?}");
        // A line ending in `{` opens no block: the block ends at its `}`.
        let Ok(config) = Config::parse(
            "os nix {\n    bindsym $mod+b exec echo {\n}\nbindsym $mod+y kill\nos nix\n",
        ) else {
            panic!("it reads")
        };
        let bound = |key: &str| {
            config
                .mode_binding(DEFAULT_MODE, &chord(key))
                .map(ToString::to_string)
        };
        assert_eq!(bound("$mod+y").as_deref(), Some("kill"));
        assert_eq!(bound("$mod+b").as_deref(), Some("host exec echo {"));
        // A mode in a block still nests.
        let Err(err) =
            Config::parse("os nix {\n    mode \"x\" {\n        bindsym $mod+q nosuch\n    }\n}\n")
        else {
            panic!("a bad line in a block's mode is refused")
        };
        assert_eq!(err.line, 3, "{err:?}");
    }

    #[test]
    fn a_variable_an_os_block_sets_is_read_by_its_own_lines_after_it() {
        let text = "set $term alacritty\nset $shell zsh\nbindsym $mod+Return exec $term\n\
                    os nix {\n    set $term kitty\n    bindsym $mod+Return exec $term\n    \
                    bindsym $mod+y exec $term -e $shell\n}\n";
        let bound = |os: &str, key: &str| {
            let read = Config::parse(&format!("{text}os {os}\n"));
            let Ok(config) = read else {
                panic!("it reads on {os}: {read:?}")
            };
            config
                .mode_binding(DEFAULT_MODE, &chord(key))
                .map(ToString::to_string)
        };
        assert_eq!(
            bound("nix", "$mod+Return").as_deref(),
            Some("host exec kitty")
        );
        // The top level's still read in it, where the block sets none.
        assert_eq!(
            bound("nix", "$mod+y").as_deref(),
            Some("host exec kitty -e zsh")
        );
        // Another system: the top level's alone.
        assert_eq!(
            bound("mac", "$mod+Return").as_deref(),
            Some("host exec alacritty")
        );
    }

    #[test]
    fn a_channel_or_an_intent_block_in_an_os_block_nests() {
        let text = "os mac {\n    intent ViewChart fdc3.instrument {\n        run open chart\n    }\n    \
                    channel \"red\" {\n        name Red\n    }\n    bindsym $mod+y kill\n}\n";
        for os in ["mac", "nix"] {
            let read = Config::parse(&format!("{text}os {os}\n"));
            let Ok(config) = read else {
                panic!("it reads on {os}: {read:?}")
            };
            let bound = config
                .mode_binding(DEFAULT_MODE, &chord("$mod+y"))
                .map(ToString::to_string);
            assert_eq!(bound.as_deref(), (os == "mac").then_some("kill"), "{os}");
        }
        // A writer of the config's text counts them too.
        assert!(opens_a_block("intent ViewChart fdc3.instrument {"));
        assert!(opens_a_block("channel \"red\" {  # trading"));
    }

    #[test]
    fn a_key_bound_at_run_time_wins_over_an_os_blocks() {
        let Ok(mut config) = Config::parse("os win {\n    bindsym $mod+t open\n}\nos win\n") else {
            panic!("it reads")
        };
        let bound = |config: &Config| {
            config
                .mode_binding(DEFAULT_MODE, &chord("$mod+t"))
                .map(ToString::to_string)
        };
        assert_eq!(bound(&config).as_deref(), Some("open"));
        assert_eq!(config.extend_lines("bindsym $mod+t kill"), Ok(()));
        assert_eq!(bound(&config).as_deref(), Some("kill"));
        // Still, the blocks read over again under it.
        for (name, value) in [("hints", "on"), ("os", "nix"), ("os", "win")] {
            let Ok(set) = config.with_setting(name, value) else {
                panic!("{name} {value} sets")
            };
            assert_eq!(bound(&set).as_deref(), Some("kill"), "{name} {value}");
            config = set;
        }
    }

    #[test]
    fn an_i3_mod1_key_is_mod_in_sequences_and_its_nop_unbinds() {
        let mut config = Config::default();
        assert!(config.extend("bindsym $mod+z kill").is_ok());
        assert!(
            config
                .mode_binding(DEFAULT_MODE, &chord("$mod+z"))
                .is_some()
        );
        let read = config.extend("bindsym Mod1+g g focus left\nbindsym Mod1+z nop");
        assert!(read.is_ok(), "{read:?}");
        let (_, run) = config.sequence(DEFAULT_MODE, &[chord("$mod+g"), chord("g")]);
        assert!(run.is_some(), "the sequence fires as $mod+g g");
        // The later line wins; a nop takes it away.
        let read = config.extend("bindsym $mod+h h focus right\nbindsym Mod1+h h focus left");
        assert!(read.is_ok(), "{read:?}");
        let (_, run) = config.sequence(DEFAULT_MODE, &[chord("$mod+h"), chord("h")]);
        assert_eq!(run.map(ToString::to_string).as_deref(), Some("focus left"));
        assert!(config.extend("bindsym Mod1+h h nop").is_ok());
        let (_, run) = config.sequence(DEFAULT_MODE, &[chord("$mod+h"), chord("h")]);
        assert_eq!(run, None);
        assert_eq!(config.mode_binding(DEFAULT_MODE, &chord("$mod+z")), None);
        assert_eq!(config.mode_binding(DEFAULT_MODE, &chord("Alt+z")), None);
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
    fn a_timer_unlock_key_no_terminal_sends_is_refused_as_bindsym_refuses_it() {
        let said = Config::parse("timer {\n    unlock Shift+slash\n}\n")
            .err()
            .map(|err| format!("{err:?}"));
        assert!(
            said.as_deref()
                .is_some_and(|said| said.contains("no terminal sends")),
            "{said:?}"
        );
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
        assert_eq!(config.extend(BUILT_IN_CONFIG), Ok(()));
        assert_eq!(config.extend(DEFAULT_CONFIG), Ok(()));
        assert_eq!(config, Config::default());
        // i3's keys, as the design names them (`keys simple` has its own).
        assert_eq!(config.extend("keys i3"), Ok(()));
        assert_eq!(config.modkey, ModKey::Alt);
        for (mode, keys, command) in [
            // COMMAND, the default: i3's keys without $mod, and the modes.
            (DEFAULT_MODE, "i", "mode input"),
            (DEFAULT_MODE, "v", "mode visual"),
            (DEFAULT_MODE, "r", "mode resize"),
            (DEFAULT_MODE, "h", "focus left"),
            (DEFAULT_MODE, "j", "focus down"),
            (DEFAULT_MODE, "l", "focus right"),
            (DEFAULT_MODE, "Shift+h", "move left"),
            (DEFAULT_MODE, "Shift+l", "move right"),
            (DEFAULT_MODE, "Shift+Right", "move right"),
            (DEFAULT_MODE, "Return", "open"),
            (DEFAULT_MODE, "3", "workspace 3"),
            (DEFAULT_MODE, "Shift+0", "move container to workspace 10"),
            (DEFAULT_MODE, "b", "split h"),
            (DEFAULT_MODE, "s", "split v"),
            (DEFAULT_MODE, "Shift+s", "layout stacking"),
            (DEFAULT_MODE, "Shift+space", "floating toggle"),
            (DEFAULT_MODE, "space", "leader"),
            (DEFAULT_MODE, "question", "help"),
            (DEFAULT_MODE, "$mod+g", "map"),
            (INPUT_MODE, "$mod+i", "mode default"),
            (INPUT_MODE, "$mod+Escape", "mode default"),
            // VISUAL: vim's motions on the tree, and the register.
            (VISUAL_MODE, "h", "focus parent"),
            (VISUAL_MODE, "j", "focus sibling next"),
            (VISUAL_MODE, "Shift+g", "focus sibling last"),
            (VISUAL_MODE, "Ctrl+u", "scroll up half"),
            (VISUAL_MODE, "PageDown", "scroll down page"),
            (VISUAL_MODE, "Escape", "mode home"),
            ("resize", "Escape", "mode home"),
        ] {
            let bound = config.binding(mode, &chord(keys)).map(ToString::to_string);
            assert_eq!(bound.as_deref(), Some(command), "{mode} {keys}");
        }
        // No other mode than the four.
        let modes: Vec<&str> = config
            .modes
            .keys()
            .map(String::as_str)
            .filter(|name| !name.contains(':'))
            .collect();
        // The four: the rest of ctm's keys are the leader's.
        assert_eq!(modes, [DEFAULT_MODE, INPUT_MODE, "resize", VISUAL_MODE]);
        // The $mod layer, i3's keys, from any mode; $mod+o the leader.
        for mode in [DEFAULT_MODE, INPUT_MODE, VISUAL_MODE, "resize"] {
            assert_eq!(
                config
                    .mode_binding(mode, &chord("$mod+h"))
                    .map(ToString::to_string)
                    .as_deref(),
                Some("focus left"),
                "{mode}"
            );
        }
        assert_eq!(
            config.mode_binding(INPUT_MODE, &chord("j")),
            None,
            "the pane's"
        );
        assert!(
            matches!(config.leader.get(&Key::Char('f')), Some(Leader::Group(Some(name), keys)) if name == "find" && keys.len() == 3)
        );
        assert!(
            matches!(config.leader.get(&Key::Char('s')), Some(Leader::Group(Some(name), keys)) if name == "session" && keys.get(&Key::Char('s')) == Some(&Leader::Run(Command::Stats)))
        );
        assert_eq!(
            config
                .mode_binding(INPUT_MODE, &chord("$mod+o"))
                .map(ToString::to_string)
                .as_deref(),
            Some("leader")
        );
        // ctm's own config binds no program's command: a key to `host
        // …` is the program's to bind (imux's in its own defaults), else
        // every other program on ctm would show keys that do nothing.
        assert!(
            DEFAULT_CONFIG
                .lines()
                .chain(BUILT_IN_CONFIG.lines())
                .filter(|line| !line.trim_start().starts_with('#'))
                .all(|line| !line.split_whitespace().any(|word| word == "host")),
            "a host command in ctm's own config"
        );
        // COMMAND keeps i3's keys, the modes' and the leader's, and
        // vim's on the tree where i3 leaves a key free (x, o, Tab, z…):
        // nothing else.
        for gone in ["n", "comma", "bracketright", "Shift+m"] {
            assert_eq!(config.binding(DEFAULT_MODE, &chord(gone)), None, "{gone}");
        }
        assert!(
            config.passes("nano", &chord("$mod+u")),
            "nano's own Alt keys"
        );
        assert_eq!(
            config.leader.get(&Key::Space),
            Some(&Leader::Run(Command::Picker(PickerTab::Launch)))
        );
    }

    #[test]
    fn a_bindsym_of_keys_before_its_command_is_a_sequence() {
        let config = Config::parse("bindsym g x kill\nbindsym g g focus parent\n")
            .unwrap_or_else(|err| panic!("{err:?}"));
        let g: Chord = "g".parse().unwrap_or_else(|err| panic!("{err:?}"));
        let x: Chord = "x".parse().unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(config.sequence(DEFAULT_MODE, &[g]), (true, None));
        assert_eq!(
            config.sequence(DEFAULT_MODE, &[g, x]),
            (false, Some(&Command::Kill))
        );
        // A key bound alone, and as the first of a sequence: g alone
        // still runs, g x the sequence.
        let config = Config::parse("bindsym g focus parent\nbindsym g x kill\n")
            .unwrap_or_else(|err| panic!("{err:?}"));
        assert!(config.binding(DEFAULT_MODE, &g).is_some());
        assert_eq!(
            config.sequence(DEFAULT_MODE, &[g, x]).1,
            Some(&Command::Kill)
        );
        // A mistyped command is still the mistake it was.
        assert!(Config::parse("bindsym x layut cards\n").is_err());
    }

    #[test]
    fn the_default_config_shows_the_built_in_modes_as_they_are_commented_out() {
        let marker =
            "# ----- The built-in modes, as ctm has them: copy a line to change it. -----\n#\n";
        let (_, shown) = DEFAULT_CONFIG
            .split_once(marker)
            .unwrap_or_else(|| panic!("the default config shows the built-in modes"));
        let uncommented: String = shown
            .lines()
            .map(|line| {
                line.strip_prefix("# ")
                    .or_else(|| line.strip_prefix('#'))
                    .unwrap_or(line)
            })
            .fold(String::new(), |mut all, line| {
                all.push_str(line);
                all.push('\n');
                all
            });
        assert_eq!(
            uncommented, BUILT_IN_CONFIG,
            "copied out, they are the built-in keys"
        );
        // Copied into a config and changed, a line changes its key.
        let config = Config::parse("mode \"visual\" {\n    bindsym j focus next\n}\n")
            .unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(
            config.binding(VISUAL_MODE, &chord("j")),
            Some(&Command::Focus(crate::command::FocusArg::Next))
        );
        assert_eq!(
            config.binding(VISUAL_MODE, &chord("k")),
            Some(&Command::Focus(crate::command::FocusArg::Sibling(
                crate::command::Sibling::Prev
            )))
        );
        let config = Config::parse("mode \"command\" {\n    bindsym q kill\n}\n")
            .unwrap_or_else(|err| panic!("{err:?}"));
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("q")),
            Some(&Command::Kill)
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
                .binding(DEFAULT_MODE, &chord("k"))
                .map(ToString::to_string)
                .as_deref(),
            Some("focus up"),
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
        let config = Config::i3();
        let chords: Vec<String> = config
            .chords_of(&Command::Kill)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            chords,
            ["Shift+q", "$mod+Shift+q"],
            "kill is COMMAND's, and the $mod layer's"
        );
        let in_visual: Vec<String> = config
            .chords_in(VISUAL_MODE, &Command::Delete)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(in_visual.is_empty(), "delete is the map's alone");
        let parent: Vec<String> = config
            .chords_in(
                VISUAL_MODE,
                &Command::Focus(crate::command::FocusArg::Parent),
            )
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(parent, ["h", "Left"]);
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

    #[test]
    fn the_status_line_s_segments_are_ctm_s_or_a_plugin_s() {
        let Ok(config) =
            Config::parse("statusline mode clock | position\nstatusbars all\nnumbers on\n")
        else {
            panic!("the status line's settings read");
        };
        assert_eq!(
            config.statusline.left,
            [Segment::Mode, Segment::Own("clock".to_owned())]
        );
        assert_eq!(config.statusline.right, [Segment::Position]);
        assert_eq!(config.statusbars, Bars::All);
        assert!(config.numbers);
        assert!(
            Config::parse("statusline mode a/b\n").is_err(),
            "not a name"
        );
        assert!(Config::parse("statusbars some\n").is_err());
        assert_eq!(Config::default().lines, Lines::Rounded);
        assert!(Config::parse("lines middle\n").is_ok_and(|config| config.lines == Lines::Middle));
        assert!(Config::parse("lines edge\n").is_ok_and(|config| config.lines == Lines::Edge));
        assert!(Config::parse("lines top\n").is_err());
        // The defaults, as the default config shows them commented out.
        let shown = "statusline mode pane | program position\n";
        let Ok(shown) = Config::parse(shown) else {
            panic!("the commented-out line reads");
        };
        assert_eq!(shown.statusline, StatusLine::default());
        assert!(
            DEFAULT_CONFIG.contains(&format!("# {}", "statusline mode pane | program position"))
        );
        assert_eq!(Config::default().statusbars, Bars::Screen);
        assert!(
            Config::parse("statusbars screen\n").is_ok_and(|config| config.statusbars.screen())
        );
    }

    #[test]
    fn a_channel_block_defines_a_context_channel_and_none_gives_fdc3_s_eight() {
        let config = Config::default();
        let start = config.starting_channels();
        assert_eq!(start.len(), 8);
        assert_eq!(
            (start[0].id.as_str(), start[0].name.as_str()),
            ("fdc3.channel.1", "Red")
        );
        let mut config = Config::default();
        let text = "channel \"prices\" {\n    name Prices\n    colour #e5484d\n    \
                    description \"what the desk looks at\"\n}\nchannel news {\n    colour blue\n}\n";
        assert_eq!(config.extend(text), Ok(()));
        let start = config.starting_channels();
        assert_eq!(
            start,
            vec![
                ChannelDef {
                    id: "prices".to_owned(),
                    name: "Prices".to_owned(),
                    colour: Rgb(0xe5, 0x48, 0x4d),
                    description: "what the desk looks at".to_owned(),
                },
                ChannelDef {
                    id: "news".to_owned(),
                    name: "news".to_owned(),
                    colour: Rgb(0, 0, 0xff),
                    description: String::new(),
                },
            ]
        );
        let mut bad = Config::default();
        assert!(bad.extend("channel x {\n    colour rouge\n}\n").is_err());
    }

    #[test]
    fn an_intent_block_says_what_starts_when_no_one_takes_an_intent() {
        let block = "intent ViewChart fdc3.instrument {\n    run \"chart-cli --fdc3\"\n}\n";
        let commented = block.lines().fold(String::new(), |mut out, line| {
            out.push_str("# ");
            out.push_str(line);
            out.push('\n');
            out
        });
        assert!(
            DEFAULT_CONFIG.contains(&commented),
            "shown in default.config"
        );
        let mut config = Config::default();
        let text = format!("{block}intent ViewNews {{\n    run news --follow\n}}\n");
        assert_eq!(config.extend(&text), Ok(()));
        let chart = config.intent_launcher("ViewChart", "fdc3.instrument");
        assert_eq!(
            chart.map(|launcher| launcher.run.as_str()),
            Some("chart-cli --fdc3")
        );
        assert_eq!(config.intent_launcher("ViewChart", "fdc3.contact"), None);
        // No types: any.
        let news = config.intent_launcher("ViewNews", "fdc3.contact");
        assert_eq!(
            news.map(|launcher| launcher.run.as_str()),
            Some("news --follow")
        );
        assert_eq!(config.intent_launcher("ViewQuote", "fdc3.instrument"), None);
        // A block without a run line is refused, and kept out.
        let mut bad = Config::default();
        assert!(bad.extend("intent ViewChart {\n}\n").is_err());
        assert_eq!(bad.intents, Vec::new());
    }

    #[test]
    fn a_kind_of_pane_has_keys_and_commands_of_its_own() {
        // As default.config shows it, commented out.
        let block = "pane \"terminal\" {\n    bindsym ctrl+g pane send lazygit\\n\n    command gs pane send git status\\n\n    min_width 40\n    min_height 5\n}\n";
        let commented = block.lines().fold(String::new(), |mut out, line| {
            out.push_str("# ");
            out.push_str(line);
            out.push('\n');
            out
        });
        assert!(
            DEFAULT_CONFIG.contains(&commented),
            "shown in default.config"
        );
        let Ok(config) = Config::parse(block) else {
            panic!("the pane block reads");
        };
        // Its least size, in place of every pane's.
        assert_eq!(config.pane_min_size("terminal"), (40, 5));
        assert_eq!(config.pane_min_size("table"), (1, 1));
        let Ok(chord) = "ctrl+g".parse::<Chord>() else {
            panic!("a chord");
        };
        assert_eq!(
            config
                .binding(&pane_mode("terminal"), &chord)
                .map(ToString::to_string),
            Some("pane send lazygit\\n".to_owned())
        );
        assert_eq!(config.pane_commands.get("terminal").map(Vec::len), Some(1));
        assert!(
            Config::parse("pane \"x\" {\n    command gs\n}\n").is_err(),
            "a command needs one to run"
        );
    }

    #[test]
    fn the_mod_layer_is_i3_s_keys_and_any_other_mod_key_is_the_program_s() {
        let config = Config::i3();
        for (keys, command) in [
            ("$mod+Return", "open"),
            ("$mod+Shift+q", "kill"),
            ("$mod+d", "picker launch"),
            ("$mod+h", "focus left"),
            ("$mod+j", "focus down"),
            ("$mod+k", "focus up"),
            ("$mod+l", "focus right"),
            ("$mod+Shift+h", "move left"),
            ("$mod+Shift+l", "move right"),
            ("$mod+b", "split h"),
            ("$mod+v", "split v"),
            ("$mod+f", "fullscreen toggle"),
            ("$mod+s", "layout stacking"),
            ("$mod+w", "layout tabbed"),
            ("$mod+e", "layout toggle split"),
            ("$mod+Shift+space", "floating toggle"),
            ("$mod+space", "focus mode_toggle"),
            ("$mod+a", "focus parent"),
            ("$mod+0", "workspace 10"),
            ("$mod+Shift+3", "move container to workspace 3"),
            ("$mod+Shift+e", "exit"),
            ("$mod+r", "mode resize"),
        ] {
            assert_eq!(
                config
                    .mode_binding(INPUT_MODE, &chord(keys))
                    .map(ToString::to_string)
                    .as_deref(),
                Some(command),
                "{keys}"
            );
        }
        // COMMAND's plain keys are not reached with $mod: in INPUT these
        // are the program's (readline's Alt+u).
        for keys in ["$mod+u", "$mod+x", "$mod+Tab"] {
            assert_eq!(
                config.mode_binding(INPUT_MODE, &chord(keys)),
                None,
                "{keys}"
            );
        }
    }

    #[test]
    fn a_key_bound_twice_in_one_text_is_said_and_the_later_wins() {
        let config =
            Config::parse("bindsym $mod+t kill\nbindsym $mod+y open\nbindsym $mod+t open\n")
                .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            config.doubled,
            ["line 3: $mod+t in COMMAND, bound on line 1 too (this line wins)"]
        );
        assert_eq!(
            config.binding(DEFAULT_MODE, &chord("$mod+t")),
            Some(&Command::Open(None))
        );
        // Mod1+t is $mod+t with $mod as Alt: the same key twice.
        let config = Config::parse("bindsym $mod+t kill\nbindsym Mod1+t open\n")
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(config.doubled.len(), 1, "{:?}", config.doubled);
        // Over the defaults is no double: a config changes their keys.
        let config = Config::parse("bindsym $mod+j kill\nmode \"resize\" {\nbindsym j kill\n}\n")
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(config.doubled.is_empty(), "{:?}", config.doubled);
        // The defaults themselves bind no key twice.
        let mut fresh = Config::empty();
        assert_eq!(fresh.extend(BUILT_IN_CONFIG), Ok(()));
        assert!(fresh.doubled.is_empty(), "{:?}", fresh.doubled);
        assert_eq!(fresh.extend(DEFAULT_CONFIG), Ok(()));
        assert!(fresh.doubled.is_empty(), "{:?}", fresh.doubled);
    }

    #[test]
    fn the_mod_keys_a_shell_binds_with_alt_are_named() {
        for (key, _) in ALT_KEYS {
            assert!(key.parse::<Chord>().is_ok(), "{key}");
        }
        let shadowed = Config::i3().shadowed();
        let named = |keys: &str| {
            shadowed
                .iter()
                .find(|(chord, _, _)| *chord == super::tests::chord(keys))
                .map(|(_, command, what)| (command.to_string(), *what))
        };
        assert_eq!(
            named("$mod+f"),
            Some(("fullscreen toggle".to_owned(), "readline: forward a word"))
        );
        assert_eq!(
            named("$mod+b"),
            Some(("split h".to_owned(), "readline: back a word"))
        );
        assert_eq!(named("$mod+u"), None, "the program's");
        // The pane's settings, from every mode: readline's Alt+c given up.
        assert_eq!(
            named("$mod+c"),
            Some(("settings".to_owned(), "readline: capitalise a word"))
        );
        // With a prefix for $mod no Alt key is taken.
        let prefixed = Config::parse("set $mod Ctrl+a\n").unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(prefixed.shadowed(), Vec::new());
    }

    #[test]
    fn passthrough_names_a_program_and_its_mod_keys() {
        let config = Config::parse("passthrough nvim\npassthrough vim $mod+h Alt+l\n")
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(config.passes("nvim", &chord("$mod+j")));
        assert!(config.passes("vim", &chord("$mod+h")));
        assert!(config.passes("vim", &chord("$mod+l")), "Alt is $mod here");
        assert!(!config.passes("vim", &chord("$mod+j")));
        assert!(!config.passes("zsh", &chord("$mod+j")));
        assert!(Config::parse("passthrough vim h\n").is_err(), "a plain key");
    }

    #[test]
    fn mode_once_and_pass_read_and_write_back() {
        for text in ["mode --once open", "mode --once \"my mode\"", "pass"] {
            let command: Command = text.parse().unwrap_or(Command::Nop);
            assert_ne!(command, Command::Nop, "{text}");
            assert_eq!(command.to_string(), text);
        }
    }
}
