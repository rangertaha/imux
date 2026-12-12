//! The boundary between ctm and its host: the [`Component`].
//!
//! ctm places panes; what a pane shows is a component the host registers
//! ([`Components`]). ctm asks a component for its title, hands it the
//! area to draw in, reads the keys that are not a tree command's through
//! the modes it declares ([`Component::keymaps`]) and hands it the
//! actions they name ([`Component::act`]), and keeps what it saves with
//! the layout. A component knows nothing of the tree.

use crate::app::{App, NoApp};
use std::borrow::Cow;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use crate::keymap::{Act, Keymaps};

use crate::model::{LevelStats, PREDICT, Table};
use crate::tree::PaneId;

/// The name of the one component ctm ships: the model's figures, which
/// the `stats` command opens in a floating pane. A host's registry does
/// not offer it.
pub const STATS: &str = "stats";

/// The name ctm's own metrics component is made by: the `metrics`
/// command opens it floating, and debug builds record while it is open.
pub const METRICS: &str = "metrics";

/// What a component did with a key.
pub enum Outcome<A: App = NoApp> {
    /// It took the key.
    Handled,
    /// The key means nothing to it.
    Ignored,
    /// It asks for one of ctm's commands to be run.
    Run(crate::Command),
    /// It asks for `text` to be put on the system clipboard
    /// ([`crate::Effect::Copy`]).
    Copy(String),
    /// It asks for `url` to be opened in the system's browser
    /// ([`crate::Effect::Browse`]).
    Browse(String),
    /// It asks for a pane of `component`, made from `saved`, to open (a
    /// table popped out, a chart's series).
    Open {
        /// The component's name.
        component: String,
        /// What it is made from.
        saved: serde_json::Value,
        /// Whether it is typed into (an editor): opened in INPUT, as
        /// [`Components::typed_in`] makes a component.
        typed: bool,
    },
    /// It asks for one of the host's commands, as a line the command line
    /// would hand it ([`crate::Effect::Host`]).
    Host(String),
    /// It asks the application for something of its own, typed
    /// ([`crate::Effect::Send`]).
    Send(A::Msg),
    /// It asks for a chooser over `source`: ctm draws it, takes its keys,
    /// and runs the command a pick comes to.
    Choose(Box<dyn ChooserSource<A>>),
    /// It asks to show `group`, of `key` (a row), beside its pane: one of
    /// that key already open takes the focus; else it opens, the first to
    /// the pane's right, each after under the last, the focus staying.
    Beside {
        /// What to show: a pane, or panes in splits and tabs.
        group: Panes,
        /// What it is of: a row's key.
        key: String,
    },
    /// It asks to close the group of `key` it showed beside its pane.
    CloseBeside {
        /// What it is of: a row's key.
        key: String,
    },
    /// It asks for the command line, `text` typed in it already, on its
    /// pane's last row rather than the status line: the same command line
    /// (`:`), its completions, history and way of running a line, drawn
    /// where the pane takes its typing (an input box of its own).
    CommandLine(String),
}

impl<A: App> std::fmt::Debug for Outcome<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Handled => f.write_str("Handled"),
            Self::Ignored => f.write_str("Ignored"),
            Self::Run(command) => f.debug_tuple("Run").field(command).finish(),
            Self::Copy(text) => f.debug_tuple("Copy").field(text).finish(),
            Self::Browse(url) => f.debug_tuple("Browse").field(url).finish(),
            Self::Open { component, .. } => f
                .debug_struct("Open")
                .field("component", component)
                .finish_non_exhaustive(),
            Self::Host(text) => f.debug_tuple("Host").field(text).finish(),
            Self::Send(msg) => f.debug_tuple("Send").field(msg).finish(),
            Self::Choose(source) => f.debug_tuple("Choose").field(&source.title()).finish(),
            Self::Beside { key, .. } => f
                .debug_struct("Beside")
                .field("key", key)
                .finish_non_exhaustive(),
            Self::CloseBeside { key } => f.debug_struct("CloseBeside").field("key", key).finish(),
            Self::CommandLine(text) => f.debug_tuple("CommandLine").field(text).finish(),
        }
    }
}

/// Panes to open together, in the shape they are laid out in: what
/// [`Outcome::Beside`] shows. The first pane is the group's head: closing
/// it closes the group.
#[derive(Debug, Clone, PartialEq)]
pub enum Panes {
    /// A pane of component `name`, made from `saved`.
    Pane {
        /// The component's name.
        name: String,
        /// What it is made from.
        saved: serde_json::Value,
    },
    /// Parts side by side (`vertical`: one above another), each with its
    /// share.
    Split {
        /// Whether the parts stack one above another.
        vertical: bool,
        /// The parts and their shares.
        parts: Vec<(f32, Panes)>,
    },
    /// Parts as tabs along the top, the first showing.
    TabbedH(Vec<Panes>),
    /// Its group locked: it moves and closes as one, its inside kept.
    Locked(Box<Self>),
}

