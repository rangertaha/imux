//! [`Command`]: everything ctm does, by name.
//!
//! The Command pattern: a key binding, the picker, the command line, the
//! leader, a binding mode and the map all name the same commands, in
//! i3's words where i3 has them (`focus left`, `move container to
//! workspace 3`, `layout toggle split`). A command is read from text
//! ([`FromStr`]) and written back as its canonical text ([`Display`]),
//! which is also its name in the model's chain of commands.
//!
//! [`Display`]: std::fmt::Display

use std::fmt;
use std::str::FromStr;

use crate::ops::{Dimension, LayoutArg};
use crate::tree::{Direction, Layout};

/// What `focus` is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FocusArg {
    /// The pane, or with a container focused the node, that way.
    Direction(Direction),
    /// The container above the focused node.
    Parent,
    /// One level down again, towards the pane.
    Child,
    /// Between the tiling and the floating layer.
    ModeToggle,
    /// i3's `focus next`: right, or down, as the focused node's
    /// container runs.
    Next,
    /// i3's `focus prev`: left, or up.
    Prev,
    /// The next tiled pane of the workspace in tree order, around the
    /// end (`focus pane next`), or the one before (`prev`).
    Pane(bool),
    /// The floating layer (`focus floating`).
    Floating,
    /// The tiling (`focus tiling`).
    Tiling,
    /// The pane the model finds most likely to follow.
    Predicted,
    /// The pane focused before, on the jump list (vim's `Ctrl-o`).
    Back,
    /// The pane focused after, on the jump list (vim's `Ctrl-i`).
    Forward,
    /// The focused container's child of this number (from 1), or the
    /// focused pane's container's: `focus child 2`.
    ChildAt(u16),
    /// The focused node's sibling: `focus sibling next`.
    Sibling(Sibling),
}

/// Which sibling `focus sibling` goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sibling {
    /// The one after (none after the last).
    Next,
    /// The one before (none before the first).
    Prev,
    /// The first.
    First,
    /// The last.
    Last,
}

/// How far `scroll` goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScrollBy {
    /// That many lines.
    Lines(u16),
    /// Half the pane's height.
    Half,
    /// The pane's height.
    Page,
}

/// What `workspace` is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkspaceArg {
    /// That workspace.
    Number(u16),
    /// The one shown before this one.
    BackAndForth,
    /// The one the model finds most likely to follow.
    Predicted,
    /// The next there is, after the last the first (`:tabnext`).
    Next,
    /// The one before, before the first the last (`:tabprevious`).
    Prev,
    /// The first number free, a pane opened there (`:tabnew`).
    New,
}

/// A tab of the picker.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PickerTab {
    /// What a session starts with: restoring the last one.
    Start,
    /// The open panes, to go to.
    Open,
    /// The components, to open in a new pane: the host's first group.
    Launch,
    /// One group of the host's components, by its word.
    Group(String),
    /// The commands, to run.
    Commands,
}

impl PickerTab {
    /// Its name in a command: `start`, `open`, `launch`, a group's word,
    /// `commands`.
    #[must_use]
    pub fn word(&self) -> &str {
        match self {
            Self::Start => "start",
            Self::Open => "open",
            Self::Launch => "launch",
            Self::Group(word) => word,
            Self::Commands => "commands",
        }
    }
}

/// How long a timer runs, and which way it counts: `+10m` up from
/// nothing, `-10m` down to nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimerSpan {
    /// Counting up (`+`), or down (`-`).
    pub up: bool,
    /// Its length, in seconds.
    pub secs: u64,
}

impl TimerSpan {
    /// `+10m`, `-1h30m`, `-90s`: a sign and a time in hours, minutes and
    /// seconds (`1h30m`); a number alone is minutes. None for anything
    /// else, or no time at all.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (up, rest) = match text.as_bytes().first()? {
            b'+' => (true, &text[1..]),
            b'-' => (false, &text[1..]),
            _ => return None,
        };
        let secs = span_secs(rest)?;
        (secs > 0).then_some(Self { up, secs })
    }
}

impl fmt::Display for TimerSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.up { '+' } else { '-' };
        let (h, m, s) = (self.secs / 3600, self.secs / 60 % 60, self.secs % 60);
        write!(f, "{sign}")?;
        if h > 0 {
            write!(f, "{h}h")?;
        }
        if m > 0 {
            write!(f, "{m}m")?;
        }
        if s > 0 || self.secs == 0 {
            write!(f, "{s}s")?;
        }
        Ok(())
    }
}

/// `1h30m`, `90s`, `1.5h`, `10m`, `10` (minutes): whole seconds, read
/// as every time a config holds is ([`crate::duration`]), but a number
/// alone.
fn span_secs(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    // A number with no unit, whole or not, is minutes.
    let text = if text.bytes().any(|b| b.is_ascii_alphabetic()) {
        text.to_owned()
    } else {
        format!("{text}m")
    };
    crate::duration::parse(&text)
        .ok()
        .map(|time| time.as_secs())
}

/// How much a notice asks for attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Level {
    /// For the record: counted on the bar, weighing nothing.
    #[default]
    Info,
    /// Worth a look: weighs its pane as a failure does, in the warning's
    /// colour.
    Warn,
    /// Something is wrong: weighs its pane in the danger's colour.
    Error,
}

impl Level {
    /// Its name: `info`, `warn`, `error`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    /// The level named `word`, as `notify` and the escapes take it.
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        match word.to_ascii_lowercase().as_str() {
            "info" | "low" | "normal" => Some(Self::Info),
            "warn" | "warning" => Some(Self::Warn),
            "error" | "err" | "critical" => Some(Self::Error),
            _ => None,
        }
    }
}

/// `notices …`: the notices posted (`notify`, a program's escape, a long
/// command done).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticesArg {
    /// The list of them, the newest first: Enter goes to one's pane.
    List,
    /// Every one seen: their weight off the tree, the bar's count gone.
    Clear,
    /// Notice `n` seen, the focus on its pane.
    Go(u64),
}

/// `errors …`: where the panes whose programs failed are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorsArg {
    /// To the next pane with errors, after the focused one (`]e`).
    Next,
    /// To the one before (`[e`).
    Previous,
    /// The focused pane's errors cleared: its weight off the tree
    /// (`Shift+c`).
    Clear,
}

/// `timer …`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TimerArg {
    /// `timer [+|-TIME] [LINE]`: a timer over the whole screen, taking
    /// every key until it is done, then `LINE` run where the focused pane
    /// runs; what is left out, the config's.
    Start {
        /// Its length and way; none, the config's.
        span: Option<TimerSpan>,
        /// The line run when it is done; none, the config's.
        exec: Option<String>,
    },
    /// `timer cancel`: the timer stopped, its line not run (from outside:
    /// `imux cmd timer cancel`).
    Cancel,
}

