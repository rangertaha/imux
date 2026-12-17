//! The [`Manager`]: ctm as its host holds it.
//!
//! An Elm-style core. The host owns the terminal and the loop; it hands
//! each event to [`Manager::update`], runs the [`Effect`]s that come
//! back, and draws with `view`. Nothing here blocks, reads a file or
//! knows the time.
//!
//! A key is read in this order:
//!
//! 1. `$mod` is resolved: Alt held, or the prefix chord pressed before.
//! 2. A `$mod` key is the mode's own binding of it, else the `$mod`
//!    layer's (COMMAND's `$mod` keys, i3's, from any mode). In INPUT, a
//!    program given `$mod` keys (`passthrough`) has them first, and a
//!    `$mod` key bound in neither is the program's.
//! 3. In INPUT, every other key goes to the focused pane: a terminal's
//!    program types it.
//! 4. In COMMAND (the default mode), a container's own key (the arrows in
//!    tabs), then a bound key runs its command, unless the focused pane
//!    takes text or binds a key starting with it itself.
//! 5. In VISUAL with the pane in a mode not its first (a terminal's
//!    scrollback), the pane's keys first; then the mode's. In any other
//!    mode the mode's keys; one not bound says so and does nothing.
//! 6. Every other key goes to the component of the focused pane, as an
//!    action of its keymap (a terminal in COMMAND types nothing); with a
//!    container focused, the pane last focused inside it.
//!
//! While an overlay is open (the picker, the command line, the leader's
//! panel, settings, help, the map) it is handed every key instead, but
//! the `$mod` key bound to `exit`, which leaves from anywhere.
//!
//! After every key the model counts the step, and the tree is tidied.

mod channels;
mod layouts;
mod messages;
mod notices;
mod operator;
mod panes;
mod predict;
mod register;
mod run;
mod usage;
mod view;
mod weights;

pub use channels::{ChannelLook, MOST_CHANNELS};
pub use notices::Notice;
pub(crate) use usage::LITTLE;
pub use view::View;
pub(crate) use weights::FULL;
pub use weights::Signal;

use std::collections::{BTreeMap, HashMap};

use ratatui::crossterm::event::{KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::app::{App, NoApp};
use crate::chrome::{Flow, Overlay, bar};
use crate::command::{Command, FocusArg};
use crate::component::{Component, Components, Group, Outcome, PaneCtx, Panes, Pick, STATS};
use crate::components::stats::Stats;
use crate::config::{Config, DEFAULT_MODE, INPUT_MODE, VISUAL_MODE};
use crate::input;
use crate::keymap::{Border, Keymaps, Reader, Step};
use crate::keys::{Chord, Key, ModKey};
use crate::model::{Model, Table};
use crate::ops::Shape;
use crate::scope::Focus;
use crate::state::{PaneState, State, StateError, VERSION};
use crate::theme::Theme;
use crate::tree::{NodeId, PaneId, Tree};

/// What the host hands to [`Manager::update`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// A key.
    Key(KeyEvent),
    /// The mouse: a left click focuses the pane under it, shows the tab
    /// under it, or goes to the workspace under it on the bar. While an
    /// overlay is open the mouse does nothing.
    Mouse(MouseEvent),
    /// Text pasted (bracketed paste): handed to the focused pane while it
    /// takes raw keys ([`crate::Component::paste`]).
    Paste(String),
}

/// What the last draw put where, for a click to land on.
#[derive(Debug, Clone, Default)]
pub(crate) struct Hits {
    /// Every target, in the order drawn: the last under a point is the
    /// one on top, and the one hit.
    targets: Vec<(Rect, Target)>,
    /// Each pane's inside, as drawn: where a click in it lands, the part
    /// of it its program shows (past its margin), and the cell of what
    /// its component drew that shows at its corner (a place cropped and
    /// panned: not its first).
    insides: Vec<(PaneId, Rect, Rect, Position)>,
    /// Each pane's grip: its mode's letter, in its top left corner (else
    /// on the line beside it). A drag from it moves the pane; from the
    /// rest of its lines (its name too), it sizes it.
    grips: Vec<(PaneId, Rect)>,
}

impl Hits {
    /// Records pane `pane`'s grip, drawn in `area`.
    pub(crate) fn grip(&mut self, pane: PaneId, area: Rect) {
        if !area.is_empty() {
            self.grips.push((pane, area));
        }
    }

    /// The pane whose grip is at `at`: the last drawn, on top.
    pub(crate) fn grip_at(&self, at: Position) -> Option<PaneId> {
        self.grips
            .iter()
            .rev()
            .find(|(_, area)| area.contains(at))
            .map(|(pane, _)| *pane)
    }

    /// Pane `pane`'s whole place, lines and all, as drawn last.
    pub(crate) fn area_of(&self, pane: PaneId) -> Option<Rect> {
        self.targets
            .iter()
            .rev()
            .find(|(_, target)| *target == Target::Pane(pane))
            .map(|(area, _)| *area)
    }

    /// Records that `target` was drawn in `area`, over what came before.
    pub(crate) fn put(&mut self, area: Rect, target: Target) {
        self.targets.push((area, target));
    }

    /// Records that pane `pane`'s inside was drawn in `area`, its first
    /// `margin` columns its own ([`crate::Component::margin`]).
    pub(crate) fn inside(&mut self, pane: PaneId, area: Rect, margin: u16) {
        let margin = margin.min(area.width);
        let program = Rect::new(area.x + margin, area.y, area.width - margin, area.height);
        self.insides.push((pane, area, program, Position::ORIGIN));
    }

    /// Records that pane `pane`'s inside, last recorded, shows what its
    /// component drew from cell `from` (rows skipped, columns panned).
    pub(crate) fn cropped(&mut self, pane: PaneId, from: Position) {
        if let Some(inside) = self.insides.iter_mut().rev().find(|(id, ..)| *id == pane) {
            inside.3 = from;
        }
    }

    /// Screen point `at` as a cell of what pane `pane`'s component drew:
    /// the one way a click, a pick or the mouse reaches it, a cropped
    /// place's offset added. None outside its inside.
    pub(crate) fn cell_of(&self, pane: PaneId, at: Position) -> Option<Position> {
        let (_, inside, _, from) = self.insides.iter().rev().find(|(id, ..)| *id == pane)?;
        inside
            .contains(at)
            .then(|| Position::new(at.x - inside.x + from.x, at.y - inside.y + from.y))
    }

    /// Where pane `pane`'s cropped place starts in what its component
    /// drew: the origin for a place showing it whole.
    pub(crate) fn crop_of(&self, pane: PaneId) -> Position {
        self.insides
            .iter()
            .rev()
            .find(|(id, ..)| *id == pane)
            .map_or(Position::ORIGIN, |inside| inside.3)
    }

    /// Pane `pane`'s inside, as drawn.
    pub(crate) fn inside_of(&self, pane: PaneId) -> Option<Rect> {
        self.insides
            .iter()
            .rev()
            .find(|(id, ..)| *id == pane)
            .map(|(_, area, ..)| *area)
    }

    /// The part of pane `pane`'s inside its program shows, as drawn in
    /// this view: where a mouse reaches it.
    pub(crate) fn program_of(&self, pane: PaneId) -> Option<Rect> {
        self.insides
            .iter()
            .rev()
            .find(|(id, ..)| *id == pane)
            .map(|(_, _, program, _)| *program)
    }

    /// What is on top at `at`.
    pub(crate) fn at(&self, at: Position) -> Option<Target> {
        self.targets
            .iter()
            .rev()
            .find(|(area, _)| area.contains(at))
            .map(|(_, target)| *target)
    }
}

/// What a click or a turn of the wheel lands on: what the last draw put
/// there, on top of whatever else is under it. Every target goes
/// through [`Hits::put`] in the order drawn, the bar's right end and
/// the floating panes last, so a thing drawn over another is the one
/// hit: kept as a list per kind, a floating pane over a tabs' line and
/// the clock over a workspace's chip were each hit by what lay beneath.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// A workspace's chip on the bar.
    Workspace(u16),
    /// A tab or a stacked title: the node it shows.
    Tab(NodeId),
    /// A pane, tiled or floating.
    Pane(PaneId),
    /// The menu's name at the bar's left end: the menu.
    Menu,
    /// The notices' count on the bar: their list.
    Notices,
    /// An exploded container's outline: the container, selected.
    Group(NodeId),
    /// A row of the monitor: its pane, brought into view.
    Reach(PaneId),
    /// The monitor's box (its title, what no row covers): over the
    /// panes, so a press there is on neither their grips nor their lines.
    Monitor,
}

/// One tab of the picker after Open, as the host orders them: a group
/// of its components, or ctm's commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ComponentGroup {
    /// A group of components.
    Components {
        /// The group's word in a command.
        word: String,
        /// The group's title, on its tab.
        title: String,
        /// Its components.
        members: Vec<ComponentEntry>,
    },
    /// The commands of ctm itself.
    Commands,
}

/// One component, as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComponentEntry {
    /// Its name.
    pub(crate) name: String,
    /// Its title.
    pub(crate) title: String,
    /// Whether it is the one a new pane holds when none is named.
    pub(crate) default: bool,
    /// What it is, in a few words, as the host says.
    pub(crate) about: Option<String>,
}

/// What [`Manager::update`] asks the host to do.
#[non_exhaustive]
pub enum Effect<A: App = NoApp> {
    /// The session changed: write [`Manager::state`] to the state file,
    /// debounced.
    Save,
    /// The person asked to leave.
    Exit,
    /// A component asked for one of the host's commands: the host's to
    /// run.
    Host(String),
    /// A component asked for `text` on the system clipboard: the host
    /// writes it (OSC 52, or the platform's clipboard).
    Copy(String),
    /// A component asked for `url` in the system's browser: the runner
    /// opens it.
    Browse(String),
    /// A component asked the application for something of its own.
    Send(A::Msg),
}

impl<A: App> std::fmt::Debug for Effect<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Save => f.write_str("Save"),
            Self::Exit => f.write_str("Exit"),
            Self::Host(text) => f.debug_tuple("Host").field(text).finish(),
            Self::Copy(text) => f.debug_tuple("Copy").field(text).finish(),
            Self::Browse(url) => f.debug_tuple("Browse").field(url).finish(),
            Self::Send(msg) => f.debug_tuple("Send").field(msg).finish(),
        }
    }
}

/// Effects are equal when their messages are: an application whose
/// messages compare (and the default, which has none) compares effects.
impl<A: App> PartialEq for Effect<A>
where
    A::Msg: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Save, Self::Save) | (Self::Exit, Self::Exit) => true,
            (Self::Host(a), Self::Host(b))
            | (Self::Copy(a), Self::Copy(b))
            | (Self::Browse(a), Self::Browse(b)) => a == b,
            (Self::Send(a), Self::Send(b)) => a == b,
            _ => false,
        }
    }
}

/// A pane's own keys and commands, each with what it runs.
pub(crate) type PaneOwns = (Vec<(Chord, Command)>, Vec<(String, Command)>);

/// A pane: its component, and what ctm keeps of it.
pub(crate) struct Pane<A: App = NoApp> {
    /// The name its component is registered under.
    pub(crate) component: String,
    /// The label the person gave it.
    pub(crate) label: Option<String>,
    /// What it is for, as it was described (`describe`): never shown.
    pub(crate) description: Option<String>,
    /// Its startup script (`startup`): run in it each time it loads.
    pub(crate) startup: Option<String>,
    /// Its own model, which its component feeds.
    pub(crate) model: Table,
    /// The component.
    pub(crate) instance: Box<dyn Component<A>>,
    /// The mode it is in, one of its component's: the first, its
    /// default, until the component changes it.
    pub(crate) mode: String,
    /// Its status bar pinned shown or hidden (`zS`); none: as the
    /// `statusbars` setting says.
    pub(crate) bar: Option<bool>,
    /// Its line numbers set on or off (`numbers`); none: as the config's
    /// `numbers` says.
    pub(crate) numbers: Option<bool>,
    /// The context channel it is on (FDC3's user channel), by id; none:
    /// on none.
    pub(crate) channel: Option<String>,
    /// Its own keys, bound while it runs (`bind`): before its kind's.
    pub(crate) own_keys: Vec<(Chord, Command)>,
    /// Its own commands, defined while it runs (`define`).
    pub(crate) own_commands: Vec<(String, Command)>,
    /// Its component's failures when it was last cleared (`errors
    /// clear`): its weight is those since.
    pub(crate) cleared: u64,
    /// Its component's matches of the watch when they were last seen
    /// (the pane focused) or cleared: its matches' weight is those since.
    pub(crate) seen_matches: u64,
    /// The failures last noted, and when they last rose while the
    /// person had not come to the pane.
    pub(crate) failures_seen: u64,
    pub(crate) failed_at: Option<std::time::Instant>,
    /// How much it has been used: visits, time focused, keys typed.
    pub(crate) usage: ctm_core::usage::Usage,
    /// Its keymaps, made whole the first time asked and kept: a
    /// component's keys are fixed once it is made, and the config with
    /// the manager.
    made: std::cell::OnceCell<std::rc::Rc<Keymaps>>,
}

impl<A: App> Pane<A> {
    /// A pane of `instance` as `stored` keeps it: its component, label,
    /// model and settings. Every way a stored pane comes back (restore,
    /// undo, a layout) makes it here, so none forgets a setting.
    pub(crate) fn restored(
        stored: &crate::state::PaneState,
        instance: Box<dyn Component<A>>,
    ) -> Self {
        let mut pane = Self::new(
            stored.component.clone(),
            stored.label.clone(),
            stored.model.clone(),
            instance,
        );
        pane.bar = stored.bar;
        pane.numbers = stored.numbers;
        pane.channel.clone_from(&stored.channel);
        pane.usage = stored.usage;
        pane.description.clone_from(&stored.description);
        pane.startup.clone_from(&stored.startup);
        pane
    }

    /// Runs its startup script, if it has one: it has loaded.
    pub(crate) fn start(&mut self) {
        if let Some(script) = &self.startup {
            let _ = self.instance.start(script);
        }
    }

    /// A pane of `instance`, registered as `component`, in its default
    /// mode.
    pub(crate) fn new(
        component: String,
        label: Option<String>,
        model: Table,
        instance: Box<dyn Component<A>>,
    ) -> Self {
        let mode = instance
            .keymaps()
            .default_mode()
            .unwrap_or_default()
            .to_owned();
        Self {
            component,
            label,
            description: None,
            startup: None,
            model,
            instance,
            mode,
            bar: None,
            numbers: None,
            channel: None,
            own_keys: Vec::new(),
            own_commands: Vec::new(),
            cleared: 0,
            seen_matches: 0,
            failures_seen: 0,
            failed_at: None,
            usage: ctm_core::usage::Usage::default(),
            made: std::cell::OnceCell::new(),
        }
    }

    /// Its component's keymaps, with the person's `map` lines over them:
    /// made once, then kept.
    pub(crate) fn keymaps(&self, config: &Config) -> std::rc::Rc<Keymaps> {
        std::rc::Rc::clone(
            self.made
                .get_or_init(|| std::rc::Rc::new(self.make_keymaps(config))),
        )
    }

    /// Its keymaps, made whole: the component's, ctm's own in every pane
    /// (`gt` `gT` `zS`), the config's `map` lines.
    fn make_keymaps(&self, config: &Config) -> Keymaps {
        let mut keymaps = self.instance.keymaps();
        // `gt` / `gT` in every pane's default mode: the tabs it is in;
        // not where `g` is a key itself, which would then wait.
        if let Some(first) = keymaps
            .modes
            .first_mut()
            .filter(|first| !first.binds.iter().any(|bind| bind.keys_text() == "g"))
        {
            for (keys, action, help) in [
                ("gt", "tab-next", "the next tab"),
                ("gT", "tab-previous", "the tab before"),
                (
                    "zS",
                    "status-bar",
                    "this pane's status bar, shown or hidden",
                ),
            ] {
                if !first.binds.iter().any(|bind| bind.keys_text() == keys) {
                    first
                        .binds
                        .push(crate::keymap::Bind::act(keys, action, help));
                }
            }
        }
        for map in config
            .maps
            .iter()
            .filter(|map| map.component == keymaps.component)
        {
            if let Some(mode) = keymaps.modes.iter_mut().find(|mode| mode.name == map.mode) {
                mode.remap(&map.keys, &map.action);
            }
        }
        keymaps
    }
}

/// The jump list: the panes focused, in turn, where `focus back` and
/// `focus forward` stand on it, and whether the focus last moved by a
/// jump (not noted again).
#[derive(Debug, Default, Clone)]
pub(crate) struct Jumps {
    pub(crate) panes: Vec<PaneId>,
    pub(crate) at: usize,
    pub(crate) jumping: bool,
}

/// What the chrome shows besides content (`:set hints`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shows {
    /// The idle command line's keys.
    pub(crate) hints: bool,
    /// Which panes' lines show.
    pub(crate) outline: crate::chrome::frame::Outline,
}

impl Default for Shows {
    fn default() -> Self {
        Self {
            hints: true,
            outline: crate::chrome::frame::Outline::default(),
        }
    }
}

/// The idle command line's keys, and the pane and mode they are for.
/// What a pane's keys likely next were worked out for: its mode, the
/// last key.
type HintsKey = (String, Option<String>);

/// A group shown beside a pane: what it is of (a row's key), its head,
/// its top node, its panes.
#[derive(Debug, Clone)]
struct Shown {
    key: String,
    head: PaneId,
    root: NodeId,
    members: Vec<PaneId>,
}

/// What `undo` brings back after a `kill`: the closed panes, in the
/// tree as it was then (`run.rs`'s `undo` keeps every other pane as it
/// is now).
struct Undo {
    /// What was closed, for the message.
    label: String,
    /// The session before the kill: the tree and the closed panes come
    /// from it.
    state: State,
    /// The panes the kill closed: the only ones undo makes again (not one
    /// closed since another way, nor one another view showed).
    closed: Vec<PaneId>,
    /// Whether containers were closed (a container, a workspace), so
    /// what comes back is them; else only panes.
    whole: bool,
}

/// Whose action the host carries out now.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Acting {
    /// An agent's, a script's, an extension's, the mesh's: a pane it
    /// opens goes behind a fullscreen one.
    #[default]
    Other,
    /// The person's own (a command a key of theirs ran).
    Person,
}

/// What a mode's key does, as its hint lists it: back for the way out.
/// A key as help shows it: an arrow as its arrow (`Alt+←`).
pub(crate) fn panel_key(key: &str) -> String {
    let (before, last) = key.rsplit_once('+').map_or(("", key), |(a, b)| (a, b));
    let arrow = match last {
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        _ => return key.to_owned(),
    };
    if before.is_empty() {
        arrow.to_owned()
    } else {
        format!("{before}+{arrow}")
    }
}

/// Whether `key` is one [`panel_key`] drew as an arrow.
fn is_arrow(key: &str) -> bool {
    key.ends_with(['←', '→', '↑', '↓'])
}

/// Rows of keys and what they do, one row for each thing done: its keys
/// joined (`←|h`), an arrow first, in the order first met.
pub(crate) fn merged_keys(
    rows: impl IntoIterator<Item = (String, String)>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (key, does) in rows {
        let key = panel_key(&key);
        match out.iter_mut().find(|(_, had)| *had == does) {
            Some((had, _)) if is_arrow(&key) && !is_arrow(had) => *had = format!("{key}|{had}"),
            Some((had, _)) => *had = format!("{had}|{key}"),
            None => out.push((key, does)),
        }
    }
    out
}

fn mode_key_label(config: &Config, command: &Command) -> String {
    match command {
        Command::Mode(name) => config.mode_label(name),
        command => command.to_string(),
    }
}

/// A mode entered for one key: the mode, the mode it was entered from,
/// and the pane that had the focus then.
#[derive(Debug, Clone)]
pub(crate) struct Once {
    mode: String,
    from: String,
    pane: Option<PaneId>,
}

/// How many columns a step of the wheel pans a place along.
const PAN_STEP: u16 = 4;