impl Panes {
    /// This group, locked.
    #[must_use]
    pub fn locked(self) -> Self {
        Self::Locked(Box::new(self))
    }

    /// A group of one pane.
    #[must_use]
    pub fn pane(name: &str, saved: serde_json::Value) -> Self {
        Self::Pane {
            name: name.to_owned(),
            saved,
        }
    }
}

/// What is under a component's cursor, as the host knows things: its
/// kind (`entity`, `story`, `topic`), its key and its name. Actions on
/// it (open, target, copy) are the host's, the same whichever component
/// it is under; ctm asks for it to say what is focused and, later, for
/// the mouse and a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    /// What kind of thing it is.
    pub kind: String,
    /// Its key.
    pub key: String,
    /// Its name, as shown.
    pub name: String,
}

/// An item a component adds to its pane's menu: what it says, its key,
/// and the action it runs (as its key would).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    /// What it says.
    pub label: String,
    /// Its key, as shown.
    pub key: String,
    /// The action it runs: the component's own, or, after a `:`, one of
    /// ctm's commands as the command line takes it (`:host detach`), its
    /// key then the one bound to it when `key` is empty.
    pub action: String,
}

/// What a row's note says of it, in the theme's colours: nothing more
/// (dim), well (`ok`), a warning, or trouble (`danger`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tone {
    /// Said as any note is: dim.
    #[default]
    Plain,
    /// Well: running, done (the theme's `ok`, green).
    Ok,
    /// On its way, or worth a look (`warning`).
    Warning,
    /// Stopped, failed (`danger`, red).
    Danger,
}

/// One row of a chooser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What a pick hands back.
    pub id: String,
    /// What it shows.
    pub label: String,
    /// A note at its right: a type, a country, the alias matched.
    pub note: String,
    /// Whether it is picked now (a list field's current values).
    pub ticked: bool,
    /// The note's colour: [`Tone::Plain`] for most.
    pub tone: Tone,
    /// A chip before the label, a word on its tone's colour (a state:
    /// `running`); a row with one has its note drawn as a status bar.
    /// Empty for most.
    pub chip: String,
}

/// How far a pane's program has got, as it says (OSC 9;4, as Windows
/// Terminal and `ConEmu` take it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// So many percent.
    Percent(u8),
    /// Busy, how far not known.
    Busy,
    /// Stopped by an error, at so many percent.
    Error(u8),
    /// Paused, at so many percent.
    Paused(u8),
}

impl Progress {
    /// As a title shows it: `42%`, `…`, `✗42%`, `‖42%`.
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::Percent(p) => format!("{p}%"),
            Self::Busy => "…".to_owned(),
            Self::Error(p) => format!("✗{p}%"),
            Self::Paused(p) => format!("‖{p}%"),
        }
    }
}

/// What a chooser shows and what a pick does: a component's.
pub trait ChooserSource<A: App = NoApp> {
    /// The chooser's title.
    fn title(&self) -> String;

    /// What its typed lines and picks are kept under (Ctrl+Up's history,
    /// the rows picked first): a name that stays, whatever its title says
    /// now. Its title by default.
    fn key(&self) -> String {
        self.title()
    }

    /// The rows for `text`, as typed so far: a source that searches something
    /// slow answers from what it has, its search running on its own, and is
    /// asked again at each key and draw.
    fn rows(&mut self, text: &str) -> Vec<Choice>;

    /// Whether it picks several: Tab ticks, Enter takes the ticked.
    fn several(&self) -> bool {
        false
    }

    /// What picking `ids` comes to, as a component's key would:
    /// [`Outcome::Handled`] when nothing more.
    fn pick(&mut self, ids: Vec<String>) -> Outcome<A>;

    /// Whether, where it picks several, Enter with none ticked picks the
    /// row it is on (rather than none).
    fn row_when_none_ticked(&self) -> bool {
        false
    }

    /// Alt+Enter: what adding `text` comes to (a new entity named by it):
    /// [`Outcome::Handled`] by default, nothing more.
    fn create(&mut self, text: &str) -> Outcome<A> {
        let _ = text;
        Outcome::Handled
    }