/// A command.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Command {
    /// `focus left|right|up|down`, `focus parent|child`, `focus child N`,
    /// `focus sibling next|prev|first|last`, `focus next|prev`, `focus pane
    /// next|prev`, `focus mode_toggle|floating|tiling`, `focus back|forward`,
    /// `focus predicted`: the focus moved that way, up or down the tree, to
    /// a sibling, between the tiling and the floating layer, along the jump
    /// list (vim's Ctrl+o, Ctrl+i), or to the pane likeliest next.
    Focus(FocusArg),
    /// `move left|right|up|down`: moves the focused node.
    Move(Direction),
    /// `timer [+|-TIME] [LINE]`, `timer cancel`: a timer over the whole
    /// screen, taking every key until it is done, then `LINE` run where the
    /// focused pane runs (what is left out, the config's); `cancel` stops
    /// it, its line not run.
    Timer(TimerArg),
    /// `move container to workspace N`: sends the focused node there.
    MoveToWorkspace(u16),
    /// `workspace N`, `workspace back_and_forth|predicted|next|prev|new`:
    /// to workspace 1 to 10, the one shown before, the likeliest next, the
    /// next or the one before round the numbers, or the first free one.
    Workspace(WorkspaceArg),
    /// `rename workspace to NAME`: names the workspace showing.
    RenameWorkspace(String),
    /// `split h|v` (`horizontal`, `vertical`): where the next pane opens,
    /// beside the focused one or below it.
    Split(Layout),
    /// `layout default|toggle split|splith|splitv|stacking|cards|carousel`,
    /// `layout tabbed [top|left|bottom|right]`: the focused container's
    /// layout, its tabs on the side named.
    Layout(LayoutArg),
    /// `kill`: closes the focused node.
    Kill,
    /// `resize grow|shrink width|height`: the focused node made bigger or
    /// smaller that way.
    Resize(Dimension, bool),
    /// `resize even`: the focused container's children given the same size.
    ResizeEven,
    /// `floating toggle`: the focused pane floated over the tiling, or put
    /// back in it.
    FloatingToggle,
    /// `floating back`: a floating pane put back in the tiling where it
    /// floated from (beside the node it was next to), or a tiled one
    /// floated. imux's own: i3's `floating toggle` tiles a pane beside
    /// the focused one instead.
    FloatingBack,
    /// `fullscreen toggle`: the focused node over the whole screen, no
    /// border, or back.
    FullscreenToggle,
    /// `mode NAME`: enters a binding mode; `default` leaves it.
    Mode(String),
    /// `mode --once NAME`: enters a binding mode for one key, then goes
    /// back to the mode it was entered from (INPUT, say): a key of its
    /// runs, any other key or Escape only goes back.
    ModeOnce(String),
    /// `pass`: the next key goes to the focused terminal's program as it
    /// was typed, a `$mod` key too (as vim's Ctrl+v takes the next key
    /// verbatim).
    Pass,
    /// `open [COMPONENT]` (`term`, `terminal`: a terminal): a new pane, of
    /// the default component when none is named.
    Open(Option<String>),
    /// `collapse`: folds the focused pane's split into tabs.
    Collapse,
    /// `expand`: unfolds it.
    Expand,
    /// `fold toggle`: folds the focused pane's split, or unfolds the
    /// folded container above it (vim's `za`).
    FoldToggle,
    /// `collapse all` (true), `expand all`: every container of the
    /// workspace folded, or unfolded (vim's `zM`, `zR`).
    FoldAll(bool),
    /// `undo`: brings back what the last `kill` closed.
    Undo,
    /// `yank`: copies the focused node (a pane, or a container with its
    /// panes) into the register, for `put` to make again elsewhere.
    Yank,
    /// `delete`: takes the focused node out of the tree into the
    /// register, its panes running on, for `put` to place elsewhere.
    Delete,
    /// `scroll up|down [N|half|page]`: the focused pane's history, as
    /// the wheel scrolls it (a terminal's scrollback, in its reading
    /// mode); a line when no amount is given.
    Scroll(bool, ScrollBy),
    /// `put [before]`: places what the register holds after the focused
    /// node (before it), on any workspace: the panes `delete` took, or
    /// new ones made as the panes `yank` copied were.
    Put(bool),
    /// `restore`: restores the last session.
    Restore,
    /// `label [TEXT]`: names the focused node, asking for the name when
    /// none is given.
    Label(Option<String>),
    /// `describe [TEXT]`: gives the focused pane a description, never
    /// shown on the screen (`pane.list`, MCP's `list_panes` read it);
    /// without text, takes it away.
    Describe(Option<String>),
    /// `startup [SCRIPT]`: gives the focused pane a startup script, run
    /// in it each time it loads (its session or a layout bringing it
    /// back): a bash script's path, or a line of commands; without one,
    /// takes it away.
    Startup(Option<String>),
    /// `picker [TAB]`: opens the picker.
    Picker(PickerTab),
    /// `map`: opens the map of every workspace.
    Map,
    /// `settings`: opens the settings of the focused node.
    Settings,
    /// `explode`, `implode`, `explode toggle` (none): the tree drawn
    /// exploded, each container outlined with a gap inside it and each
    /// pane boxed, or back as it was.
    Explode(Option<bool>),
    /// `set [NAME [VALUE]]`: a setting of the config set for this
    /// session and kept in the config file (as vim's `:set`); `set NAME`
    /// says its value, `set` alone offers them all.
    Set(String),
    /// `help`: lists the keys.
    Help,
    /// `tour`: a short guided tour of the keys, a step at a time on the
    /// command line; `tour stop` ends it.
    Tour(bool),
    /// `stats`: opens the model in a floating pane.
    Stats,
    /// `metrics`: opens the debug metrics in a floating pane, recording
    /// while it is open; again, closes it.
    Metrics,
    /// `monitor`: shows the monitor, a row for each pane in progress in
    /// any workspace, at the tiling's top right; again, hides it.
    Monitor,
    /// `leader`: opens the which-key panel.
    Leader,
    /// `cmdline [text]`: starts typing a command on the global command
    /// line, `text` (and a space) typed already: `cmdline layout save`.
    CommandLine(String),
    /// `menu`: opens the menu, the one there is, on the focused pane (as
    /// a right-click on it).
    Menu,
    /// `menu workspace`: opens the same menu, as a click on its name at
    /// the bar's left end does; kept for configs that name it.
    WorkspaceMenu,
    /// `close workspace`: closes every pane of the workspace showing.
    CloseWorkspace,
    /// `tab next` / `tab previous`: the next or the previous tab of the
    /// nearest tabbed container (`gt` `gT`).
    Tab(bool),
    /// `statusbar`: the focused pane's status bar, pinned shown or
    /// hidden (`zS`).
    StatusBar,
    /// `numbers [on|off]`: the focused pane's line numbers (a terminal's,
    /// absolute on the cursor's row, relative on the others), the other
    /// way from how they show, or as said.
    Numbers(Option<bool>),
    /// `errors next|previous|clear`: the panes whose programs failed
    /// since they were last cleared, the tree weighed by them: to the
    /// next or the one before (on whichever workspace), or the focused
    /// pane's cleared.
    Errors(ErrorsArg),
    /// `watch <pattern>` (`:/ <pattern>` on the command line): every
    /// pane's output watched for it from now on, a line matching on a
    /// pane out of sight weighing the tree as a failure does, in its own
    /// colour; `watch off` (`:/` alone): nothing watched.
    Watch(Option<String>),
    /// `notify [info|warn|error] <text>`: a notice posted, counted on the
    /// bar for every client, its level weighing the focused pane.
    Notify {
        /// How much it asks for attention.
        level: Level,
        /// What it says.
        text: String,
    },
    /// `notices`, `notices clear`, `notices go <n>`: the notices listed (the
    /// newest first), every one marked seen, or notice `n` seen with the
    /// focus on its pane.
    Notices(NoticesArg),
    /// `matches next|previous`: to the next pane with matches of the
    /// watch not yet seen, or the one before (`]m`, `[m`).
    Matches(bool),
    /// `rank more|less [session]`: to the pane used next more (or less)
    /// than the focused one, by frecency: on this workspace, or in the
    /// whole session (the menu's `n l`, `n h`; `n k`, `n j`).
    Rank {
        /// Toward the more used.
        more: bool,
        /// The session's ranking, not the workspace's.
        session: bool,
    },
    /// `bind <key> <command>`: a key of the focused pane's own, before
    /// COMMAND's (a `$mod` key from any mode), while it has the focus.
    PaneBind(crate::keys::Chord, Box<Command>),
    /// `unbind <key>`: the focused pane's own key let go.
    PaneUnbind(crate::keys::Chord),
    /// `define <name> <command>`: a command of the focused pane's own,
    /// `:name` while it has the focus.
    PaneDefine(String, Box<Command>),
    /// `lock`: locks what the scope is on, or unlocks it: an item stays in
    /// its place, a tiled pane stays in its place (others jump over it),
    /// a container moves and closes as one, its inside kept. In a locked
    /// group, unlocks the group.
    Lock,
    /// `host <text>`, `exec <line>`, `ls` (`buffers`, `files`): hands `text`
    /// to the host as its own command, as a command line it does not know
    /// would (`host layouts`); `exec` runs a shell line there, and `ls` is
    /// `host panes`, the list of panes.
    Host(String),
    /// `pane-cmdline [text]`: starts typing one of the focused pane's
    /// commands in its own box, `text` typed already (a query to change);
    /// the global command line for a pane with none.
    PaneCommandLine(String),
    /// `pane <line>`: runs `line` in the focused pane's component, as its
    /// command box would (a `$mod` key that reaches a terminal pane).
    Pane(String),
    /// `exit`: asks the host to end.
    Exit,
    /// `nop`: nothing, to unbind a key.
    Nop,
    /// `explore`: the files under the focused pane's directory, as a tree,
    /// a path picked typed into the pane (`:Ex`, as Neovim's).
    Explore,
    /// `a; b`: commands run one after another, as i3 chains them
    /// (`layout tabbed; mode "default"`). A `;` inside double quotes is
    /// the command's own.
    Chain(Vec<Command>),
}

/// Text that is no command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError(pub String);

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no command {:?}", self.0)
    }
}

impl std::error::Error for CommandError {}

fn direction(word: &str) -> Option<Direction> {
    Direction::ALL.into_iter().find(|dir| dir.word() == word)
}

fn workspace_number(words: &[&str]) -> Option<u16> {
    match words {
        ["number", n] | [n] => number_of_workspace(n),
        _ => None,
    }
}

/// A workspace's number written as digits alone, 1 to
/// [`Tree::WORKSPACES`]: no sign, nothing past the last workspace.
pub(crate) fn number_of_workspace(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u16>()
        .ok()
        .filter(|n| (1..=crate::tree::Tree::WORKSPACES).contains(n))
}

/// Whether a command line starting `line` takes the rest of it as its
/// own text, `;` and all (`notify hi; there`), not as a chain. `:!` too,
/// as vim reads it: `!make; exit` is the shell's line, never imux's
/// `exit` after it. A pane's own text too: `startup cd ~/src/app; npm
/// run dev` is one script, as `label` and `describe` take theirs.
fn takes_rest(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or_default();
    line.trim_start().starts_with(['/', '!'])
        || matches!(
            first,
            "pane"
                | "pane-cmdline"
                | "cmdline"
                | "watch"
                | "notify"
                | "bind"
                | "define"
                | "unbind"
                | "startup"
                | "describe"
                | "label"
        )
}