/// The tile manager.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a state of its own (a prefix pressed, the next key passed, ...), none depends on another"
)]
pub struct Manager<A: App = NoApp> {
    config: Config,
    pub(crate) components: Box<dyn Components<A>>,
    tree: Tree,
    pub(crate) panes: panes::Panes<A>,
    model: Model,
    /// The binding mode keys are read in.
    mode: String,
    /// The home mode of the config before the last one put in place
    /// ([`Self::set_config`]): a view in it goes to the new one.
    home_before: String,
    /// The prefix chord was pressed: the next key is a `$mod` key.
    prefix_pending: bool,
    /// What the command line shows.
    pub(crate) message: Option<String>,
    /// Why the last command line failed, past parsing (a pane's command
    /// it has not, a host's that could not be done): said, and kept for
    /// a caller to answer with ([`Manager::take_failure`]).
    failure: Option<String>,
    /// Who took the mouse's button down, until it comes up: the drag and
    /// release are theirs alone, wherever they fall.
    mouse_held: Option<Gesture>,
    undo: Vec<Undo>,
    /// The undo entry an `undo` running now took: given back when the
    /// nesting gate puts the session back ([`Manager::run`]), never lost
    /// with the change it refused.
    undoing: Option<Undo>,
    /// The colours kept in Settings › Colours (Ctrl+s): a theme, and each
    /// role's colour (none: the theme's own), read over the config each
    /// time it is put in place, until the session ends.
    kept_colours: (
        Option<String>,
        std::collections::BTreeMap<crate::config::Role, Option<crate::config::Rgb>>,
    ),
    /// The last session, offered to be restored.
    offered: Option<State>,
    /// The session was replaced by a stored one (`restore`) in the
    /// command being run: what it holds passed its own checks, and the
    /// nesting gate has nothing of the session before to put back.
    replaced: bool,
    /// The action the model is to count for the step being taken: the
    /// first one named wins.
    action: Option<&'static str>,
    /// What this update asks of the host.
    effects: Vec<Effect<A>>,
    /// The context channels as the host defines them, for their colours.
    pub(crate) channels: Vec<channels::ChannelLook>,
    /// Whether the host set the channels: the config's no longer.
    pub(crate) channels_from_host: bool,
    /// Panes whose channel changed, for the host to take
    /// ([`Self::take_channel_changes`]).
    pub(crate) channel_changes: Vec<(PaneId, Option<String>)>,
    /// The overlay that is open, which takes every key.
    pub(crate) overlay: Option<Box<dyn Overlay<A>>>,
    /// Set by the yes/no question as `y` runs the command it asked
    /// about: its kills close without asking again, until it has run.
    pub(crate) kill_confirmed: bool,
    /// The pane whose own command (`define`) the close question is
    /// about, as it is asked and again as `y` runs it: run for that pane,
    /// as unasked.
    pub(crate) kill_owner: Option<PaneId>,
    /// How deep in [`Self::run`] the command running is: 0 outside it,
    /// 1 for a command a person or the host ran, more for the commands
    /// it runs (a chain's, `close workspace`'s kills).
    pub(crate) running: u8,
    /// The last click on a pane, when, which and where: a second soon
    /// after on the same cell of the same pane is a double click.
    last_click: Option<(std::time::Instant, PaneId, Position)>,
    /// The last click on a floating pane's grip, when and which: a second
    /// soon after tiles it again where it was ([`Tree::tile_back`]).
    last_grip: Option<(std::time::Instant, PaneId)>,
    /// The pane a drag just lifted out of the tiling: its release is the
    /// lift's end, never a click on its grip (nor the first of a double).
    lifted: Option<PaneId>,
    /// The panes focused, in turn: `focus back` and `focus forward` walk
    /// it.
    jumps: Jumps,
    /// What the chrome shows besides content: the menus' `MENU`, the
    /// command line's keys.
    pub(crate) shows: Shows,
    /// When panes show their status bars (`:set statusbars`).
    pub(crate) statusbars: crate::chrome::frame::Bars,
    /// Where the focused pane's status line was drawn last: the command
    /// line takes it over (`:` types there, a message shows there).
    pub(crate) focus_bar: Option<ratatui::layout::Rect>,
    /// The progress of panes with no top line (at the tiling's top),
    /// drawn on the bar's row over their columns once the bar is: each
    /// the columns filled and its colour.
    pub(crate) bar_progress:
        std::cell::RefCell<Vec<(ratatui::layout::Rect, ratatui::style::Color)>>,
    /// The keys likely next, as last worked out, and for what pane, mode
    /// and last key.
    pub(crate) hints: HashMap<PaneId, (HintsKey, Vec<(String, String)>)>,
    /// The debug metrics: recorded while the metrics pane is open.
    pub(crate) metrics: crate::metrics::Book,
    /// The host's text at the bar's right end, before the clock: its
    /// extensions' segments, say.
    status: String,
    /// The time at the right end of the bar, as the host sets it.
    clock: String,
    /// What the last draw put where.
    pub(crate) hits: Hits,
    /// Each pane's cells as it last drew them, and what they were drawn
    /// at: kept while that is the same ([`Component::drawn_key`]).
    pub(crate) kept: HashMap<PaneId, crate::render::Kept>,
    /// How many times a pane kept its cells rather than drawing.
    pub(crate) kept_draws: u64,
    /// The keys of a sequence of the mode's read so far (`]` of `]e`),
    /// and when the last came: past `timeoutlen`, the first runs its own
    /// binding.
    sequence: Option<(Vec<Chord>, std::time::Instant)>,
    /// The pattern every pane's output is watched for (`:/ ERROR`).
    pub(crate) watch: Option<String>,
    /// The pane that has the focus and since when: its visit is counted
    /// when the focus leaves it.
    focus_since: Option<(PaneId, std::time::Instant)>,
    /// No one is there (no client, or none whose terminal has the
    /// focus), since when: no visit is counted, the time away no pane's
    /// use.
    away: Option<std::time::Instant>,
    /// The ranking `rank more|less` walks, and when it last stepped: kept
    /// while the steps follow each other, so a visit on the way does not
    /// reorder it.
    walk: Option<(bool, Vec<PaneId>, std::time::Instant)>,
    /// A mode entered for one key (`mode --once "open"`): back to where
    /// it was entered from once a key is read in it.
    once: Option<Once>,
    /// The next key goes to the focused terminal as typed (`pass`).
    pass_next: bool,
    /// The pane an overlay previews (the chooser's row on), drawn this
    /// frame as it draws itself: what the overlay shows of it.
    pub(crate) shot: Option<ratatui::buffer::Buffer>,
    /// The keys read so far in the focused pane: a sequence's start, a
    /// count, an operator waiting for its motion.
    reader: Reader,
    /// The pane focused after the last step: when the focus leaves it, it
    /// goes back to its default mode.
    last_focused: Option<PaneId>,
    /// Whether the scope is on the focused pane's items (fields, columns,
    /// tabs) rather than the pane: set again each time the focus comes to
    /// a pane, lifted by `focus parent`.
    items: bool,
    /// When keys became pending in the focused pane: its which-key panel
    /// shows `timeoutlen` after.
    /// A `$mod` digit path (`$mod+1 1 1`): when the last was pressed and
    /// the node it reached.
    path: Option<(std::time::Instant, crate::tree::NodeId)>,
    /// The pane the mode that is on was entered on: when the focus leaves
    /// it, INPUT ends.
    mode_pane: Option<PaneId>,
    /// The mode VISUAL was entered from by a pane going into a mode not
    /// its first on its own (the wheel, `pane scroll`): back to it when
    /// the pane is back in its first. None when VISUAL was entered.
    visual_from: Option<String>,
    /// What `yank` or `delete` put in the register, for `put`.
    pub(crate) register: Option<register::Register>,
    /// What the command line's row says to someone new: the start hint,
    /// the tour's step, or nothing.
    pub(crate) guide: crate::tour::Guide,
    pending_since: Option<std::time::Instant>,
    /// When INPUT last ended on its own (the focus moved to another
    /// pane): a `$mod` key back into it just after was pressed to leave
    /// it, as the person saw it, and is taken as that. A key without
    /// `$mod` forgets it.
    input_ended: Option<std::time::Instant>,
    /// How the event being taken came, when it is the person's: the
    /// commands it runs are their actions.
    pub(crate) via: Option<ctm_core::operator::Via>,
    /// The host carries out the person's own action now (a command a key
    /// of theirs ran): a pane it opens takes the focus, out of fullscreen.
    acting: Acting,
    /// A tip to show once the event is done.
    tip: Option<String>,
    /// What the host was told the person would likely do next, and the
    /// guesses judged ([`Speculation`](operator::Speculation)).
    speculation: operator::Speculation,
    /// The host's own levels for `stats`.
    host_stats: Vec<ctm_core::model::LevelStats>,
    /// The notices posted, the oldest first, and the last one's number.
    notices: std::collections::VecDeque<Notice>,
    notice_id: u64,
    /// The notices posted since the host last took them.
    posted: std::collections::VecDeque<Notice>,
    /// The second the screen was last drawn in: a running command's
    /// time on its title moves on with each.
    pub(crate) running_drawn: std::cell::Cell<u64>,
    /// When the mode that is on last took a key (or was entered): one
    /// with a `--timeout` ends that long after.
    pub(crate) mode_since: std::time::Instant,
    /// The lines run in panes' command boxes, by the panes' kind.
    histories: BTreeMap<String, Vec<String>>,
    /// The groups each pane shows beside it, in the order opened: one a
    /// row (a detail each), while open.
    beside: BTreeMap<PaneId, Vec<Shown>>,
    /// When the which-key panel (the leader's or a pane's) was first
    /// drawn, while it shows: how far it has risen.
    pub(crate) panel_since: Option<std::time::Instant>,
    /// The edge a focus key ran into (no pane that way): the pane it
    /// was pressed on, the side, and when, lit while the key is held
    /// (its repeats light it again).
    pub(crate) edge_flash: Option<(PaneId, crate::tree::Direction, std::time::Instant)>,
    /// Whether the tree is drawn exploded (`explode`): every container
    /// outlined, a gap inside it, each pane boxed.
    pub(crate) exploded: bool,
    /// The person is resizing: every pane's minimum is a cell, for the
    /// one step ([`Self::sized_by_person`]).
    pub(crate) resizing: bool,
    /// Whether the monitor shows (`monitor`): a row for each pane in
    /// progress, at the tiling's top right.
    pub(crate) monitor: bool,
    /// The host's tasks in progress, rows of the monitor under the
    /// panes' ([`Manager::set_tasks`]).
    pub(crate) tasks: Vec<crate::compact::Task>,
    /// Whether a panel rises in steps (the host's `smooth`), or at once.
    smooth: bool,
    /// What the keymap lint found in the person's `map` lines, said at
    /// the end of the step, over what the step said.
    lint_said: Option<String>,
    /// The colours and glyphs ctm draws with: the config's, unless the
    /// host sets others (`NO_COLOR`, an ASCII glyph set).
    theme: Theme,
    /// The tiling as last drawn: what a resize or a new pane is checked
    /// against, so none leaves a pane below its minimum.
    pub(crate) tiling: Option<Rect>,
    /// The panes this drawing sizes; none: all it draws.
    pub(crate) sizing: Option<std::collections::HashSet<PaneId>>,
    /// How far along a place showing a pane bigger than it is panned:
    /// the column it starts at (Shift and the wheel move it).
    pub(crate) pans: HashMap<PaneId, u16>,
    /// The size the person resized a pane or a place to (RESIZE, a
    /// border dragged), where that is under its minimum: its minimum
    /// then, so a layout keeps what they chose. By the place's own id,
    /// not its pane's: the same pane shown in two places has a size in
    /// each; and the view's own, as its tiling is (another client's
    /// resizing never drops it). None there: its own minimum.
    pub(crate) sized: HashMap<PaneId, (u16, u16)>,
    /// Each place's text cursor on the screen as it was last drawn
    /// there: the focused one's is the terminal's.
    pub(crate) cursors: HashMap<PaneId, Option<Position>>,
    /// The panes (places) the view's tiling showed when last drawn: only
    /// theirs is a change worth a frame ([`Self::stale`]); one hidden is
    /// drawn as it shows again.
    pub(crate) shown: std::collections::HashSet<PaneId>,
}

impl<A: App> Manager<A> {
    /// How many closed nodes `undo` remembers.
    const UNDO_DEPTH: usize = 20;
    /// How many lines one turn of the wheel scrolls.
    const WHEEL_LINES: usize = 3;

    /// A manager with nothing open: one empty workspace.
    #[must_use]
    pub fn new(config: Config, components: Box<dyn Components<A>>) -> Self {
        let theme = Theme::of(&config);
        let statusbars = config.statusbars;
        let mut tree = Tree::new();
        tree.set_names(&config.workspaces);
        let channels = channels::looks_of(&config);
        let home = config.home.clone();
        Self {
            config,
            components,
            tree,
            panes: panes::Panes::default(),
            model: Model::default(),
            mode: home.clone(),
            home_before: home,
            prefix_pending: false,
            message: None,
            failure: None,
            mouse_held: None,
            undo: Vec::new(),
            undoing: None,
            kept_colours: (None, std::collections::BTreeMap::new()),
            offered: None,
            action: None,
            effects: Vec::new(),
            channels,
            channels_from_host: false,
            channel_changes: Vec::new(),
            overlay: None,
            kill_confirmed: false,
            kill_owner: None,
            running: 0,
            last_click: None,
            last_grip: None,
            lifted: None,
            jumps: Jumps::default(),
            replaced: false,
            shows: Shows::default(),
            statusbars,
            focus_bar: None,
            bar_progress: std::cell::RefCell::default(),
            hints: HashMap::new(),
            metrics: crate::metrics::Book::default(),
            status: String::new(),
            clock: String::new(),
            hits: Hits::default(),
            kept: HashMap::new(),
            kept_draws: 0,
            shot: None,
            sequence: None,
            watch: None,
            focus_since: None,
            away: None,
            walk: None,
            once: None,
            pass_next: false,
            reader: Reader::default(),
            last_focused: None,
            items: true,
            pending_since: None,
            path: None,
            mode_pane: None,
            visual_from: None,
            register: None,
            guide: crate::tour::Guide::Greeting,
            mode_since: std::time::Instant::now(),
            input_ended: None,
            acting: Acting::Other,
            via: None,
            tip: None,
            speculation: operator::Speculation::default(),
            host_stats: Vec::new(),
            notices: std::collections::VecDeque::new(),
            notice_id: 0,
            posted: std::collections::VecDeque::new(),
            running_drawn: std::cell::Cell::new(0),
            histories: BTreeMap::new(),
            beside: BTreeMap::new(),
            panel_since: None,
            edge_flash: None,
            exploded: false,
            resizing: false,
            monitor: false,
            tasks: Vec::new(),
            smooth: false,
            lint_said: None,
            theme,
            tiling: None,
            sizing: None,
            pans: HashMap::new(),
            sized: HashMap::new(),
            cursors: HashMap::new(),
            shown: std::collections::HashSet::new(),
        }
    }

    /// Starts a session: nothing is open, and the picker shows, offering
    /// the last session when one was handed to [`Manager::offer`].
    pub fn start(&mut self) {
        // Not through `run`: the session has not begun, and opening its
        // first picker is no command of the person's for the model to count.
        let picker = crate::chrome::picker::Picker::new(self, &crate::command::PickerTab::Start);
        self.open_overlay(Box::new(picker));
    }

    /// Sets the host's tasks in progress (a script's work), each a row of
    /// the monitor under the panes in progress: whether they changed.
    pub fn set_tasks(&mut self, tasks: Vec<crate::compact::Task>) -> bool {
        if self.tasks == tasks {
            return false;
        }
        self.tasks = tasks;
        true
    }

    /// Sets the host's text at the bar's right end, before the clock.
    pub fn set_status(&mut self, status: impl Into<String>) {
        self.status = status.into();
    }

    /// Sets the time at the right end of the bar (`14:05`); none when
    /// empty.
    pub fn set_clock(&mut self, clock: impl Into<String>) {
        self.clock = clock.into();
    }

    /// The time at the right end of the bar.
    #[must_use]
    pub fn clock(&self) -> &str {
        &self.clock
    }

    /// The host's text at the bar's right end.
    #[must_use]
    pub fn status(&self) -> &str {
        &self.status
    }

    /// What the bar's chip says: the mode that is on (`COMMAND`, `INPUT`,
    /// `VISUAL`, a config's own), the focused pane's under it when that
    /// is not its first (`VISUAL › SCROLL`), `PREFIX`, or what an overlay
    /// taking the keys says.
    #[must_use]
    pub fn chip(&self) -> String {
        let overlay = self.overlay.as_ref().map(|overlay| overlay.chip());
        let pane = self
            .tree
            .focused()
            .and_then(|id| self.pane_mode(id))
            .filter(|(_, _, default)| !default)
            .map(|(word, ..)| word);
        bar::chip(&self.mode, self.prefix_pending, overlay, pane.as_deref())
    }

    /// How many times a pane kept its cells rather than drawing: the
    /// debug metrics' count, and a test's.
    #[must_use]
    pub const fn kept_draws(&self) -> u64 {
        self.kept_draws
    }

    /// Whether an overlay is open and taking the keys.
    #[must_use]
    pub fn overlay_open(&self) -> bool {
        self.overlay.is_some()
    }

    pub(crate) fn tree_mut(&mut self) -> &mut Tree {
        &mut self.tree
    }

    /// Shows `text` on the command line.
    pub fn say(&mut self, text: impl Into<String>) {
        self.message = Some(text.into());
    }

    /// Says why a command failed, and keeps it for the caller that ran
    /// the line ([`Manager::take_failure`]): a script, the API, MCP.
    pub fn fail(&mut self, why: impl Into<String>) {
        let why = why.into();
        self.message = Some(why.clone());
        self.failure = Some(why);
    }

    /// Why the line run last failed, if it did: taken.
    pub fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    /// Names the action the model is to count for the step being taken,
    /// unless one was named already.
    pub(crate) fn act(&mut self, action: &'static str) {
        if self.action.is_none() {
            self.action = Some(action);
        }
    }

    /// Counts a key in the model's chain of keys.
    pub(crate) fn pressed(&mut self, chord: &str) {
        self.model.pressed(chord);
    }

    /// The label the person gave pane `id`.
    #[must_use]
    pub fn pane_label(&self, id: PaneId) -> Option<String> {
        self.panes.get(&id)?.label.clone()
    }

    /// What pane `id` is for, as it was described (`describe`): for
    /// whoever asks (`pane.list`), never shown on the screen.
    #[must_use]
    pub fn pane_description(&self, id: PaneId) -> Option<String> {
        self.panes.get(&id)?.description.clone()
    }

    pub(crate) fn set_pane_label(&mut self, id: PaneId, label: Option<String>) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.label = label;
        }
    }

    /// The title of the component pane `id` holds.
    #[must_use]
    pub fn pane_title(&self, id: PaneId) -> Option<String> {
        Some(self.panes.get(&id)?.instance.title().into_owned())
    }

    /// The picker's tabs after Open, as the host orders them, the
    /// commands last when the host leaves them out.
    pub(crate) fn component_groups(&self) -> Vec<ComponentGroup> {
        let default = self.components.default_name();
        let mut out: Vec<ComponentGroup> = self
            .components
            .groups()
            .into_iter()
            .map(|group| match group {
                Group::Commands => ComponentGroup::Commands,
                Group::Components { title, names } => ComponentGroup::Components {
                    word: title.to_lowercase(),
                    title,
                    members: names
                        .iter()
                        .filter(|name| *name != STATS)
                        .map(|name| ComponentEntry {
                            name: name.clone(),
                            title: self.components.title(name).unwrap_or_else(|| name.clone()),
                            default: *name == default,
                            about: self.components.describe(name),
                        })
                        .collect(),
                },
            })
            .collect();
        if !out.contains(&ComponentGroup::Commands) {
            out.push(ComponentGroup::Commands);
        }
        out
    }

    /// The focused pane's marks and what they mean.
    pub(crate) fn focused_legend(&self) -> Vec<(String, String)> {
        self.tree
            .focused()
            .and_then(|id| self.panes.get(&id))
            .map(|pane| pane.instance.legend())
            .unwrap_or_default()
    }

    /// The focused pane's title, mode and keymaps (with the person's
    /// `map` lines).
    pub(crate) fn focused_keymaps(&self) -> Option<(String, String, Keymaps)> {
        let pane = self.panes.get(&self.tree.focused()?)?;
        Some((
            pane.instance.title().into_owned(),
            pane.mode.clone(),
            (*pane.keymaps(&self.config)).clone(),
        ))
    }

    /// Pane `id`'s mode: its word, its border's line, and whether it is
    /// the component's default.
    #[must_use]
    pub fn pane_mode(&self, id: PaneId) -> Option<(String, Border, bool)> {
        let pane = self.panes.get(&id)?;
        if self.overlay.as_ref().and_then(|overlay| overlay.pane()) == Some(id) {
            return Some(("PROMPT".to_owned(), Border::Single, false));
        }
        let keymaps = pane.keymaps(&self.config);
        let mode = keymaps.mode(&pane.mode)?;
        // A mode shown as the default's word (a popup over NORMAL) is
        // the default, as far as the screen goes.
        let default = keymaps
            .modes
            .first()
            .is_some_and(|first| first.word == mode.word);
        Some((mode.word.clone(), mode.border, default))
    }

    /// Pane `id`'s badge, unless it has the focus: its text, and whether
    /// any of it is new.
    #[must_use]
    pub fn pane_badge(&self, id: PaneId) -> Option<(String, bool)> {
        if self.tree.focused() == Some(id) {
            return None;
        }
        self.panes.get(&id)?.instance.badge()
    }

    /// The badges of the panes on workspace `n`, focused or not, each
    /// with its pane's name: what the card since you were away says.
    #[must_use]
    pub fn workspace_badges(&self, n: u16) -> Vec<String> {
        // What it shows, places too, each pane once.
        self.shown_on(Some(n))
            .into_iter()
            .filter_map(|id| {
                self.pane_badge(id)
                    .map(|(badge, _)| format!("{} {badge}", self.pane_caption(id)))
            })
            .collect()
    }

    /// Whether a pane on workspace `n` has something new.
    #[must_use]
    pub fn workspace_has_new(&self, n: u16) -> bool {
        self.shown_on(Some(n))
            .into_iter()
            .any(|id| self.pane_badge(id).is_some_and(|(_, new)| new))
    }

    /// The focused pane's word for the bar, if it has one.
    #[must_use]
    pub fn focused_bar_word(&self) -> Option<String> {
        self.panes.get(&self.tree.focused()?)?.instance.bar_word()
    }

    /// Whether any pane is drawing a motion in steps: the host draws
    /// again soon while one is.
    #[must_use]
    pub fn animating(&self) -> bool {
        self.panes.values().any(|pane| pane.instance.animating())
            || self.panel_rise() < 1.0
            || self.edge_flash.is_some()
    }

    /// Opens a chooser over `source`, as a component's
    /// [`Outcome::Choose`] does: for a host's own list (saved layouts).
    pub fn choose(&mut self, source: Box<dyn crate::ChooserSource<A>>) {
        self.open_overlay(Box::new(crate::chrome::chooser::Chooser::new(source)));
    }

    /// Closes the chooser over the host's list `key`
    /// ([`crate::ChooserSource::key`]) when it is the overlay open, as
    /// when what it asks is no longer asked. Whether it was.
    pub fn close_chooser(&mut self, key: &str) -> bool {
        if self
            .overlay
            .as_ref()
            .is_none_or(|open| open.chooses().as_deref() != Some(key))
        {
            return false;
        }
        if let Some(mut open) = self.overlay.take() {
            open.closed(self);
        }
        true
    }

    /// The debug metrics.
    #[must_use]
    pub const fn metrics(&self) -> &crate::metrics::Book {
        &self.metrics
    }

    /// The debug metrics, for a host to add its own: a flush, a key to
    /// its frame, memory.
    pub const fn metrics_mut(&mut self) -> &mut crate::metrics::Book {
        &mut self.metrics
    }

    /// Whether the screen would draw differently now with no key: a
    /// pane's content changed, or keys wait for which-key's panel.
    #[must_use]
    pub fn stale(&self) -> bool {
        self.pending_since.is_some()
            || self.mode_panel_coming()
            || self.sequence.is_some()
            || self.overlay.as_ref().is_some_and(|overlay| overlay.stale())
            || self.shown_stale(&self.shown)
            || self.running_due()
    }

    /// Whether `view`, swapped out, has something new to draw: a pane it
    /// shows, or its overlay (an explorer whose read came). The panes are
    /// the session's, so another view's are as much this one's to draw.
    #[must_use]
    pub fn view_stale(&self, view: &View<A>) -> bool {
        view.overlay.as_ref().is_some_and(|overlay| overlay.stale())
            || self.shown_stale(&view.shown)
    }

    /// Whether a pane of `shown` has changed since it was drawn.
    fn shown_stale(&self, shown: &std::collections::HashSet<PaneId>) -> bool {
        shown
            .iter()
            .any(|id| self.panes.get(id).is_some_and(|pane| pane.instance.stale()))
    }

    /// Sets whether a which-key panel rises in steps or shows at once.
    pub const fn set_smooth(&mut self, smooth: bool) {
        self.smooth = smooth;
    }

    /// How long a which-key panel takes to rise.
    pub(crate) const PANEL_RISE: std::time::Duration = std::time::Duration::from_millis(200);

    /// How far the which-key panel has risen, from 0 to 1: 1 once risen,
    /// at once without `smooth`, and when none shows.
    #[must_use]
    pub(crate) fn panel_rise(&self) -> f32 {
        match self.panel_since {
            Some(since) if self.smooth => {
                (since.elapsed().as_secs_f32() / Self::PANEL_RISE.as_secs_f32()).min(1.0)
            }
            _ => 1.0,
        }
    }

    /// Pane `id`'s minimum inside, width by height: the more of its
    /// component's and the config's for its kind (`pane "terminal" {
    /// min_width 40 }`, else `min_width` for every pane).
    /// A size the person chose under it (RESIZE, a border dragged) is
    /// its minimum in its place; while they resize, every pane's is a
    /// cell.
    pub(crate) fn min_size(&self, id: PaneId) -> (u16, u16) {
        if self.resizing {
            return (1, 1);
        }
        let (w, h) = self.own_min_size(id);
        match self.sized.get(&id).copied() {
            Some((sw, sh)) => (w.min(sw), h.min(sh)),
            None => (w, h),
        }
    }

    /// Pane `id`'s own minimum: its component's and its kind's.
    fn own_min_size(&self, id: PaneId) -> (u16, u16) {
        self.panes.get(&id).map_or((1, 1), |pane| {
            let (w, h) = pane.instance.min_size();
            let (cw, ch) = self.config.pane_min_size(&pane.component);
            (w.max(cw), h.max(ch))
        })
    }

    /// `change` to the panes' sizes, the person's own (RESIZE, a border
    /// dragged, the settings' size): it may take a pane under its
    /// minimum, down to a cell, and what it leaves under one is that
    /// place's minimum from then on ([`panes::Panes::sized`]). Refused,
    /// put back, only where a pane would have less than a cell.
    ///
    /// # Errors
    ///
    /// No room: said as every resize refused says it.
    pub(crate) fn sized_by_person<T>(
        &mut self,
        change: impl FnOnce(&mut crate::tree::Tree) -> T,
    ) -> Result<T, String> {
        self.resizing = true;
        let done = self.in_room(change);
        if done.is_ok() {
            self.keep_sizes();
        }
        self.resizing = false;
        done
    }

    /// Each tiled pane on the workspace showing that is under its own
    /// minimum, as laid out now, keeps its size as its minimum; one that
    /// is not has its own again.
    fn keep_sizes(&mut self) {
        let Some(tiling) = self.tiling else {
            return;
        };
        let placement = crate::layout::place(&self.tree, self.tree.current(), tiling, self);
        let sized: Vec<(PaneId, Option<(u16, u16)>)> = placement
            .panes
            .iter()
            .filter(|placed| !placed.floating)
            .map(|placed| {
                let (w, h) = self.own_min_size(placed.pane);
                let inside = (
                    placed
                        .area
                        .width
                        .saturating_sub(crate::layout::BORDER)
                        .max(1),
                    placed
                        .area
                        .height
                        .saturating_sub(crate::layout::BORDER)
                        .max(1),
                );
                let kept = (w.min(inside.0), h.min(inside.1));
                (placed.pane, (kept != (w, h)).then_some(kept))
            })
            .collect();
        // By the place, never the pane it shows: each place of a pane
        // has a size of its own.
        for (place, size) in sized {
            match size {
                Some(size) => self.sized.insert(place, size),
                None => self.sized.remove(&place),
            };
        }
        // A place no longer in this view's tree keeps no size.
        let tree = &self.tree;
        self.sized
            .retain(|id, _| tree.leaf(*id).is_some() || tree.float(*id).is_some());
    }
}