    /// Whether its rows would differ now with no key (a search answered,
    /// a wait for typing to pause ended): the chooser draws again.
    fn stale(&self) -> bool {
        false
    }

    /// The cell it belongs to, on the screen as last drawn: shown as a
    /// small dropdown there (typed in the cell, the list under it)
    /// rather than over the tiling. None by default: centred.
    fn anchor(&self) -> Option<ratatui::layout::Rect> {
        None
    }

    /// What the row `id` holds, at more length: lines a preview shows
    /// beside the list (as Telescope's). None by default. A line
    /// beginning `▶ ` is the row's own, highlighted.
    fn preview(&mut self, id: &str) -> Vec<String> {
        let _ = id;
        Vec::new()
    }

    /// The pane the row `id` is, by number, when it is one: the preview
    /// shows the pane itself as it draws, its colours and all, rather
    /// than [`Self::preview`]'s lines. None by default.
    fn preview_pane(&mut self, id: &str) -> Option<u32> {
        let _ = id;
        None
    }

    /// The preview's title.
    fn preview_title(&self) -> String {
        "Preview".to_owned()
    }

    /// Its tabs (search.nvim's: `Files | Grep | Commits`), each a search
    /// of its own, Tab and Shift+Tab going between them: none by default.
    fn tabs(&self) -> Vec<String> {
        Vec::new()
    }

    /// Tab `tab` (of [`Self::tabs`]) is the one searched now.
    fn set_tab(&mut self, tab: usize) {
        let _ = tab;
    }

    /// How many rows there are to find, for `found / of`: none, the
    /// count found alone.
    fn total(&mut self) -> Option<usize> {
        None
    }

    /// Whether it can add one named by what is typed: the dropdown's last
    /// row offers it (`+ add …`), as Alt+Enter does.
    fn can_create(&self) -> bool {
        false
    }

    /// Ctrl+t: what "more" comes to (every match as a table):
    /// [`Outcome::Handled`] by default, nothing more.
    fn more(&mut self, text: &str) -> Outcome<A> {
        let _ = text;
        Outcome::Handled
    }
}

/// What a component is told about its pane when it is drawn.
#[derive(Debug, Clone, Copy)]
pub struct PaneView<'a> {
    /// The pane.
    pub id: PaneId,
    /// The pane's name: its label, or the component's title and the
    /// pane's number.
    pub name: &'a str,
    /// Whether the pane has the focus.
    pub focused: bool,
    /// The pane's own model: what the component has reported.
    pub model: &'a Table,
    /// What every level of the session's model has learned, when a
    /// component that shows it is open.
    pub stats: &'a [LevelStats],
    /// The debug metrics, for the component that shows them.
    pub metrics: &'a crate::metrics::Book,
    /// Whether this drawing decides the pane's size: false where the pane
    /// shows in several views and another view sizes it (a terminal then
    /// draws at its size, cropped or padded, its program not resized).
    pub sizes: bool,
    /// Whether the pane shows line numbers (`numbers`): a component with
    /// lines (a terminal) numbers them, absolute on the cursor's row and
    /// relative on the others, as nvim's `number` with `relativenumber`.
    pub numbers: bool,
}

/// What a component is handed with an action: its pane, a line to say
/// something on, the pane's mode, and the pane's own model.
#[derive(Debug)]
pub struct PaneCtx<'a> {
    /// The pane.
    pub id: PaneId,
    /// The pane's name.
    pub name: &'a str,
    pub(crate) model: &'a mut Table,
    pub(crate) message: &'a mut Option<String>,
    pub(crate) mode: &'a mut String,
    /// Why what it was asked failed, when it did ([`Self::fail`]).
    pub(crate) failed: Option<String>,
}

impl PaneCtx<'_> {
    /// The pane's mode, by name.
    #[must_use]
    pub fn mode(&self) -> &str {
        self.mode
    }

    /// Puts the pane in mode `mode`, one of the component's: ctm shows
    /// it, and reads the next keys through its map.
    pub fn set_mode(&mut self, mode: &str) {
        mode.clone_into(self.mode);
    }

    /// Shows `text` on the command line.
    pub fn say(&mut self, text: impl Into<String>) {
        *self.message = Some(text.into());
    }

    /// Says why the command it runs failed (`no key C-1`): shown as
    /// [`Self::say`] shows it, and the command fails with it, as one of
    /// ctm's would (a call, `imux pane`, gets the error, not success).
    pub fn fail(&mut self, why: impl Into<String>) {
        let why = why.into();
        *self.message = Some(why.clone());
        self.failed = Some(why);
    }

    /// Reports a step to the pane's model: after `action`, the component
    /// is in `state` (a table: its row). A step taken to a predicted
    /// state ([`PREDICT`]) counts its action but is not learned from.
    pub fn observe(&mut self, state: &str, action: &str) {
        self.model.observe(state, Some(action), action != PREDICT);
    }

    /// The state most likely to follow the one the component is in, with
    /// its probability; none when nothing has followed it yet.
    #[must_use]
    pub fn predict(&self) -> Option<(String, f64)> {
        let at = self.model.at.as_deref()?;
        self.model.predict(at, |state| state != at)
    }

    /// The pane's model, to read.
    #[must_use]
    pub const fn model(&self) -> &Table {
        self.model
    }
}