/// `line` split at spaces, as i3 reads a line: a word in quotes is one,
/// spaces and all (`mode "my resize"`), its quotes kept.
pub(crate) fn words(line: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut rest = line.trim_start();
    while !rest.is_empty() {
        let end = if let Some(quoted) = rest.strip_prefix('"') {
            // To the quote that ends a word: one before a space or the end.
            quoted
                .match_indices('"')
                .map(|(at, _)| at + 2)
                .find(|&at| rest[at..].is_empty() || rest[at..].starts_with(char::is_whitespace))
                .unwrap_or_else(|| rest.find(char::is_whitespace).unwrap_or(rest.len()))
        } else {
            rest.find(char::is_whitespace).unwrap_or(rest.len())
        };
        words.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    words
}

/// The text of `src` that `part` spans, as written, spaces and quotes
/// kept: `part` words of `src` as [`words`] cut it (`exec printf 'a  b'`
/// keeps its two spaces). The words joined by one space when they are
/// not of `src`.
pub(crate) fn span<'a>(src: &'a str, part: &[&str]) -> std::borrow::Cow<'a, str> {
    let (Some(first), Some(last)) = (part.first(), part.last()) else {
        return std::borrow::Cow::Borrowed("");
    };
    let base = src.as_ptr().addr();
    let start = first.as_ptr().addr().wrapping_sub(base);
    let end = last
        .as_ptr()
        .addr()
        .wrapping_sub(base)
        .wrapping_add(last.len());
    match src.get(start..end) {
        Some(text) if start <= end => std::borrow::Cow::Borrowed(text),
        _ => std::borrow::Cow::Owned(part.join(" ")),
    }
}

/// The text words `part` of `src` give as one argument (a name, a
/// timer's text): as written ([`span`]), trimmed, one pair of quotes
/// around the whole of it taken off. The one reader of a text argument,
/// the command line's and the config's alike.
pub(crate) fn text_of(src: &str, part: &[&str]) -> String {
    unquoted(span(src, part).trim()).to_owned()
}

/// `text` without the one pair of quotes around the whole of it, when it
/// has them: `"a;b"` is `a;b`, `say "hi"` is itself.
///
/// The one rule of a quoted whole, the command line's, the config's and
/// `exec`'s: a pair of quotes comes off only when no quote inside is
/// unescaped (`"a; b"`, `"say \\"hi\\""`); `"a" "b"` and `"my "big" one"`
/// are words quoted each, kept as written.
#[must_use]
pub fn unquoted(text: &str) -> &str {
    let one_whole = |inner: &str| {
        let mut escaped = false;
        inner.chars().all(|c| {
            let ok = c != '"' || escaped;
            escaped = c == '\\' && !escaped;
            ok
        })
    };
    text.strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .filter(|inner| one_whole(inner))
        .unwrap_or(text)
}

/// `text` written as a text argument [`text_of`] reads back as itself:
/// bare when it reads so, else in quotes (a `;`, a space or a quote at
/// an end, nothing at all), as [`unquoted`] takes them off. The one
/// writer of what `text_of` reads. A text with a quote of its own that
/// would need quotes is none `text_of` gives (its quotes are kept whole,
/// a `;` cut by the chain before): written bare.
pub(crate) fn text_arg(text: &str) -> std::borrow::Cow<'_, str> {
    text_arg_unless(text, |_| false)
}

/// A mode's name as a command's argument: as [`text_arg`], quoted too
/// where it holds a space.
fn mode_arg(name: &str) -> std::borrow::Cow<'_, str> {
    text_arg_unless(name, |name| name.contains(char::is_whitespace))
}

/// As [`text_arg`], quoted too where `also` says the bare text would read
/// otherwise (the timer's: a span, `cancel`).
fn text_arg_unless(text: &str, also: impl Fn(&str) -> bool) -> std::borrow::Cow<'_, str> {
    let bare = !text.is_empty()
        && !text.contains(';')
        && text.trim() == text
        && unquoted(text) == text
        && !also(text);
    let quoted = format!("\"{text}\"");
    if bare || unquoted(&quoted) != text {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(quoted)
    }
}

impl FromStr for Command {
    type Err = CommandError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // `/ ERROR` (`:/ ERROR`): every pane watched for it, as typed,
        // `;` and all; `/` alone: nothing watched.
        if let Some(pattern) = text.trim_start().strip_prefix('/') {
            let pattern = pattern.trim();
            return Ok(Command::Watch(
                (!pattern.is_empty()).then(|| pattern.to_owned()),
            ));
        }
        let first = text.split_whitespace().next().unwrap_or_default();
        // `watch PATTERN`: the pattern as typed, spaces and all.
        if first == "watch" {
            let pattern = text.trim_start()["watch".len()..].trim();
            return match pattern {
                "" => Err(CommandError(text.trim().to_owned())),
                "off" => Ok(Command::Watch(None)),
                pattern => Ok(Command::Watch(Some(pattern.to_owned()))),
            };
        }
        // A pane's own key or command: the rest is its command, `;` and all.
        if matches!(first, "bind" | "define" | "unbind") {
            return pane_own(text.trim()).ok_or_else(|| CommandError(text.trim().to_owned()));
        }
        // Text for a pane or a command line is its own, `;` and all.
        let parts = if takes_rest(text) {
            vec![text.trim()]
        } else {
            chained(text)
        };
        if let [] | [_] = parts.as_slice() {
            let one = parts.first().copied().unwrap_or_default();
            return parse(one, &words(one)).ok_or_else(|| CommandError(text.trim().to_owned()));
        }
        // A part that is a chain itself (`vs`: split, then open) is laid
        // in this one, as its text reads back.
        let mut commands = Vec::new();
        for part in &parts {
            match part.parse()? {
                Command::Chain(inner) => commands.extend(inner),
                command => commands.push(command),
            }
        }
        Ok(Command::Chain(commands))
    }
}

/// Every word a command of ctm's starts with: none a host, a script or
/// an extension may take as its own command's name, which the command
/// line would read before ctm's (`kill`, `split`).
pub const WORDS: &[&str] = &[
    "Ex",
    "Explore",
    "Explorer",
    "Lex",
    "Lexplore",
    "bN",
    "bNext",
    "bind",
    "bn",
    "bnext",
    "bp",
    "bprev",
    "bprevious",
    "buffers",
    "clo",
    "close",
    "cmdline",
    "collapse",
    "define",
    "delete",
    "describe",
    "errors",
    "exec",
    "exit",
    "expand",
    "explode",
    "explore",
    "files",
    "floating",
    "focus",
    "fold",
    "fullscreen",
    "h",
    "help",
    "host",
    "implode",
    "kill",
    "label",
    "layout",
    "leader",
    "lock",
    "ls",
    "map",
    "matches",
    "menu",
    "metrics",
    "mode",
    "monitor",
    "move",
    "new",
    "nop",
    "notices",
    "notify",
    "numbers",
    "open",
    "pane",
    "pane-cmdline",
    "pass",
    "picker",
    "put",
    "q",
    "qa",
    "qa!",
    "qall",
    "qall!",
    "quit",
    "quitall",
    "rank",
    "rename",
    "resize",
    "restore",
    "scroll",
    "session",
    "set",
    "settings",
    "sp",
    "split",
    "startup",
    "stats",
    "statusbar",
    "tab",
    "tabN",
    "tabNext",
    "tabc",
    "tabclose",
    "tabe",
    "tabedit",
    "tabn",
    "tabnew",
    "tabnext",
    "tabp",
    "tabprevious",
    "ter",
    "term",
    "terminal",
    "timer",
    "tour",
    "unbind",
    "undo",
    "vne",
    "vnew",
    "vs",
    "vsplit",
    "watch",
    "workspace",
    "yank",
];

/// Whether `word` starts a command of ctm's ([`WORDS`]).
#[must_use]
pub fn is_word(word: &str) -> bool {
    WORDS.contains(&word)
}

/// `bind <key> <command>`, `unbind <key>`, `define <name> <command>`.
fn pane_own(text: &str) -> Option<Command> {
    let (word, rest) = text.split_once(char::is_whitespace)?;
    let (what, command) = rest
        .trim_start()
        .split_once(char::is_whitespace)
        .map_or((rest.trim(), ""), |(what, command)| (what, command.trim()));
    let chord = || what.parse::<crate::keys::Chord>().ok();
    match (word, command.is_empty()) {
        ("bind", false) => Some(Command::PaneBind(chord()?, Box::new(command.parse().ok()?))),
        ("unbind", true) => Some(Command::PaneUnbind(chord()?)),
        ("define", false) if !what.is_empty() => Some(Command::PaneDefine(
            what.to_owned(),
            Box::new(command.parse().ok()?),
        )),
        _ => None,
    }
}