impl<A: App> crate::layout::Sizes for Manager<A> {
    fn least(&self, pane: PaneId) -> (u16, u16) {
        self.min_size(pane)
    }

    fn fits(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|it| it.instance.fits())
    }

    /// What it holds, and its status bar's line when that shows inside
    /// it (a focused pane's hints).
    fn wanted(&self, pane: PaneId) -> Option<u16> {
        let found = self.panes.get(&pane)?;
        let wanted = found.instance.wanted_height()?;
        Some(wanted.saturating_add(u16::from(self.bar_held(pane))))
    }

    fn caption_width(&self, pane: PaneId) -> u16 {
        u16::try_from(crate::text::width(&self.pane_caption(pane))).unwrap_or(u16::MAX)
    }

    fn exploded(&self) -> bool {
        self.exploded
    }

    /// Too small to use, compacting on, and not the tiled pane with the
    /// focus: it opens instead.
    fn compacted(&self, pane: PaneId, area: ratatui::layout::Rect) -> bool {
        use crate::layout::{COMPACT_H, COMPACT_W};
        (area.width < COMPACT_W || area.height < COMPACT_H) && self.can_compact(pane)
    }

    fn can_compact(&self, pane: PaneId) -> bool {
        self.compacting() && !self.opens(pane)
    }

    fn opens(&self, pane: PaneId) -> bool {
        self.compacting()
            && self
                .tree
                .workspace_of(pane)
                .and_then(|n| self.tree.focused_tiled(n))
                == Some(pane)
    }
}

impl<A: App> Manager<A> {
    /// Whether panes too small to use are drawn compact: `compact on`,
    /// the tree not exploded (that shows every pane boxed, as it is).
    pub(crate) fn compacting(&self) -> bool {
        self.config().compact && !self.exploded
    }
}

impl<A: App> Manager<A> {
    /// How far the current workspace's weights leave its panes short of
    /// their minimums on the tiling as last drawn (none: they fit).
    pub(crate) fn weights_short(&self) -> u32 {
        let Some(tiling) = self.tiling else {
            return 0;
        };
        crate::layout::weights_short(&self.tree, self.tree.current(), tiling, self)
    }

    /// Whether the current workspace fits the tiling as last drawn, every
    /// pane at least its minimum.
    pub(crate) fn fits(&self) -> bool {
        let Some(tiling) = self.tiling else {
            return true;
        };
        let Some(ws) = self.tree.workspace(self.tree.current()) else {
            return true;
        };
        let placement = crate::layout::place(&self.tree, self.tree.current(), tiling, self);
        let (need_w, need_h) = crate::layout::min_of(&self.tree, ws.root, self);
        let each = placement
            .panes
            .iter()
            .filter(|placed| !placed.floating)
            .all(|placed| {
                let (w, h) = self.min_size(placed.pane);
                placed.area.width >= w.saturating_add(crate::layout::BORDER)
                    && placed.area.height >= h.saturating_add(crate::layout::BORDER)
            });
        need_w <= tiling.width && need_h <= tiling.height && each
    }

    /// The colours and glyphs ctm draws with.
    #[must_use]
    pub const fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Draws with `theme` from now on: the host's, when it is not the
    /// config's alone (`NO_COLOR`, the glyph set).
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    /// Keeps a theme and colours chosen (Settings › Colours) for the
    /// session, over the config as it is now and as it is read again.
    pub(crate) fn keep_colours(
        &mut self,
        theme: Option<&str>,
        changed: &std::collections::BTreeMap<crate::config::Role, Option<crate::config::Rgb>>,
    ) {
        if let Some(theme) = theme {
            self.kept_colours.0 = Some(theme.to_owned());
            // A theme chosen afresh: the roles changed before it go.
            self.kept_colours.1.clear();
        }
        self.kept_colours
            .1
            .extend(changed.iter().map(|(role, rgb)| (*role, *rgb)));
        self.theme = self.kept_theme(&self.config);
    }

    /// The theme `config` gives with the colours kept drawn over it. They
    /// are a layer, never written into the config: the config stays the
    /// host's (the file's), so a role reset (kept as none) is the file's
    /// colour again, and a config taken from [`Self::config`] (a key bound
    /// by a call) carries none of them.
    fn kept_theme(&self, config: &Config) -> Theme {
        let mut config = config.clone();
        let (theme, roles) = &self.kept_colours;
        if theme.is_some() {
            config.theme.clone_from(theme);
            config.colours.clear();
        }
        for (role, rgb) in roles {
            if let Some(rgb) = rgb {
                config.colours.insert(*role, *rgb);
            }
        }
        Theme::of(&config)
    }

    /// The colours a role reset shows and keeps: the theme kept this
    /// session, else the config's own (its theme and `client.*` lines).
    pub(crate) fn reset_theme(&self) -> Theme {
        let mut config = self.config.clone();
        if let Some(theme) = &self.kept_colours.0 {
            config.theme = Some(theme.clone());
            config.colours.clear();
        }
        Theme::of(&config)
    }

    /// The first words of the host's own commands, for completions.
    pub(crate) fn host_command_names(&self) -> Vec<String> {
        self.components.commands()
    }

    /// What the host's command `name` does, in a few words.
    pub(crate) fn host_command_about(&self, name: &str) -> Option<String> {
        self.components.command_about(name)
    }

    /// What the host completes typed `line` to: whole lines, each with a
    /// note.
    pub(crate) fn host_complete(&self, line: &str) -> Vec<(String, String)> {
        self.components.complete(line)
    }

    /// What a typed line runs. Every way of running a line (the command
    /// line, `imux cmd`, the API, MCP) reads it here: a chain cut at its
    /// `;`s (one in quotes is its command's own), and each command the
    /// focused pane's own (`define`, its kind's `pane` block), else the
    /// host's (`set tz UTC`, whatever of ctm's it might match), else
    /// ctm's.
    ///
    /// # Errors
    ///
    /// A command of it is none of them.
    pub fn resolve(&self, text: &str) -> Result<Command, crate::command::CommandError> {
        self.read_line(text, true)
    }

    /// [`Self::resolve`] for a line kept to run later wherever the focus
    /// is (a key bound by a program, `keys.bind`): the host's commands,
    /// else ctm's, read now; no pane's own looked up, as no pane is the
    /// one it will run on.
    ///
    /// # Errors
    ///
    /// A command of it is none of them.
    pub fn resolve_anywhere(&self, text: &str) -> Result<Command, crate::command::CommandError> {
        self.read_line(text, false)
    }

    /// The one reader of a line: [`Self::resolve`] with the focused
    /// pane's own commands looked up first when `pane`.
    fn read_line(&self, text: &str, pane: bool) -> Result<Command, crate::command::CommandError> {
        let typed = text.trim();
        let pane_command = |part: &str| pane.then(|| self.pane_command(part)).flatten();
        if let Some(command) = pane_command(typed) {
            return Ok(command);
        }
        let parts = crate::command::parts(typed);
        if parts.len() <= 1 {
            return self.resolve_one(typed, pane);
        }
        let mut commands = Vec::new();
        let text = self.components.text_commands();
        for part in parts {
            // A host command that takes text takes the rest of the line
            // (`msg bob ok; q`: no `q` run).
            let first = part.split_whitespace().next().unwrap_or_default();
            if pane_command(part).is_none() && text.iter().any(|name| name == first) {
                let at = part.as_ptr() as usize - typed.as_ptr() as usize;
                commands.push(Command::Host(typed[at..].to_owned()));
                break;
            }
            match self.resolve_one(part, pane)? {
                Command::Chain(inner) => commands.extend(inner),
                command => commands.push(command),
            }
        }
        Ok(if commands.len() == 1 {
            commands.remove(0)
        } else {
            Command::Chain(commands)
        })
    }

    /// One command of a line: the pane's own (when `pane`), the host's,
    /// else ctm's.
    fn resolve_one(&self, part: &str, pane: bool) -> Result<Command, crate::command::CommandError> {
        if let Some(command) = pane.then(|| self.pane_command(part)).flatten() {
            return Ok(command);
        }
        if self.host_takes(part) {
            return Ok(Command::Host(part.to_owned()));
        }
        // None of ctm's: the focused component's own (a terminal's
        // `scroll`), as its pane's box would run it.
        part.parse().or_else(|err| {
            let first = part.split_whitespace().next().unwrap_or_default();
            if pane
                && self
                    .component_commands()
                    .iter()
                    .any(|(usage, _)| usage.split_whitespace().next() == Some(first))
            {
                Ok(Command::Pane(part.to_owned()))
            } else {
                Err(err)
            }
        })
    }

    /// The focused pane's component's own commands: each its usage (its
    /// name first) and what it does.
    pub(crate) fn component_commands(&self) -> Vec<(String, String)> {
        self.tree
            .focused()
            .and_then(|pane| self.panes.get(&pane))
            .map(|pane| pane.instance.commands())
            .unwrap_or_default()
    }

    /// The command `chord` runs when it is the way out: ctm's `exit`, or
    /// a host's command that leaves (imux's detach), on a `$mod` key.
    fn leaving(&self, chord: Chord) -> Option<Command> {
        if !chord.modifier {
            return None;
        }
        self.config
            .mode_binding(DEFAULT_MODE, &chord)
            .filter(|command| match command {
                Command::Exit => true,
                Command::Host(line) => self.components.leaves(line),
                _ => false,
            })
            .cloned()
    }

    /// Whether `text` is one of the host's commands, by its first word.
    #[must_use]
    pub fn host_takes(&self, text: &str) -> bool {
        let typed: Vec<&str> = text.split_whitespace().collect();
        let mut commands = self.components.commands();
        commands.extend(self.components.hidden_commands());
        commands.iter().any(|own| {
            let words: Vec<&str> = own.split_whitespace().collect();
            !words.is_empty() && typed.starts_with(&words)
        })
    }

    /// Follows `outcome` from an overlay over the focused pane (a
    /// chooser's pick), as its component's would be.
    pub(crate) fn follow_outcome(&mut self, outcome: Outcome<A>) {
        if let Some(id) = self.tree.focused() {
            self.follow(id, outcome);
        }
    }

    /// The keys pending, as typed: a sequence of the mode's (`]`), else
    /// the focused pane's (`5d`, `g`).
    #[must_use]
    pub fn pending_keys(&self) -> String {
        match &self.sequence {
            Some((keys, _)) => keys.iter().map(Chord::to_string).collect(),
            None => self.reader.pending_text(),
        }
    }

    /// Reads `chord` as part of a key sequence of the mode's (`bindsym
    /// bracketright e errors next`), as Neovim reads mappings: a key
    /// that begins one waits for the rest; the whole runs its command;
    /// another key instead runs the first key's own binding (`]`'s
    /// `focus next`), then goes on as it would have. Whether the key
    /// was taken.
    fn sequence_key(&mut self, chord: Chord) -> bool {
        // Plain keys are the pane's while it takes text, reads a sequence
        // of its own, or is in INPUT.
        if self.sequence.is_none()
            && !chord.modifier
            && (self.mode == INPUT_MODE || self.gives_way(chord) || !self.reader.is_idle())
        {
            return false;
        }
        let had = self
            .sequence
            .take()
            .map(|(keys, _)| keys)
            .unwrap_or_default();
        let mut keys = had.clone();
        keys.push(chord);
        let (longer, exact) = self.sequence_of(&keys);
        if longer {
            self.sequence = Some((keys, std::time::Instant::now()));
            return true;
        }
        if let Some(command) = exact {
            self.reader.reset();
            self.path = None;
            self.run(&command);
            return true;
        }
        // Waited for nothing: what the keys before it run (a sequence
        // whole, or the first key's own binding), then this key as it
        // comes. Keys that ran nothing (a prefix bound to nothing alone,
        // as vim's g, z and Ctrl+w are) take this one with them, as vim
        // drops the rest of a command it does not know: `gd` never runs
        // d.
        let ran = self.run_waited(&had);
        if !had.is_empty() && !ran {
            self.reader.reset();
            self.path = None;
            let typed: Vec<String> = keys.iter().map(ToString::to_string).collect();
            self.fail(format!("{}: no such keys", typed.join(" ")));
            return true;
        }
        false
    }

    /// Keys a sequence waited on and that went no further: what they run
    /// whole when they are a sequence of their own (`$mod+z q` beside
    /// `$mod+z q q`), as Neovim runs a mapping a longer one begins with;
    /// else the first key's own binding.
    /// Whether they ran anything.
    fn run_waited(&mut self, keys: &[Chord]) -> bool {
        if keys.len() > 1
            && let (_, Some(command)) = self.sequence_of(keys)
        {
            self.reader.reset();
            self.path = None;
            self.run(&command);
            return true;
        }
        keys.first().is_some_and(|first| self.run_first_of(*first))
    }

    /// Whether a sequence goes on from `keys`, and what `keys` run whole:
    /// the mode's; one a `$mod` key begins is COMMAND's in every mode, as
    /// a `$mod` key alone is.
    fn sequence_of(&self, keys: &[Chord]) -> (bool, Option<Command>) {
        let (longer, exact) = self.config.sequence(&self.mode, keys);
        if longer || exact.is_some() {
            return (longer, exact.cloned());
        }
        if keys.first().is_some_and(|first| first.modifier) && self.mode != DEFAULT_MODE {
            let (longer, exact) = self.config.sequence(DEFAULT_MODE, keys);
            return (longer, exact.cloned());
        }
        (false, None)
    }

    /// The first key of a sequence that went no further: its own binding
    /// in the mode (a `$mod` key's in COMMAND's), if it has one. Whether
    /// it had.
    fn run_first_of(&mut self, first: Chord) -> bool {
        let bound = self
            .config
            .mode_binding(&self.mode, &first)
            .or_else(|| {
                first
                    .modifier
                    .then(|| self.config.mode_binding(DEFAULT_MODE, &first))
                    .flatten()
            })
            .cloned();
        let Some(command) = bound else {
            return false;
        };
        self.path = None;
        self.run(&command);
        self.model.pressed(&first.to_string());
        true
    }

    /// A sequence's first key waited past `timeoutlen` with no more: its
    /// own binding runs. Whether one did.
    fn sequence_timed_out(&mut self) -> bool {
        let waited = self.sequence.as_ref().is_some_and(|(_, since)| {
            since.elapsed() >= std::time::Duration::from_millis(self.config.timeoutlen)
        });
        if !waited {
            return false;
        }
        if let Some((keys, _)) = self.sequence.take() {
            let _ = self.run_waited(&keys);
            self.settle_mode(true);
            self.after();
        }
        true
    }

    /// The which-key panel: the focused pane's, once keys have been
    /// pending `timeoutlen` (the keys so far, and what can follow each);
    /// else a mode's of the config's own, waited in as long.
    #[must_use]
    pub fn pending_panel(&self) -> Option<(String, Vec<(String, String)>)> {
        self.pane_panel().or_else(|| self.mode_panel())
    }

    /// A mode of the config's own (RESIZE) with no key for
    /// `timeoutlen`: its keys, as which-key shows the leader's. The
    /// built-in modes' keys are many and known: `?` lists them.
    fn mode_panel(&self) -> Option<(String, Vec<(String, String)>)> {
        // Up once shown, while the mode is on: each key restarts the
        // mode's time (its `--timeout` counts from the last key), and the
        // panel would go and rise again with every resize step.
        if crate::config::BUILT_IN_MODES.contains(&self.mode.as_str())
            || (self.panel_since.is_none()
                && self.mode_since.elapsed()
                    < std::time::Duration::from_millis(self.config.timeoutlen))
        {
            return None;
        }
        let keys = self
            .config
            .modes
            .get(&self.mode)?
            .iter()
            .map(|(chord, command)| (self.show_chord(*chord), command))
            .chain(
                self.config
                    .sequences
                    .get(&self.mode)
                    .into_iter()
                    .flatten()
                    .map(|(chords, command)| (self.show_sequence(chords), command)),
            );
        // One row a command, its keys joined (`←|h  shrink width`), an
        // arrow first; the mode's own word left off its commands.
        let rows = merged_keys(keys.map(|(key, command)| {
            let label = mode_key_label(&self.config, command);
            let label = label
                .strip_prefix(&format!("{} ", self.mode))
                .map_or(label.clone(), str::to_owned);
            (key, label)
        }));
        let once = self
            .once
            .as_ref()
            .is_some_and(|once| once.mode == self.mode);
        let title = crate::config::mode_word(&self.mode);
        Some((
            if once {
                format!("{title}: one key")
            } else {
                title
            },
            rows,
        ))
    }

    /// Whether a mode's hint is yet to show or still rising: drawn again
    /// until it is up.
    fn mode_panel_coming(&self) -> bool {
        !crate::config::BUILT_IN_MODES.contains(&self.mode.as_str())
            && self.mode_since.elapsed()
                < std::time::Duration::from_millis(self.config.timeoutlen) + Self::PANEL_RISE * 2
    }

    fn pane_panel(&self) -> Option<(String, Vec<(String, String)>)> {
        let since = self.pending_since?;
        if since.elapsed() < std::time::Duration::from_millis(self.config.timeoutlen) {
            return None;
        }
        let pane = self.panes.get(&self.tree.focused()?)?;
        let keymaps = pane.keymaps(&self.config);
        let mode = keymaps.mode(&pane.mode)?;
        let rows = crate::keymap::continuations(mode, &self.reader);
        Some((format!("{}…", self.reader.pending_text()), rows))
    }

    /// What is wrong with pane `id`'s keys with the person's `map` lines
    /// over them, said once when the pane opens: the keymap lint.
    pub(crate) fn lint_pane(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let keymaps = pane.keymaps(&self.config);
        if !self
            .config
            .maps
            .iter()
            .any(|map| map.component == keymaps.component)
        {
            return;
        }
        let wrong = crate::keymap::lint_keymaps(&keymaps);
        if let Some(first) = wrong.first() {
            let more = if wrong.len() > 1 {
                format!(" (and {} more)", wrong.len() - 1)
            } else {
                String::new()
            };
            self.lint_said = Some(format!("your map: {first}{more}"));
        }
    }

    /// `chord` as the person presses it: `$mod` by its name, a prefix
    /// before the key it arms.
    #[must_use]
    pub fn show_chord(&self, chord: Chord) -> String {
        self.show_keys(&chord.to_string())
    }

    /// Keys as the model's chain names them (`move $mod+h`), with `$mod`
    /// by its name.
    pub(crate) fn show_keys(&self, keys: &str) -> String {
        match self.config.modkey {
            ModKey::Alt => keys.replace("$mod", "Alt"),
            ModKey::Prefix(prefix) => keys.replace("$mod+", &format!("{prefix} ")),
        }
    }

    /// The one key that runs `command` straight away from where a
    /// session starts: with `keys simple` (INPUT first) a `$mod` key, the
    /// fewest keys held; with `keys i3` COMMAND's first. What the leader's
    /// panel shows beside each command, to learn it by.
    #[must_use]
    pub fn direct_key(&self, command: &Command) -> Option<String> {
        self.config
            .home_chord(command)
            .map(|chord| self.show_chord(chord))
    }

    /// The key that opens the leader from where a session starts:
    /// `$mod+Space` with `keys simple` (Space there is typed), Space
    /// with `keys i3`.
    #[must_use]
    pub fn leader_key(&self) -> String {
        self.direct_key(&Command::Leader)
            .unwrap_or_else(|| "Space".to_owned())
    }

    /// The key that runs `command`: its first in COMMAND (the default
    /// mode), else its key in VISUAL after the one entering it, else its
    /// place under the leader. With `keys simple`, where every plain key
    /// is typed into the pane, its `$mod` key, else its place under the
    /// leader.
    #[must_use]
    pub fn key_of(&self, command: &Command) -> Option<String> {
        if self.config.home == INPUT_MODE {
            return self.direct_key(command).or_else(|| {
                leader_path(&self.config.leader, command)
                    .map(|path| format!("{} {path}", self.leader_key()))
            });
        }
        if let Some(chord) = self.config.chords_of(command).first() {
            return Some(self.show_chord(*chord));
        }
        // A sequence of COMMAND's (`]e`).
        if let Some((chords, _)) = self
            .config
            .sequences
            .get(DEFAULT_MODE)
            .into_iter()
            .flatten()
            .find(|(_, bound)| bound == command)
        {
            return Some(self.show_sequence(chords));
        }
        if let (Some(chord), Some(enter)) = (
            self.config.chords_in(VISUAL_MODE, command).first(),
            self.config
                .chords_of(&Command::Mode(VISUAL_MODE.to_owned()))
                .first(),
        ) {
            return Some(format!(
                "{} {}",
                self.show_chord(*enter),
                self.show_chord(*chord)
            ));
        }
        leader_path(&self.config.leader, command)
            .map(|path| format!("{} {path}", self.leader_key()))
    }