/// How the mouse picks in a pane, besides a click ([`Component::select`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// The button held down and moved: from where it went down to here.
    Drag,
    /// A Shift+click: from the cursor to here.
    Extend,
    /// A Ctrl+click: this one in, or out.
    Toggle,
}

/// What a pane shows.
pub trait Component<A: App = NoApp> {
    /// Its title: with the pane's number, the pane's default name.
    fn title(&self) -> Cow<'_, str>;

    /// Draws into `area`, the inside of the pane.
    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>);

    /// The name of the program in its foreground now (a terminal's:
    /// `nvim` while the shell runs nvim): what `passthrough` matches.
    /// None for a pane that runs none.
    fn foreground(&self) -> Option<String> {
        None
    }

    /// Its modes and their keys, the first mode its default: what ctm
    /// reads the keys through, shows, and lists in help. None for a pane
    /// that takes no keys.
    fn keymaps(&self) -> Keymaps {
        Keymaps::default()
    }

    /// Does `act`, an action its keys named in the pane's mode (with its
    /// count, an operator's motion, a typed character).
    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let _ = (act, pane);
        Outcome::Ignored
    }

    /// What it reports of itself to a host's list of panes (a terminal:
    /// its program, whether it is busy, when it last wrote). None by
    /// default.
    fn report(&self) -> Option<serde_json::Value> {
        None
    }

    /// What it says about itself (its rows, whether it is live, a
    /// search's matches): a status bar ctm draws on the last line of its
    /// pane while the pane has the focus, and nowhere else. None by
    /// default: no bar.
    fn status(&self) -> Option<String> {
        None
    }

    /// Its main actions, by name, for its status bar's keys after those
    /// the model finds likely (`open`, `target`). None by default.
    fn hints(&self) -> Vec<String> {
        Vec::new()
    }

    /// What it adds to its pane's menu, beside its keys: groups, each a
    /// title (a subject's name) and its items. None by default.
    fn menu(&self) -> Vec<(String, Vec<MenuEntry>)> {
        Vec::new()
    }

    /// What is under its cursor ([`Subject`]): a row's thing, a field's
    /// relation. None by default.
    fn subject(&self) -> Option<Subject> {
        None
    }

    /// How many times what runs in it failed since it opened (a shell's
    /// commands that exited non-zero, a program that did): a count that
    /// only grows. ctm weighs the tree by it from where the person last
    /// cleared the pane (`errors clear`), and colours the containers and
    /// the workspace holding it. 0 by default.
    fn failures(&self) -> u64 {
        0
    }

    /// How many lines matching the watch (`:/ ERROR`, [`Self::watch`])
    /// it has shown since it opened: a count that only grows. ctm weighs
    /// the tree by it as by failures, from when the pane was last seen
    /// (focused) or cleared. 0 by default.
    fn matches(&self) -> u64 {
        0
    }

    /// How far what it runs has got, as the program says (OSC 9;4): its
    /// title and its workspace's number show it. None by default.
    fn progress(&self) -> Option<Progress> {
        None
    }

    /// How long the command it runs has been running, as its shell says
    /// (OSC 133;C, until 133;D): the bar shows the focused pane's
    /// before the clock. None by default.
    fn running(&self) -> Option<std::time::Duration> {
        None
    }

    /// The pattern to watch its output for from now on (a regular
    /// expression, smart case, as a search; the text itself when it is
    /// none), or none: nothing watched. Ignored by default.
    fn watch(&mut self, pattern: Option<&str>) {
        let _ = pattern;
    }

    /// What needs attention in it, while its pane is not focused: a badge
    /// on its title (`●4 ◆2`), and whether any of it is new, which puts a
    /// dot on its workspace's chip. None by default.
    fn badge(&self) -> Option<(String, bool)> {
        None
    }

    /// A word for the bar's right end while its pane has the focus: the
    /// state of the app the pane brings (`✎ WRITE`). None by default.
    fn bar_word(&self) -> Option<String> {
        None
    }

    /// The selection, given up to a pane of its own: the move keys ask it
    /// first, and with one, ctm opens the component it names, made from
    /// what it gives, toward the move's side, instead of moving the pane
    /// (a pop-out). None, the move moves, by default.
    fn take_selection(&mut self) -> Option<(String, serde_json::Value)> {
        None
    }

    /// Whether it is drawing a motion in steps (a jump sliding): the host
    /// draws again soon rather than at its idle pace while any pane is.
    fn animating(&self) -> bool {
        false
    }

    /// Whether it takes exactly its minimum height ([`Component::min_size`])
    /// where it is one of several one above another, its siblings the
    /// rest: a pane that grows and shrinks with what it holds. False by
    /// default: it shares by its weight.
    fn fits(&self) -> bool {
        false
    }

    /// The inside height a fitting pane ([`Component::fits`]) takes when
    /// there is room: what it holds (a detail's field lines). With less,
    /// it shrinks toward its minimum and scrolls. None: its minimum.
    fn wanted_height(&self) -> Option<u16> {
        None
    }

    /// Whether it has items the scope can be on, below the pane: fields,
    /// columns, tabs, parts. Its pane's scope starts on them; the focus keys
    /// (`$mod+h j k l`) go from item to item ([`Component::focus_item`]),
    /// the move keys (`$mod+Shift+h j k l`) move one ([`Component::move_item`]), `lock` locks one. False
    /// by default.
    fn has_items(&self) -> bool {
        false
    }

    /// Moves its cursor to the item that way: whether there was one (no:
    /// the focus goes on to the pane that way).
    fn focus_item(&mut self, direction: crate::tree::Direction) -> bool {
        let _ = direction;
        false
    }

    /// The focus came in from `from` (the side it came from): its cursor
    /// to the first item seen from there (the leftmost, from the left).
    fn enter_items(&mut self, from: crate::tree::Direction) {
        let _ = from;
    }

    /// Moves the item under its cursor that way, a locked item jumped
    /// over: whether it moved (a locked one, or one at its end, does not).
    fn move_item(&mut self, direction: crate::tree::Direction) -> bool {
        let _ = direction;
        false
    }

    /// Locks the item under its cursor, or unlocks it: whether it is
    /// locked now; none when it has no item there. A locked item stays
    /// where it is.
    fn lock_item(&mut self) -> Option<bool> {
        None
    }

    /// The item under its cursor, named for the scope line (`NATIONALITY`).
    fn item_name(&self) -> Option<String> {
        None
    }

    /// Whether its border names it ([`Component::title`]): false for a
    /// pane whose content names itself. Its mode, lock mark and badge
    /// show either way, and the bar and the lists name it still. True
    /// by default.
    fn named(&self) -> bool {
        true
    }

    /// What it counts, for the metrics: name and count (renders, cache
    /// hits, rows read, bytes). Asked while the debug metrics record and
    /// for a host's samples; keep it cheap. None by default.
    fn metrics(&self) -> Vec<(String, u64)> {
        Vec::new()
    }

    /// Whether it is still finding out if it has anything to show (its
    /// first answer on its way): a tab line with such a tab waits, drawn
    /// empty, so it shows once with the tabs that step aside left out.
    /// False by default.
    fn settling(&self) -> bool {
        false
    }

    /// Whether it has nothing to show and steps aside where it is one of
    /// several tabs: its tab is left out of the tab line and of `gt`
    /// `gT`, another showing in its place. False by default.
    fn hidden(&self) -> bool {
        false
    }

    /// Whether what it shows has changed since it last drew without a
    /// key (rows arrived, an answer came): the host draws again only then,
    /// or on a key, a step of a motion, or at its slowest pace. False by
    /// default: a component that changes by itself says so.
    fn stale(&self) -> bool {
        false
    }

    /// The smallest inside its pane can be, width by height: ctm never
    /// gives it less, and refuses a resize or a new pane that would. One
    /// cell by one line by default.
    fn min_size(&self) -> (u16, u16) {
        (1, 1)
    }

    /// The pane lost the focus: ctm has put it back in its default mode.
    /// A component keeps what it needs to resume (an edit's draft).
    fn focus_lost(&mut self) {}

    /// Takes a left click at `at`, inside its pane (its top-left is
    /// 0, 0), the pane focused already; `double`, a second on the same
    /// cell soon after. Ignored by default.
    fn click(
        &mut self,
        at: ratatui::layout::Position,
        double: bool,
        pane: &mut PaneCtx<'_>,
    ) -> Outcome<A> {
        let _ = (at, double, pane);
        Outcome::Ignored
    }

    /// How many columns at the left of `area` it draws as its own (line
    /// numbers), not its program's, drawn in `view`: a mouse there is
    /// ctm's, and a mouse past them reaches [`Component::mouse`] from
    /// its first column. A function of what it is handed, never of its
    /// last draw: a pane shown in two views has a margin in each. None
    /// by default.
    fn margin(&self, _area: Rect, _view: &PaneView<'_>) -> u16 {
        0
    }

    /// A key of everything it draws: while it is the same (and its
    /// pane's area, focus, name, mode and the theme are), the pane keeps
    /// the cells it drew last instead of drawing again. It must change
    /// with anything its drawing reads (its state, what it shows, the
    /// [`PaneView`] beyond its focus and name). None, the default: drawn
    /// every frame. A pane animating is drawn every frame anyway.
    fn drawn_key(&self) -> Option<u64> {
        None
    }

    /// Takes a pick of the mouse at `at`, inside its pane (its top-left
    /// 0, 0), the pane focused: a drag from where the button went down
    /// ([`Pick::Drag`], `at` kept to the pane's inside as the pane
    /// scrolls under it), a Shift+click ([`Pick::Extend`]) or a
    /// Ctrl+click ([`Pick::Toggle`]). Ignored by default.
    fn select(&mut self, at: Position, how: Pick, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let _ = (at, how, pane);
        Outcome::Ignored
    }

    /// The button let go after a press in its pane that ctm kept for
    /// picking (a drag's end, or a click's): where a component that copies
    /// what was dragged over copies it. Ignored by default.
    fn released(&mut self, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let _ = pane;
        Outcome::Ignored
    }

    /// Takes the mouse's wheel, turned over the pane: `down` is away
    /// from the person, `lines` how far. The pane need not be focused,
    /// and is not focused by it. Ignored unless the component scrolls.
    fn scroll(&mut self, down: bool, lines: usize, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let _ = (down, lines, pane);
        Outcome::Ignored
    }

    /// Its own commands, offered and run by the command line (`:`) while
    /// its pane has the focus, and by its pane's box (`pane-cmdline`):
    /// each its usage (`sort <field> [desc]`, the first word its name)
    /// and what it does. A command of ctm's of the same name is ctm's.
    /// None by default.
    fn commands(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// What can complete `line`, the box's text so far: whole lines to
    /// put in its place. By default its commands' names that begin with
    /// the line's first word; a component adds its arguments.
    fn complete(&self, line: &str) -> Vec<String> {
        let typed = line.trim_start();
        if typed.contains(' ') {
            return Vec::new();
        }
        self.commands()
            .into_iter()
            .filter_map(|(usage, _)| usage.split_whitespace().next().map(str::to_owned))
            .filter(|name| name.starts_with(typed))
            .collect()
    }

    /// Runs `line`, typed in its pane's command box. `Ignored` for a line
    /// it does not know, which ctm says.
    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let _ = (line, pane);
        Outcome::Ignored
    }

    /// Where its cursor is, for its status line's right end (`12:4`, a
    /// list's `3/40`, a terminal's in its scrollback). None by default.
    fn position(&self) -> Option<String> {
        None
    }

    /// Where its text is being typed, on the screen as it last drew: the
    /// terminal's cursor goes there, blinking, while its pane has the
    /// focus. None (no cursor shown) by default.
    fn cursor(&self) -> Option<ratatui::layout::Position> {
        None
    }

    /// Whether it takes every key as it is pressed, in the mode it is in
    /// now (a terminal): ctm then hands it each key that is not a `$mod`
    /// key ([`Component::key`]) before its own plain keys (`:`, Space,
    /// `?`, Esc) and before the mode's keymap. False by default.
    fn raw_keys(&self) -> bool {
        false
    }

    /// Whether text put back into it ([`Component::paste`]: a finder's
    /// pick, `input.replay`) goes in, whatever mode it is in now: a
    /// terminal in copy mode takes it, leaving copy mode as typing does.
    /// Said by what does something with a paste: false by default (the
    /// default `paste` drops it, so a put back would be lost unsaid).
    fn takes_paste(&self) -> bool {
        false
    }

    /// Takes `chord`, pressed while it takes raw keys
    /// ([`Component::raw_keys`]). Ignored by default.
    fn key(&mut self, chord: crate::keys::Chord, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let _ = (chord, pane);
        Outcome::Ignored
    }

    /// Takes text pasted while its pane has the focus and it takes raw
    /// keys, with its pane's context (a mode it leaves, as typing does,
    /// or a failure said). Ignored by default.
    fn paste(&mut self, text: &str, pane: &mut PaneCtx<'_>) {
        let _ = (text, pane);
    }

    /// Takes text the person pasted (their terminal's paste, not text a
    /// command, a script or a pick puts in): [`Self::paste`] by default;
    /// a component keeping what the person types tells the two apart here.
    fn person_pasted(&mut self, text: &str, pane: &mut PaneCtx<'_>) {
        self.paste(text, pane);
    }

    /// The directory it works in (a terminal's program's): where the
    /// explorer opens. None by default.
    fn cwd(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// The host its program is on when that is not this one (a terminal
    /// whose foreground program is `ssh web1`: `web1`): where the
    /// commands run from its pane go. None, here, by default.
    fn host(&self) -> Option<String> {
        None
    }

    /// How to reach [`Component::host`] again, as a command line to run
    /// a command after (`ssh -p 2222 me@web1`): the program's own user,
    /// port and options. None, here, by default.
    fn remote(&self) -> Option<Vec<String>> {
        None
    }

    /// Takes `mouse` inside its focused pane, its column and row from the
    /// pane's inside top-left, before ctm: whether it took it (a terminal
    /// whose program asked for the mouse). Not asked with Shift held,
    /// which keeps the mouse ctm's. False by default.
    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        let _ = mouse;
        false
    }

    /// What it shows, as plain text, a line a row: for a program reading
    /// the pane (a script, an agent). With `scrollback`, up to as many
    /// lines from before the screen come first. None by default.
    fn text(&self, scrollback: usize) -> Option<String> {
        let _ = scrollback;
        None
    }

    /// The text of its rows `from` up to (not with) `to`, each counted
    /// from the first row it ever showed (a terminal's lines as they
    /// scroll on), and how many of them it no longer keeps (scrolled out
    /// of its scrollback): for a program reading one command's output.
    /// With `last_cols`, only as many columns of the last row. None by
    /// default.
    fn text_rows(&self, from: u64, to: u64, last_cols: Option<u16>) -> Option<(String, u64)> {
        let _ = (from, to, last_cols);
        None
    }

    /// A key of its [`Self::text`]: while it is the same, the text is,
    /// so what was made from it (a finder's lines) is kept instead of
    /// read again. It must change with anything the text reads. None,
    /// the default: read each time.
    fn text_key(&self) -> Option<u64> {
        None
    }

    /// Whether what it shows has ended (its process exited): ctm closes
    /// its pane at the next [`crate::Manager::reap`]. False by default.
    fn ended(&self) -> bool {
        false
    }

    /// What its marks mean (a glyph, what it says: `●`, new since seen),
    /// for help's and the leader's Marks tab. None by default.
    fn legend(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The value under its cursor, as text, for `Ctrl+r` in its command
    /// box. None by default.
    fn cursor_value(&self) -> Option<String> {
        None
    }

    /// Its own state, kept with the layout and handed back to
    /// [`Components::create`] when the layout is restored.
    fn save(&self) -> serde_json::Value {
        serde_json::Value::Null
    }

    /// Runs its pane's startup script (`startup`), `script`: a bash
    /// script's path, or a line of commands. Asked when the pane loads
    /// (its session or a layout bringing it back). Whether it ran: a
    /// component with nothing to run a script in (the default) says no.
    fn start(&mut self, script: &str) -> bool {
        let _ = script;
        false
    }
}