/// A command line's commands, as a chain reads them: cut at each `;`
/// outside double quotes, unless its first command takes the rest as its
/// own text (`notify hi; there`, `/ a;b`, `bind`, `define`), when it is
/// one. For a host to read each part as its own or ctm's.
#[must_use]
pub fn parts(text: &str) -> Vec<&str> {
    let first = text.split_whitespace().next().unwrap_or_default();
    if takes_rest(text) || first == "watch" {
        vec![text.trim()]
    } else {
        chained(text)
    }
}

/// `text` cut at each `;` outside double quotes ([`DoubleQuotes`]: a
/// `\` takes the character after it, `\"` no quote, `\;` no cut), each
/// part trimmed, the empty ones left out. Single quotes keep no `;`, as
/// in i3: `exec sh -c 'a; b'` is cut; `exec sh -c "a; b"` is not.
fn chained(text: &str) -> Vec<&str> {
    let (mut parts, mut from, mut quotes) = (Vec::new(), 0, DoubleQuotes::default());
    for (at, c) in text.char_indices() {
        if quotes.read(c) == Quoting::Plain && c == ';' {
            parts.push(&text[from..at]);
            from = at + 1;
        }
    }
    parts.push(&text[from..]);
    parts
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

/// What a character of a line is to its double quotes ([`DoubleQuotes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Quoting {
    /// Outside them, as it is: the one kind a `;` cuts at or a `#`
    /// starts a comment at.
    Plain,
    /// A quote that ends a string.
    Closes,
    /// Any other: in a string, a quote opening one, a `\` or the
    /// character it takes.
    Held,
}

/// Double quotes as a line's reading tells them, the one rule the chain's
/// cut ([`chained`]) and the config's comments
/// ([`crate::config::uncommented`]) share, as the shell an `exec` line
/// goes to reads them: a `"` opens a string and the next ends it; a `\`,
/// in one or outside, takes the character after it as it is (`"a \" b"`
/// is one string, `\"` opens none).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DoubleQuotes {
    open: bool,
    escaped: bool,
}

impl DoubleQuotes {
    /// What `c`, the line's next character, is.
    pub(crate) fn read(&mut self, c: char) -> Quoting {
        if self.escaped {
            self.escaped = false;
            return Quoting::Held;
        }
        match c {
            '\\' => {
                self.escaped = true;
                Quoting::Held
            }
            '"' if self.open => {
                self.open = false;
                Quoting::Closes
            }
            '"' => {
                self.open = true;
                Quoting::Held
            }
            _ if self.open => Quoting::Held,
            _ => Quoting::Plain,
        }
    }
}

/// Neovim's names for what imux does, as its command line takes them:
/// `:q` closes a pane as vim closes a window, `:vs` opens one beside,
/// `:tabnew` a workspace (vim's tabs).
fn vim(src: &str, words: &[&str]) -> Option<Command> {
    Some(match words {
        // `:!make test`: run where the focused pane runs, in a pane.
        [first, ..] if first.starts_with('!') => {
            let line = span(src, words);
            let line = line[1..].trim();
            if line.is_empty() {
                return None;
            }
            Command::Host(format!("exec {line}"))
        }
        ["q" | "quit" | "clo" | "close"] => Command::Kill,
        ["qa" | "qall" | "quitall" | "qa!" | "qall!"] => Command::Exit,
        ["sp" | "split" | "new"] => {
            Command::Chain(vec![Command::Split(Layout::SplitV), Command::Open(None)])
        }
        ["vs" | "vsplit" | "vne" | "vnew"] => {
            Command::Chain(vec![Command::Split(Layout::SplitH), Command::Open(None)])
        }
        ["bn" | "bnext"] => Command::Focus(FocusArg::Pane(true)),
        ["bp" | "bprev" | "bprevious" | "bN" | "bNext"] => Command::Focus(FocusArg::Pane(false)),
        ["workspace", "next"] | ["tabn" | "tabnext"] => Command::Workspace(WorkspaceArg::Next),
        ["workspace", "prev" | "previous"] | ["tabp" | "tabprevious" | "tabN" | "tabNext"] => {
            Command::Workspace(WorkspaceArg::Prev)
        }
        ["workspace", "new"] | ["tabnew" | "tabe" | "tabedit"] => {
            Command::Workspace(WorkspaceArg::New)
        }
        ["tabc" | "tabclose"] => Command::CloseWorkspace,
        ["term" | "terminal" | "ter"] => Command::Open(None),
        ["h" | "help"] => Command::Help,
        ["tour"] => Command::Tour(true),
        ["tour", "stop"] => Command::Tour(false),
        ["ls" | "buffers" | "files"] => Command::Host("panes".to_owned()),
        _ => return None,
    })
}