    /// A key sequence as a note names it: its keys, each as bound, one
    /// after another (`] e`).
    #[must_use]
    pub fn show_sequence(&self, chords: &[Chord]) -> String {
        chords
            .iter()
            .map(|chord| self.show_chord(*chord))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The key that opens the help in the mode it is now: its own key
    /// there, else the `$mod` one every mode takes, else `:help`.
    fn help_key(&self) -> String {
        self.config
            .chords_in(&self.mode, &Command::Help)
            .first()
            .map(|chord| self.show_chord(*chord))
            .or_else(|| self.mod_key_of(&Command::Help))
            .unwrap_or_else(|| ":help".to_owned())
    }

    /// The `$mod` key that runs `command` from any mode: a key of
    /// COMMAND's (a letter before an arrow) with `$mod` on it, as a note
    /// names a key; only one bound to it (`keys simple` leaves `$mod+f`
    /// to the shell, `f` fullscreen's).
    #[must_use]
    pub fn mod_key_of(&self, command: &Command) -> Option<String> {
        self.config
            .chords_of(command)
            .into_iter()
            .map(|chord| Chord {
                modifier: true,
                ..chord
            })
            .filter(|chord| self.config.mode_binding(DEFAULT_MODE, chord) == Some(command))
            .min_by_key(|chord| {
                (
                    !matches!(chord.key, crate::keys::Key::Char(_)),
                    u8::from(chord.shift) + u8::from(chord.ctrl) + u8::from(chord.alt),
                )
            })
            .map(|chord| self.show_chord(chord))
    }

    /// The `$mod` keys that move a node, as bound (`Alt+Shift+j k l
    /// Right`); `:move` when none is.
    #[must_use]
    pub fn move_keys(&self) -> String {
        let keys: Vec<String> = [
            crate::tree::Direction::Left,
            crate::tree::Direction::Down,
            crate::tree::Direction::Up,
            crate::tree::Direction::Right,
        ]
        .into_iter()
        .filter_map(|dir| self.mod_key_of(&Command::Move(dir)))
        .collect();
        if keys.is_empty() {
            ":move".to_owned()
        } else {
            crate::chrome::keys_joined(&keys)
        }
    }

    /// The keys that work now, for help and for a host's own panel.
    #[must_use]
    pub fn help(&self) -> Vec<crate::chrome::help::HelpRow> {
        crate::chrome::help::rows(self, &self.mode)
    }

    /// Every node of every workspace, a workspace after the other: what
    /// the map lists, for a host's own panel.
    #[must_use]
    pub fn map(&self) -> Vec<crate::chrome::map::MapRow> {
        crate::chrome::map::rows(self)
    }

    /// The tree.
    #[must_use]
    pub const fn tree(&self) -> &Tree {
        &self.tree
    }

    /// The model.
    #[must_use]
    pub const fn model(&self) -> &Model {
        &self.model
    }

    /// The config.
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// Puts `config` in place of the config, as a session reads it again:
    /// keys, theme and workspace names change; panes and layout stay.
    pub fn set_config(&mut self, config: Config) {
        self.theme = self.kept_theme(&config);
        for pane in self.panes.values_mut() {
            pane.made = std::cell::OnceCell::new();
        }
        self.statusbars = config.statusbars;
        if !self.channels_from_host {
            self.channels = channels::looks_of(&config);
        }
        self.home_before = std::mem::replace(&mut self.config, config).home;
        self.view_reconfigured();
    }

    /// View `view` (one not shown now: another client's) made over the
    /// config as it is now, as [`Self::set_config`] makes the one shown:
    /// a reload reaches every view.
    pub fn reconfigure_view(&mut self, view: &mut View<A>) {
        self.swap_view(view);
        self.view_reconfigured();
        self.swap_view(view);
    }

    /// The view shown made over the config: its workspaces named as the
    /// config names them, what it drew and hinted made again, keys half
    /// read let go; its mode kept while the config still has it (a
    /// reload while typing in INPUT leaves it INPUT), else the home
    /// mode; in the old home mode, the new one (`keys i3` taken out:
    /// typing again, never COMMAND's plain keys run while typing).
    fn view_reconfigured(&mut self) {
        // A workspace named as the config named it before takes its new
        // name; a name given at runtime is kept.
        let names = self.config.workspaces.clone();
        self.tree.set_names(&names);
        self.hints.clear();
        self.kept.clear();
        let known = self.mode == DEFAULT_MODE
            || crate::config::BUILT_IN_MODES.contains(&self.mode.as_str())
            || self.config.modes.contains_key(&self.mode);
        let home_gone = self.home_before != self.config.home && self.mode == self.home_before;
        if !known || home_gone {
            self.mode.clone_from(&self.config.home);
            self.visual_from = None;
            self.mode_pane = self.tree.focused();
        }
        self.prefix_pending = false;
        self.reader.reset();
    }

    /// The binding mode keys are read in.
    #[must_use]
    pub fn mode(&self) -> &str {
        &self.mode
    }

    /// The colour the mode that is on gives the bar's chip (`--colour`).
    #[must_use]
    pub fn mode_colour(&self) -> Option<ratatui::style::Color> {
        self.config
            .mode_options
            .get(&self.mode)
            .and_then(|options| options.colour)
            .map(|crate::config::Rgb(r, g, b)| ratatui::style::Color::Rgb(r, g, b))
    }

    /// Back to the default mode when the mode that is on has a
    /// `--timeout` and no key came for that long: whether it was.
    pub fn expire_mode(&mut self) -> bool {
        let timeout = self
            .config
            .mode_options
            .get(&self.mode)
            .and_then(|options| options.timeout);
        if timeout.is_some_and(|timeout| self.mode_since.elapsed() >= timeout) {
            self.mode.clone_from(&self.config.home);
            return true;
        }
        false
    }

    /// Whether `view`, not the one in, has something due with time: a
    /// half-typed sequence, or a mode with a `--timeout`. The host swaps
    /// such a view in on its tick for [`Manager::tick_view`].
    #[must_use]
    pub fn view_waits(&self, view: &View<A>) -> bool {
        view.sequence.is_some()
            || self
                .config
                .mode_options
                .get(&view.mode)
                .is_some_and(|options| options.timeout.is_some())
    }

    /// What time does to the view in alone (a background client's): its
    /// mode's timeout, its sequence's. The effects, and whether anything
    /// changed.
    pub fn tick_view(&mut self) -> (bool, Vec<Effect<A>>) {
        let expired = self.expire_mode();
        if self.sequence_timed_out() {
            return (true, std::mem::take(&mut self.effects));
        }
        (expired, Vec::new())
    }

    /// What the command line shows.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Whether the prefix chord was pressed and the next key is awaited.
    #[must_use]
    pub const fn prefix_pending(&self) -> bool {
        self.prefix_pending
    }

    /// A pane's name: its label, or its component's title and its number
    /// ("Table 3").
    #[must_use]
    pub fn pane_name(&self, id: PaneId) -> String {
        match self.panes.get(&id) {
            Some(Pane {
                label: Some(label), ..
            }) => label.clone(),
            // A place is called as the pane it shows is.
            Some(pane) => format!("{} {}", pane.instance.title(), self.panes.pane_of(id)),
            None => format!("pane {id}"),
        }
    }

    /// What a pane is called on the screen (its title, its tab, its card):
    /// its name ([`Self::pane_name`]: the one it was given, else what it
    /// holds and its number, `Table 3`); with `node_numbers on` its place
    /// in its container, before the name it was given (`2 · build logs`,
    /// `2`). The program's own title is not shown.
    #[must_use]
    pub fn pane_caption(&self, id: PaneId) -> String {
        let label = self.panes.get(&id).and_then(|pane| pane.label.as_ref());
        if !self.config.node_numbers {
            return self.pane_name(id);
        }
        let number = self.node_label(id);
        match label {
            Some(label) => format!("{number} · {label}"),
            None => number,
        }
    }

    /// What pane `id`'s top line names it by: the name it was given
    /// alone, never what it holds (`zsh 1`) or its mode; with
    /// `node_numbers on` its place before it (`2 · build logs`, `2`).
    /// None: its line unbroken.
    #[must_use]
    pub fn pane_frame_caption(&self, id: PaneId) -> Option<String> {
        let label = self.panes.get(&id).and_then(|pane| pane.label.clone());
        if !self.config.node_numbers {
            return label;
        }
        let number = self.node_label(id);
        Some(match label {
            Some(label) => format!("{number} · {label}"),
            None => number,
        })
    }

    /// What pane `id`'s title numbers it by: its place among its
    /// parent's children, the last step of its path (`4` for `1234`, the
    /// digits that go to it); a floating pane, in no container, its own
    /// number.
    fn node_label(&self, id: PaneId) -> String {
        self.tree
            .leaf(id)
            .and_then(|leaf| self.tree.path_of(leaf))
            .map_or_else(|| id.get().to_string(), |path| path.label().to_string())
    }

    /// The name of the component pane `id` holds.
    #[must_use]
    pub fn pane_component(&self, id: PaneId) -> Option<&str> {
        self.panes.get(&id).map(|pane| pane.component.as_str())
    }

    /// Takes an event, and gives what the host is to do.
    pub fn update(&mut self, event: Event) -> Vec<Effect<A>> {
        match event {
            Event::Key(key) => {
                // No key in the span: in INPUT a key is what a person
                // types, a password too ([`crate::trace::span_with`]).
                let _span = crate::trace::span("ctm.key");
                self.via = Some(self.via_of(false));
                if key.code == ratatui::crossterm::event::KeyCode::Esc {
                    self.operator_escaped();
                }
                self.key(key);
            }
            Event::Mouse(mouse) => {
                let _span = crate::trace::span("ctm.mouse");
                self.via = Some(self.via_of(true));
                self.operator_mouse(mouse);
                self.mouse(mouse);
            }
            Event::Paste(text) => {
                let _span = crate::trace::span("ctm.paste");
                self.paste(&text);
            }
        }
        self.operator_after();
        if self.overlay.is_some() {
            self.guide.greeted();
        }
        std::mem::take(&mut self.effects)
    }

    /// A left click goes to what is under it, as the last draw placed it;
    /// the wheel scrolls the pane under it, without focusing it.
    /// Offers `mouse`, at `at` on the screen, to the focused pane's
    /// component when it falls on what its program shows, on top there:
    /// whether it took it. Shift keeps the mouse ctm's.
    fn offer_to_pane(&mut self, mouse: MouseEvent, at: Position) -> Option<PaneId> {
        let id = self.tree.focused()?;
        let area = self.hits.program_of(id)?;
        (!mouse.modifiers.contains(KeyModifiers::SHIFT)
            && area.contains(at)
            // On top there: not under a float drawn over it.
            && self.hits.at(at) == Some(Target::Pane(id))
            && self.send_mouse(id, mouse, at, area))
        .then_some(id)
    }

    /// Hands `mouse`, at `at` on the screen, to pane `id`'s component, as
    /// a cell of what its program shows (held to it): as drawn in this
    /// view, else as it was at the press (`was`: it left the view since).
    /// Whether it took it.
    fn send_mouse(&mut self, id: PaneId, mouse: MouseEvent, at: Position, was: Rect) -> bool {
        let inside = self.hits.program_of(id).unwrap_or(was);
        let from = self.hits.crop_of(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        let mut within = mouse;
        within.column =
            at.x.saturating_sub(inside.x)
                .min(inside.width.saturating_sub(1))
                .saturating_add(from.x);
        within.row =
            at.y.saturating_sub(inside.y)
                .min(inside.height.saturating_sub(1))
                .saturating_add(from.y);
        pane.instance.mouse(within)
    }

    /// A right-click on a pane its program does not take: the pane
    /// focused, the menu open on its PANE items.
    fn right_click(&mut self, at: Position) {
        if let Some(Target::Pane(pane)) = self.hits.at(at) {
            self.tree.set_focus(pane);
            self.after();
            self.run(&Command::Menu);
        }
    }

    /// A press starts a gesture ([`Gesture`]) that whoever took it keeps
    /// until the release, the one record of a press: its drag and
    /// release are its taker's alone, wherever they fall and whatever
    /// opened or moved since (a program is told of its release over an
    /// overlay, its pane gone from view; nothing of a press ctm or an
    /// overlay took).
    fn mouse(&mut self, mouse: MouseEvent) {
        // A press or a scroll is another key: a sequence's first key
        // waiting runs its own binding first, where the focus is now,
        // never later from wherever the click put it (or under a menu).
        if matches!(
            mouse.kind,
            MouseEventKind::Down(_) | MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        ) && let Some((keys, _)) = self.sequence.take()
        {
            let _ = self.run_waited(&keys);
            self.settle_mode(true);
        }
        let at = Position::new(mouse.column, mouse.row);
        let gesture = match mouse.kind {
            MouseEventKind::Drag(_) | MouseEventKind::Up(_) => self.mouse_held,
            _ => None,
        };
        if matches!(mouse.kind, MouseEventKind::Up(_)) {
            self.mouse_held = None;
        }
        if let Some(Gesture::Pane(id, was)) = gesture {
            self.send_mouse(id, mouse, at, was);
            return;
        }
        // A pick's release, over an overlay opened since the press: told
        // to its pane all the same, which would wait for it till the next.
        if let (MouseEventKind::Up(MouseButton::Left), Some(Gesture::Pick(pane))) =
            (mouse.kind, gesture)
        {
            self.released(pane);
            return;
        }
        // An overlay takes the click: a row of a list, or outside it.
        // The wheel moves its rows as the arrows do.
        if let Some(mut overlay) = self.overlay.take() {
            if let MouseEventKind::Down(_) = mouse.kind {
                self.mouse_held = Some(Gesture::Ctm);
            }
            let flow = match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => Some(overlay.click(at, self)),
                MouseEventKind::ScrollDown => Some(overlay.wheel(true, self)),
                MouseEventKind::ScrollUp => Some(overlay.wheel(false, self)),
                _ => None,
            };
            match flow {
                Some(flow) => self.flow(flow, overlay),
                None => self.overlay = Some(overlay),
            }
            return;
        }
        if self.held_drag(mouse.kind, gesture, at) {
            return;
        }
        if let Some(id) = self.offer_to_pane(mouse, at) {
            if let MouseEventKind::Down(_) = mouse.kind {
                let was = self.hits.program_of(id).unwrap_or_default();
                self.mouse_held = Some(Gesture::Pane(id, was));
            }
            // A program that reads the mouse has the click; the pane is
            // typed in from then on all the same.
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                self.clicked_into(id, false);
            }
            return;
        }
        if let MouseEventKind::Down(_) = mouse.kind {
            self.mouse_held = Some(Gesture::Ctm);
        }
        let target = self.hits.at(at);
        // The right button on a line between panes holds it, to resize
        // them by a drag; anywhere else, the pane's menu.
        if mouse.kind == MouseEventKind::Down(MouseButton::Right) {
            if !(self.grab_float_edge(target, at) || self.grab_border(target, at)) {
                self.right_click(at);
            }
            return;
        }
        if self.wheel_pans(target, mouse) {
            return;
        }
        let down = match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => None,
            MouseEventKind::ScrollDown => Some(true),
            MouseEventKind::ScrollUp => Some(false),
            _ => return,
        };
        if down.is_none()
            && (self.grab_grip(target, at)
                || self.grab_float_edge(target, at)
                || self.grab_border(target, at))
        {
            return;
        }
        if down.is_none()
            && let Some(Target::Pane(pane)) = target
            && self.pressed_in(pane, at, mouse.modifiers)
        {
            return;
        }
        if let Some(down) = down {
            match target {
                Some(Target::Pane(pane)) => self.scroll(pane, down),
                // Over a tabs' line (or a stack's titles): tab to tab.
                Some(Target::Tab(node)) => self.wheel_tabs(node, down),
                _ => {}
            }
            return;
        }
        self.left_click(target, at);
    }

    /// The rest of a press ctm holds (a floating pane by its top, a
    /// pick, a line between panes): a drag moves it. Whether it was one.
    fn held_drag(&mut self, kind: MouseEventKind, gesture: Option<Gesture>, at: Position) -> bool {
        match (kind, gesture) {
            (MouseEventKind::Drag(MouseButton::Left), Some(Gesture::Float(pane, from, float))) => {
                // Moved: not a click, so no half of a double one.
                if at != from {
                    self.last_grip = None;
                }
                self.drag_float((pane, from, float), at);
                true
            }
            (
                MouseEventKind::Drag(MouseButton::Left | MouseButton::Right),
                Some(Gesture::FloatSize(pane, edges, from, float)),
            ) => {
                self.size_float((pane, edges, from, float), at);
                true
            }
            (MouseEventKind::Drag(MouseButton::Left), Some(Gesture::Pick(pane))) => {
                self.drag(pane, at);
                true
            }
            (MouseEventKind::Drag(MouseButton::Left), Some(Gesture::Lift(pane, from))) => {
                if at != from {
                    self.lift(pane, at);
                }
                true
            }
            // A floating pane's grip let go where it went down: a click;
            // a second soon after, the pane tiled again where it was.
            (MouseEventKind::Up(MouseButton::Left), Some(Gesture::Float(pane, _, _)))
                if self.lifted.take() == Some(pane) =>
            {
                true
            }
            (MouseEventKind::Up(MouseButton::Left), Some(Gesture::Float(pane, from, _)))
                if at == from =>
            {
                let now = std::time::Instant::now();
                let double = self.last_grip.is_some_and(|(when, on)| {
                    on == pane && now.duration_since(when) < Self::DOUBLE
                });
                self.last_grip = if double { None } else { Some((now, pane)) };
                if double {
                    self.tree.tile_back(pane);
                    self.after();
                }
                true
            }
            // Let go where it went down: a click on the pane.
            (MouseEventKind::Up(MouseButton::Left), Some(Gesture::Lift(pane, from))) => {
                self.left_click(Some(Target::Pane(pane)), from);
                true
            }
            (
                MouseEventKind::Drag(MouseButton::Left | MouseButton::Right),
                Some(Gesture::Border {
                    before,
                    after,
                    across,
                }),
            ) => {
                self.drag_border(before, after, across, at);
                true
            }
            // The rest of a press ctm took: its own.
            (MouseEventKind::Drag(_) | MouseEventKind::Up(_), Some(_)) => true,
            _ => false,
        }
    }

    /// Over a place too small for its pane, the wheel sideways (or with
    /// Shift) pans along it: whether it did.
    fn wheel_pans(&mut self, target: Option<Target>, mouse: MouseEvent) -> bool {
        let Some(Target::Pane(pane)) = target else {
            return false;
        };
        if !self.pans.contains_key(&pane) {
            return false;
        }
        let shift = mouse.modifiers.contains(KeyModifiers::SHIFT);
        let right = match mouse.kind {
            MouseEventKind::ScrollRight => true,
            MouseEventKind::ScrollLeft => false,
            MouseEventKind::ScrollDown if shift => true,
            MouseEventKind::ScrollUp if shift => false,
            _ => return false,
        };
        self.pan(pane, right);
        true
    }

    /// Place `pane`, too small for the pane it shows, panned four columns
    /// right (else left), as far as the pane goes (the draw stops it).
    pub(crate) fn pan(&mut self, pane: PaneId, right: bool) {
        let at = self.pans.entry(pane).or_insert(0);
        *at = if right {
            at.saturating_add(PAN_STEP)
        } else {
            at.saturating_sub(PAN_STEP)
        };
    }

    /// A pane clicked, `other` than the one focused before: focused and in
    /// INPUT, to type in at once (INPUT's pane the one clicked, so the
    /// focus moving does not end it). VISUAL stays when the click is in
    /// its own pane: there a click moves the selection.
    fn clicked_into(&mut self, pane: PaneId, other: bool) {
        if self.mode == INPUT_MODE {
            if other {
                self.mode_pane = Some(pane);
            }
        } else if other || self.mode != VISUAL_MODE {
            self.run(&Command::Mode(INPUT_MODE.to_owned()));
        }
    }

    /// A left click on `target` (none: nothing there), outside any pane's
    /// own handling.
    fn left_click(&mut self, target: Option<Target>, at: Position) {
        self.message = None;
        // A double click is two on one pane: anything else between ends it.
        if !matches!(target, Some(Target::Pane(_))) {
            self.last_click = None;
        }
        match target {
            Some(Target::Workspace(n)) => {
                self.run(&Command::Workspace(crate::command::WorkspaceArg::Number(n)));
            }
            Some(Target::Tab(node)) => {
                self.act("click");
                if let Some(pane) = self
                    .tree
                    .focused_leaf_under(node)
                    .and_then(|leaf| self.tree.pane_at(leaf))
                {
                    self.tree.set_focus(pane);
                }
            }
            Some(Target::Pane(pane)) => {
                self.act("click");
                let other = self.tree.focused() != Some(pane);
                self.tree.set_focus(pane);
                self.clicked_into(pane, other);
                self.click_in(pane, at);
            }
            Some(Target::Menu) => {
                self.act("click");
                self.run(&Command::Menu);
            }
            Some(Target::Notices) => {
                self.run(&Command::Notices(crate::command::NoticesArg::List));
            }
            Some(Target::Group(node)) => {
                self.act("click");
                let _ = self.tree.focus_node(node);
            }
            Some(Target::Reach(pane)) => {
                self.act("click");
                if let Err(why) = self.bring_into_view(pane) {
                    self.fail(why);
                }
            }
            Some(Target::Monitor) | None => return,
        }
        self.after();
    }

    /// How many panes the jump list keeps.
    const JUMPS: usize = 50;

    /// Puts the focused pane on the jump list when the focus moved to
    /// another (not by a jump): what was ahead of it goes, as in vim.
    fn note_jump(&mut self) {
        if std::mem::take(&mut self.jumps.jumping) {
            return;
        }
        let Some(pane) = self.tree.focused() else {
            return;
        };
        let jumps = &mut self.jumps;
        if jumps.panes.get(jumps.at) == Some(&pane) {
            return;
        }
        jumps.panes.truncate(jumps.at + 1);
        jumps.panes.push(pane);
        if jumps.panes.len() > Self::JUMPS {
            jumps.panes.remove(0);
        }
        jumps.at = jumps.panes.len() - 1;
    }

    /// The workspace menu's name on the bar ([`Components::menu_name`]).
    pub(crate) fn menu_name(&self) -> String {
        self.components.menu_name()
    }

    /// What the host adds to the workspace menu.
    pub(crate) fn host_menu(&self) -> Vec<(String, Vec<crate::MenuEntry>)> {
        self.components.menu()
    }

    /// What pane `pane`'s component adds to its menu.
    pub(crate) fn pane_menu(&self, pane: PaneId) -> Vec<(String, Vec<crate::MenuEntry>)> {
        self.panes
            .get(&pane)
            .map(|found| found.instance.menu())
            .unwrap_or_default()
    }

    /// Runs action `action` of pane `pane`'s component, as its key would,
    /// and does what it asks.
    pub(crate) fn act_on_pane(&mut self, pane: PaneId, action: &str) {
        self.pane_act(pane, &crate::keymap::Act::named(action));
    }

    /// Whether pane `pane` gives its last line to a status line: the one
    /// test, for drawing it and for sizing what the pane holds. Whether
    /// it has the focus changes nothing, so the focus moving never
    /// resizes a program: the focused pane draws its whole line there,
    /// every other a faint one.
    pub(crate) fn bar_held(&self, pane: PaneId) -> bool {
        self.panes
            .get(&pane)
            .is_some_and(|found| self.statusbars.holds(found.bar))
    }

    /// When panes show their status bars (`:set statusbars`).
    pub const fn set_statusbars(&mut self, bars: crate::chrome::frame::Bars) {
        self.statusbars = bars;
    }

    /// Which panes' lines show (`:set borders`).
    pub const fn set_borders(&mut self, outline: crate::chrome::frame::Outline) {
        self.shows.outline = outline;
    }

    /// Whether the idle command line shows the keys of what has the
    /// focus (`:set hints`).
    pub const fn set_line_hints(&mut self, shown: bool) {
        self.shows.hints = shown;
    }

    /// Whether pane `pane` shows line numbers: as set for it, else as the
    /// config says.
    pub(crate) fn numbers_shown(&self, pane: PaneId) -> bool {
        self.panes
            .get(&pane)
            .and_then(|found| found.numbers)
            .unwrap_or(self.config.numbers)
    }

    /// The command the focused pane's own key `chord` runs: one bound
    /// while it runs (`bind`), else its kind's (`pane "terminal" {
    /// bindsym ... }`). A plain key only in COMMAND, with nothing pending
    /// and the pane taking no text; a `$mod` key from any mode.
    pub(crate) fn pane_key(&self, chord: Chord) -> Option<Command> {
        if !chord.modifier
            && (self.mode != DEFAULT_MODE || !self.reader.is_idle() || self.gives_way(chord))
        {
            return None;
        }
        let found = self.panes.get(&self.tree.focused()?)?;
        match found.own_keys.iter().find(|(bound, _)| *bound == chord) {
            // Let go here (`unbind`): COMMAND's, as if never bound.
            Some((_, Command::Nop)) => None,
            Some((_, command)) => Some(command.clone()),
            None => self
                .config
                .binding(&crate::config::pane_mode(&found.component), &chord)
                .cloned(),
        }
    }

    /// The focused pane's own keys and commands, each with what it runs:
    /// its own (`bind`, `define`) first, then its kind's not overridden.
    pub(crate) fn pane_owns(&self) -> PaneOwns {
        self.tree
            .focused()
            .map_or_else(|| (Vec::new(), Vec::new()), |pane| self.pane_owns_of(pane))
    }

    /// Pane `id`'s own keys and commands, as [`Self::pane_owns`].
    pub(crate) fn pane_owns_of(&self, id: PaneId) -> PaneOwns {
        let Some(found) = self.panes.get(&id) else {
            return (Vec::new(), Vec::new());
        };
        let mut keys = found.own_keys.clone();
        for (chord, command) in self
            .config
            .modes
            .get(&crate::config::pane_mode(&found.component))
            .into_iter()
            .flatten()
        {
            if !keys.iter().any(|(bound, _)| bound == chord) {
                keys.push((*chord, command.clone()));
            }
        }
        // One let go here hides its kind's, and is no key itself.
        keys.retain(|(_, command)| *command != Command::Nop);
        let mut commands = found.own_commands.clone();
        for (name, command) in self
            .config
            .pane_commands
            .get(&found.component)
            .into_iter()
            .flatten()
        {
            if !commands.iter().any(|(known, _)| known == name) {
                commands.push((name.clone(), command.clone()));
            }
        }
        (keys, commands)
    }

    /// The command the focused pane's own command `name` runs.
    pub(crate) fn pane_command(&self, name: &str) -> Option<Command> {
        self.pane_owns()
            .1
            .into_iter()
            .find(|(known, _)| known == name)
            .map(|(_, command)| command)
    }

    /// `bind`, `unbind`, `define`: the focused pane's own keys and
    /// commands, while it runs.
    pub(crate) fn pane_own(&mut self, command: &Command) {
        // Read as the config's `pane` block reads its keys: a key no
        // terminal sends refused, Alt as `$mod`. A name of ctm's is the
        // pane's own here, looked up first as every way to it looks up.
        let chord = match command {
            Command::PaneBind(chord, _) | Command::PaneUnbind(chord) => {
                match self.config.binding_chord(*chord) {
                    Ok(chord) => Some(chord),
                    Err(why) => return self.fail(why),
                }
            }
            _ => None,
        };
        let Some(id) = self.tree.focused().filter(|id| self.panes.contains_key(id)) else {
            self.message = Some("no pane has the focus".to_owned());
            return;
        };
        let kind_binds = |manager: &Self, chord: Chord| {
            manager.panes.get(&id).is_some_and(|found| {
                manager
                    .config
                    .binding(&crate::config::pane_mode(&found.component), &chord)
                    .is_some()
            })
        };
        let of_kind = chord.is_some_and(|chord| kind_binds(self, chord));
        let Some(found) = self.panes.get_mut(&id) else {
            return;
        };
        let said = match (command, chord) {
            (Command::PaneBind(_, run), Some(chord)) => {
                found.own_keys.retain(|(bound, _)| *bound != chord);
                found.own_keys.push((chord, (**run).clone()));
                format!("{chord} runs {run} in this pane")
            }
            (Command::PaneUnbind(_), Some(chord)) => {
                let before = found.own_keys.len();
                found.own_keys.retain(|(bound, _)| *bound != chord);
                // Its kind's (the config's `pane` block): hidden here, as
                // the KEYS menu lists it among this pane's own.
                if of_kind {
                    found.own_keys.push((chord, Command::Nop));
                }
                if found.own_keys.len() == before && !of_kind {
                    format!("{chord} is no key of this pane's own")
                } else {
                    format!("{chord} let go")
                }
            }
            (Command::PaneDefine(name, run), _) => {
                found.own_commands.retain(|(known, _)| known != name);
                found.own_commands.push((name.clone(), (**run).clone()));
                format!(":{name} runs {run} in this pane")
            }
            _ => return,
        };
        self.message = Some(said);
    }

    /// What the focused pane shows and has of its own: its status line
    /// pinned (`statusbar`), its line numbers (`numbers`), its own keys
    /// and commands (`bind`, `unbind`, `define`).
    pub(crate) fn pane_setting(&mut self, command: &crate::command::Command) {
        match command {
            crate::command::Command::StatusBar => self.toggle_bar(),
            crate::command::Command::Numbers(on) => self.set_numbers(*on),
            _ => self.pane_own(command),
        }
    }

    /// `numbers [on|off]`: the focused pane's line numbers as said, else
    /// the other way from how they show.
    pub(crate) fn set_numbers(&mut self, on: Option<bool>) {
        let Some(pane) = self.tree.focused() else {
            return;
        };
        let on = on.unwrap_or(!self.numbers_shown(pane));
        if let Some(found) = self.panes.get_mut(&pane) {
            found.numbers = Some(on);
            self.kept.remove(&pane);
            self.message = Some(
                if on {
                    "line numbers on"
                } else {
                    "line numbers off"
                }
                .to_owned(),
            );
        }
    }

    /// `zS`: pins the focused pane's status bar the other way from how
    /// it shows now.
    pub(crate) fn toggle_bar(&mut self) {
        let Some(pane) = self.tree.focused() else {
            return;
        };
        let shown = self.bar_held(pane);
        if let Some(found) = self.panes.get_mut(&pane) {
            found.bar = Some(!shown);
            self.message = Some(
                if shown {
                    "status bar hidden"
                } else {
                    "status bar shown"
                }
                .to_owned(),
            );
        }
    }

    /// The keys likely next in pane `pane`, as (keys, title), five at
    /// most: in a mode that takes text, that mode's own; else those the
    /// model saw follow the last key, then the component's main ones
    /// ([`crate::Component::hints`]). Kept until the pane, its mode or
    /// the last key changes.
    pub(crate) fn hints_for(&mut self, pane: PaneId) -> Vec<(String, String)> {
        let Some(found) = self.panes.get(&pane) else {
            return Vec::new();
        };
        let key = (found.mode.clone(), self.model.keys.at.clone());
        if let Some((at, hints)) = self.hints.get(&pane)
            && *at == key
        {
            return hints.clone();
        }
        let keymaps = found.keymaps(&self.config);
        let Some(mode) = keymaps.mode(&found.mode) else {
            return Vec::new();
        };
        let shown = |bind: &crate::keymap::Bind| (bind.keys_text(), bind.title().to_lowercase());
        let hints: Vec<(String, String)> = if mode.text {
            mode.binds.iter().take(5).map(shown).collect()
        } else {
            let likely = self
                .model
                .keys
                .at
                .as_deref()
                .map(|at| self.model.keys.following(at))
                .unwrap_or_default();
            let mut actions: Vec<String> = likely
                .into_iter()
                .filter_map(|(chord, _)| {
                    let chord = chord.rsplit(' ').next().unwrap_or(&chord).to_owned();
                    mode.binds
                        .iter()
                        .find(|bind| bind.keys_text() == chord)
                        .map(|bind| bind.action.clone())
                })
                .collect();
            actions.extend(found.instance.hints());
            let mut seen = std::collections::HashSet::new();
            actions
                .into_iter()
                .filter(|action| seen.insert(action.clone()))
                .filter_map(|action| mode.binds.iter().find(|bind| bind.action == action))
                .take(5)
                .map(shown)
                .collect()
        };
        self.hints.insert(pane, (key, hints.clone()));
        hints
    }

    /// How soon a second click on the same cell is a double click.
    const DOUBLE: std::time::Duration = std::time::Duration::from_millis(400);

    /// Hands a click at `at` to pane `pane`'s component, where it falls
    /// inside it (a second on the same cell soon after: a double click),
    /// and does what it asks.
    fn click_in(&mut self, pane: PaneId, at: Position) {
        let Some(within) = self.hits.cell_of(pane, at) else {
            return;
        };
        let now = std::time::Instant::now();
        let double = self.last_click.is_some_and(|(when, on, was)| {
            on == pane && was == at && now.duration_since(when) < Self::DOUBLE
        });
        self.last_click = if double { None } else { Some((now, pane, at)) };
        let name = self.pane_name(pane);
        let Some(found) = self.panes.get_mut(&pane) else {
            return;
        };
        let mut ctx = PaneCtx {
            id: pane,
            name: &name,
            model: &mut found.model,
            message: &mut self.message,
            mode: &mut found.mode,
            failed: None,
        };
        let outcome = found.instance.click(within, double, &mut ctx);
        self.follow(pane, outcome);
    }

    /// Runs a command by its text, as the command line does.
    ///
    /// # Errors
    ///
    /// The text is no command.
    pub fn command(&mut self, text: &str) -> Result<Vec<Effect<A>>, crate::command::CommandError> {
        let command = self.resolve(text)?;
        self.message = None;
        self.failure = None;
        self.run(&command);
        self.after();
        Ok(std::mem::take(&mut self.effects))
    }

    fn key(&mut self, event: KeyEvent) {
        let Some(raw) = input::chord(&event) else {
            return;
        };
        let once = self.once.as_ref().map(|once| once.mode.clone());
        self.read_key(raw);
        // A key read in a mode entered for one: back where it was entered
        // from, unless it waits for more (a prefix, a sequence).
        if let Some(mode) = once
            && !self.prefix_pending
            && self.sequence.is_none()
            && self.once.as_ref().is_some_and(|once| once.mode == mode)
            && let Some(once) = self.once.take()
        {
            self.end_once(once);
        }
    }

    /// Back from a mode entered for one key to the mode it was entered
    /// from, when the key left it there: INPUT only on the pane it was
    /// on (INPUT ends when the focus leaves its pane), else COMMAND.
    fn end_once(&mut self, once: Once) {
        if self.mode != once.mode {
            return;
        }
        let back = if once.from == INPUT_MODE
            && self.tree.focused() != once.pane
            && self.config.home != INPUT_MODE
        {
            DEFAULT_MODE.to_owned()
        } else {
            once.from
        };
        self.mode = back;
        self.mode_since = std::time::Instant::now();
        self.mode_pane = self.tree.focused();
    }

    /// Whether `chord`, a `$mod` key in INPUT, is the focused program's
    /// by `passthrough` (`passthrough nvim`): never INPUT's own (the way
    /// out), nor, with `keys simple` (no way out of INPUT, none needed),
    /// the leader's, every other action's way in.
    fn passes_through(&self, chord: Chord) -> bool {
        if self.mode != INPUT_MODE
            || !chord.modifier
            || self.config.passthrough.is_empty()
            || self.config.binding(INPUT_MODE, &chord).is_some()
            || (self.config.home == INPUT_MODE
                && self.config.mode_binding(DEFAULT_MODE, &chord) == Some(&Command::Leader))
            || !self.focused_takes_raw()
        {
            return false;
        }
        self.tree
            .focused()
            .and_then(|id| self.panes.get(&id))
            .and_then(|pane| pane.instance.foreground())
            .is_some_and(|program| self.config.passes(&program, &chord))
    }

    /// Hands `chord` to the focused terminal as it was typed: a `$mod`
    /// key as Alt with the key, or the prefix and then the key.
    fn hand_typed(&mut self, chord: Chord) {
        if !chord.modifier {
            self.hand_raw(chord);
            return;
        }
        match self.config.modkey {
            ModKey::Alt => self.hand_raw(Chord {
                alt: true,
                ..chord.as_typed()
            }),
            ModKey::Prefix(prefix) => {
                self.hand_raw(prefix);
                self.hand_raw(chord.as_typed());
            }
        }
    }

    /// A key while a timer is up: it holds every key but its unlock, as
    /// written or as `$mod` makes it.
    fn locked_key(&mut self, raw: Chord) {
        {
            let unlock = self.config.timer.unlock;
            let resolved = match self.config.modkey {
                ModKey::Alt if raw.alt => Some(Chord { alt: false, ..raw }.under_mod()),
                ModKey::Prefix(_) if self.prefix_pending => {
                    self.prefix_pending = false;
                    Some(raw.under_mod())
                }
                // The prefix arms the next key, the unlock's.
                ModKey::Prefix(prefix) if raw == prefix => {
                    self.prefix_pending = true;
                    return;
                }
                ModKey::Alt | ModKey::Prefix(_) => None,
            };
            if unlock.is_some() && (unlock == Some(raw) || unlock == resolved) {
                if let Some(mut overlay) = self.overlay.take() {
                    overlay.closed(self);
                }
                self.message = Some("timer stopped: its line not run".to_owned());
                self.after();
            }
        }
    }

    fn read_key(&mut self, raw: Chord) {
        if self.overlay.as_ref().is_some_and(|overlay| overlay.locks()) {
            self.locked_key(raw);
            return;
        }
        let Some(chord) = self.resolve_mod(raw) else {
            return;
        };
        // After `pass`: this key is the program's as typed, whatever it is.
        if std::mem::take(&mut self.pass_next) {
            self.reader.reset();
            self.hand_typed(chord);
            self.after();
            return;
        }
        if chord.modifier {
            self.guide.greeted();
        }
        self.message = None;
        // The focus may have moved since the last key (a click, the host):
        // the mode is the pane's it is on now.
        self.settle_mode(false);
        if let Some(mut overlay) = self.overlay.take() {
            // The way out works from anywhere: an overlay takes every key
            // but the `$mod` key that leaves.
            let leaving = (!overlay.locks()).then(|| self.leaving(chord)).flatten();
            let chord = overlay_chord(chord, overlay.passes_keys_on());
            let flow = match leaving {
                Some(command) => Flow::Run(command),
                None => overlay.key(chord, self),
            };
            if matches!(flow, Flow::Pass) {
                overlay.closed(self);
            } else {
                self.flow(flow, overlay);
                return;
            }
        }
        // A program given `$mod` keys (`passthrough nvim`) has them in
        // INPUT, before any of imux's.
        if self.passes_through(chord) {
            self.reader.reset();
            self.hand_typed(chord);
            return;
        }
        // A key sequence of the mode's (`]e`): waited on, or run.
        if self.sequence_key(chord) {
            self.model.pressed(&chord.to_string());
            self.settle_mode(true);
            self.after();
            return;
        }
        // The focused pane's own keys (`bind`, its kind's `pane` block):
        // a `$mod` key from any mode, a plain one in COMMAND, as COMMAND's.
        if let Some(command) = self.pane_key(chord) {
            self.reader.reset();
            self.path = None;
            self.run(&command);
            self.model.pressed(&chord.to_string());
            self.settle_mode(true);
            self.after();
            return;
        }
        // A pane that takes every key (a terminal) has each but `$mod`'s
        // in INPUT, and in its own reading mode while it does (a search
        // typed in its scrollback).
        if !chord.modifier
            && self.focused_takes_raw()
            && (self.mode == INPUT_MODE || self.focused_deep())
        {
            self.reader.reset();
            self.hand_raw(chord);
            return;
        }
        // In INPUT a `$mod` key that neither INPUT nor the `$mod` layer
        // binds is the program's (Alt+b, Alt+f in a shell), and so is one
        // that would only enter INPUT (`keys simple` takes INPUT's
        // `$mod+i` away: COMMAND's enters INPUT, a key for nothing here).
        let nothing_here = |command: &Command| matches!(command, Command::Mode(mode) if self.config.entered(mode) == INPUT_MODE);
        if chord.modifier
            && self.mode == INPUT_MODE
            && self.focused_takes_raw()
            && self
                .config
                .mode_binding(INPUT_MODE, &chord)
                .is_none_or(nothing_here)
        {
            self.reader.reset();
            self.hand_typed(chord);
            return;
        }
        // A key of the mode's own (VISUAL's `l`) keeps the mode as it
        // moves the focus; so does any key but in INPUT, which ends with
        // the focus leaving its pane.
        let own = self.mode != INPUT_MODE || self.config.binding(&self.mode, &chord).is_some();
        self.input_ended = self.input_ended.filter(|_| chord.modifier);
        let handled = if self.mode == DEFAULT_MODE {
            self.key_in_default(chord)
        } else {
            self.mode_since = std::time::Instant::now();
            // INPUT's keys are the pane's; in VISUAL, its reading mode's.
            let pane_s = !chord.modifier
                && (self.mode == INPUT_MODE
                    || (self.focused_deep()
                        && (!self.reader.is_idle() || self.focused_binds_first(chord))));
            if pane_s {
                self.hand_to_component(chord)
            } else {
                self.key_in_mode(chord)
            }
        };
        if handled {
            // COMMAND's keys and the pane's typing as they are; another
            // mode's after its name.
            let pressed = if self.mode == DEFAULT_MODE || self.mode == INPUT_MODE {
                chord.to_string()
            } else {
                format!("{} {chord}", self.mode)
            };
            self.model.pressed(&pressed);
            self.settle_mode(own);
            self.after();
        }
    }

    /// Starts a timer over the whole screen (what is left out, the
    /// config's), or stops the one up.
    pub(crate) fn timer(&mut self, arg: &crate::command::TimerArg) {
        use crate::command::TimerArg;
        let defaults = self.config.timer.clone();
        match arg {
            TimerArg::Cancel => {
                if self.overlay.as_ref().is_some_and(|overlay| overlay.locks()) {
                    if let Some(mut overlay) = self.overlay.take() {
                        overlay.closed(self);
                    }
                    self.message = Some("timer stopped: its line not run".to_owned());
                } else {
                    self.message = Some("no timer is up".to_owned());
                }
            }
            TimerArg::Start { span, exec } => {
                let span = span.unwrap_or(defaults.span);
                let exec = exec.clone().or(defaults.exec);
                // Under the digits, the config's text and nothing else.
                let mut timer = crate::widget::Timer::new(span, defaults.text);
                if let Some(crate::config::Rgb(r, g, b)) = defaults.colour {
                    timer = timer.colour(ratatui::style::Color::Rgb(r, g, b));
                }
                self.open_overlay(Box::new(crate::chrome::timer::TimerLock::new(timer, exec)));
            }
        }
    }

    /// As time passes with no key: an overlay that has something to do
    /// by now (a timer done) does it. The effects to carry out, and
    /// whether anything changed.
    pub fn tick(&mut self) -> (bool, Vec<Effect<A>>) {
        self.operator_idle();
        self.speculate_idle();
        if self.sequence_timed_out() {
            return (true, std::mem::take(&mut self.effects));
        }
        let Some(mut overlay) = self.overlay.take() else {
            return (false, Vec::new());
        };
        let Some(flow) = overlay.tick(self) else {
            self.overlay = Some(overlay);
            return (false, Vec::new());
        };
        self.flow(flow, overlay);
        (true, std::mem::take(&mut self.effects))
    }

    /// Keeps the mode with the focus: a pane in a mode not its first is
    /// in VISUAL (and back where it was from when the pane went there on
    /// its own), and INPUT ends when the focus moves to another pane,
    /// unless `carry`: a pane the focus comes to starts in COMMAND.
    pub(crate) fn settle_mode(&mut self, carry: bool) {
        self.settle_visual();
        let now = self.tree.focused();
        if now == self.mode_pane {
            return;
        }
        self.mode_pane = now;
        // With INPUT the home mode (`keys simple`), typing goes on to the
        // pane the focus comes to.
        if !carry && self.mode == INPUT_MODE && self.config.home != INPUT_MODE {
            DEFAULT_MODE.clone_into(&mut self.mode);
            self.mode_since = std::time::Instant::now();
            self.input_ended = Some(std::time::Instant::now());
        }
    }

    /// A pane in a mode not its first, nor one taking text (a terminal's
    /// scrollback), is in VISUAL: entered when it went there on its own,
    /// and left for where it was from when it is back in its first.
    fn settle_visual(&mut self) {
        let deep = self.focused_deep();
        if deep && self.mode != VISUAL_MODE {
            self.visual_from = Some(std::mem::replace(&mut self.mode, VISUAL_MODE.to_owned()));
            self.mode_since = std::time::Instant::now();
        } else if !deep
            && self.mode == VISUAL_MODE
            && let Some(from) = self.visual_from.take()
        {
            self.mode = from;
            self.mode_since = std::time::Instant::now();
        }
    }

    /// Whether the focused pane is in a mode not its first that takes no
    /// text: its own reading mode, below VISUAL (a terminal's SCROLL).
    pub(crate) fn focused_deep(&self) -> bool {
        let Some(pane) = self.tree.focused().and_then(|id| self.panes.get(&id)) else {
            return false;
        };
        let keymaps = pane.keymaps(&self.config);
        keymaps
            .default_mode()
            .is_some_and(|first| first != pane.mode)
            && keymaps.mode(&pane.mode).is_some_and(|mode| !mode.text)
    }

    /// Puts the focused pane back in its first mode, its component told
    /// as when the focus leaves it: VISUAL ended under its reading mode.
    pub(crate) fn leave_deep(&mut self) {
        if !self.focused_deep() {
            return;
        }
        if let Some(pane) = self.tree.focused().and_then(|id| self.panes.get_mut(&id)) {
            let first = pane
                .instance
                .keymaps()
                .default_mode()
                .unwrap_or_default()
                .to_owned();
            pane.mode = first;
            pane.instance.focus_lost();
        }
        self.reader.reset();
    }

    /// Opens `overlay`, the one open closed first (its `closed` run: a
    /// preview put back, a pin let go), by whatever opens it: a key, a
    /// command from outside, the host's chooser. Refused while the one
    /// open holds every key (the timer), as a key is.
    pub(crate) fn open_overlay(&mut self, overlay: Box<dyn Overlay<A>>) {
        if self.overlay.as_ref().is_some_and(|open| open.locks()) {
            self.fail("the timer holds the screen until it is done".to_owned());
            return;
        }
        if let Some(mut open) = self.overlay.take() {
            open.closed(self);
        }
        self.overlay = Some(overlay);
    }

    /// Does what an overlay asked for after a key.
    fn flow(&mut self, flow: Flow, mut overlay: Box<dyn Overlay<A>>) {
        match flow {
            Flow::Stay => {
                self.overlay = Some(overlay);
                return;
            }
            Flow::Close | Flow::Pass => overlay.closed(self),
            Flow::Run(command) => {
                overlay.closed(self);
                match self.kill_owner.take() {
                    Some(id) => self.pane_run_confirmed(id, &command),
                    None => self.run(&command),
                }
            }
            Flow::Focus(pane) => {
                overlay.closed(self);
                self.tree.set_focus(pane);
            }
            Flow::Paste(pane, text) => {
                overlay.closed(self);
                self.tree.set_focus(pane);
                self.paste_in(pane, &text, false);
            }
        }
        self.after();
    }

    /// Tells `$mod` from the key as the terminal sent it. None when the
    /// key was the prefix itself, which only arms the next key.
    fn resolve_mod(&mut self, mut chord: Chord) -> Option<Chord> {
        match self.config.modkey {
            ModKey::Alt if chord.alt => {
                chord.alt = false;
                Some(chord.under_mod())
            }
            ModKey::Prefix(_) if self.prefix_pending => {
                self.prefix_pending = false;
                Some(chord.under_mod())
            }
            ModKey::Prefix(prefix) if chord == prefix => {
                self.prefix_pending = true;
                self.message = Some(format!("{}: waiting for a key", self.config.modkey.name()));
                None
            }
            ModKey::Alt | ModKey::Prefix(_) => Some(chord),
        }
    }

    /// Whether the focused pane is in its default mode and binds no Esc
    /// there: Esc then goes up a level.
    fn focused_leaves_on_esc(&self) -> bool {
        self.focused_lacks("Esc")
    }

    /// Whether the focused pane is in its default mode and binds no key
    /// `keys` there: what ctm's own fallbacks (Esc, `t`) wait for.
    fn focused_lacks(&self, keys: &str) -> bool {
        let Some(pane) = self.tree.focused().and_then(|id| self.panes.get(&id)) else {
            return false;
        };
        let keymaps = pane.keymaps(&self.config);
        // A pane of no modes lacks every key; one with modes, in another
        // than its first, lacks none.
        if keymaps
            .default_mode()
            .is_some_and(|default| default != pane.mode)
        {
            return false;
        }
        keymaps
            .mode(&pane.mode)
            .is_none_or(|mode| !mode.binds.iter().any(|bind| bind.keys_text() == keys))
    }

    fn key_in_default(&mut self, chord: Chord) -> bool {
        // A container's own keys (arrows in tabs) before COMMAND's, while
        // the pane is in its first mode with nothing pending.
        if !chord.modifier
            && let Some(command) = self.container_key(chord)
        {
            self.run(&command);
            return true;
        }
        let bound = self.config.mode_binding(DEFAULT_MODE, &chord).cloned();
        match bound {
            // ctm's own plain keys (`:`, Space, `?`) give way while the
            // pane takes text or reads a sequence; `$mod` keys never do.
            Some(command)
                if chord.modifier || (self.reader.is_idle() && !self.gives_way(chord)) =>
            {
                self.reader.reset();
                if chord.modifier && self.path_digit(&command) {
                    return true;
                }
                self.path = None;
                self.run(&command);
                true
            }
            None if chord.modifier => false,
            // A container focused: Esc goes up again, Enter back down.
            None if self.tree.scoped_container().is_some()
                && !chord.ctrl
                && !chord.alt
                && matches!(chord.key, Key::Esc | Key::Enter) =>
            {
                let to = if chord.key == Key::Esc {
                    FocusArg::Parent
                } else {
                    FocusArg::Child
                };
                self.run(&Command::Focus(to));
                true
            }
            // Esc in a pane's NORMAL with nothing pending, where the pane
            // has no Esc of its own: up one level, as `$mod+a`. (Not in a
            // terminal: COMMAND is where Esc comes back to.)
            None if chord.key == Key::Esc
                && !chord.ctrl
                && !chord.alt
                && self.reader.is_idle()
                && !self.focused_takes_raw()
                && self.focused_leaves_on_esc() =>
            {
                self.run(&Command::Focus(FocusArg::Parent));
                true
            }
            // Esc in COMMAND on a terminal: already where Esc comes back
            // to, so nothing to do and nothing missed (the program sees
            // keys in INPUT only).
            None if chord.key == Key::Esc
                && !chord.ctrl
                && !chord.alt
                && self.mode == DEFAULT_MODE
                && self.focused_takes_raw() =>
            {
                true
            }
            _ => self.hand_to_component(chord),
        }
    }

    /// What `chord` runs in the containers around the focused pane,
    /// innermost first (`tabbed bindsym Left tab previous`): none while
    /// the pane takes text, is in a mode not its first, or reads keys.
    fn container_key(&self, chord: Chord) -> Option<Command> {
        if chord.modifier || self.focused_takes_text() || !self.reader.is_idle() {
            return None;
        }
        let pane = self.tree.focused()?;
        let found = self.panes.get(&pane)?;
        let first = found.keymaps(&self.config);
        if first.default_mode() != Some(found.mode.as_str()) {
            return None;
        }
        let leaf = self.tree.leaf(pane)?;
        self.tree.ancestors(leaf).into_iter().find_map(|node| {
            let layout = self.tree.container(node)?.layout.keys_word()?;
            self.config
                .modes
                .get(&crate::config::layout_mode(layout))?
                .iter()
                .find(|(bound, _)| *bound == chord)
                .map(|(_, command)| command.clone())
        })
    }

    fn key_in_mode(&mut self, chord: Chord) -> bool {
        let bound = self.config.mode_binding(&self.mode, &chord).cloned();
        if self.action.is_none() {
            self.action = Some("mode");
        }
        match bound {
            Some(command) if self.path_digit(&command) => {}
            Some(command) => {
                self.path = None;
                self.run(&command);
            }
            // A mode entered for one key: any other key only goes back.
            None if self
                .once
                .as_ref()
                .is_some_and(|once| once.mode == self.mode) => {}
            // Something happened: the key did nothing here. `?` has the keys.
            None => {
                self.operator_missed(&chord.to_string());
                self.message = Some(format!(
                    "{} is no key in {} · {} shows them",
                    self.show_chord(chord),
                    crate::config::mode_word(&self.mode),
                    self.help_key()
                ));
            }
        }
        true
    }

    /// Whether the focused pane takes every key ([`crate::Component::raw_keys`]).
    pub(crate) fn focused_takes_raw(&self) -> bool {
        self.tree
            .focused()
            .is_some_and(|id| self.pane_takes_raw(id))
    }

    /// Whether text put back goes into pane `id`
    /// ([`crate::Component::takes_paste`]).
    #[must_use]
    pub fn pane_takes_paste(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .is_some_and(|pane| pane.instance.takes_paste())
    }

    /// Whether pane `id`'s component has a command of its own named
    /// `word` (a terminal's and a feed's `send` and `key`): what a call
    /// typing into a pane asks first.
    #[must_use]
    pub fn pane_has_command(&self, id: PaneId, word: &str) -> bool {
        self.panes.get(&id).is_some_and(|pane| {
            pane.instance
                .commands()
                .iter()
                .any(|(name, _)| name.split_whitespace().next() == Some(word))
        })
    }

    /// Whether pane `id` takes every key, as a terminal does
    /// ([`crate::Component::raw_keys`]).
    #[must_use]
    pub fn pane_takes_raw(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .is_some_and(|pane| pane.instance.raw_keys())
    }

    /// Hands `chord` as it is to the focused pane's component.
    fn hand_raw(&mut self, chord: Chord) {
        let Some(id) = self.tree.focused() else {
            return;
        };
        let name = self.pane_name(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        // Typing is using it: counted, never what was typed.
        pane.usage.typed(ctm_core::usage::now_ms());
        let mut ctx = PaneCtx {
            id,
            name: &name,
            model: &mut pane.model,
            message: &mut self.message,
            mode: &mut pane.mode,
            failed: None,
        };
        let outcome = pane.instance.key(chord, &mut ctx);
        self.follow(id, outcome);
    }

    /// Pastes `text` into pane `id`'s program, as if pasted there,
    /// whatever the mode: whether it has such a pane.
    pub fn paste_into(&mut self, id: PaneId, text: &str) -> bool {
        self.paste_in(id, text, false)
    }

    /// Hands `text` to pane `id`'s component as a paste (the person's own
    /// when `person`), with the pane's context: the one way text is
    /// pasted into a pane, so a mode it leaves (copy mode, as typing
    /// leaves it) and a failure are its pane's. Whether it has such a pane.
    fn paste_in(&mut self, id: PaneId, text: &str, person: bool) -> bool {
        let name = self.pane_name(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return false;
        };
        let before = pane.mode.clone();
        let mut ctx = PaneCtx {
            id,
            name: &name,
            model: &mut pane.model,
            message: &mut self.message,
            mode: &mut pane.mode,
            failed: None,
        };
        if person {
            pane.instance.person_pasted(text, &mut ctx);
        } else {
            pane.instance.paste(text, &mut ctx);
        }
        let failed = ctx.failed.take();
        if pane.mode != before {
            self.reader.reset();
        }
        if let Some(why) = failed {
            self.fail(why);
        }
        true
    }

    /// The key bound to INPUT, as the start hint names it: what a message
    /// tells someone to press to type into a pane.
    fn input_key(&self) -> String {
        self.key_of(&Command::Mode(INPUT_MODE.to_owned()))
            .unwrap_or_else(|| ":mode input".to_owned())
    }

    /// Hands pasted `text` to the focused pane, when it takes raw keys
    /// and is in INPUT: pasting is typing.
    fn paste(&mut self, text: &str) {
        if self.overlay.is_some() || !self.focused_takes_raw() {
            return;
        }
        if self.mode != INPUT_MODE {
            self.message = Some(format!(
                "Not pasted: {} types into the pane, then paste",
                self.input_key()
            ));
            return;
        }
        if let Some(id) = self.tree.focused() {
            self.paste_in(id, text, true);
        }
    }

    /// Closes every pane whose component has ended
    /// ([`crate::Component::ended`]), the focus kept where it was when
    /// that pane stays: whether any closed.
    pub fn reap(&mut self) -> bool {
        let ended = self.ended_panes();
        self.reap_these(ended)
    }

    /// The panes whose component has ended, as they are now: the first
    /// half of a reap, for a host that tells of their end (what their
    /// components queued before they were seen to end) before
    /// [`Self::reap_these`] closes them.
    #[must_use]
    pub fn ended_panes(&self) -> Vec<PaneId> {
        self.panes
            .iter()
            .filter(|(_, pane)| pane.instance.ended())
            .map(|(id, _)| *id)
            .collect()
    }

    /// Closes the panes of `ended` ([`Self::ended_panes`]), the focus
    /// kept where it was when that pane stays: whether any closed.
    pub fn reap_these(&mut self, ended: Vec<PaneId>) -> bool {
        if ended.is_empty() {
            return false;
        }
        for id in ended {
            // Its program ended: every place that shows it closes too.
            for place in self.panes.places_of(id) {
                self.close_one(place);
            }
            self.close_one(id);
        }
        self.after();
        true
    }

    /// Closes pane `id` as `kill` closes it (undo brings it back, the
    /// groups it heads go with it), the focus kept where it was when
    /// that pane stays: how a program closes a pane (`pane.close`), as a
    /// pane's own end closes it.
    /// A place given closes alone, as `kill` on it does: the terminal
    /// it shows runs on in its other places.
    pub fn close_pane(&mut self, id: PaneId) {
        if self.panes.places().contains_key(&id) {
            self.close_one(id);
            self.after();
            return;
        }
        self.reap_these(vec![id]);
    }

    /// Pane `id` closed as `kill` closes it, nothing else moved; one
    /// this view does not show gone from the pool.
    fn close_one(&mut self, id: PaneId) {
        if self.kill_of(id).is_none() {
            self.panes.remove(&id);
        }
    }

    /// Whether the focused pane, in the mode it is in, binds a sequence
    /// starting with `chord`: in VISUAL its reading mode's keys come
    /// before VISUAL's (a scrollback's `j`, its search).
    fn focused_binds_first(&self, chord: Chord) -> bool {
        let Some(pane) = self.tree.focused().and_then(|id| self.panes.get(&id)) else {
            return false;
        };
        let keymaps = pane.keymaps(&self.config);
        keymaps.mode(&pane.mode).is_some_and(|mode| {
            mode.binds
                .iter()
                .any(|bind| bind.keys.first() == Some(&chord))
        })
    }

    /// Whether `chord`, bound in COMMAND, gives way to the focused pane:
    /// a plain key while the pane takes text (a field); a `$mod` key
    /// never does. COMMAND's keys are ctm's: a pane's own (a list's `j`,
    /// a terminal's typing) are its in INPUT, and in COMMAND only those
    /// COMMAND leaves free (a terminal's `gt`). The one test: keys are
    /// handed out by it, and the KEYS menu shows by it what runs where
    /// the focus is.
    pub(crate) fn gives_way(&self, chord: Chord) -> bool {
        !chord.modifier && self.focused_takes_text()
    }

    fn focused_takes_text(&self) -> bool {
        self.tree
            .focused()
            .and_then(|id| self.panes.get(&id))
            .is_some_and(|pane| {
                pane.keymaps(&self.config)
                    .mode(&pane.mode)
                    .is_some_and(|mode| mode.text)
            })
    }

    /// A left press on a pane's grip (its mode's letter, top left):
    /// a floating pane held to move, a tiled one held for a drag to lift
    /// it out floating ([`Self::lift`]). Whether it was one.
    fn grab_grip(&mut self, target: Option<Target>, at: Position) -> bool {
        let Some(pane) = self.hits.grip_at(at) else {
            return false;
        };
        // What is drawn on top there is the grip's: its own pane, or a
        // tiled neighbour whose line it sits on. Anything else drawn over
        // it (a floating pane, the monitor, the bar) takes the press.
        let under = match target {
            None => true,
            Some(Target::Pane(over)) => over == pane || self.tree.float_of(over).is_none(),
            Some(_) => false,
        };
        if !under {
            return false;
        }
        if let Some(float) = self.tree.float_of(pane) {
            self.mouse_held = Some(Gesture::Float(pane, at, float));
            self.tree.set_focus(pane);
            self.after();
        } else {
            self.mouse_held = Some(Gesture::Lift(pane, at));
        }
        true
    }

    /// A press on a floating pane's lines (not its grip): the edges under
    /// it held, to size it as they move. Whether it was one.
    fn grab_float_edge(&mut self, target: Option<Target>, at: Position) -> bool {
        let Some(Target::Pane(pane)) = target else {
            return false;
        };
        let Some(float) = self.tree.float_of(pane) else {
            return false;
        };
        let (Some(area), Some(inside)) = (self.hits.area_of(pane), self.hits.inside_of(pane))
        else {
            return false;
        };
        if inside.contains(at) {
            return false;
        }
        let edges = Edges {
            left: at.x == area.x,
            right: at.x + 1 == area.right(),
            top: at.y == area.y,
            bottom: at.y + 1 == area.bottom(),
        };
        if !(edges.left || edges.right || edges.top || edges.bottom) {
            return false;
        }
        self.mouse_held = Some(Gesture::FloatSize(pane, edges, at, float));
        self.tree.set_focus(pane);
        self.after();
        true
    }

    /// A floating pane held by `edges` when it was `float`, the mouse gone
    /// from `from` to `at`: those edges moved with it, the others kept.
    fn size_float(&mut self, grab: (PaneId, Edges, Position, crate::tree::Float), at: Position) {
        let (pane, edges, from, float) = grab;
        let Some(tiling) = self.tiling.filter(|tiling| !tiling.is_empty()) else {
            return;
        };
        let by = |to: u16, was: u16, cells: u16| {
            (i32::from(to) - i32::from(was)) * 100 / i32::from(cells.max(1))
        };
        let (dx, dy) = (
            by(at.x, from.x, tiling.width),
            by(at.y, from.y, tiling.height),
        );
        let (mut x, mut y) = (i32::from(float.x), i32::from(float.y));
        let (mut right, mut bottom) = (x + i32::from(float.w), y + i32::from(float.h));
        if edges.left {
            x = (x + dx).clamp(0, right - 1);
        }
        if edges.right {
            right = (right + dx).clamp(x + 1, 100);
        }
        if edges.top {
            y = (y + dy).clamp(0, bottom - 1);
        }
        if edges.bottom {
            bottom = (bottom + dy).clamp(y + 1, 100);
        }
        let cut = |value: i32| u16::try_from(value.clamp(0, 100)).unwrap_or(0);
        let (w, h) = (cut(right - x), cut(bottom - y));
        // Narrower than it may be: the edge held stops, the other stays.
        let x = if edges.left {
            cut(right).saturating_sub(w.max(Tree::FLOAT_MIN_W))
        } else {
            cut(x)
        };
        let y = if edges.top {
            cut(bottom).saturating_sub(h.max(Tree::FLOAT_MIN_H))
        } else {
            cut(y)
        };
        if self.tree.float_set(pane, x, y, w, h) {
            self.after();
        }
    }

    /// Tiled pane `pane`, held by its top line, dragged to `at`: made
    /// floating, its top left corner where the mouse is, then held as a
    /// floating pane by its top border, so the drag goes on moving it.
    fn lift(&mut self, pane: PaneId, at: Position) {
        let Some(tiling) = self.tiling.filter(|tiling| !tiling.is_empty()) else {
            return;
        };
        self.tree.set_focus(pane);
        self.run(&Command::FloatingToggle);
        // Refused (a pane locked in place): nothing lifted, and the
        // drag held as nothing, so it neither asks again at each move nor
        // ends as a click.
        if self.tree.float_of(pane).is_none() {
            self.after();
            self.mouse_held = Some(Gesture::Ctm);
            return;
        }
        let percent = |cell: u16, from: u16, cells: u16| {
            u16::try_from((u32::from(cell.saturating_sub(from)) * 100 / u32::from(cells)).min(100))
                .unwrap_or(0)
        };
        let (x, y) = (
            percent(at.x, tiling.x, tiling.width),
            percent(at.y, tiling.y, tiling.height),
        );
        self.tree.float_to(pane, x, y);
        self.after();
        self.lifted = Some(pane);
        self.last_grip = None;
        self.mouse_held = self
            .tree
            .float_of(pane)
            .map(|float| Gesture::Float(pane, at, float))
            .or(Some(Gesture::Ctm));
    }

    /// A press on the line between two tiled panes (a pane's right line,
    /// or the top line of one below another): held, for a drag to move
    /// it ([`Self::drag_border`]). Whether it was one.
    fn grab_border(&mut self, target: Option<Target>, at: Position) -> bool {
        let Some(Target::Pane(pane)) = target else {
            return false;
        };
        if self.tree.float_of(pane).is_some() {
            return false;
        }
        let Some(tiling) = self.tiling else {
            return false;
        };
        let placement = crate::layout::place(&self.tree, self.tree.current(), tiling, self);
        let Some(area) = placement
            .panes
            .iter()
            .find(|placed| placed.pane == pane && !placed.floating)
            .map(|placed| placed.area)
        else {
            return false;
        };
        // Its right line, with a pane right of it; else its top line,
        // with one above it.
        let across = if at.x + 1 == area.right() && area.right() < tiling.right() {
            true
        } else if at.y == area.y && area.y > tiling.y {
            false
        } else {
            return false;
        };
        let Some(leaf) = self.tree.leaf(pane) else {
            return false;
        };
        let split = if across {
            crate::tree::Layout::SplitH
        } else {
            crate::tree::Layout::SplitV
        };
        // The nearest container split that way where the pane's side has
        // a sibling past the line: the two that share it.
        let mut branch = leaf;
        while let Some((parent, at_place)) = self.tree.place(branch) {
            let Some(con) = self.tree.container(parent) else {
                return false;
            };
            if con.layout == split {
                let pair = if across {
                    con.children.get(at_place + 1).map(|after| (branch, *after))
                } else {
                    at_place
                        .checked_sub(1)
                        .and_then(|before| con.children.get(before))
                        .map(|before| (*before, branch))
                };
                if let Some((before, after)) = pair {
                    self.mouse_held = Some(Gesture::Border {
                        before,
                        after,
                        across,
                    });
                    return true;
                }
            }
            branch = parent;
        }
        false
    }

    /// The line held between `before` and `after` dragged to `at`: the
    /// two share their cells so the line is where the mouse is, the rest
    /// of their container as it was. The person's size: under a pane's
    /// minimum too, kept as its minimum ([`Self::sized_by_person`]).
    fn drag_border(
        &mut self,
        before: crate::tree::NodeId,
        after: crate::tree::NodeId,
        across: bool,
        at: Position,
    ) {
        let Some(tiling) = self.tiling else {
            return;
        };
        let placement = crate::layout::place(&self.tree, self.tree.current(), tiling, self);
        // Each side's cells along the axis: its panes' span.
        let span = |node: crate::tree::NodeId| -> Option<(u16, u16)> {
            let panes = self.tree.panes_under(node);
            let areas: Vec<Rect> = placement
                .panes
                .iter()
                .filter(|placed| !placed.floating && panes.contains(&placed.pane))
                .map(|placed| placed.area)
                .collect();
            let (start, end) = if across {
                (
                    areas.iter().map(|a| a.x).min()?,
                    areas.iter().map(|a| a.right()).max()?,
                )
            } else {
                (
                    areas.iter().map(|a| a.y).min()?,
                    areas.iter().map(|a| a.bottom()).max()?,
                )
            };
            Some((start, end))
        };
        let (Some((start, _)), Some((_, end))) = (span(before), span(after)) else {
            return;
        };
        let weight = |node| self.tree.node(node).map_or(1.0, |node| node.weight);
        let (was_before, was_after) = (weight(before), weight(after));
        let length = f32::from(end.saturating_sub(start).max(1));
        // The line is the last cell of `before` (a right line), or the
        // first of `after` (a top line).
        let line = if across { at.x + 1 } else { at.y };
        let cells = line.clamp(
            start.saturating_add(2),
            end.saturating_sub(2).max(start + 2),
        );
        let share = f32::from(cells - start) / length;
        let total = was_before + was_after;
        let (now_before, now_after) = (share * total, (1.0 - share) * total);
        if (now_before - was_before).abs() < f32::EPSILON {
            return;
        }
        let done = self.sized_by_person(|tree| {
            tree.resize_node(before, now_before - was_before);
            tree.resize_node(after, now_after - was_after);
        });
        if done.is_ok() {
            self.after();
        }
    }

    /// A drag of a floating pane held by its top border to `at`: it
    /// moves as far as the mouse did since the button went down, in
    /// hundredths of the tiling.
    fn drag_float(&mut self, grab: (PaneId, Position, crate::tree::Float), at: Position) {
        let (pane, from, float) = grab;
        let Some(tiling) = self.tiling.filter(|tiling| !tiling.is_empty()) else {
            return;
        };
        let shift = |start: u16, by: i32, cells: u16| {
            let moved = i32::from(start) + by * 100 / i32::from(cells);
            u16::try_from(moved.clamp(0, 100)).unwrap_or(0)
        };
        let x = shift(float.x, i32::from(at.x) - i32::from(from.x), tiling.width);
        let y = shift(float.y, i32::from(at.y) - i32::from(from.y), tiling.height);
        if self.tree.float_to(pane, x, y) {
            self.after();
        }
    }

    /// A drag in pane `id` to `at`: past its top or its foot, it scrolls
    /// a line that way first, the pick kept to its edge.
    /// The left button down over pane `pane`: with Shift or Ctrl a pick
    /// (true: done), not a click; else, inside it (not on its border,
    /// title or status line, where its component has no place to pick
    /// from), the press held for a drag to pick from.
    fn pressed_in(&mut self, pane: PaneId, at: Position, keys: KeyModifiers) -> bool {
        let how = if keys.contains(KeyModifiers::SHIFT) {
            Some(Pick::Extend)
        } else if keys.contains(KeyModifiers::CONTROL) {
            Some(Pick::Toggle)
        } else {
            None
        };
        if let Some(how) = how {
            self.tree.set_focus(pane);
            self.pick(pane, at, how);
            self.after();
            return true;
        }
        if self.hits.cell_of(pane, at).is_some() {
            self.mouse_held = Some(Gesture::Pick(pane));
        }
        false
    }

    fn drag(&mut self, id: PaneId, at: Position) {
        // No room inside (a terminal two rows high): nothing to pick.
        let Some(inside) = self.hits.inside_of(id).filter(|inside| !inside.is_empty()) else {
            return;
        };
        let kept = Position::new(
            at.x.clamp(inside.x, inside.right().saturating_sub(1)),
            at.y.clamp(inside.y, inside.bottom().saturating_sub(1)),
        );
        // Past its top or foot: picked to the edge first, where the view
        // is now (a first pick anchoring where the press was, before the
        // view moves), then scrolled and picked again.
        let past = if at.y < inside.y {
            Some(false)
        } else if at.y >= inside.bottom() {
            Some(true)
        } else {
            None
        };
        if let Some(down) = past {
            self.pick(id, kept, Pick::Drag);
            self.scroll(id, down);
        }
        self.pick(id, kept, Pick::Drag);
        self.after();
    }

    /// Tells pane `id` the button that pressed in it for picking is up.
    fn released(&mut self, id: PaneId) {
        let name = self.pane_name(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let mut ctx = PaneCtx {
            id,
            name: &name,
            model: &mut pane.model,
            message: &mut self.message,
            mode: &mut pane.mode,
            failed: None,
        };
        let outcome = pane.instance.released(&mut ctx);
        self.follow(id, outcome);
        self.after();
    }

    /// Hands pane `id` a pick at `at` (on the screen).
    fn pick(&mut self, id: PaneId, at: Position, how: Pick) {
        let Some(within) = self.hits.cell_of(id, at) else {
            return;
        };
        let name = self.pane_name(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let mut ctx = PaneCtx {
            id,
            name: &name,
            model: &mut pane.model,
            message: &mut self.message,
            mode: &mut pane.mode,
            failed: None,
        };
        let outcome = pane.instance.select(within, how, &mut ctx);
        self.follow(id, outcome);
    }

    fn scroll(&mut self, id: PaneId, down: bool) {
        self.scroll_lines(id, down, Self::WHEEL_LINES);
    }

    /// Hands pane `id`'s component a scroll of `lines`, as the wheel does.
    fn scroll_lines(&mut self, id: PaneId, down: bool, lines: usize) {
        let name = self.pane_name(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let mut ctx = PaneCtx {
            id,
            name: &name,
            model: &mut pane.model,
            message: &mut self.message,
            mode: &mut pane.mode,
            failed: None,
        };
        let outcome = pane.instance.scroll(down, lines, &mut ctx);
        if matches!(outcome, Outcome::Ignored) {
            return;
        }
        if let Outcome::Run(command) = outcome {
            // A command is a step like a key's: the tree is tidied and
            // the model counts it, so its action does not leak into the
            // next step.
            self.run(&command);
            self.after();
            return;
        }
        self.follow(id, outcome);
        // Not a step of the model, which follows the focus: a wheel turn
        // over a pane that may not be the focused one is not learned
        // from. The component's state changed, though.
        self.effects.push(Effect::Save);
    }

    /// Reads a key in the focused pane's mode, and hands its component
    /// the action the keys come to.
    fn hand_to_component(&mut self, chord: Chord) -> bool {
        if self.action.is_none() {
            self.action = Some("plain");
        }
        let Some(id) = self.tree.focused() else {
            let open = "open"
                .parse::<Command>()
                .ok()
                .and_then(|open| self.mod_key_of(&open).or_else(|| self.key_of(&open)))
                .unwrap_or_else(|| ":open".to_owned());
            self.message = Some(format!("Nothing open: {open} opens a pane"));
            return true;
        };
        let Some(pane) = self.panes.get_mut(&id) else {
            return true;
        };
        let keymaps = pane.keymaps(&self.config);
        // A terminal in COMMAND: its program sees keys in INPUT only.
        let untyped = pane.instance.raw_keys() && self.mode == DEFAULT_MODE;
        let Some(mode) = keymaps.mode(&pane.mode) else {
            // A pane that takes no keys.
            if untyped {
                self.operator_missed(&chord.to_string());
                let input_key = self.input_key();
                self.message = Some(format!(
                    "{chord}: no key in COMMAND · {input_key} types into the pane"
                ));
            }
            return true;
        };
        let step = self.reader.feed(mode, chord);
        self.pending_since = match step {
            Step::Pending => self
                .pending_since
                .or_else(|| Some(std::time::Instant::now())),
            Step::Act(_) | Step::Cancelled | Step::Unbound(_) => None,
            // A key read again may be pending once more.
            Step::Typed(_) => (!self.reader.is_idle()).then(std::time::Instant::now),
        };
        let act = match step {
            Step::Pending | Step::Cancelled => return true,
            Step::Typed(text) => {
                for c in text.chars() {
                    let act = crate::keymap::Act {
                        action: "type".to_owned(),
                        count: None,
                        motion: None,
                        text: Some(c),
                    };
                    self.pane_act(id, &act);
                }
                return true;
            }
            Step::Unbound(keys) => {
                self.operator_missed(&keys);
                let input_key = self.input_key();
                self.message = Some(if untyped {
                    format!("{keys}: no key in COMMAND · {input_key} types into the pane")
                } else {
                    format!("{keys}: not a key in {}", mode.word)
                });
                return true;
            }
            Step::Act(act) => act,
        };
        self.pane_act(id, &act);
        true
    }

    /// Runs `act` in pane `id` as its key would, the one way an action
    /// reaches a pane (its key, the menu's rows): `gt`, `gT` and `zS` are
    /// ctm's in every pane; any other the component's, a mode it does
    /// not have put back, and what it asks done.
    fn pane_act(&mut self, id: PaneId, act: &crate::keymap::Act) {
        // `gt` / `gT`: ctm's, in every pane.
        if matches!(act.action.as_str(), "tab-next" | "tab-previous") {
            self.step_tab(act.action == "tab-next");
            return;
        }
        // `zS`: ctm's, in every pane.
        if act.action == "status-bar" {
            self.toggle_bar();
            return;
        }
        let name = self.pane_name(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let keymaps = pane.keymaps(&self.config);
        let before = pane.mode.clone();
        let mut ctx = PaneCtx {
            id,
            name: &name,
            model: &mut pane.model,
            message: &mut self.message,
            mode: &mut pane.mode,
            failed: None,
        };
        // The pane by number: its given name is a person's text.
        let span = crate::trace::span_with("ctm.act", || format!("{} (pane {id})", act.action));
        let outcome = pane.instance.act(act, &mut ctx);
        drop(span);
        if keymaps.mode(&pane.mode).is_none() {
            // A mode the component does not have: back to what it was.
            pane.mode.clone_from(&before);
        }
        if pane.mode != before {
            self.reader.reset();
        }
        self.follow(id, outcome);
    }

    /// Does what pane `id`'s component's outcome asks: a command run, a
    /// chooser opened, something shown beside it.
    fn follow(&mut self, id: PaneId, outcome: Outcome<A>) {
        match outcome {
            Outcome::Run(command) => self.run(&command),
            Outcome::Copy(text) => self.effects.push(Effect::Copy(text)),
            Outcome::Browse(url) => self.effects.push(Effect::Browse(url)),
            Outcome::Host(text) => self.effects.push(Effect::Host(text)),
            Outcome::Send(msg) => self.effects.push(Effect::Send(msg)),
            Outcome::Open {
                component,
                saved,
                typed,
            } => {
                if let Some(opened) = self.open_saved(&component, &saved) {
                    if typed && self.person() {
                        // Just opened here: shown.
                        let _ = self.type_into(opened);
                    }
                    self.effects.push(Effect::Save);
                }
                // Not opened: its failure said already (no room, could not
                // be made), by open_saved.
            }
            Outcome::Choose(source) => {
                self.open_overlay(Box::new(crate::chrome::chooser::Chooser::new(source)));
            }
            Outcome::Beside { group, key } => self.show_beside(id, &group, &key),
            Outcome::CloseBeside { key } => self.close_beside(id, &key),
            Outcome::CommandLine(text) => {
                self.open_overlay(Box::new(crate::chrome::cmdline::CmdLine::in_pane(
                    id, &text,
                )));
            }
            Outcome::Handled | Outcome::Ignored => {}
        }
    }

    /// The groups beside pane `from` still open.
    fn groups_beside(&mut self, from: PaneId) -> Vec<Shown> {
        let open: Vec<Shown> = self
            .beside
            .get(&from)
            .into_iter()
            .flatten()
            .filter(|shown| self.panes.contains_key(&shown.head))
            .cloned()
            .collect();
        if open.is_empty() {
            self.beside.remove(&from);
        } else {
            self.beside.insert(from, open.clone());
        }
        open
    }

    /// Shows `group`, of `key` (a row), beside pane `from`: the one of
    /// that key, open already, takes the focus; else it opens, the first
    /// to `from`'s right, each after under the last, and `from` keeps
    /// the focus.
    fn show_beside(&mut self, from: PaneId, group: &Panes, key: &str) {
        let open = self.groups_beside(from);
        if let Some(shown) = open.iter().find(|shown| shown.key == key) {
            self.tree.set_focus(shown.head);
            return;
        }
        let mut made = Vec::new();
        let Some(shape) = self.make_shape(group, &mut made) else {
            for pane in made {
                self.panes.remove(&pane);
            }
            self.fail("that could not be opened");
            return;
        };
        let before = self.tree.clone();
        let last = open.last().map(|shown| {
            // The last group's top, or its head when it is a pane alone.
            if self.tree.container(shown.root).is_some() {
                shown.root
            } else {
                self.tree.leaf(shown.head).unwrap_or(shown.root)
            }
        });
        let root = if let Some(above) = last {
            self.tree.insert_shape_below(&shape, above)
        } else {
            self.tree.set_focus(from);
            self.tree
                .insert_shape_toward(&shape, crate::tree::Direction::Right)
        };
        if !self.fits() {
            self.tree = before;
            for pane in made {
                self.panes.remove(&pane);
            }
            self.fail(Self::NO_ROOM);
            return;
        }
        self.tree.set_focus(from);
        if let Some(head) = shape.first() {
            self.beside.entry(from).or_default().push(Shown {
                key: key.to_owned(),
                head,
                root,
                members: shape.panes(),
            });
        }
        self.effects.push(Effect::Save);
    }

    /// Closes the group of `key` beside pane `from`, every pane of it
    /// still in place; says so when there is none.
    fn close_beside(&mut self, from: PaneId, key: &str) {
        let Some(shown) = self
            .groups_beside(from)
            .into_iter()
            .find(|shown| shown.key == key)
        else {
            self.message = Some("no detail open for this row".to_owned());
            return;
        };
        let groups = self.groups_now();
        let _ = self.close_groups_of(&[shown.head], &groups);
        self.tree.set_focus(from);
        self.effects.push(Effect::Save);
    }

    /// The panes of `group`, made (each added to `made`), in its shape.
    fn make_shape(&mut self, group: &Panes, made: &mut Vec<PaneId>) -> Option<Shape> {
        match group {
            Panes::Pane { name, saved } => {
                let pane = self.made(name, Some(saved))?;
                made.push(pane);
                Some(Shape::pane(pane))
            }
            Panes::Split { vertical, parts } => {
                let layout = if *vertical {
                    crate::tree::Layout::SplitV
                } else {
                    crate::tree::Layout::SplitH
                };
                let parts = parts
                    .iter()
                    .map(|(share, part)| Some((*share, self.make_shape(part, made)?)))
                    .collect::<Option<Vec<_>>>()?;
                Some(Shape::Container {
                    layout,
                    parts,
                    locked: false,
                    owns: crate::ops::Owns::default(),
                })
            }
            Panes::TabbedH(parts) => {
                let parts = parts
                    .iter()
                    .map(|part| Some((1.0, self.make_shape(part, made)?)))
                    .collect::<Option<Vec<_>>>()?;
                Some(Shape::Container {
                    layout: crate::tree::Layout::TabbedH,
                    parts,
                    locked: false,
                    owns: crate::ops::Owns::default(),
                })
            }
            Panes::Locked(inner) => match self.make_shape(inner, made)? {
                Shape::Container {
                    layout,
                    parts,
                    owns,
                    ..
                } => Some(Shape::Container {
                    layout,
                    parts,
                    locked: true,
                    owns,
                }),
                pane @ Shape::Pane { .. } => Some(pane),
            },
        }
    }

    /// Each group beside a pane, as it is now: the pane it is beside, its
    /// head, and its panes still in place (taken before a kill, which
    /// can dissolve the group's top node).
    pub(crate) fn groups_now(&self) -> Vec<(PaneId, PaneId, Vec<PaneId>)> {
        self.beside
            .iter()
            .flat_map(|(from, open)| open.iter().map(move |shown| (from, shown)))
            .map(|(from, shown)| {
                let under = if self.tree.container(shown.root).is_some() {
                    self.tree.panes_under(shown.root)
                } else {
                    vec![shown.head]
                };
                let members = shown
                    .members
                    .iter()
                    .copied()
                    .filter(|member| under.contains(member))
                    .collect();
                (*from, shown.head, members)
            })
            .collect()
    }

    /// Closes the groups (as `groups_now` took them) whose head is among
    /// `gone`: their other panes still in place go too.
    /// The groups whose head is among `gone` closed, their members with
    /// them: the members closed, for an undo to bring back with the head.
    pub(crate) fn close_groups_of(
        &mut self,
        gone: &[PaneId],
        groups: &[(PaneId, PaneId, Vec<PaneId>)],
    ) -> Vec<PaneId> {
        let mut closed = Vec::new();
        for (from, head, members) in groups {
            if !gone.contains(head) {
                continue;
            }
            if let Some(open) = self.beside.get_mut(from) {
                open.retain(|shown| shown.head != *head);
            }
            for member in members {
                if let Some(leaf) = self.tree.leaf(*member) {
                    self.tree.remove_node(leaf);
                }
                // Closed here as kill closes: what another view shows
                // lives on there.
                if self.panes.close(member).is_some() {
                    closed.push(*member);
                }
            }
        }
        closed
    }

    /// Whether pane `id`'s component steps aside (nothing to show).
    pub(crate) fn pane_hidden(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .is_some_and(|pane| pane.instance.hidden())
    }

    /// Whether some pane under node `id` is still settling.
    pub(crate) fn any_settling(&self, id: NodeId) -> bool {
        self.tree.panes_under(id).iter().any(|pane| {
            self.panes
                .get(pane)
                .is_some_and(|it| it.instance.settling())
        })
    }

    /// Whether every pane under node `id` steps aside.
    pub(crate) fn all_hidden(&self, id: NodeId) -> bool {
        let panes = self.tree.panes_under(id);
        !panes.is_empty() && panes.iter().all(|pane| self.pane_hidden(*pane))
    }

    /// Every tabbed or stacked container showing a tab whose panes step
    /// aside shows the nearest one that does not instead, the focus
    /// moving with it when it was there.
    pub(crate) fn settle_tabs(&mut self) {
        let tabbed: Vec<NodeId> = self
            .tree
            .containers()
            .into_iter()
            .filter(|id| {
                self.tree
                    .container(*id)
                    .is_some_and(|con| !con.layout.is_split())
            })
            .collect();
        for id in tabbed {
            let Some((children, shown)) = self
                .tree
                .container(id)
                .map(|con| (con.children.clone(), con.focus))
            else {
                continue;
            };
            let Some(current) = children.get(shown).copied() else {
                continue;
            };
            if !self.all_hidden(current) {
                continue;
            }
            let Some(at) = self.shown_tab(id, shown, true, true) else {
                continue;
            };
            let focused_in = self
                .tree
                .focused()
                .is_some_and(|pane| self.tree.panes_under(current).contains(&pane));
            let pane = self
                .tree
                .focused_leaf_under(children[at])
                .and_then(|leaf| self.tree.pane_at(leaf));
            if focused_in && let Some(pane) = pane {
                self.tree.set_focus(pane);
            } else {
                self.tree.focus_child_at(id, at);
            }
        }
    }

    /// The tab of container `id` next after (`forward`) or before tab
    /// `at` whose panes do not step aside, the line's own order: past an
    /// end round to the other (`wrap`), or none. The one way the wheel,
    /// `gt`/`gT` and a tab stepping aside find a tab, as the line shows
    /// them.
    fn shown_tab(&self, id: NodeId, at: usize, forward: bool, wrap: bool) -> Option<usize> {
        let children = &self.tree.container(id)?.children;
        let count = children.len();
        (1..count)
            .filter_map(|step| match (forward, wrap) {
                (true, true) => Some((at + step) % count),
                (false, true) => Some((at + count - step % count) % count),
                (true, false) => Some(at + step).filter(|next| *next < count),
                (false, false) => at.checked_sub(step),
            })
            .find(|next| {
                children
                    .get(*next)
                    .is_some_and(|child| !self.all_hidden(*child))
            })
    }

    /// A turn of the wheel over the tabs' line of the container holding
    /// `node`: down the next tab, up the one before, staying at an end.
    fn wheel_tabs(&mut self, node: NodeId, down: bool) {
        let Some((container, _)) = self.tree.place(node) else {
            return;
        };
        let Some(con) = self.tree.container(container) else {
            return;
        };
        let shown = con.focus.min(con.children.len().saturating_sub(1));
        let Some(next) = self.shown_tab(container, shown, down, false) else {
            return;
        };
        let Some(child) = self.tree.container(container).map(|con| con.children[next]) else {
            return;
        };
        if let Some(pane) = self
            .tree
            .focused_leaf_under(child)
            .and_then(|leaf| self.tree.pane_at(leaf))
        {
            self.act("wheel");
            self.tree.set_focus(pane);
        }
    }

    /// `gt` / `gT`: the next or the previous tab of the nearest tabbed
    /// (or stacked) container: one above the focused pane, or one beside
    /// it in a container above (a detail's tabs, from its fields).
    fn step_tab(&mut self, forward: bool) {
        let Some(leaf) = self.tree.focused().and_then(|pane| self.tree.leaf(pane)) else {
            return;
        };
        let tabbed = |con: &crate::tree::Container| !con.layout.is_split();
        let mut found = None;
        let mut below = leaf;
        for above in self.tree.ancestors(leaf) {
            let Some(con) = self.tree.container(above) else {
                continue;
            };
            if tabbed(con) {
                let at = con
                    .children
                    .iter()
                    .position(|child| *child == below)
                    .unwrap_or(0);
                found = Some((above, at, con.children.len()));
                break;
            }
            let beside =
                con.children.iter().copied().find(|child| {
                    *child != below && self.tree.container(*child).is_some_and(tabbed)
                });
            if let Some(tabs) = beside
                && let Some(inner) = self.tree.container(tabs)
            {
                found = Some((tabs, inner.focus, inner.children.len()));
                break;
            }
            below = above;
        }
        let Some((tabs, at, _)) = found.filter(|(_, _, count)| *count > 0) else {
            self.message = Some("no tabs here".to_owned());
            return;
        };
        // The next tab that does not step aside.
        let next = self.shown_tab(tabs, at, forward, true).unwrap_or(at);
        let target = self
            .tree
            .container(tabs)
            .and_then(|con| con.children.get(next).copied())
            .and_then(|child| self.tree.focused_leaf_under(child))
            .and_then(|leaf| self.tree.pane_at(leaf));
        if let Some(pane) = target {
            self.tree.set_focus(pane);
        }
    }

    /// How many lines a kind of pane's command history keeps.
    const HISTORY: usize = 50;

    /// The kind of pane `id`: its keymaps' component, the history's key.
    fn pane_kind(&self, id: PaneId) -> String {
        self.panes
            .get(&id)
            .map(|pane| pane.keymaps(&self.config).component.clone())
            .unwrap_or_default()
    }

    /// What can complete `line` in pane `id`'s command box.
    pub(crate) fn pane_complete(&self, id: PaneId, line: &str) -> Vec<String> {
        self.panes
            .get(&id)
            .map(|pane| pane.instance.complete(line))
            .unwrap_or_default()
    }

    /// The lines run in panes of `id`'s kind, the newest last.
    pub(crate) fn pane_history(&self, id: PaneId) -> Vec<String> {
        self.histories
            .get(&self.pane_kind(id))
            .cloned()
            .unwrap_or_default()
    }

    /// The value under pane `id`'s cursor, for `Ctrl+r`.
    pub(crate) fn pane_value(&self, id: PaneId) -> Option<String> {
        self.panes.get(&id)?.instance.cursor_value()
    }

    /// Pane `id`'s inside on a tiling of `tiling`: below its top line, left
    /// of its right line.
    pub(crate) fn pane_inside(
        &self,
        id: PaneId,
        tiling: ratatui::layout::Rect,
    ) -> Option<ratatui::layout::Rect> {
        let placed = crate::layout::place(&self.tree, self.tree.current(), tiling, self)
            .panes
            .into_iter()
            .find(|placed| placed.pane == id)?;
        let area = placed.area;
        Some(ratatui::layout::Rect::new(
            area.x,
            area.y + 1,
            area.width.saturating_sub(1),
            area.height.saturating_sub(1),
        ))
    }

    /// What pane `id` shows, as text ([`Component::text`]).
    #[must_use]
    pub fn pane_text(&self, id: PaneId, scrollback: usize) -> Option<String> {
        self.panes.get(&id)?.instance.text(scrollback)
    }

    /// Pane `id`'s rows `from` to `to`, as text, and how many of them it
    /// no longer keeps ([`Component::text_rows`]).
    #[must_use]
    pub fn pane_text_rows(
        &self,
        id: PaneId,
        from: u64,
        to: u64,
        last_cols: Option<u16>,
    ) -> Option<(String, u64)> {
        self.panes.get(&id)?.instance.text_rows(from, to, last_cols)
    }

    /// A key of pane `id`'s text ([`crate::Component::text_key`]): the
    /// same while its text is. None when its component keeps none.
    #[must_use]
    pub fn pane_text_key(&self, id: PaneId) -> Option<u64> {
        self.panes.get(&id)?.instance.text_key()
    }

    /// Runs `line` in pane `id`'s component as a program would, kept in
    /// no history and said nowhere: first looked up in the pane's own
    /// commands (`define`, its kind's `pane` block: `noh`), as the
    /// command line looks it up.
    ///
    /// # Errors
    ///
    /// There is no such pane, or its component has no such command: said
    /// as the pane's own command box says it.
    pub fn pane_run(&mut self, id: PaneId, line: &str) -> Result<(), String> {
        match self.pane_line_command(id, line) {
            Some(command) => self.pane_run_command(id, &command),
            None => self.pane_run_component(id, line),
        }
    }

    /// The command `line` typed to pane `id` runs, if it is one of ctm's
    /// rather than the component's: the pane's own command of that name
    /// first (as the command line looks it up), else a quitting word
    /// (`q`, `qa`). What a caller is checked against before it runs.
    #[must_use]
    pub fn pane_line_command(&self, id: PaneId, line: &str) -> Option<Command> {
        self.pane_own_command(id, line).or_else(|| quit_word(line))
    }

    /// The command pane `id`'s own command `line` runs, if it is one.
    fn pane_own_command(&self, id: PaneId, line: &str) -> Option<Command> {
        let name = line.trim();
        self.pane_owns_of(id)
            .1
            .into_iter()
            .find(|(known, _)| known == name)
            .map(|(_, command)| command)
    }

    /// [`Self::pane_run`] for a program (`imux pane`, `pane.run`), as
    /// [`Self::command`] runs a line: what was said before forgotten,
    /// and what it leaves for the host to do handed back with whether it
    /// failed, so a pane's command that runs ctm's or the host's is done
    /// and told now, never with the next call.
    pub fn pane_line(&mut self, id: PaneId, line: &str) -> (Vec<Effect<A>>, Result<(), String>) {
        self.message = None;
        self.failure = None;
        let ran = self.pane_run(id, line);
        self.after();
        let failed = self.failure.take();
        (
            std::mem::take(&mut self.effects),
            ran.and_then(|()| failed.map_or(Ok(()), Err)),
        )
    }

    /// Runs `command`, one of pane `id`'s own, for pane `id`, as the
    /// command line runs it: a `pane LINE` in it is the component's own
    /// `LINE`, as an explicit `pane LINE` always is (`define echo host
    /// hi; pane echo` runs the host's, then the component's `echo`), so
    /// no command runs itself.
    fn pane_run_command(&mut self, id: PaneId, command: &Command) -> Result<(), String> {
        match command {
            Command::Pane(line) => self.pane_run_component(id, line),
            // A chain that closes asks once, for the whole of it: `y`
            // runs the rest too, `n` none of it.
            Command::Chain(_)
                if self.running == 0 && {
                    self.kill_owner = Some(id);
                    let asks = self.asks_first(command);
                    self.kill_owner = None;
                    asks
                } =>
            {
                Ok(())
            }
            Command::Chain(commands) => commands
                .iter()
                .try_for_each(|command| self.pane_run_command(id, command)),
            // Any other runs where the focus is: on this pane's only.
            command if self.tree.focused() == Some(id) => {
                self.run(command);
                Ok(())
            }
            command => Err(format!(
                "{command} runs on the focused pane: pane {id} is not"
            )),
        }
    }

    /// Runs pane `id`'s own `command` once its close question is
    /// answered `y`: as [`Self::pane_run_command`] runs it, its kills
    /// asking nothing again.
    fn pane_run_confirmed(&mut self, id: PaneId, command: &Command) {
        self.running = self.running.saturating_add(1);
        let ran = self.pane_run_command(id, command);
        self.running = self.running.saturating_sub(1);
        if self.running == 0 {
            self.kill_confirmed = false;
        }
        if let Err(error) = ran {
            self.say(error);
        }
    }

    /// Runs `line` in pane `id`'s component itself.
    fn pane_run_component(&mut self, id: PaneId, line: &str) -> Result<(), String> {
        let name = self.pane_name(id);
        let Some(pane) = self.panes.get_mut(&id) else {
            return Err(format!("no pane {id}"));
        };
        // What it says is its own, as a command's: not an earlier one's.
        self.message = None;
        let mut ctx = PaneCtx {
            id,
            name: &name,
            model: &mut pane.model,
            message: &mut self.message,
            mode: &mut pane.mode,
            failed: None,
        };
        let outcome = pane.instance.run(line, &mut ctx);
        let failed = ctx.failed.take();
        if matches!(outcome, Outcome::Ignored) {
            return Err(Self::no_pane_command(line, &name));
        }
        self.follow(id, outcome);
        failed.map_or(Ok(()), Err)
    }

    /// What is said of `line`, no command of pane `name`'s.
    fn no_pane_command(line: &str, name: &str) -> String {
        let word = line.split_whitespace().next().unwrap_or(line);
        format!("no command {word} in {name} · : for ctm's")
    }

    /// Puts the focus on pane `id`, showing its workspace: whether it is
    /// there.
    pub fn focus_pane(&mut self, id: PaneId) -> bool {
        if !self.panes.contains_key(&id) || !self.tree.set_focus(id) {
            return false;
        }
        if let Some(n) = self.tree.workspace_of(id)
            && n != self.tree.current()
        {
            self.tree.goto_workspace(n);
        }
        true
    }

    /// What pane `id`'s component reports of itself
    /// ([`crate::Component::report`]).
    #[must_use]
    pub fn pane_report(&self, id: PaneId) -> Option<serde_json::Value> {
        self.panes.get(&id)?.instance.report()
    }

    /// What pane `id`'s component counts ([`Component::metrics`]).
    #[must_use]
    pub fn pane_metrics(&self, id: PaneId) -> Vec<(String, u64)> {
        self.panes
            .get(&id)
            .map(|pane| pane.instance.metrics())
            .unwrap_or_default()
    }

    /// Whether pane `id` shows now: on the workspace shown, floating or
    /// the shown child of each tabbed, stacked or cards container above.
    #[must_use]
    pub fn pane_shown(&self, id: PaneId) -> bool {
        let tree = &self.tree;
        if tree.workspace_of(id) != Some(tree.current()) {
            return false;
        }
        let Some(mut at) = tree.leaf(id) else {
            return tree.float(id).is_some();
        };
        while let Some((parent, index)) = tree.place(at) {
            if let Some(con) = tree.container(parent)
                && !con.layout.is_split()
                && con.focus.min(con.children.len().saturating_sub(1)) != index
            {
                return false;
            }
            at = parent;
        }
        true
    }

    /// Brings `panes` to the focused pane as a deck of cards
    /// ([`ctm_core::tree::Tree::gather`]): whether it could.
    pub fn bring(&mut self, panes: &[PaneId]) -> bool {
        let panes: Vec<PaneId> = panes
            .iter()
            .copied()
            .filter(|pane| self.panes.contains_key(pane))
            .collect();
        self.tree.gather(&panes)
    }

    /// The directory pane `id` works in, as its component tells.
    #[must_use]
    pub fn pane_cwd(&self, id: PaneId) -> Option<std::path::PathBuf> {
        self.panes.get(&id).and_then(|pane| pane.instance.cwd())
    }

    /// The host pane `id`'s program is on, when not this one
    /// ([`crate::Component::host`]).
    #[must_use]
    pub fn pane_host(&self, id: PaneId) -> Option<String> {
        self.panes.get(&id).and_then(|pane| pane.instance.host())
    }

    /// How to reach pane `id`'s host ([`crate::Component::remote`]).
    #[must_use]
    pub fn pane_remote(&self, id: PaneId) -> Option<Vec<String>> {
        self.panes.get(&id).and_then(|pane| pane.instance.remote())
    }

    /// Where the focused pane runs, for a host to show: `⇄ web1` on
    /// another host, else `⌂` and its directory (home as `~`). None for a
    /// pane that runs nowhere.
    #[must_use]
    pub fn focused_place(&self) -> Option<String> {
        let id = self.tree.focused()?;
        if let Some(host) = self.pane_host(id) {
            return Some(format!("⇄ {host}"));
        }
        let cwd = self.pane_cwd(id)?;
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let shown = match home.as_deref().and_then(|home| cwd.strip_prefix(home).ok()) {
            Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
            Some(rest) => format!("~/{}", rest.display()),
            None => cwd.display().to_string(),
        };
        Some(format!("⌂ {shown}"))
    }

    /// Opens the explorer at `root`, for the focused pane: what
    /// `explore` does at the pane's directory.
    pub fn explore(&mut self, root: std::path::PathBuf) {
        let target = self.tree.focused();
        let cwd = target
            .and_then(|id| self.pane_cwd(id))
            .unwrap_or_else(|| root.clone());
        self.open_overlay(Box::new(crate::chrome::explorer::Explorer::new(
            root, cwd, target,
        )));
    }

    /// How long after a `$mod` digit another goes a level down rather
    /// than to a workspace.
    const PATH_WAIT: std::time::Duration = std::time::Duration::from_millis(1000);

    /// A key bound to `workspace N` (COMMAND's digits, `$mod+1`): typed
    /// alone, workspace N; soon after another, child N of the node the
    /// path is at, a level down each: `1 2 3 4` goes to the node whose
    /// path is `1234` (its label `4`), a way to a node besides the focus
    /// keys. False for any other command.
    fn path_digit(&mut self, command: &Command) -> bool {
        let Command::Workspace(crate::command::WorkspaceArg::Number(n)) = *command else {
            return false;
        };
        if self.path_step(n) {
            return true;
        }
        self.run(command);
        self.path = self
            .tree
            .workspace(n)
            .map(|ws| (std::time::Instant::now(), ws.root));
        true
    }

    /// A digit soon after another: child `n` of the node the path
    /// is at, focused, the path there now. False when the path has
    /// lapsed or there is no such child.
    fn path_step(&mut self, n: u16) -> bool {
        let Some((since, node)) = self.path else {
            return false;
        };
        if since.elapsed() > Self::PATH_WAIT {
            self.path = None;
            return false;
        }
        let child = self
            .tree
            .container(node)
            .and_then(|con| con.children.get(usize::from(n.saturating_sub(1))).copied());
        // No such child: the digit is the workspace's, as ever.
        let Some(child) = child else {
            self.path = None;
            return false;
        };
        self.tree.focus_node(child);
        self.path = Some((std::time::Instant::now(), child));
        true
    }

    /// The command line's history, the oldest first.
    pub(crate) fn command_history(&self) -> &[String] {
        self.history(":")
    }

    /// `line`, run from the command line: last in its history.
    pub(crate) fn remember_command(&mut self, line: &str) {
        self.remember(":", line);
    }

    /// The lines typed into `what` (`:` the command line, `find:help` a
    /// finder's query, a pane kind its box), the oldest first: kept with
    /// the session.
    pub(crate) fn history(&self, what: &str) -> &[String] {
        self.histories.get(what).map_or(&[], Vec::as_slice)
    }

    /// `name` picked in finder `what`: counted, as frecency.
    pub(crate) fn picked(&mut self, what: &str, name: &str) {
        self.model
            .pick_use
            .entry(what.to_owned())
            .or_default()
            .used(name, ctm_core::usage::now_ms());
    }

    /// `line`, typed into `what`: last in its history, once.
    pub(crate) fn remember(&mut self, what: &str, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        let past = self.histories.entry(what.to_owned()).or_default();
        past.retain(|old| old != line);
        past.push(line.to_owned());
        if past.len() > Self::HISTORY {
            past.remove(0);
        }
    }

    /// Runs `line` typed in pane `id`'s box, kept in its kind's history:
    /// its own commands first ([`Self::pane_run`]); a line it does not
    /// know is said.
    pub(crate) fn run_in_pane(&mut self, id: PaneId, line: &str) {
        self.run_typed_in_pane(id, line, true);
    }

    /// `pane LINE` from a command: the component's own `LINE` (what the
    /// command line read was looked up in the pane's own commands
    /// already), kept and said as a typed line is.
    pub(crate) fn run_in_component(&mut self, id: PaneId, line: &str) {
        self.run_typed_in_pane(id, line, false);
    }

    fn run_typed_in_pane(&mut self, id: PaneId, line: &str, own: bool) {
        let kind = self.pane_kind(id);
        self.remember(&kind, line);
        // Run as a call runs it ([`Self::pane_run`]): one path, so what
        // fails here fails there, and the line's caller is told.
        let ran = if own {
            self.pane_run(id, line)
        } else {
            self.pane_run_component(id, line)
        };
        if let Err(why) = ran {
            self.fail(why);
        }
        self.effects.push(Effect::Save);
    }

    /// Whether the scope is on the focused pane's items: it has some, no
    /// container is the focused node, and they were not lifted from.
    #[must_use]
    pub fn on_items(&self) -> bool {
        self.items
            && self.tree.scoped_container().is_none()
            && self
                .tree
                .focused()
                .and_then(|pane| self.panes.get(&pane))
                .is_some_and(|pane| pane.instance.has_items())
    }

    /// The item the scope is on, named for the scope line.
    #[must_use]
    pub fn scoped_item(&self) -> Option<String> {
        if !self.on_items() {
            return None;
        }
        let pane = self.tree.focused()?;
        self.panes.get(&pane)?.instance.item_name()
    }

    /// The focused pane's component, to act on its items.
    fn focused_instance(&mut self) -> Option<&mut Box<dyn Component<A>>> {
        let pane = self.tree.focused()?;
        self.panes.get_mut(&pane).map(|pane| &mut pane.instance)
    }

    /// Puts the pane that lost the focus back in its default mode, and
    /// tells its component; what was pending goes.
    fn settle_focus(&mut self) {
        let now = self.tree.focused();
        if now == self.last_focused {
            return;
        }
        self.reader.reset();
        self.pending_since = None;
        // A pane the focus comes to: the scope on its items.
        self.items = true;
        if let Some(pane) = self.last_focused.and_then(|id| self.panes.get_mut(&id)) {
            let default = pane
                .instance
                .keymaps()
                .default_mode()
                .unwrap_or_default()
                .to_owned();
            if pane.mode != default {
                pane.mode = default;
            }
            pane.instance.focus_lost();
        }
        self.last_focused = now;
    }

    /// What every handled key ends with: the tree is tidied, the model
    /// counts the step, and the host is asked to save.
    pub(crate) fn after(&mut self) {
        self.tree.tidy();
        // An overlay of a pane (its command box) goes with the pane, however
        // it went (its program ended, a kill, the host's close): never left
        // open, drawn nowhere, taking keys for a pane that is not there.
        if let Some(pane) = self.overlay.as_ref().and_then(|open| open.pane())
            && (!self.panes.contains_key(&pane) || !self.shows(pane))
            && let Some(mut open) = self.overlay.take()
        {
            open.closed(self);
        }
        // Recording is the metrics pane's: it stops when the pane goes,
        // however it went (kill, q), not only by `:metrics`.
        if self.metrics.on()
            && !self
                .panes
                .keys()
                .any(|pane| self.pane_component(*pane) == Some(crate::METRICS))
        {
            self.metrics.set_on(false);
        }
        self.settle_focus();
        self.settle_mode(false);
        self.count_visit();
        self.note_jump();
        if let Some(said) = self.lint_said.take() {
            self.message = Some(said);
        }
        let nodes: Vec<String> = self.live_states();
        let current = self.tree.current().to_string();
        let tree = &self.tree;
        self.model.retain(
            |state| nodes.iter().any(|node| node == state),
            |n| n.parse().is_ok_and(|n| tree.workspace(n).is_some()),
        );
        let node = self.tree.scope().map(|focus| self.state_of(focus));
        self.model
            .observe(node.as_deref(), &current, self.action.take());
        // While the last session is offered and nothing is open yet, there
        // is nothing worth writing over it.
        if (self.offered.is_none() || !self.panes.is_empty())
            && !self
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::Save))
        {
            self.effects.push(Effect::Save);
        }
    }

    /// The model's name for a focused node: `p3` for a pane, wherever it
    /// is, and `c` with the node's number for a container.
    fn state_of(&self, focus: Focus) -> String {
        let pane = match focus {
            Focus::Floating(pane) => Some(pane),
            Focus::Node(id) => self.tree.pane_at(id),
        };
        match (pane, focus) {
            (Some(pane), _) => format!("p{pane}"),
            (None, Focus::Node(id)) => container_state(id),
            (None, Focus::Floating(_)) => String::new(),
        }
    }

    /// The model's name of every node in the tree.
    pub(crate) fn live_states(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .tree
            .panes()
            .into_iter()
            .map(|pane| format!("p{pane}"))
            .collect();
        out.extend(self.tree.containers().into_iter().map(container_state));
        out
    }

    /// The session, to store.
    #[must_use]
    pub fn state(&self) -> State {
        State {
            version: VERSION,
            tree: self.settled_tree(),
            panes: self
                .panes
                .iter()
                .map(|(id, pane)| {
                    let stored = PaneState {
                        component: pane.component.clone(),
                        label: pane.label.clone(),
                        description: pane.description.clone(),
                        startup: pane.startup.clone(),
                        state: pane.instance.save(),
                        model: pane.model.clone(),
                        bar: pane.bar,
                        numbers: pane.numbers,
                        channel: pane.channel.clone(),
                        usage: pane.usage,
                    };
                    (*id, stored)
                })
                .collect(),
            model: self.model.clone(),
            histories: self.histories.clone(),
            view: None,
            home: None,
            views: BTreeMap::new(),
            places: self.panes.places().clone(),
            // A host keeping other views takes theirs out of this. A pane
            // its places alone show is shown.
            unshown: self
                .panes
                .keys()
                .copied()
                .filter(|id| {
                    let shows =
                        |id: PaneId| self.tree.leaf(id).is_some() || self.tree.float(id).is_some();
                    !shows(*id) && !self.panes.places_of(*id).into_iter().any(shows)
                })
                .collect(),
            deleted: match &self.register {
                // Kept to the panes still running (one closed since goes).
                Some(register::Register::Deleted(shapes)) => {
                    crate::state::keeping_shapes(shapes.clone(), &mut |pane| {
                        self.panes.contains_key(&pane)
                            && self.tree.leaf(pane).is_none()
                            && self.tree.float(pane).is_none()
                    })
                }
                _ => Vec::new(),
            },
            // The host's to give.
            id: None,
        }
    }

    /// Replaces the session with a stored one: every pane's component is
    /// made again from what it saved, and the model begins a new session.
    ///
    /// # Errors
    ///
    /// The stored session is refused, and nothing changes.
    ///
    /// What is said of the panes that could not be as saved (started
    /// anew, left out), for the caller to say with its own words.
    pub fn restore(&mut self, state: State) -> Result<Vec<String>, StateError> {
        let (mut panes, said) = self.make_panes(&state)?;
        // The overlay open shows the session replaced: closed over it
        // (the map's browsing undone there), never over the one restored.
        // The timer is no view of it: it stays until it is done.
        if self.overlay.as_ref().is_some_and(|open| !open.locks())
            && let Some(mut open) = self.overlay.take()
        {
            open.closed(self);
        }
        // Each pane's own model starts the session in no state, as the
        // session's levels do: the first step is not a transition from
        // where the last session left off.
        for pane in panes.values_mut() {
            pane.model.leave();
            // Loaded: its startup script runs.
            pane.start();
        }
        self.panes = panes::Panes::from_map(panes);
        // The places that showed a pane again, again: those whose pane
        // came back.
        let trees: Vec<&Tree> = std::iter::once(&state.tree)
            .chain(state.views.values())
            .collect();
        // A pane held deleted is shown by no tree, and is no placeless one.
        let deleted: Vec<PaneId> = state
            .deleted
            .iter()
            .flat_map(crate::ops::Shape::panes)
            .collect();
        self.panes.restore_places(&state.places, &|pane| {
            deleted.contains(&pane)
                || trees
                    .iter()
                    .any(|tree| tree.leaf(pane).is_some() || tree.float(pane).is_some())
        });
        // The view's state starts anew over the session restored: nothing
        // keyed by the replaced session's panes is kept, and new panes
        // are numbered past every pane stored (one kept unshown too).
        self.fresh_view(state.tree);
        self.focus_since = None;
        // The replaced session's notices are of its panes: their ids are
        // the restored panes' now, never theirs to weigh on.
        self.notices.clear();
        self.posted.clear();
        // What was deleted and not put, its panes made again: a put
        // places them.
        let shown = self.tree.panes();
        let deleted = crate::state::keeping_shapes(state.deleted, &mut |pane| {
            self.panes.contains_key(&pane) && !shown.contains(&pane)
        });
        self.register = (!deleted.is_empty()).then_some(register::Register::Deleted(deleted));
        // A pane none could be made for is left out, the rest kept.
        let left_out: Vec<PaneId> = self
            .tree
            .panes()
            .into_iter()
            .filter(|pane| !self.panes.contains_key(pane))
            .collect();
        for pane in left_out {
            self.tree.forget_pane(pane);
        }
        self.model = state.model;
        self.histories = state.histories;
        self.model.begin_session();
        // The session restored is no longer offered: `restore` would bring
        // the file back over the live one.
        self.offered = None;
        // Checked as stored (deeper than a command may nest, from an older
        // build, say): never put back by the nesting gate, which would
        // split the tree from the panes it replaced.
        self.replaced = true;
        Ok(said)
    }

    /// The panes of a stored session, their components made, and what
    /// is said of those that could not be as saved: one whose saved
    /// state does not start (its program gone) starts anew, of its kind;
    /// one of a kind the host has no more is left out.
    ///
    /// # Errors
    ///
    /// The session is not one ctm made, or none of its panes could be.
    fn make_panes(&mut self, state: &State) -> Result<MadePanes<A>, StateError> {
        state.check()?;
        let mut panes = BTreeMap::new();
        let mut said = Vec::new();
        let mut missing = None;
        for (id, stored) in &state.panes {
            let instance = if let Some(made) = self.make(&stored.component, Some(&stored.state)) {
                made
            } else if let Some(made) = self.make(&stored.component, None) {
                said.push(format!(
                    "pane {id} started anew: its saved {} did not start",
                    stored.component
                ));
                made
            } else {
                said.push(format!("pane {id} left out: no {} here", stored.component));
                missing.get_or_insert_with(|| stored.component.clone());
                continue;
            };
            panes.insert(*id, Pane::restored(stored, instance));
        }
        match missing {
            Some(component) if panes.is_empty() => Err(StateError::Component(component)),
            _ => Ok((panes, said)),
        }
    }

    /// Offers a stored session: `restore` brings it back when the person
    /// asks. It is never restored by itself.
    ///
    /// # Errors
    ///
    /// The stored session is refused, and nothing is offered.
    pub fn offer(&mut self, state: State) -> Result<(), StateError> {
        state.check()?;
        self.offered = Some(state);
        Ok(())
    }

    /// Whether a stored session is offered.
    #[must_use]
    pub const fn offered(&self) -> Option<&State> {
        self.offered.as_ref()
    }

    /// Makes a component by name: ctm's own `stats`, or one of the
    /// host's.
    fn make(
        &mut self,
        name: &str,
        saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component<A>>> {
        if name == STATS {
            return Some(Box::new(Stats::new(saved, self.theme)));
        }
        if name == crate::METRICS {
            self.metrics.set_on(true);
            return Some(Box::new(crate::components::metrics::Metrics::new(
                saved, self.theme,
            )));
        }
        let mut made = self.components.create(name, saved)?;
        // The watch on every pane, new ones too (`:/ ERROR`).
        if let Some(watch) = &self.watch {
            made.watch(Some(watch));
        }
        Some(made)
    }
}

/// A stored session's panes made, and what is said of those that could
/// not be as saved.
type MadePanes<A> = (BTreeMap<PaneId, Pane<A>>, Vec<String>);

/// What a quitting word typed to a pane runs: `q` closes the pane, as
/// vim's closes its window, `qa` ends it all; the command line's words
/// (`clo`, `qa!` too). Read the same by the pane's box and by a call.
fn quit_word(line: &str) -> Option<Command> {
    match line.trim() {
        "q" | "quit" | "clo" | "close" => Some(Command::Kill),
        "qa" | "qall" | "quitall" | "qa!" | "qall!" => Some(Command::Exit),
        _ => None,
    }
}

/// Where `command` is under the leader's `keys`, as the keys to press
/// after Space.
fn leader_path(
    keys: &BTreeMap<crate::keys::Key, crate::config::Leader>,
    command: &Command,
) -> Option<String> {
    use crate::config::Leader;
    keys.iter().find_map(|(key, does)| match does {
        Leader::Run(bound) if bound == command => Some(key.to_string()),
        Leader::Run(_) => None,
        Leader::Group(_, inner) => Some(format!("{key} {}", leader_path(inner, command)?)),
    })
}

/// The last of `items` drawn at `at`: the one on top.
/// The model's name for container `id`.
fn container_state(id: NodeId) -> String {
    format!("c{}", id.number())
}

/// `chord` as an overlay reads it: Ctrl+c is Esc in every one, as in a
/// shell's line, but one that `passes` keys on to the pane under it.
fn overlay_chord(chord: Chord, passes: bool) -> Chord {
    if !passes && chord.ctrl && !chord.alt && !chord.modifier && chord.key == Key::Char('c') {
        Chord::plain(Key::Esc)
    } else {
        chord
    }
}

/// Who took a mouse button's press, until its release: the one record
/// of a press.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gesture {
    /// A pane's program, with what it showed at the press: its drag and
    /// release are its own.
    Pane(PaneId, Rect),
    /// ctm's drag in a pane: picking its text.
    Pick(PaneId),
    /// A floating pane held by its grip (its mode's letter): it, where the
    /// button went down,
    /// and where it was then.
    Float(PaneId, Position, crate::tree::Float),
    /// A floating pane held by its edges (`Edges`): sized as they move.
    FloatSize(PaneId, Edges, Position, crate::tree::Float),
    /// A tiled pane held by its grip (its mode's letter),
    /// where the button went down: a drag lifts it out floating and moves
    /// it ([`Manager::lift`]); let go where it was, a click.
    Lift(PaneId, Position),
    /// The line between two tiled siblings, held: `before` (the node left
    /// of it or above it) and `after` share their place as it moves, the
    /// cells along `across` (true: a line down, moved left and right).
    Border {
        before: crate::tree::NodeId,
        after: crate::tree::NodeId,
        across: bool,
    },
    /// ctm otherwise (a click, a pick, an overlay): no program hears the
    /// rest.
    Ctm,
}

/// The edges of a floating pane held: a corner holds two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "four edges")]
struct Edges {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}