/// One tab of the picker after Open: a group of the host's components,
/// or ctm's own commands, where the host puts them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Group {
    /// Components, to open in a new pane.
    Components {
        /// The tab's title: `Entities`.
        title: String,
        /// The components in it, by name, in the order shown.
        names: Vec<String>,
    },
    /// The commands of ctm itself, to run. Last when the host leaves it out.
    Commands,
}

impl Group {
    /// Its name in a command (`picker entities`): the title, lowercased;
    /// `commands`.
    #[must_use]
    pub fn word(&self) -> String {
        match self {
            Self::Components { title, .. } => title.to_lowercase(),
            Self::Commands => "commands".to_owned(),
        }
    }
}

/// The pane a status-line segment is asked for.
#[derive(Debug, Clone, Copy)]
pub struct SegmentPane<'a> {
    /// The pane.
    pub id: PaneId,
    /// Its title.
    pub title: &'a str,
    /// Its component's name (`terminal`, `list`).
    pub component: &'a str,
    /// Its directory, when it has one.
    pub cwd: Option<&'a std::path::Path>,
    /// Whether it has the focus.
    pub focused: bool,
}

/// The host's registry of components.
pub trait Components<A: App = NoApp> {
    /// The names of the components it can make.
    fn names(&self) -> Vec<String>;