#[expect(clippy::too_many_lines, reason = "the grammar: an arm a command")]
/// Reads `words`, cut from `src` ([`words`]): a command taking the
/// rest of the line takes it as written ([`span`]).
fn parse(src: &str, words: &[&str]) -> Option<Command> {
    if let Some(command) = vim(src, words) {
        return Some(command);
    }
    let as_written = |part: &[&str]| span(src, part).into_owned();
    // A name the rest of the line gives, as written, one pair of quotes
    // around the whole of it taken off (`rename workspace to "my mail"`).
    let rest = |from: usize| {
        words
            .get(from..)
            .map(|rest| text_of(src, rest))
            .filter(|s| !s.is_empty())
    };
    Some(match words {
        ["focus", "child", n] => {
            Command::Focus(FocusArg::ChildAt(n.parse().ok().filter(|n: &u16| *n > 0)?))
        }
        ["focus", "pane", which] => Command::Focus(FocusArg::Pane(match *which {
            "next" => true,
            "prev" | "previous" => false,
            _ => return None,
        })),
        ["focus", which @ ("next" | "prev" | "previous"), "sibling"] => {
            Command::Focus(FocusArg::Sibling(if *which == "next" {
                Sibling::Next
            } else {
                Sibling::Prev
            }))
        }
        ["focus", "sibling", which] => Command::Focus(FocusArg::Sibling(match *which {
            "next" => Sibling::Next,
            "prev" | "previous" => Sibling::Prev,
            "first" => Sibling::First,
            "last" => Sibling::Last,
            _ => return None,
        })),
        ["focus", arg] => Command::Focus(match *arg {
            "parent" => FocusArg::Parent,
            "child" => FocusArg::Child,
            "mode_toggle" => FocusArg::ModeToggle,
            "floating" => FocusArg::Floating,
            "tiling" => FocusArg::Tiling,
            "next" => FocusArg::Next,
            "prev" | "previous" => FocusArg::Prev,
            "predicted" => FocusArg::Predicted,
            "back" => FocusArg::Back,
            "forward" => FocusArg::Forward,
            word => FocusArg::Direction(direction(word)?),
        }),
        ["move", "container", "to", "workspace", n @ ..] => {
            Command::MoveToWorkspace(workspace_number(n)?)
        }
        ["move", word] => Command::Move(direction(word)?),
        ["workspace", "back_and_forth"] => Command::Workspace(WorkspaceArg::BackAndForth),
        ["workspace", "predicted"] => Command::Workspace(WorkspaceArg::Predicted),
        ["workspace", n @ ..] => Command::Workspace(WorkspaceArg::Number(workspace_number(n)?)),
        ["rename", "workspace", "to", ..] => Command::RenameWorkspace(rest(3)?),
        ["split", "h" | "horizontal"] => Command::Split(Layout::SplitH),
        ["split", "v" | "vertical"] => Command::Split(Layout::SplitV),
        ["layout", "default"] => Command::Layout(LayoutArg::Default),
        ["layout", "toggle", "split"] => Command::Layout(LayoutArg::ToggleSplit),
        ["layout", "splith"] => Command::Layout(LayoutArg::Set(Layout::SplitH)),
        ["layout", "splitv"] => Command::Layout(LayoutArg::Set(Layout::SplitV)),
        ["layout", "tabbed"] | ["layout", "tabbed", "h" | "top"] => {
            Command::Layout(LayoutArg::Set(Layout::TabbedH))
        }
        ["layout", "tabbed", "v" | "left"] => Command::Layout(LayoutArg::Set(Layout::TabbedV)),
        ["layout", "tabbed", "bottom"] => Command::Layout(LayoutArg::Set(Layout::TabbedB)),
        ["layout", "tabbed", "right"] => Command::Layout(LayoutArg::Set(Layout::TabbedR)),
        ["layout", "stacking"] => Command::Layout(LayoutArg::Set(Layout::Stacking)),
        ["layout", "cards"] => Command::Layout(LayoutArg::Set(Layout::Cards)),
        ["layout", "carousel"] => Command::Layout(LayoutArg::Set(Layout::Carousel)),
        ["kill"] => Command::Kill,
        ["resize", "even"] => Command::ResizeEven,
        [
            "resize",
            change @ ("grow" | "shrink"),
            dimension @ ("width" | "height"),
        ] => Command::Resize(
            if *dimension == "width" {
                Dimension::Width
            } else {
                Dimension::Height
            },
            *change == "grow",
        ),
        ["floating", "toggle"] => Command::FloatingToggle,
        ["floating", "back"] => Command::FloatingBack,
        ["fullscreen"] | ["fullscreen", "toggle"] => Command::FullscreenToggle,
        ["mode", name] if !name.trim_matches('"').is_empty() => {
            Command::Mode(crate::config::mode_name(name.trim_matches('"')).to_owned())
        }
        ["mode", "--once", name] if !name.trim_matches('"').is_empty() => {
            Command::ModeOnce(crate::config::mode_name(name.trim_matches('"')).to_owned())
        }
        ["pass"] => Command::Pass,
        ["open"] => Command::Open(None),
        // A component's name may have spaces in it (a relation's, say):
        // the rest of the line is the name.
        ["open", ..] => Command::Open(rest(1)),
        ["collapse"] => Command::Collapse,
        ["expand"] => Command::Expand,
        ["fold", "toggle"] => Command::FoldToggle,
        ["collapse", "all"] => Command::FoldAll(true),
        ["expand", "all"] => Command::FoldAll(false),
        ["undo"] => Command::Undo,
        ["yank"] => Command::Yank,
        ["delete"] => Command::Delete,
        ["put"] => Command::Put(false),
        ["put", "before"] => Command::Put(true),
        ["scroll", way @ ("up" | "down"), amount @ ..] if amount.len() <= 1 => {
            let by = match amount.first().copied() {
                None => ScrollBy::Lines(1),
                Some("half") => ScrollBy::Half,
                Some("page") => ScrollBy::Page,
                Some(n) => match n.parse() {
                    Ok(n) if n > 0 => ScrollBy::Lines(n),
                    _ => return None,
                },
            };
            Command::Scroll(*way == "down", by)
        }
        ["restore"] => Command::Restore,
        ["label", ..] => Command::Label(rest(1)),
        ["describe", ..] => Command::Describe(rest(1)),
        ["startup", ..] => Command::Startup(rest(1)),
        ["picker"] => Command::Picker(PickerTab::Launch),
        ["picker", tab] => Command::Picker(match *tab {
            "start" => PickerTab::Start,
            "open" => PickerTab::Open,
            "launch" => PickerTab::Launch,
            "commands" => PickerTab::Commands,
            word => PickerTab::Group(word.to_owned()),
        }),
        ["map"] => Command::Map,
        ["explore" | "Explore" | "Ex" | "Explorer" | "Lexplore" | "Lex"] => Command::Explore,
        ["settings"] => Command::Settings,
        ["explode"] => Command::Explode(Some(true)),
        ["implode"] => Command::Explode(Some(false)),
        ["explode", "toggle"] => Command::Explode(None),
        ["set", setting @ ..] => Command::Set(as_written(setting)),
        ["stats"] => Command::Stats,
        ["metrics"] => Command::Metrics,
        ["monitor"] => Command::Monitor,
        ["lock"] => Command::Lock,
        ["menu"] => Command::Menu,
        ["menu", "workspace"] => Command::WorkspaceMenu,
        ["close", "workspace"] => Command::CloseWorkspace,
        ["tab", "next"] => Command::Tab(true),
        ["tab", "previous" | "prev"] => Command::Tab(false),
        ["statusbar"] => Command::StatusBar,
        ["notify", level, text @ ..] if !text.is_empty() && Level::named(level).is_some() => {
            Command::Notify {
                level: Level::named(level).unwrap_or_default(),
                text: as_written(text),
            }
        }
        ["notify", text @ ..] if !text.is_empty() => Command::Notify {
            level: Level::Info,
            text: as_written(text),
        },
        ["notices"] => Command::Notices(NoticesArg::List),
        ["notices", "clear"] => Command::Notices(NoticesArg::Clear),
        ["notices", "go", n] => Command::Notices(NoticesArg::Go(n.parse().ok()?)),
        ["watch", "off"] => Command::Watch(None),
        ["watch", pattern @ ..] if !pattern.is_empty() => Command::Watch(Some(as_written(pattern))),
        ["rank", way @ ("more" | "less"), rest @ ..] if matches!(rest, [] | ["session"]) => {
            Command::Rank {
                more: *way == "more",
                session: !rest.is_empty(),
            }
        }
        ["matches", "next"] => Command::Matches(true),
        ["matches", "previous" | "prev"] => Command::Matches(false),
        ["errors", "next"] => Command::Errors(ErrorsArg::Next),
        ["errors", "previous" | "prev"] => Command::Errors(ErrorsArg::Previous),
        ["errors", "clear"] => Command::Errors(ErrorsArg::Clear),
        ["numbers"] => Command::Numbers(None),
        ["numbers", "on"] => Command::Numbers(Some(true)),
        ["numbers", "off"] => Command::Numbers(Some(false)),
        ["leader"] => Command::Leader,
        ["cmdline", typed @ ..] => Command::CommandLine(as_written(typed)),
        ["host", said @ ..] if !said.is_empty() => Command::Host(as_written(said)),
        // i3's `exec`: the host runs it (imux, in a pane of its own).
        ["timer", "cancel" | "stop"] => Command::Timer(TimerArg::Cancel),
        ["timer", rest @ ..] => {
            let (span, line) = match rest.first() {
                Some(first) if first.starts_with(['+', '-']) => {
                    (Some(TimerSpan::parse(first)?), &rest[1..])
                }
                _ => (None, rest),
            };
            let line = as_written(line);
            let line = unquoted(line.trim()).trim();
            Command::Timer(TimerArg::Start {
                span,
                exec: (!line.is_empty()).then(|| line.to_owned()),
            })
        }
        ["exec", line @ ..] if !line.is_empty() => {
            Command::Host(format!("exec {}", as_written(line)))
        }
        ["pane-cmdline", typed @ ..] => Command::PaneCommandLine(as_written(typed)),
        ["pane", line @ ..] if !line.is_empty() => Command::Pane(as_written(line)),
        ["exit"] => Command::Exit,
        ["nop"] => Command::Nop,
        _ => return None,
    })
}

impl fmt::Display for Command {
    #[expect(clippy::too_many_lines, reason = "an arm a command")]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Focus(FocusArg::ChildAt(n)) => write!(f, "focus child {n}"),
            Self::Focus(FocusArg::Pane(next)) => {
                write!(f, "focus pane {}", if *next { "next" } else { "prev" })
            }
            Self::Focus(FocusArg::Sibling(which)) => write!(
                f,
                "focus sibling {}",
                match which {
                    Sibling::Next => "next",
                    Sibling::Prev => "prev",
                    Sibling::First => "first",
                    Sibling::Last => "last",
                }
            ),
            Self::Focus(arg) => {
                let word = match arg {
                    FocusArg::Direction(dir) => dir.word(),
                    FocusArg::Parent => "parent",
                    // ChildAt and Sibling are written above, with their
                    // arguments.
                    FocusArg::Child
                    | FocusArg::ChildAt(_)
                    | FocusArg::Sibling(_)
                    | FocusArg::Pane(_) => "child",
                    FocusArg::Floating => "floating",
                    FocusArg::Tiling => "tiling",
                    FocusArg::ModeToggle => "mode_toggle",
                    FocusArg::Next => "next",
                    FocusArg::Prev => "prev",
                    FocusArg::Predicted => "predicted",
                    FocusArg::Back => "back",
                    FocusArg::Forward => "forward",
                };
                write!(f, "focus {word}")
            }
            Self::Move(dir) => write!(f, "move {}", dir.word()),
            Self::MoveToWorkspace(n) => write!(f, "move container to workspace {n}"),
            Self::Workspace(WorkspaceArg::Number(n)) => write!(f, "workspace {n}"),
            Self::Workspace(WorkspaceArg::BackAndForth) => f.write_str("workspace back_and_forth"),
            Self::Workspace(WorkspaceArg::Predicted) => f.write_str("workspace predicted"),
            Self::Workspace(WorkspaceArg::Next) => f.write_str("workspace next"),
            Self::Workspace(WorkspaceArg::Prev) => f.write_str("workspace prev"),
            Self::Workspace(WorkspaceArg::New) => f.write_str("workspace new"),
            Self::RenameWorkspace(name) => write!(f, "rename workspace to {}", text_arg(name)),
            Self::Split(layout) => {
                write!(
                    f,
                    "split {}",
                    if *layout == Layout::SplitV { "v" } else { "h" }
                )
            }
            Self::Layout(LayoutArg::Default) => f.write_str("layout default"),
            Self::Layout(LayoutArg::ToggleSplit) => f.write_str("layout toggle split"),
            Self::Layout(LayoutArg::Set(layout)) => {
                let word = match layout {
                    Layout::SplitH => "splith",
                    Layout::SplitV => "splitv",
                    Layout::TabbedH => "tabbed",
                    Layout::TabbedV => "tabbed v",
                    Layout::TabbedB => "tabbed bottom",
                    Layout::TabbedR => "tabbed right",
                    Layout::Stacking => "stacking",
                    Layout::Cards => "cards",
                    Layout::Carousel => "carousel",
                };
                write!(f, "layout {word}")
            }
            Self::Kill => f.write_str("kill"),
            Self::Resize(dimension, grow) => write!(
                f,
                "resize {} {}",
                if *grow { "grow" } else { "shrink" },
                if *dimension == Dimension::Width {
                    "width"
                } else {
                    "height"
                }
            ),
            Self::ResizeEven => f.write_str("resize even"),
            Self::FloatingToggle => f.write_str("floating toggle"),
            Self::FloatingBack => f.write_str("floating back"),
            Self::FullscreenToggle => f.write_str("fullscreen toggle"),
            // In quotes where a `;` or a space would cut it from what
            // follows, as every text argument is (one rule, read back).
            Self::Mode(name) => write!(f, "mode {}", mode_arg(name)),
            Self::ModeOnce(name) => write!(f, "mode --once {}", mode_arg(name)),
            Self::Pass => f.write_str("pass"),
            Self::Open(None) => f.write_str("open"),
            Self::Open(Some(component)) => write!(f, "open {}", text_arg(component)),
            Self::Collapse => f.write_str("collapse"),
            Self::Expand => f.write_str("expand"),
            Self::FoldToggle => f.write_str("fold toggle"),
            Self::FoldAll(true) => f.write_str("collapse all"),
            Self::FoldAll(false) => f.write_str("expand all"),
            Self::Undo => f.write_str("undo"),
            Self::Yank => f.write_str("yank"),
            Self::Delete => f.write_str("delete"),
            Self::Put(false) => f.write_str("put"),
            Self::Put(true) => f.write_str("put before"),
            Self::Scroll(down, by) => {
                let way = if *down { "down" } else { "up" };
                match by {
                    ScrollBy::Lines(1) => write!(f, "scroll {way}"),
                    ScrollBy::Lines(n) => write!(f, "scroll {way} {n}"),
                    ScrollBy::Half => write!(f, "scroll {way} half"),
                    ScrollBy::Page => write!(f, "scroll {way} page"),
                }
            }
            Self::Restore => f.write_str("restore"),
            Self::Label(None) => f.write_str("label"),
            Self::Label(Some(text)) => write!(f, "label {}", text_arg(text)),
            Self::Describe(None) => f.write_str("describe"),
            Self::Describe(Some(text)) => write!(f, "describe {}", text_arg(text)),
            Self::Startup(None) => f.write_str("startup"),
            Self::Startup(Some(text)) => write!(f, "startup {}", text_arg(text)),
            Self::Picker(tab) => write!(f, "picker {}", tab.word()),
            Self::Map => f.write_str("map"),
            Self::Explore => f.write_str("explore"),
            Self::Settings => f.write_str("settings"),
            Self::Explode(Some(true)) => f.write_str("explode"),
            Self::Explode(Some(false)) => f.write_str("implode"),
            Self::Explode(None) => f.write_str("explode toggle"),
            Self::Set(setting) if setting.is_empty() => f.write_str("set"),
            Self::Set(setting) => write!(f, "set {setting}"),
            Self::Help => f.write_str("help"),
            Self::Tour(true) => f.write_str("tour"),
            Self::Tour(false) => f.write_str("tour stop"),
            Self::Stats => f.write_str("stats"),
            Self::Metrics => f.write_str("metrics"),
            Self::Monitor => f.write_str("monitor"),
            Self::Lock => f.write_str("lock"),
            Self::Menu => f.write_str("menu"),
            Self::WorkspaceMenu => f.write_str("menu workspace"),
            Self::CloseWorkspace => f.write_str("close workspace"),
            Self::Tab(true) => f.write_str("tab next"),
            Self::Tab(false) => f.write_str("tab previous"),
            Self::StatusBar => f.write_str("statusbar"),
            Self::Numbers(None) => f.write_str("numbers"),
            Self::Errors(ErrorsArg::Next) => f.write_str("errors next"),
            Self::Errors(ErrorsArg::Previous) => f.write_str("errors previous"),
            Self::Errors(ErrorsArg::Clear) => f.write_str("errors clear"),
            Self::Notify { level, text } => write!(f, "notify {} {text}", level.name()),
            Self::Notices(NoticesArg::List) => f.write_str("notices"),
            Self::Notices(NoticesArg::Clear) => f.write_str("notices clear"),
            Self::Notices(NoticesArg::Go(n)) => write!(f, "notices go {n}"),
            Self::Watch(None) => f.write_str("watch off"),
            // The word `off` watched is written as `/` takes it.
            Self::Watch(Some(pattern)) if pattern == "off" => f.write_str("/ off"),
            Self::Watch(Some(pattern)) => write!(f, "watch {pattern}"),
            Self::Rank { more, session } => write!(
                f,
                "rank {}{}",
                if *more { "more" } else { "less" },
                if *session { " session" } else { "" }
            ),
            Self::Matches(true) => f.write_str("matches next"),
            Self::Matches(false) => f.write_str("matches previous"),
            Self::PaneBind(chord, command) => write!(f, "bind {chord} {command}"),
            Self::PaneUnbind(chord) => write!(f, "unbind {chord}"),
            Self::PaneDefine(name, command) => write!(f, "define {name} {command}"),
            Self::Numbers(Some(on)) => write!(f, "numbers {}", if *on { "on" } else { "off" }),
            Self::Leader => f.write_str("leader"),
            Self::CommandLine(typed) if typed.is_empty() => f.write_str("cmdline"),
            Self::CommandLine(typed) => write!(f, "cmdline {typed}"),
            // `!make; exit` (`:!`), a line a chain would cut (or a `;`
            // it would drop, `!make ;`), read back as typed.
            Self::Host(said)
                if let Some(line) = said.strip_prefix("exec ")
                    && chained(said) != [said.trim()] =>
            {
                write!(f, "!{line}")
            }
            Self::Host(said) => write!(f, "host {said}"),
            Self::Timer(TimerArg::Cancel) => f.write_str("timer cancel"),
            Self::Timer(TimerArg::Start { span, exec }) => {
                f.write_str("timer")?;
                if let Some(span) = span {
                    write!(f, " {span}")?;
                }
                if let Some(exec) = exec {
                    // In quotes where it would not read back as the line
                    // it is: cut at a `;`, taken for a span or for cancel.
                    let read_otherwise = |text: &str| {
                        text.starts_with(['+', '-']) || matches!(text, "cancel" | "stop")
                    };
                    write!(f, " {}", text_arg_unless(exec, read_otherwise))?;
                }
                Ok(())
            }
            Self::PaneCommandLine(typed) if typed.is_empty() => f.write_str("pane-cmdline"),
            Self::PaneCommandLine(typed) => write!(f, "pane-cmdline {typed}"),
            Self::Pane(line) => write!(f, "pane {line}"),
            Self::Exit => f.write_str("exit"),
            Self::Nop => f.write_str("nop"),
            Self::Chain(commands) => {
                // A chain led by a command whose text is its own (`notify
                // hi; kill`) starts with `;`, as one is typed, so it reads
                // back as a chain.
                let first = commands.first().map(ToString::to_string);
                if commands.len() > 1 && first.as_deref().is_some_and(takes_rest) {
                    f.write_str("; ")?;
                }
                // A part ending in a backslash is parted by ` ; `, as it
                // is typed: written `\;`, its `;` would be text.
                let mut last_escapes = false;
                for (at, command) in commands.iter().enumerate() {
                    if at > 0 {
                        f.write_str(if last_escapes { " ; " } else { "; " })?;
                    }
                    let text = command.to_string();
                    last_escapes = text.ends_with('\\');
                    f.write_str(&text)?;
                }
                Ok(())
            }
        }
    }
}