    /// The picker's tabs after Open, in order: the components in groups,
    /// and ctm's commands where the host puts them (last, when left
    /// out). One group, `Launch`, of every component, then the commands,
    /// unless the host says otherwise. A component in no group is in
    /// none of the picker's tabs.
    fn groups(&self) -> Vec<Group> {
        vec![
            Group::Components {
                title: "Launch".to_owned(),
                names: self.names(),
            },
            Group::Commands,
        ]
    }

    /// The component a new pane holds when none is named.
    fn default_name(&self) -> String;

    /// What `open NAME` opens when `NAME` is another way of opening a
    /// component, not a component's own name: the component, and what it
    /// is made from (`open iterm`: a terminal, `{"kind": "iterm"}`). The
    /// pane is the component's, as any other of it. None by default.
    fn variant(&self, name: &str) -> Option<(String, serde_json::Value)> {
        let _ = name;
        None
    }

    /// The first words of the host's own commands (`set`, `layout save`):
    /// the command line hands a line starting with one, word for word, to
    /// the host ([`crate::Effect::Host`]). None by default.
    fn commands(&self) -> Vec<String> {
        Vec::new()
    }

    /// What the host's command `name` does, in a few words: the command
    /// line's menu shows it beside the name. None by default.
    fn command_about(&self, _name: &str) -> Option<String> {
        None
    }

    /// What the host completes typed `line` to, beyond the commands'
    /// names: whole lines to put in its place, each with a note (a
    /// command's arguments: `trigger deploy env=`). None by default.
    fn complete(&self, _line: &str) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Commands the host takes that are no person's to type (a script's
    /// bound key's line): run as its own are, never offered.
    fn hidden_commands(&self) -> Vec<String> {
        Vec::new()
    }

    /// The host's commands that take text (`msg NAME TEXT`, `note
    /// TITLE`): each takes the rest of its line, `;`s and all, as ctm's
    /// own `notify` does; any other command ends at a `;` (i3's chain).
    fn text_commands(&self) -> Vec<String> {
        Vec::new()
    }

    /// Whether host command `line` leaves the session as ctm's `exit`
    /// does (imux's `detach`): its key is the way out of any overlay.
    fn leaves(&self, line: &str) -> bool {
        let _ = line;
        false
    }

    /// The text of status-line segment `name`, one the config names that
    /// is none of ctm's (`statusline mode clock | position`), for `pane`:
    /// what a host or its plugins show there. None by default: nothing.
    fn segment(&self, name: &str, pane: &SegmentPane<'_>) -> Option<String> {
        let _ = (name, pane);
        None
    }

    /// The name the menu goes by at the bar's left end, where a click
    /// opens it: `MENU` by default (imux's: `M`).
    fn menu_name(&self) -> String {
        "MENU".to_owned()
    }