impl Command {
    /// The action the model observes when the command runs: what kind of
    /// step it is, whichever node it lands on.
    #[must_use]
    pub const fn action(&self) -> &'static str {
        match self {
            Self::Focus(FocusArg::Parent) => "parent",
            Self::Focus(FocusArg::Child) => "child",
            Self::Focus(FocusArg::ModeToggle) => "layer",
            Self::Focus(FocusArg::Predicted) => crate::model::PREDICT,
            Self::Focus(_)
            | Self::Errors(ErrorsArg::Next | ErrorsArg::Previous)
            | Self::Matches(_)
            | Self::Notices(NoticesArg::Go(_))
            | Self::Rank { .. } => "focus",
            Self::Move(_) => "move",
            Self::Timer(_) => "timer",
            Self::MoveToWorkspace(_) => "send",
            Self::Workspace(WorkspaceArg::Predicted) => crate::model::PREDICT_WORKSPACE,
            Self::Leader => crate::model::PREFIX,
            Self::Workspace(_) | Self::RenameWorkspace(_) => "workspace",
            Self::Split(_) => "split",
            Self::Layout(_) | Self::Explode(_) => "layout",
            Self::Kill => "kill",
            Self::Resize(..) | Self::ResizeEven => "resize",
            Self::FloatingToggle | Self::FloatingBack => "float",
            Self::FullscreenToggle => "fullscreen",
            Self::Mode(_) | Self::ModeOnce(_) => "mode",
            Self::Pass => "pass",
            Self::Open(_) => "new",
            Self::Collapse | Self::Expand | Self::FoldToggle | Self::FoldAll(_) => "fold",
            Self::Undo => "undo",
            Self::Yank | Self::Delete | Self::Put(_) => "register",
            Self::Scroll(..) => "scroll",
            Self::Label(_) => "label",
            Self::Describe(_) => "describe",
            Self::Startup(_) => "startup",
            Self::Restore
            | Self::Picker(_)
            | Self::Map
            | Self::Settings
            | Self::Set(_)
            | Self::Help
            | Self::Tour(_)
            | Self::Stats
            | Self::Metrics
            | Self::Monitor
            | Self::Lock
            | Self::Menu
            | Self::WorkspaceMenu
            | Self::CloseWorkspace
            | Self::Tab(_)
            | Self::StatusBar
            | Self::Numbers(_)
            | Self::Errors(ErrorsArg::Clear)
            | Self::Watch(_)
            | Self::Notify { .. }
            | Self::Notices(NoticesArg::List | NoticesArg::Clear)
            | Self::PaneBind(..)
            | Self::PaneUnbind(_)
            | Self::PaneDefine(..)
            | Self::CommandLine(_)
            | Self::Host(_)
            | Self::PaneCommandLine(_)
            | Self::Pane(_)
            | Self::Exit
            | Self::Nop
            | Self::Explore
            | Self::Chain(_) => "command",
        }
    }
}

#[cfg(test)]
mod words_tests {
    /// Every word a match arm of the parser starts a command with is in
    /// [`super::WORDS`]: read from this file, so a new command is in it.
    #[test]
    fn every_command_word_the_parser_reads_is_listed() {
        let source = include_str!("command.rs");
        let (Some(from), Some(to)) = (source.find("fn vim("), source.find("#[cfg(test)]")) else {
            panic!("the parser's place");
        };
        for arm in source[from..to].split("[\"").skip(1) {
            // `["q" | "quit" | ...]`: each word up to the arm's first `,` or `]`.
            let head = &arm[..arm.find([',', ']']).unwrap_or(arm.len())];
            for word in head.split('|').map(|word| word.trim().trim_matches('"')) {
                if word.is_empty()
                    || !word
                        .chars()
                        .all(|c| c.is_ascii_alphabetic() || "_!-".contains(c))
                {
                    continue;
                }
                assert!(super::is_word(word), "{word} not in WORDS");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn again(command: &Command) -> Command {
        command
            .to_string()
            .parse()
            .unwrap_or_else(|err| panic!("{command} reads back: {err:?}"))
    }

    #[test]
    fn a_timer_s_quoted_argument_keeps_its_closing_quote() {
        let Ok(Command::Timer(TimerArg::Start { exec, .. })) =
            "timer -25m notify-send \"done\"".parse::<Command>()
        else {
            panic!("a timer");
        };
        assert_eq!(exec.as_deref(), Some("notify-send \"done\""));
        let semi: Command = "timer -1m \"x;y\"".parse().unwrap_or(Command::Kill);
        assert_eq!(again(&semi), semi);
    }

    #[test]
    fn watching_off_or_spaced_words_reads_back_as_it_was() {
        for typed in ["/ off", "/ a  b", "watch a  b"] {
            let command: Command = typed.parse().unwrap_or(Command::Kill);
            assert!(matches!(command, Command::Watch(Some(_))), "{typed}");
            assert_eq!(again(&command), command, "{typed}");
        }
        assert_eq!(
            "watch off".parse::<Command>().ok(),
            Some(Command::Watch(None))
        );
    }

    #[test]
    fn a_mode_named_with_a_space_reads_and_reads_back() {
        assert_eq!(
            words(r#"mode "my resize" {"#),
            vec!["mode", r#""my resize""#, "{"]
        );
        let command: Command = r#"mode "my resize""#.parse().unwrap_or(Command::Kill);
        assert_eq!(command, Command::Mode("my resize".to_owned()));
        assert_eq!(again(&command), command);
        assert_eq!(words(r#"exec say "hi""#), vec!["exec", "say", r#""hi""#]);
    }

    #[test]
    fn a_mode_named_with_a_quote_reads_back_as_itself() {
        for typed in [r#"mode x";next"#, r#"mode --once "a;b""#, "mode a\"b"] {
            let Ok(command) = typed.parse::<Command>() else {
                continue;
            };
            assert_eq!(again(&command), command, "{typed} as {command}");
        }
    }

    #[test]
    fn a_chain_led_by_a_text_command_reads_back_as_a_chain() {
        for typed in ["; notify hi; kill", "; watch off; kill", "kill; / x"] {
            let command: Command = typed.parse().unwrap_or(Command::Kill);
            assert!(matches!(command, Command::Chain(_)), "{typed}");
            assert_eq!(again(&command), command, "{typed}");
        }
    }

    #[test]
    fn a_timer_counts_up_or_down_and_runs_a_line() {
        let timer = |text: &str| text.parse::<Command>().ok();
        let start = |up, secs, exec: Option<&str>| {
            Some(Command::Timer(TimerArg::Start {
                span: Some(TimerSpan { up, secs }),
                exec: exec.map(str::to_owned),
            }))
        };
        assert_eq!(
            timer("timer +10m ./script.sh"),
            start(true, 600, Some("./script.sh"))
        );
        assert_eq!(timer("timer -1h30m"), start(false, 5400, None));
        assert_eq!(
            timer("timer -90s make test"),
            start(false, 90, Some("make test"))
        );
        assert_eq!(timer("timer -5"), start(false, 300, None), "minutes alone");
        assert_eq!(
            timer("timer -1.5h"),
            start(false, 5400, None),
            "as every time is read"
        );
        assert_eq!(
            timer("timer -1.5"),
            start(false, 90, None),
            "minutes alone, whole or not"
        );
        assert_eq!(
            timer("timer"),
            Some(Command::Timer(TimerArg::Start {
                span: None,
                exec: None
            }))
        );
        assert_eq!(
            timer("timer cancel"),
            Some(Command::Timer(TimerArg::Cancel))
        );
        assert_eq!(timer("timer +10x"), None);
        assert_eq!(timer("timer -0m"), None);
        assert_eq!(
            Command::Timer(TimerArg::Start {
                span: Some(TimerSpan {
                    up: false,
                    secs: 5430
                }),
                exec: Some("./a.sh".into())
            })
            .to_string(),
            "timer -1h30m30s ./a.sh"
        );
    }

    #[test]
    fn a_pane_s_own_text_takes_the_rest_of_the_line_and_reads_back() {
        for (text, want) in [
            (
                "startup cd ~/src/app; npm run dev",
                Command::Startup(Some("cd ~/src/app; npm run dev".to_owned())),
            ),
            (
                "describe builds; then tests",
                Command::Describe(Some("builds; then tests".to_owned())),
            ),
            ("label a; b", Command::Label(Some("a; b".to_owned()))),
        ] {
            let read: Command = text.parse().unwrap_or(Command::Nop);
            assert_eq!(read, want, "{text}");
            let again: Command = read.to_string().parse().unwrap_or(Command::Nop);
            assert_eq!(again, want, "{read} reads back");
        }
        // Led by one in a chain, it reads back as that chain.
        let chain = Command::Chain(vec![
            Command::Startup(Some("make; make test".to_owned())),
            Command::Kill,
        ]);
        let again: Command = chain.to_string().parse().unwrap_or(Command::Nop);
        assert_eq!(again, chain, "{chain}");
    }

    #[test]
    fn only_one_pair_of_quotes_around_the_whole_comes_off() {
        assert_eq!(unquoted("\"a b\""), "a b");
        assert_eq!(unquoted("\"a\" \"b\""), "\"a\" \"b\"");
        assert_eq!(unquoted("\"my \"big\" one\""), "\"my \"big\" one\"");
        assert_eq!(unquoted("\"say \\\"hi\\\"\""), "say \\\"hi\\\"");
        let label: Command = "label \"x\" and \"y\"".parse().unwrap_or(Command::Nop);
        assert_eq!(label, Command::Label(Some("\"x\" and \"y\"".to_owned())));
    }

    #[test]
    fn a_command_written_out_reads_back_as_itself() {
        for text in [
            "timer -5m \"make; make test\"",
            "timer \"cancel\"",
            "timer \"+5m\"",
            "mode \"a;b\"",
            "vs; label code",
            "sp; vs",
            // A text argument: one pair of quotes off as read, put back
            // as written when it would not read back bare.
            "rename workspace to \"a;b\"",
            "rename workspace to \" a \"",
            "rename workspace to \"a\" \"b\"",
            "label \"a;b\"",
            "label \"x\" and \"y\"",
            "open \"chat\"",
            // Quotes inside: words quoted each, kept whole as written.
            "rename workspace to \"my \"big\" one\"",
            "label a\";b",
            "rename workspace to 5\";x",
            "timer \"\"x\"\"",
            "timer +5m \"say \\\"hi\\\"; done\"",
        ] {
            let command: Command = text.parse().unwrap_or(Command::Nop);
            assert_ne!(command, Command::Nop, "{text}");
            assert_eq!(
                command.to_string().parse::<Command>().as_ref(),
                Ok(&command),
                "{text} written {command}"
            );
        }
    }

    /// One of every command, by its canonical text.
    const CANONICAL: &[&str] = &[
        "notify info build done",
        "notify error deploy failed; rolled back",
        "notices",
        "notices clear",
        "notices go 3",
        "timer",
        "timer cancel",
        "timer -10m",
        "timer +1h5s ./script.sh",
        "focus left",
        "focus right",
        "focus up",
        "focus down",
        "focus back",
        "focus forward",
        "focus parent",
        "focus child",
        "focus mode_toggle",
        "focus next",
        "focus prev",
        "focus pane next",
        "focus pane prev",
        "focus sibling next",
        "focus floating",
        "focus tiling",
        "focus predicted",
        "move left",
        "move down",
        "move container to workspace 3",
        "workspace 10",
        "workspace back_and_forth",
        "workspace predicted",
        "rename workspace to news desk",
        "split h",
        "split v",
        "layout default",
        "layout toggle split",
        "layout splith",
        "layout splitv",
        "layout tabbed",
        "layout tabbed v",
        "layout tabbed bottom",
        "layout tabbed right",
        "layout stacking",
        "layout carousel",
        "kill",
        "resize grow width",
        "resize shrink height",
        "resize even",
        "floating toggle",
        "floating back",
        "fullscreen toggle",
        "mode resize",
        "open",
        "open table",
        "open relation:works for",
        "collapse",
        "expand",
        "fold toggle",
        "collapse all",
        "expand all",
        "undo",
        "restore",
        "label",
        "label the wire",
        "describe",
        "describe the build's logs",
        "startup",
        "startup ~/bin/dev.sh",
        "picker start",
        "picker open",
        "picker launch",
        "picker commands",
        "map",
        "explore",
        "settings",
        "set",
        "set hints on",
        "set editor code --wait",
        "explode",
        "implode",
        "explode toggle",
        "help",
        "tour",
        "tour stop",
        "stats",
        "metrics",
        "monitor",
        "lock",
        "menu",
        "menu workspace",
        "close workspace",
        "tab next",
        "tab previous",
        "statusbar",
        "errors next",
        "errors previous",
        "errors clear",
        "watch off",
        "watch ERROR",
        "matches next",
        "matches previous",
        "rank more",
        "rank less",
        "rank more session",
        "rank less session",
        "leader",
        "cmdline",
        "pane-cmdline",
        "mode --once open",
        "pass",
        "exit",
        "nop",
    ];

    #[test]
    fn a_bang_line_is_the_shell_s_to_its_end() {
        let read = |text: &str| text.parse::<Command>().ok();
        let host = |said: &str| Some(Command::Host(said.to_owned()));
        assert_eq!(read("!make; exit"), host("exec make; exit"));
        assert_eq!(read("!cd /tmp; ls"), host("exec cd /tmp; ls"));
        assert_eq!(read("  !make"), host("exec make"));
        assert_eq!(parts("!make; exit"), vec!["!make; exit"]);
        // Read back as typed, never as a chain.
        for typed in ["!make; exit", "!make", "!make ;", "! 0 ; ;"] {
            let command = read(typed).unwrap_or(Command::Nop);
            assert_eq!(again(&command), command, "{typed}");
        }
        // A chain's part ending in a backslash: never one with the next.
        for typed in [r"exec \ ; q", r"open \ ; kill", r"kill; notify a\ ; kill"] {
            let command = read(typed).unwrap_or(Command::Nop);
            assert!(matches!(command, Command::Chain(_)), "{typed}: {command:?}");
            assert_eq!(again(&command), command, "{typed}");
        }
    }

    #[test]
    fn a_double_quote_s_escape_keeps_its_semicolon_and_single_quotes_keep_none() {
        let read = |text: &str| text.parse::<Command>().ok();
        let host = |said: &str| Some(Command::Host(said.to_owned()));
        // i3's: `\"` in a string is a quote of the string's.
        assert_eq!(
            read(r#"exec "sh -c \"echo a; echo b\"""#),
            host(r#"exec "sh -c \"echo a; echo b\"""#)
        );
        // Never a string closed early that lets a `kill` out.
        assert_eq!(
            read(r#"exec sh -c "echo \" ; kill ; exec echo \"""#),
            host(r#"exec sh -c "echo \" ; kill ; exec echo \"""#)
        );
        assert_eq!(read(r#"exec sh -c "a; b""#), host(r#"exec sh -c "a; b""#));
        // Single quotes keep no `;`, as in i3: cut.
        assert_eq!(
            parts("exec sh -c 'a; kill'"),
            vec!["exec sh -c 'a", "kill'"]
        );
        // `\"` outside a string opens none; `\;` is no cut.
        assert_eq!(
            parts(r#"exec echo \"; kill"#),
            vec![r#"exec echo \""#, "kill"]
        );
        assert_eq!(
            parts(r"exec find . -exec rm {} \; ; kill"),
            vec![r"exec find . -exec rm {} \;", "kill"]
        );
        // The cut and the comments read double quotes alike: the line,
        // its comment off, and its parts.
        for (line, uncommented, cut) in [
            (
                r#"exec echo "a \" ; # b" ; kill"#,
                r#"exec echo "a \" ; # b" ; kill"#,
                vec![r#"exec echo "a \" ; # b""#, "kill"],
            ),
            (
                r#"exec echo \" ; # b"#,
                r#"exec echo \" ;"#,
                vec![r#"exec echo \""#, "# b"],
            ),
            (
                r#"exec echo "a \\" ; # b"#,
                r#"exec echo "a \\" ;"#,
                vec![r#"exec echo "a \\""#, "# b"],
            ),
        ] {
            assert_eq!(crate::config::uncommented(line), uncommented, "{line}");
            assert_eq!(parts(line), cut, "{line}");
        }
    }

    #[test]
    fn a_command_s_text_reads_back_as_the_same_command() {
        for text in CANONICAL {
            let command: Result<Command, _> = text.parse();
            assert_eq!(
                command.map(|command| command.to_string()),
                Ok((*text).to_owned())
            );
        }
    }

    #[test]
    fn i3_s_other_spellings_are_read() {
        for (text, canonical) in [
            (
                "move container to workspace number 2",
                "move container to workspace 2",
            ),
            ("workspace number 4", "workspace 4"),
            ("split horizontal", "split h"),
            ("split vertical", "split v"),
            ("fullscreen", "fullscreen toggle"),
            ("mode \"resize\"", "mode resize"),
            ("  focus   left ", "focus left"),
            ("picker", "picker launch"),
            ("quit", "kill"),
            ("qa", "exit"),
            ("vs", "split h; open"),
            ("sp", "split v; open"),
            ("bn", "focus pane next"),
            ("tabn", "workspace next"),
            ("tabnew", "workspace new"),
            ("h", "help"),
        ] {
            let command: Result<Command, _> = text.parse();
            assert_eq!(
                command.map(|command| command.to_string()),
                Ok(canonical.to_owned())
            );
        }
    }

    #[test]
    fn text_that_is_no_command_is_refused_by_what_was_typed() {
        for text in [
            "",
            "focus",
            "focus sideways",
            "workspace 0",
            "workspace x",
            "move",
            "frobnicate",
        ] {
            assert_eq!(text.parse::<Command>(), Err(CommandError(text.to_owned())));
        }
    }

    #[test]
    fn commands_chain_as_i3_chains_them() {
        let chained: Command = "layout tabbed; mode \"default\""
            .parse()
            .unwrap_or(Command::Nop);
        assert_eq!(
            chained,
            Command::Chain(vec![
                Command::Layout(LayoutArg::Set(Layout::TabbedH)),
                Command::Mode("default".into()),
            ])
        );
        assert_eq!(chained.to_string(), "layout tabbed; mode default");
        assert_eq!(chained.to_string().parse::<Command>().ok(), Some(chained));
        // One part alone is that command; empty parts are nothing.
        assert_eq!("kill;".parse::<Command>().ok(), Some(Command::Kill));
        // Every part must be a command.
        assert!("kill; frobnicate".parse::<Command>().is_err());
        // A `;` in quotes, or in a pane's line, is the command's own.
        assert_eq!(
            "exec \"make; make install\"; mode default"
                .parse::<Command>()
                .ok(),
            Some(Command::Chain(vec![
                Command::Host("exec \"make; make install\"".into()),
                Command::Mode("default".into()),
            ]))
        );
        assert_eq!(
            "pane echo a; echo b".parse::<Command>().ok(),
            Some(Command::Pane("echo a; echo b".into()))
        );
        assert_eq!(
            "exec htop".parse::<Command>().ok(),
            Some(Command::Host("exec htop".into()))
        );
        assert_eq!(
            "!make test".parse::<Command>().ok(),
            Some(Command::Host("exec make test".into()))
        );
    }
}