    /// What the host adds to the workspace menu, after WORKSPACES and
    /// MODES: groups, each a title and its items (`SESSION`: detach,
    /// end it). None by default.
    fn menu(&self) -> Vec<(String, Vec<MenuEntry>)> {
        Vec::new()
    }

    /// The title of component `name`, without making one.
    fn title(&self, name: &str) -> Option<String>;

    /// What component `name` is, in a few words, for the picker. None by
    /// default.
    fn describe(&self, name: &str) -> Option<String> {
        let _ = name;
        None
    }

    /// Whether a session holds one component `name` at most: opening it
    /// again goes to the one open. False by default.
    fn single(&self, name: &str) -> bool {
        let _ = name;
        false
    }

    /// Whether component `name` is typed into: opened or gone to, it is
    /// in INPUT. False by default.
    fn typed_in(&self, name: &str) -> bool {
        let _ = name;
        false
    }

    /// Makes component `name`, from `saved` when a layout is restored.
    /// None when it has no such component.
    fn create(
        &mut self,
        name: &str,
        saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component<A>>>;

    /// The person's likely next actions (commands as the command line
    /// writes them: `open`, `workspace new`), the likeliest first with
    /// its chance: told once while they pause after an action, and only
    /// when the operator's model has been right often enough
    /// (`speculate off` never). The host may do the work one needs
    /// early, if it is cheap and thrown away unused: nothing by default.
    fn speculate(&mut self, guesses: &[(String, f64)]) {
        let _ = guesses;
    }

    /// As time passes: work done early and still unused is let go when
    /// it is old. Called each tick: cheap.
    fn settle(&mut self) {}
}
