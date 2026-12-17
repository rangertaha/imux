//! Running a [`Command`]: the one place a command's name becomes what
//! it does.

use super::{Acting, Effect, Manager, Pane, Undo};
use crate::app::App;
use crate::chrome::cmdline::CmdLine;
use crate::chrome::help::Help;
use crate::chrome::map::Map;
use crate::chrome::picker::Picker;
use crate::chrome::settings::Settings;
use crate::chrome::whichkey::WhichKey;
use crate::command::{Command, FocusArg, WorkspaceArg};
use crate::component::STATS;
use crate::config::DEFAULT_MODE;
use crate::model::Table;
use crate::note::Note;
use crate::tree::PaneId;

/// How long after INPUT ended on its own a `$mod` key into it is the
/// one pressed to leave it.
const INPUT_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);

/// Whether `command` closes a pane: a kill, or a chain with one.
fn kills(command: &Command) -> bool {
    match command {
        Command::Kill => true,
        Command::Chain(commands) => commands.iter().any(kills),
        _ => false,
    }
}

impl<A: App> Manager<A> {
    /// Where the stats pane floats when it opens: its left, top, width
    /// and height, in hundredths of the tiling.
    const STATS_AT: (u16, u16, u16, u16) = (46, 6, 52, 72);

    /// `resize`: the person's own size, which may take a pane under its
    /// minimum (down to a cell), kept as its minimum from then on
    /// ([`Self::sized_by_person`]). The refusal's words when refused.
    fn resize(&mut self, dimension: crate::Dimension, grow: bool) -> Result<Option<Note>, String> {
        self.sized_by_person(|tree| tree.resize(dimension, grow))
    }

    /// `change` made to the tree, unless it leaves panes shorter of their
    /// minimums than they were: the one gate every resize asks (RESIZE,
    /// the settings' size, under the person's sizes a cell each), put
    /// back and refused else.
    pub(super) fn in_room<T>(
        &mut self,
        change: impl FnOnce(&mut crate::tree::Tree) -> T,
    ) -> Result<T, String> {
        let before = self.tree.clone();
        let short = self.weights_short();
        let done = change(&mut self.tree);
        if self.weights_short() > short {
            self.tree = before;
            return Err(Self::NO_ROOM.to_owned());
        }
        Ok(done)
    }

    /// Container `node` sized by `step` among its siblings, as RESIZE
    /// sizes (under a pane's minimum too): refused where RESIZE would be.
    ///
    /// # Errors
    ///
    /// No room: said as RESIZE says it.
    pub(crate) fn resize_node(
        &mut self,
        node: crate::tree::NodeId,
        step: f32,
    ) -> Result<(), String> {
        self.sized_by_person(|tree| tree.resize_node(node, step))
            .map(drop)
    }

    /// Container `node` laid out as `layout`, as `:layout` lays out the
    /// focused one: refused in a locked group, as `:layout` is.
    ///
    /// # Errors
    ///
    /// It is locked: said as `:layout` says it.
    pub(crate) fn set_container_layout(
        &mut self,
        node: crate::tree::NodeId,
        layout: crate::tree::Layout,
    ) -> Result<(), String> {
        if self.tree.lock_of(node).is_some() {
            return Err(self.locked());
        }
        self.tree.set_container_layout(node, layout);
        Ok(())
    }

    /// What is said of a change refused in a locked group: one wording,
    /// with the key (else the command) that unlocks it.
    pub(super) fn locked(&self) -> String {
        format!("locked: {}", self.unlocks())
    }

    /// How a lock comes off: `Space t l unlocks it`, or `:lock`'s.
    pub(super) fn unlocks(&self) -> String {
        format!("{} unlocks it", self.key_or_command(&Command::Lock))
    }
    /// What every step refused for want of room says (and fails with).
    pub(super) const NO_ROOM: &str = "refused: no room";

    /// Counts a command run as the person's action. A chain is counted
    /// by its parts, each run through `run`: never the line and its parts
    /// too.
    fn count(&mut self, command: &Command) {
        if !matches!(
            command,
            Command::Leader
                | Command::CommandLine(_)
                | Command::PaneCommandLine(_)
                | Command::Nop
                | Command::Chain(_)
        ) {
            // The chain of commands is the person's, as the operator's
            // is: an event of theirs ran it.
            self.model.ran(&command.to_string(), self.via.is_some());
            self.operator_ran(command);
        }
    }

    /// Runs `command`: the model's chain of commands counts it, and its
    /// action is the step's unless one was named already.
    pub(crate) fn run(&mut self, command: &Command) {
        // The one gate on nesting: a command that puts containers deeper
        // than they may go is put back whole and refused, whatever made
        // them: the tree with every pane, place and register it changed,
        // never the tree alone.
        // Closing by hand asks first, once for the command a person ran
        // (a chain with a kill in it, whole), never for the kills it runs
        // itself (`close workspace`'s).
        if self.running == 0 && self.asks_first(command) {
            return;
        }
        self.running = self.running.saturating_add(1);
        let outer = std::mem::take(&mut self.replaced);
        let (before, nesting) = (Before::of(self), self.tree.nesting());
        self.run_command(command);
        self.running = self.running.saturating_sub(1);
        if self.running == 0 {
            self.kill_confirmed = false;
        }
        let replaced = std::mem::replace(&mut self.replaced, outer);
        // A session restored is as stored, checked then: a chain it ran in
        // is not put back over it either.
        self.replaced |= replaced;
        let now = self.tree.nesting();
        let undone = self.undoing.take();
        if !replaced && now > crate::tree::MAX_NESTING && now > nesting {
            before.put_back(self);
            // An undo refused here is kept for another try, as one that
            // could not be done is.
            if let Some(undo) = undone {
                self.undo.push(undo);
            }
            self.fail(format!(
                "containers nest {} deep at most",
                crate::tree::MAX_NESTING
            ));
        }
    }

    /// `resize …` and `resize even`, both through the gate every resize
    /// passes: refused when it would leave a pane below its minimum, the
    /// person's sizes kept.
    fn resize_by(&mut self, command: &Command) -> Result<Option<Note>, String> {
        match command {
            Command::Resize(dimension, grow) => self.resize(*dimension, *grow),
            _ => self.sized_by_person(crate::tree::Tree::resize_even),
        }
    }

    /// Runs `command`, its nesting not yet checked ([`Self::run`]).
    fn run_command(&mut self, command: &Command) {
        // Its action, never its text: arguments are a person's (`pane
        // send …`, a name), and spans are kept ([`crate::trace::span_with`]).
        let _span = crate::trace::span_with("ctm.command", || command.action().to_owned());
        if self.action.is_none() {
            self.action = Some(command.action());
        }
        self.tour_step(command);
        self.count(command);
        let note = match command {
            Command::Focus(arg) => self.focus(*arg),
            Command::Move(dir) => {
                if self.pop_out(*dir) {
                    return;
                }
                // The scope on items: the item moves, never the pane.
                if self.on_items() {
                    let moved = self
                        .focused_instance()
                        .is_some_and(|instance| instance.move_item(*dir));
                    if !moved {
                        self.fail("it stays: locked, or at its end");
                    }
                    return;
                }
                self.as_group(|manager| manager.tree.move_direction(*dir))
            }
            Command::MoveToWorkspace(n) => {
                self.as_group(|manager| manager.tree.move_to_workspace(*n))
            }
            Command::Lock if self.on_items() => {
                let locked = self
                    .focused_instance()
                    .and_then(|instance| instance.lock_item());
                match locked {
                    Some(true) => self.say("locked: it stays where it is"),
                    Some(false) => self.say("unlocked"),
                    None => self.fail("nothing here to lock"),
                }
                None
            }
            Command::Lock => self.toggle_lock(),
            Command::Tab(forward) => {
                self.step_tab(*forward);
                None
            }
            Command::WorkspaceMenu | Command::CloseWorkspace => {
                self.workspace_command(command);
                None
            }
            Command::Menu => {
                self.open_overlay(Box::new(crate::chrome::menu::Menu::main(self)));
                None
            }
            // Each lays out what is under the lock again, as collapse and
            // expand do.
            Command::Split(_)
            | Command::Layout(_)
            | Command::FloatingToggle
            | Command::FloatingBack
            | Command::Collapse
            | Command::Expand
            | Command::FoldToggle
                if self.tree.focused_lock().is_some() =>
            {
                self.fail(self.locked());
                None
            }
            Command::Workspace(arg) => self.workspace(*arg),
            Command::RenameWorkspace(name) => {
                self.tree.name_workspace(self.tree.current(), name);
                None
            }
            Command::Split(layout) => self.tree.split(*layout),
            Command::Layout(arg) => self.tree.set_layout(*arg),
            Command::Kill => self.as_group(Self::kill),
            Command::Resize(..) | Command::ResizeEven => match self.resize_by(command) {
                Ok(note) => note,
                Err(refused) => {
                    self.fail(refused);
                    return;
                }
            },
            Command::FloatingToggle => self.tree.toggle_floating(),
            Command::FloatingBack => self.floating_back(),
            Command::FullscreenToggle => {
                self.tree.fullscreen_toggle();
                None
            }
            Command::Collapse => self.tree.collapse(),
            Command::Expand => self.tree.expand(),
            Command::FoldToggle => self.tree.fold_toggle(),
            Command::FoldAll(fold) => self.tree.fold_all(*fold),
            _ => return self.run_other(command),
        };
        if let Some(note) = note {
            let said = self.describe(&note);
            // A refusal said as a note fails the call as `fail` does.
            if note.refused() {
                self.fail(said);
            } else {
                self.message = Some(said);
            }
        }
    }

    /// The commands that are not the tree's alone.
    fn run_other(&mut self, command: &Command) {
        match command {
            Command::Mode(name) => self.enter_mode(name),
            Command::ModeOnce(name) => {
                let from = self.mode.clone();
                let pane = self.tree.focused();
                self.enter_mode(name);
                let name = self.config.entered(name).to_owned();
                let name = name.as_str();
                if self.mode == name && from != name {
                    self.once = Some(super::Once {
                        mode: name.to_owned(),
                        from,
                        pane,
                    });
                }
            }
            Command::Pass => {
                if self.focused_takes_raw() {
                    self.pass_next = true;
                    self.message = Some("the next key is the program's, as typed".to_owned());
                } else {
                    self.fail("pass: only a terminal takes a key as typed".to_owned());
                }
            }
            Command::Open(component) => {
                self.open(component.as_deref());
            }
            Command::Undo => self.undo(),
            Command::StatusBar
            | Command::Numbers(_)
            | Command::PaneBind(..)
            | Command::PaneUnbind(_)
            | Command::PaneDefine(..) => self.pane_setting(command),
            Command::Errors(arg) => self.errors(*arg),
            Command::Watch(pattern) => self.set_watch(pattern.clone()),
            Command::Notify { level, text } => self.notices_command(None, Some((*level, text))),
            Command::Notices(arg) => self.notices_command(Some(*arg), None),
            Command::Matches(next) => self.go_to_matches(*next),
            Command::Rank { more, session } => self.rank_step(*more, *session),
            // A locked group yanks and deletes as one, as `Q` closes it.
            Command::Yank => {
                let _ = self.as_group(|m| {
                    m.yank();
                    None
                });
            }
            Command::Delete => {
                let _ = self.as_group(|m| {
                    m.delete();
                    None
                });
            }
            // Put beside the group, never into it, as open puts a pane.
            Command::Put(before) => {
                let _ = self.as_group(|m| {
                    m.put(*before);
                    None
                });
            }
            Command::Scroll(down, by) => self.scroll_focused(*down, *by),
            Command::Restore => self.restore_offered(),
            Command::Label(Some(text)) => self.label(text),
            Command::Describe(text) => {
                let text = text
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty());
                match self.tree.focused().and_then(|id| self.panes.get_mut(&id)) {
                    Some(pane) => pane.description = text.map(str::to_owned),
                    None => self.fail("no pane to describe"),
                }
            }
            Command::Startup(script) => self.set_startup(script.as_deref()),
            Command::Stats => self.open_stats(),
            Command::Metrics => self.toggle_metrics(),
            Command::Monitor => {
                self.monitor = !self.monitor;
                self.message = Some(
                    if self.monitor {
                        "monitor: every pane in progress · :monitor hides it"
                    } else {
                        "monitor: hidden"
                    }
                    .to_owned(),
                );
            }
            Command::Exit => self.effects.push(Effect::Exit),
            _ => self.open_chrome(command),
        }
    }

    /// `startup [SCRIPT]`: the focused pane's startup script set, or
    /// taken away; run when it loads, not now.
    /// A relative path naming a file in the pane's folder is kept whole,
    /// so it still names that file once the shell has changed folder.
    fn set_startup(&mut self, script: Option<&str>) {
        let script = script.map(str::trim).filter(|script| !script.is_empty());
        let Some(id) = self.tree.focused().filter(|id| self.panes.contains_key(id)) else {
            self.fail("no pane to give a startup script");
            return;
        };
        let whole = script
            .filter(|script| !script.contains('\n') && !script.starts_with('~'))
            .map(std::path::Path::new)
            .filter(|path| path.is_relative())
            .filter(|_| self.pane_host(id).is_none())
            .and_then(|path| Some(self.pane_cwd(id)?.join(path)))
            .filter(|path| path.is_file())
            .map(|path| path.display().to_string());
        let script = whole.as_deref().or(script);
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        pane.startup = script.map(str::to_owned);
        self.message = Some(match script {
            Some(script) => format!("startup: {script} · runs when it loads"),
            None => "startup: none".to_owned(),
        });
        self.effects.push(super::Effect::Save);
    }

    /// The commands that open an overlay.
    fn open_chrome(&mut self, command: &Command) {
        match command {
            Command::Picker(tab) => self.open_overlay(Box::new(Picker::new(self, tab))),
            Command::Explore => {
                let root = self
                    .tree
                    .focused()
                    .and_then(|id| self.pane_cwd(id))
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_default();
                self.explore(root);
            }
            Command::Timer(arg) => self.timer(arg),
            Command::Map => {
                let map = Map::open(self);
                self.open_overlay(Box::new(map));
            }
            Command::Set(line) => self.set(line),
            Command::Explode(on) => {
                // Seen at once: nothing said, the command line's row
                // (over the tiling's last) left to the outlines.
                self.exploded = on.unwrap_or(!self.exploded);
            }
            Command::Settings | Command::Label(None) => {
                let Some(settings) = Settings::of_focused(self) else {
                    self.message = Some("Nothing to configure".to_owned());
                    return;
                };
                let settings = if *command == Command::Settings {
                    settings
                } else {
                    settings.editing_label(self)
                };
                self.open_overlay(Box::new(settings));
            }
            Command::Tour(on) => {
                self.guide = if *on {
                    crate::tour::Guide::Touring(0)
                } else {
                    crate::tour::Guide::Quiet
                };
                if !on {
                    self.message = Some("tour stopped".to_owned());
                }
            }
            Command::Help => {
                let has_pane = self.tree.focused().is_some();
                self.open_overlay(Box::new(Help::new(&self.mode, has_pane)));
            }
            Command::Leader => self.open_overlay(Box::new(WhichKey::of(self))),
            Command::CommandLine(typed) => {
                self.open_overlay(Box::new(CmdLine::typed(typed)));
            }
            Command::Host(said) => self.effects.push(Effect::Host(said.clone())),
            Command::Chain(commands) => {
                for command in commands {
                    self.run(command);
                }
            }
            Command::Pane(line) => {
                if let Some(id) = self.tree.focused() {
                    self.run_in_component(id, line);
                }
            }
            Command::PaneCommandLine(typed) => {
                let pane = self.tree.focused().filter(|id| {
                    self.panes
                        .get(id)
                        .is_some_and(|pane| !pane.instance.commands().is_empty())
                });
                self.open_overlay(match pane {
                    Some(id) => Box::new(crate::chrome::panebox::PaneBox::typed(id, typed)),
                    None => Box::new(CmdLine::default()),
                });
            }
            _ => {}
        }
    }

    /// `stats`: the model in a pane, floating over the tiling; with one
    /// open already, goes to it.
    /// Runs `act` on the locked group the focus is in, as a whole (a move
    /// or a kill of one of its panes moves or closes it all), the focus
    /// put back where it was inside after; on the focused node else.
    /// A scope already on a container holding the group acts on that
    /// container: the group never narrows it.
    fn as_group(&mut self, act: impl FnOnce(&mut Self) -> Option<Note>) -> Option<Note> {
        let Some(lock) = self.tree.focused_lock() else {
            return act(self);
        };
        let n = self.tree.current();
        let before = self.tree.workspace(n).and_then(|ws| ws.scope);
        if before.is_some_and(|scope| scope == lock || self.tree.ancestors(lock).contains(&scope)) {
            return act(self);
        }
        self.tree.set_workspace_scope(n, Some(lock));
        let note = act(self);
        // Moved, the group keeps its inner focus; closed, nothing to keep.
        let n = self.tree.current();
        let kept = before.filter(|node| self.tree.node(*node).is_some());
        if self
            .tree
            .workspace(n)
            .is_some_and(|ws| ws.scope == Some(lock))
        {
            self.tree.set_workspace_scope(n, kept);
        }
        note
    }

    /// `lock`, on what the scope is on (its items aside): a container
    /// locked as a group or unlocked; in a locked group, the group
    /// unlocked; a tiled pane locked in its place or unlocked.
    fn toggle_lock(&mut self) -> Option<Note> {
        let root = self.tree.workspace(self.tree.current()).map(|ws| ws.root);
        // The scope on a container: it, locked as a group or unlocked.
        if let Some(node) = self.tree.scoped_container() {
            if Some(node) == root {
                self.fail("the workspace does not lock");
                return None;
            }
            let locked = !self.tree.container(node).is_some_and(|con| con.locked);
            self.tree.set_locked(node, locked);
            self.message = Some(
                if locked {
                    "locked: it moves and closes as one"
                } else {
                    "unlocked"
                }
                .to_owned(),
            );
            return None;
        }
        // In a locked group, which the scope passes over: the group freed.
        if let Some(lock) = self.tree.focused_lock() {
            self.tree.set_locked(lock, false);
            self.message = Some("unlocked".to_owned());
            return None;
        }
        // The scope on a tiled pane: it, locked in its place or unlocked.
        let pane = self.tree.focused()?;
        if self.tree.float(pane).is_some() {
            self.fail("a floating pane does not lock");
            return None;
        }
        let locked = !self.tree.pane_locked(pane);
        self.tree.set_pane_locked(pane, locked);
        self.message = Some(
            if locked {
                "locked: it stays where it is"
            } else {
                "unlocked"
            }
            .to_owned(),
        );
        None
    }

    /// `menu workspace`: the workspace menu; `close workspace`: its panes
    /// closed.
    fn workspace_command(&mut self, command: &Command) {
        match command {
            Command::WorkspaceMenu => {
                self.open_overlay(Box::new(crate::chrome::menu::Menu::workspaces(self)));
            }
            _ => self.close_workspace(),
        }
    }

    /// `close workspace`: every pane of the workspace showing closed, one
    /// by one as `kill` closes each (a locked group as one).
    fn close_workspace(&mut self) {
        let n = self.tree.current();
        let count = self.tree.panes().len();
        // One undo for it all, as closing a container is: the kills' own
        // entries set aside and the state before kept.
        let before = self.state();
        let mut held = self.tree.tiled(n);
        if let Some(ws) = self.tree.workspace(n) {
            held.extend(ws.floating.iter().map(|float| float.pane));
        }
        // The panes the places among them show: one that ends with its
        // last place is closed too.
        let shown: Vec<crate::tree::PaneId> = held
            .iter()
            .map(|pane| self.panes.pane_of(*pane))
            .filter(|of| !held.contains(of))
            .collect();
        let kept = std::mem::take(&mut self.undo);
        for _ in 0..=count {
            let pane = self.tree.workspace(n).and_then(|ws| {
                ws.floating
                    .first()
                    .map(|float| float.pane)
                    .or_else(|| self.tree.tiled(n).first().copied())
            });
            let Some(pane) = pane else {
                break;
            };
            self.tree.set_focus(pane);
            self.run(&Command::Kill);
        }
        // What went, read from the tree and the pool, not from the kills'
        // entries, which the undo depth may have cut short: each place
        // gone from the tree (a pane whose places show it runs on, its
        // own place closed all the same), and each pane ended with its
        // last place.
        self.undo = kept;
        let now = self.tree.panes();
        let mut closed: Vec<crate::tree::PaneId> = held
            .into_iter()
            .filter(|pane| !now.contains(pane))
            .chain(
                shown
                    .into_iter()
                    .filter(|pane| !self.panes.contains_key(pane)),
            )
            .collect();
        closed.dedup();
        if !closed.is_empty() {
            self.undo.push(Undo {
                label: format!("close workspace {n}"),
                state: before,
                closed,
                whole: true,
            });
            if self.undo.len() > Self::UNDO_DEPTH {
                self.undo.remove(0);
            }
        }
        self.message = Some(format!("workspace {n} closed"));
    }

    /// `metrics`: opens the metrics pane floating and records, or closes
    /// it and stops.
    fn toggle_metrics(&mut self) {
        let open = self
            .tree
            .panes()
            .into_iter()
            .find(|pane| self.pane_component(*pane) == Some(crate::METRICS));
        if let Some(pane) = open {
            self.tree.set_focus(pane);
            self.kill();
            self.metrics.set_on(false);
            self.message = Some("metrics: off".to_owned());
            return;
        }
        let Some(pane) = self.add_pane(crate::METRICS) else {
            return;
        };
        self.tree.add_float(pane, Self::STATS_AT);
        self.metrics.set_on(true);
        self.message = Some(if cfg!(debug_assertions) {
            "metrics: recording · :metrics closes".to_owned()
        } else {
            "metrics record in a debug build only".to_owned()
        });
    }

    fn open_stats(&mut self) {
        let open = self
            .tree
            .panes()
            .into_iter()
            .find(|pane| self.pane_component(*pane) == Some(STATS));
        if let Some(pane) = open {
            self.tree.set_focus(pane);
            self.message = Some("Stats".to_owned());
            return;
        }
        let Some(pane) = self.add_pane(STATS) else {
            return;
        };
        self.tree.add_float(pane, Self::STATS_AT);
        // The keys as bound (a command where none is), as every note.
        let back = self.key_or_command(&Command::Focus(FocusArg::ModeToggle));
        let tile = self.key_or_command(&Command::FloatingToggle);
        self.message = Some(format!(
            "Stats, floating: {back} back to the tiling · {tile} tiles it"
        ));
    }

    fn focus(&mut self, arg: FocusArg) -> Option<Note> {
        match arg {
            FocusArg::Direction(dir) => self.focus_toward(dir),
            // From items, up to their pane.
            FocusArg::Parent if self.on_items() => {
                self.items = false;
                self.tree.focused().map(Note::ScopePane)
            }
            FocusArg::Parent => {
                let note = self.tree.focus_parent();
                self.past_locks(true);
                note
            }
            // From a pane with items, down to them.
            FocusArg::Child
                if self.tree.scoped_container().is_none()
                    && !self.items
                    && self
                        .tree
                        .focused()
                        .and_then(|pane| self.panes.get(&pane))
                        .is_some_and(|pane| pane.instance.has_items()) =>
            {
                self.items = true;
                None
            }
            FocusArg::Child => {
                let note = self.tree.focus_child();
                self.past_locks(false);
                note
            }
            FocusArg::ModeToggle => self.tree.focus_mode_toggle(),
            FocusArg::ChildAt(n) => self.tree.focus_child_numbered(n),
            FocusArg::Sibling(which) => self.tree.focus_sibling(which),
            FocusArg::Pane(next) => self.tree.focus_pane_cycle(next),
            FocusArg::Floating | FocusArg::Tiling => {
                let floating = self
                    .tree
                    .focused()
                    .is_some_and(|pane| self.tree.float(pane).is_some());
                if floating == matches!(arg, FocusArg::Floating) {
                    None
                } else {
                    self.tree.focus_mode_toggle()
                }
            }
            FocusArg::Next => self.tree.focus_cycle(true, self.config.focus_wrapping),
            FocusArg::Prev => self.tree.focus_cycle(false, self.config.focus_wrapping),
            FocusArg::Predicted => {
                self.focus_predicted();
                None
            }
            FocusArg::Back => {
                self.jump(false);
                None
            }
            FocusArg::Forward => {
                self.jump(true);
                None
            }
        }
    }

    /// `$mod+h j k l`: from item to item while the scope is on items; past
    /// the last that way (or from a pane), on to the pane that way, its
    /// cursor on the first item seen coming in from this side.
    fn focus_toward(&mut self, dir: crate::tree::Direction) -> Option<Note> {
        if self.on_items()
            && self
                .focused_instance()
                .is_some_and(|instance| instance.focus_item(dir))
        {
            return None;
        }
        let before = self.tree.focused();
        // No pane that way: its edge lit while the key is held.
        self.edge_flash = before
            .filter(|_| self.tree.at_edge(dir))
            .map(|pane| (pane, dir, std::time::Instant::now()));
        let note = self.tree.focus_toward(dir, self.config.focus_wrapping);
        if self.tree.focused() != before {
            self.items = true;
            let from = opposite(dir);
            if let Some(instance) = self.focused_instance() {
                instance.enter_items(from);
            }
        }
        note
    }

    /// The scope past locked containers, which are no level of their own:
    /// on up (`up`) or on down while the focused node is one.
    fn past_locks(&mut self, up: bool) {
        for _ in 0..64 {
            let locked = self
                .tree
                .scoped_container()
                .and_then(|node| self.tree.container(node))
                .is_some_and(|con| con.locked);
            if !locked {
                return;
            }
            let moved = if up {
                self.tree.focus_parent()
            } else {
                self.tree.focus_child()
            };
            if matches!(moved, None | Some(Note::TopOfTree)) {
                return;
            }
        }
    }

    /// `set [NAME [VALUE]]`: alone, the command line offering every
    /// setting; a name, its value said; a name and a value, set here and
    /// handed to the host to keep in the config file (`setting NAME
    /// VALUE`), which a host without one leaves.
    fn set(&mut self, line: &str) {
        let line = line.trim();
        let Some((name, value)) = line
            .split_once(char::is_whitespace)
            .map(|(name, value)| (name, value.trim()))
            .or((!line.is_empty()).then_some((line, "")))
        else {
            self.open_overlay(Box::new(crate::chrome::cmdline::CmdLine::typed("set ")));
            return;
        };
        if value.is_empty() {
            match self.config.settings().into_iter().find(|s| s.name == name) {
                Some(setting) => {
                    let choices = if setting.choices.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", setting.choices.join(", "))
                    };
                    self.message = Some(format!("{name} {}{choices}", setting.value));
                }
                None => self.fail(format!(
                    "no setting {name}: {}",
                    self.config
                        .settings()
                        .iter()
                        .map(|setting| setting.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
            return;
        }
        match self.config.with_setting(name, value) {
            Ok(config) => {
                self.set_config(config);
                self.message = Some(format!("{name} {value}"));
                self.effects
                    .push(Effect::Host(format!("setting {name} {value}")));
            }
            Err(why) => self.fail(why),
        }
    }

    /// `focus back` / `focus forward`: the pane focused before (or after)
    /// on the jump list, a closed one passed over.
    fn jump(&mut self, forward: bool) {
        let mut at = self.jumps.at;
        loop {
            let next = if forward {
                at.checked_add(1)
                    .filter(|next| *next < self.jumps.panes.len())
            } else {
                at.checked_sub(1)
            };
            let Some(next) = next else {
                self.message = Some(
                    if forward {
                        "no later pane"
                    } else {
                        "no earlier pane"
                    }
                    .to_owned(),
                );
                return;
            };
            at = next;
            let pane = self.jumps.panes[at];
            if self.panes.contains_key(&pane) && self.tree.set_focus(pane) {
                if let Some(n) = self.tree.workspace_of(pane)
                    && n != self.tree.current()
                {
                    self.tree.goto_workspace(n);
                }
                self.jumps.at = at;
                self.jumps.jumping = true;
                return;
            }
        }
    }

    fn workspace(&mut self, arg: WorkspaceArg) -> Option<Note> {
        let from = self.tree.current();
        self.go_to_workspace(arg);
        // A workspace made by going to it starts with a pane of the
        // default component (a terminal), as `workspace new` does: never
        // an empty screen to open one in.
        let at = self.tree.current();
        if at != from
            && self
                .tree
                .panes()
                .into_iter()
                .all(|pane| self.tree.workspace_of(pane) != Some(at))
        {
            self.open(None);
        }
        None
    }

    /// Goes to the workspace `arg` names, made if need be.
    fn go_to_workspace(&mut self, arg: WorkspaceArg) {
        match arg {
            WorkspaceArg::Number(n) => self.tree.goto_workspace(n),
            WorkspaceArg::BackAndForth => self.tree.back_and_forth(),
            WorkspaceArg::Predicted => self.workspace_predicted(),
            WorkspaceArg::Next | WorkspaceArg::Prev => {
                let numbers: Vec<u16> = self.tree.workspaces().map(|(n, _)| n).collect();
                let at = numbers.iter().position(|n| *n == self.tree.current());
                let to = match (arg, at) {
                    (_, None) => numbers.first(),
                    (WorkspaceArg::Next, Some(at)) => numbers.get((at + 1) % numbers.len()),
                    (_, Some(at)) => numbers.get((at + numbers.len() - 1) % numbers.len()),
                };
                if let Some(&n) = to {
                    self.tree.goto_workspace(n);
                }
            }
            WorkspaceArg::New => {
                let numbers: Vec<u16> = self.tree.workspaces().map(|(n, _)| n).collect();
                let free = (1..=crate::tree::Tree::WORKSPACES).find(|n| !numbers.contains(n));
                match free {
                    Some(n) => {
                        self.tree.goto_workspace(n);
                        self.open(None);
                    }
                    None => self.message = Some("Every workspace is in use".to_owned()),
                }
            }
        }
    }

    fn enter_mode(&mut self, name: &str) {
        // `mode "home"`: the mode a session starts in (`keys simple`'s
        // INPUT, `keys i3`'s COMMAND), the way out of the others.
        let name = self.config.entered(name).to_owned();
        let name = name.as_str();
        // `$mod+i` leaves INPUT; pressed just after INPUT ended on its
        // own (a pane opened and took the focus), it was pressed to leave,
        // and goes nowhere.
        if name == crate::config::INPUT_MODE
            && self
                .input_ended
                .take()
                .is_some_and(|ended| ended.elapsed() < INPUT_GRACE)
        {
            self.message = Some("COMMAND: the focus had moved, which ended INPUT".to_owned());
            return;
        }
        // Out of VISUAL: the pane out of its reading mode too.
        if name != crate::config::VISUAL_MODE {
            self.leave_deep();
        }
        self.visual_from = None;
        self.mode_pane = self.tree.focused();
        if name == DEFAULT_MODE || crate::config::BUILT_IN_MODES.contains(&name) {
            name.clone_into(&mut self.mode);
            self.mode_since = std::time::Instant::now();
        } else if self.config.modes.contains_key(name) {
            // The bar and the border say the mode; `?` has its keys.
            name.clone_into(&mut self.mode);
            self.mode_since = std::time::Instant::now();
        } else {
            self.fail(format!("No mode {name}"));
        }
    }

    /// Opens a new pane of component `name`, or of the default one (the
    /// config's `default_pane`, else the components'), in the tiling:
    /// inside the focused container when one is focused, else after the
    /// focused pane. A name that is a way of opening a component
    /// ([`crate::Components::variant`]: `open iterm`) opens that.
    pub fn open(&mut self, name: Option<&str>) -> Option<PaneId> {
        let name = name
            .map(str::to_owned)
            .or_else(|| self.config().default_pane.clone())
            .unwrap_or_else(|| self.components.default_name());
        if let Some((component, saved)) = self.components.variant(&name) {
            return self.open_variant(&component, &saved);
        }
        // One a session: the one open, wherever it is, brought here.
        if let Some(id) = self.the_single(&name) {
            // A script's or an agent's: the one open is the answer, the
            // person's focus left where it is.
            if !self.person() {
                return Some(id);
            }
            if let Err(why) = self.bring_into_view(id) {
                self.fail(format!("{name}: {why}"));
                return None;
            }
            self.message = self.components.title(&name);
            if self.components.typed_in(&name) {
                let _ = self.type_into(id);
            }
            return Some(id);
        }
        let into_container = self.tree.scoped_container().is_some();
        let id = self.made(&name, None)?;
        if !self.insert_or_refuse(id) {
            self.panes.remove(&id);
            return None;
        }
        self.say_opened(id, into_container);
        if self.person() && self.components.typed_in(&name) {
            // Just inserted: shown.
            let _ = self.type_into(id);
        }
        Some(id)
    }

    /// Pane `id` brought into this view, focused, in INPUT: a pane opened
    /// or gone to to be typed into. INPUT that the move itself ended is
    /// no reason to refuse it.
    ///
    /// # Errors
    ///
    /// It could not be shown here ([`Self::bring_into_view`]).
    pub fn type_into(&mut self, id: PaneId) -> Result<(), String> {
        self.bring_into_view(id)?;
        self.input_ended = None;
        self.enter_mode(crate::config::INPUT_MODE);
        Ok(())
    }

    /// The pane of component `name` already open, when the session has
    /// one of it at most ([`crate::Components::single`]): every way of
    /// opening a pane asks here first, so none makes a second.
    fn the_single(&self, name: &str) -> Option<PaneId> {
        if !self.components.single(name) {
            return None;
        }
        self.all_panes()
            .into_iter()
            .find(|pane| self.pane_component(*pane) == Some(name))
    }

    /// Opens a new pane of component `name`, made from `saved`, where
    /// `open` would put one, and gives it the focus: a host opening a
    /// pane with something in it. None when there is no such component.
    /// A component the session has one of: the one open, as `open`
    /// answers a script.
    pub fn open_saved(&mut self, name: &str, saved: &serde_json::Value) -> Option<PaneId> {
        if let Some(id) = self.the_single(name) {
            return Some(id);
        }
        let into_container = self.tree.scoped_container().is_some();
        let id = self.made(name, Some(saved))?;
        if !self.insert_or_refuse(id) {
            self.panes.remove(&id);
            return None;
        }
        // The person's own (`exec`, a note): said as `open` says it.
        if self.person() {
            self.say_opened(id, into_container);
        }
        Some(id)
    }

    /// Says pane `id` opened, by its title.
    fn say_opened(&mut self, id: PaneId, into_container: bool) {
        let title = self
            .panes
            .get(&id)
            .map(|pane| pane.instance.title().into_owned());
        self.message = Some(if into_container {
            "New pane in this container".to_owned()
        } else {
            format!("New pane: {}", title.unwrap_or_default())
        });
    }

    /// As [`Self::open_saved`], but right after tiled pane `beside`, of
    /// the workspace showing, without going to `beside` first: a script
    /// opening a pane next to one moves the person no further than any
    /// opening does (behind a pane shown fullscreen, not at all). Beside the group
    /// `beside` is locked in, never inside it; where `open` would put it
    /// when `beside` is not tiled here.
    pub fn open_saved_beside(
        &mut self,
        name: &str,
        saved: &serde_json::Value,
        beside: PaneId,
    ) -> Option<PaneId> {
        if let Some(id) = self.the_single(name) {
            return Some(id);
        }
        let Some(leaf) = self
            .tree
            .leaf(beside)
            .filter(|_| self.tree.workspace_of(beside) == Some(self.tree.current()))
        else {
            return self.open_saved(name, saved);
        };
        let id = self.made(name, Some(saved))?;
        let before = self.tree.clone();
        // Beside its group when it is in a locked one: the tree's rule.
        if !self.tree.insert_pane_beside(leaf, id) {
            self.tree.insert_pane(id);
        }
        if self.person() {
            self.tree.set_focus(id);
        }
        if self.fits() {
            return Some(id);
        }
        self.tree = before;
        self.panes.remove(&id);
        self.fail(Self::NO_ROOM);
        None
    }

    /// As [`Self::open_saved_beside`] (`beside` some) or
    /// [`Self::open_saved`] (none) when that found no room: the pane put
    /// as a tab beside `beside` when it is tiled on the workspace
    /// showing (its own container made tabs), else beside the focused
    /// tiled pane there, the two sharing its place as tabs made for room
    /// ([`crate::tree::Tree::insert_pane_as_tabs`]). Never by moving the
    /// focus first: a float with the focus, or a pane shown fullscreen,
    /// keeps it as any opening leaves it. Refused (no room even so), the
    /// tree is left exactly as it was.
    pub fn open_saved_as_tabs(
        &mut self,
        name: &str,
        saved: &serde_json::Value,
        beside: Option<PaneId>,
    ) -> Option<PaneId> {
        if let Some(id) = self.the_single(name) {
            return Some(id);
        }
        let current = self.tree.current();
        let named = beside.filter(|id| {
            self.tree.leaf(*id).is_some() && self.tree.workspace_of(*id) == Some(current)
        });
        let Some(target) = named.or_else(|| self.tree.focused_tiled(current)) else {
            self.fail("no pane to share a place with");
            return None;
        };
        let id = self.made(name, Some(saved))?;
        let before = self.tree.clone();
        if self.tree.insert_pane_as_tabs(target, id, named.is_some()) && self.fits() {
            return Some(id);
        }
        self.tree = before;
        self.panes.remove(&id);
        self.fail(Self::NO_ROOM);
        None
    }

    /// Lays tiled pane `pane` out in a container of its own of `layout`
    /// ([`crate::tree::Tree::lay_out_pane`]), the focus and a pane shown
    /// fullscreen left as they are: what a program lays out of its own
    /// panes, never whatever has the focus. Refused, with why, when the
    /// pane is not tiled, is in a locked group, or the layout leaves no
    /// room: the tree as it was.
    ///
    /// # Errors
    ///
    /// Why it was refused.
    pub fn lay_out_pane(
        &mut self,
        pane: PaneId,
        layout: crate::tree::Layout,
    ) -> Result<(), String> {
        if !self.panes.contains_key(&pane) {
            return Err(format!("no pane {}", pane.get()));
        }
        let before = self.tree.clone();
        if self.tree.lay_out_pane(pane, layout).is_none() {
            return Err(format!(
                "pane {} is not tiled, or is inside a locked group",
                pane.get()
            ));
        }
        if self.fits() {
            return Ok(());
        }
        self.tree = before;
        Err(Self::NO_ROOM.to_owned())
    }

    /// Opens a new pane of component `name`, made from `saved`, floating
    /// over the tiling with the focus (over a pane shown fullscreen too,
    /// which stays): a popup. None when there is no such component.
    pub fn open_saved_floating(&mut self, name: &str, saved: &serde_json::Value) -> Option<PaneId> {
        if let Some(id) = self.the_single(name) {
            return Some(id);
        }
        let id = self.made(name, Some(saved))?;
        self.tree.add_float(id, crate::tree::Tree::FLOAT_DEFAULT);
        Some(id)
    }

    /// Whether what runs now is the person's: a key of theirs, or a
    /// command one ran ([`Self::set_person`]).
    pub(super) fn person(&self) -> bool {
        self.via.is_some() || self.acting == Acting::Person
    }

    /// Whether what runs now is the person's own action (a command a key
    /// of theirs ran, carried out by the host): a pane it opens takes the
    /// focus, out of fullscreen. Set around it, cleared after.
    pub fn set_person(&mut self, person: bool) {
        self.acting = if person {
            Acting::Person
        } else {
            Acting::Other
        };
    }

    /// A move with a selection in the focused pane: the selection opens in
    /// a pane of its own toward `toward`, and takes the focus. Whether
    /// there was one.
    fn pop_out(&mut self, toward: crate::tree::Direction) -> bool {
        let Some(id) = self.tree.focused() else {
            return false;
        };
        let Some((name, saved)) = self
            .panes
            .get_mut(&id)
            .and_then(|pane| pane.instance.take_selection())
        else {
            return false;
        };
        self.action = Some("pop");
        let Some(new) = self.made(&name, Some(&saved)) else {
            return true;
        };
        let before = self.tree.clone();
        self.tree.insert_pane_toward(new, toward);
        if !self.fits() {
            self.tree = before;
            self.panes.remove(&new);
            self.fail(Self::NO_ROOM);
            return true;
        }
        self.message = Some("popped out".to_owned());
        true
    }

    /// Puts pane `id`, made but not yet placed, where a new pane goes,
    /// unless that leaves a pane below its minimum on the screen as last
    /// drawn: then it is dropped and refused. Whether it was placed.
    pub(super) fn insert_or_refuse(&mut self, id: PaneId) -> bool {
        let before = self.tree.clone();
        // From inside a locked group: beside it, never into it (the
        // tree's own rule).
        // Behind a pane shown fullscreen, whoever opened it, the focus
        // left there (i3's `manage.c`).
        self.tree.insert_pane(id);
        if self.fits() {
            return true;
        }
        self.tree = before;
        self.fail(Self::NO_ROOM);
        false
    }

    /// `open` of a variant: a pane of `component` made from `saved`,
    /// opened as `open` opens one, typed into as its component is.
    fn open_variant(&mut self, component: &str, saved: &serde_json::Value) -> Option<PaneId> {
        let into_container = self.tree.scoped_container().is_some();
        let id = self.made(component, Some(saved))?;
        if !self.insert_or_refuse(id) {
            self.panes.remove(&id);
            return None;
        }
        self.say_opened(id, into_container);
        if self.person() && self.components.typed_in(component) {
            let _ = self.type_into(id);
        }
        Some(id)
    }

    /// Makes a pane of component `name`, not yet in the tree.
    /// A pane of component `name` made from `saved`, not yet in the
    /// tree; none made, the one failure every way of opening says (a
    /// caller reads it with [`Manager::take_failure`]).
    pub(super) fn made(&mut self, name: &str, saved: Option<&serde_json::Value>) -> Option<PaneId> {
        let made = self.add_pane_from(name, saved);
        if made.is_none() {
            self.fail(format!("{name} could not be opened"));
        }
        made
    }

    pub(super) fn add_pane(&mut self, name: &str) -> Option<PaneId> {
        self.add_pane_from(name, None)
    }

    /// Makes a pane of component `name` from `saved`, not yet in the tree.
    pub(super) fn add_pane_from(
        &mut self,
        name: &str,
        saved: Option<&serde_json::Value>,
    ) -> Option<PaneId> {
        let instance = self.make(name, saved)?;
        let id = self.tree.new_pane();
        let pane = Pane::new(name.to_owned(), None, Table::default(), instance);
        self.panes.insert(id, pane);
        // Opened from the focused pane (not in the tree yet, it is still
        // the parent): its settings and context channel taken.
        if let Some(parent) = self.tree.focused() {
            self.inherit_into(parent, id);
        }
        self.lint_pane(id);
        Some(id)
    }

    /// `kill`: closes the focused node, remembering the session as it
    /// was for `undo`.
    /// Asks before `command` when it closes the focused node (`kill`, a
    /// chain with one) by hand with `confirm_kill on`, and is not the one
    /// a `y` answered: whether it asked. It runs, and counts, once
    /// answered. A script's or the API's, with no event of a person's
    /// behind it, never asks; nor does one with nothing focused, which
    /// closes nothing (the rest of a chain runs).
    pub(crate) fn asks_first(&mut self, command: &Command) -> bool {
        !self.kill_confirmed
            && self.config.confirm_kill
            && self.via.is_some()
            && kills(command)
            && self.ask_to_kill(command)
    }

    /// `floating back`: the focused floating pane tiled where it floated
    /// from; a tiled one floated.
    fn floating_back(&mut self) -> Option<Note> {
        match self.tree.focused() {
            Some(pane) if self.tree.float(pane).is_some() => self.tree.tile_back(pane),
            _ => self.tree.toggle_floating(),
        }
    }

    /// Asks whether to close what `kill` would close: the focused pane by
    /// its name, or a container (the scope, or the locked group the pane
    /// is in, which closes whole) by how many panes go with it; a chain
    /// that does something else first (`focus left; kill`) by what it
    /// runs, as what it closes is not known yet. `y` runs `command`
    /// while the focus is still where it was asked. Whether it asked:
    /// with nothing focused it does not.
    fn ask_to_kill(&mut self, command: &Command) -> bool {
        let owner = self.kill_owner;
        let commands = match command {
            Command::Chain(commands) => commands.as_slice(),
            command => std::slice::from_ref(command),
        };
        let focused = self.tree.focused();
        // Nothing focused: a kill before any other command closes
        // nothing, and the rest runs; one after a command that may move
        // the focus (`workspace 2; kill`) is asked about.
        if focused.is_none()
            && !commands
                .iter()
                .skip_while(|command| matches!(command, Command::Kill))
                .any(kills)
        {
            return false;
        }
        let (Some(pane), Some(Command::Kill)) = (focused, commands.first()) else {
            self.open_overlay(Box::new(crate::chrome::confirm::Confirm::kill(
                format!("Run “{command}”, which closes? y/n"),
                command.clone(),
                focused,
                owner,
            )));
            return true;
        };
        let scope = self.tree.scoped_container();
        let node = match self.tree.focused_lock() {
            Some(lock)
                if !scope.is_some_and(|scope| {
                    scope == lock || self.tree.ancestors(lock).contains(&scope)
                }) =>
            {
                Some(lock)
            }
            _ => scope,
        };
        let what = match node {
            Some(node) => match self.tree.panes_under(node).len() {
                1 => "1 pane".to_owned(),
                n => format!("{n} panes"),
            },
            None => self.pane_caption(pane),
        };
        self.open_overlay(Box::new(crate::chrome::confirm::Confirm::kill(
            format!("Close {what}? y/n"),
            command.clone(),
            Some(pane),
            owner,
        )));
        true
    }

    pub(crate) fn kill(&mut self) -> Option<Note> {
        self.killed(crate::tree::Tree::kill)
    }

    /// Pane `id` closed as `kill` closes the focused one (undo, the
    /// groups it heads), nothing else moved: the focus, the fullscreen
    /// pane, the workspace gone back to stay unless they were on it.
    pub(crate) fn kill_of(&mut self, id: PaneId) -> Option<Note> {
        self.killed(|tree| tree.close_pane(id))
    }

    /// What `close` closes in the tree, done with what every close does
    /// besides: the panes dropped, the groups they head closed, an undo
    /// kept.
    fn killed(
        &mut self,
        close: impl FnOnce(&mut crate::tree::Tree) -> Option<Note>,
    ) -> Option<Note> {
        let before = self.state();
        let groups = self.groups_now();
        let note = close(&mut self.tree)?;
        if let Note::Killed(panes, container) = &note {
            // A place's pane that ends with its last place closes too: an
            // undo makes it again, its places pointing at it. What another
            // view still shows lives on there.
            let mut closed = panes.clone();
            for pane in panes {
                let of = self.panes.pane_of(*pane);
                if self.panes.close(pane).is_some() && of != *pane && !closed.contains(&of) {
                    closed.push(of);
                }
            }
            // A group's head gone: the group with it, and back with it
            // on undo.
            for member in self.close_groups_of(panes, &groups) {
                if !closed.contains(&member) {
                    closed.push(member);
                }
            }
            let label = if *container {
                format!("close {} panes", panes.len())
            } else {
                "kill the pane".to_owned()
            };
            self.undo.push(Undo {
                label,
                state: before,
                closed,
                whole: *container,
            });
            if self.undo.len() > Self::UNDO_DEPTH {
                self.undo.remove(0);
            }
        }
        Some(note)
    }

    /// `undo`: brings back the panes the last `kill` closed, each node
    /// where it sat then, into the tree as it is now. Only the closed
    /// panes come from that moment: every pane that survived keeps what
    /// its component, its model and its place hold now, and no pane id
    /// is given twice.
    fn undo(&mut self) {
        let Some(undo) = self.undo.pop() else {
            self.message = Some("Nothing to undo".to_owned());
            return;
        };
        match self.undo_this(&undo) {
            Ok(()) => {
                self.message = Some(format!("Undid: {}", undo.label));
                self.undoing = Some(undo);
            }
            // Not done, nothing changed: kept for another try.
            Err(why) => {
                self.undo.push(undo);
                self.message = Some(why);
            }
        }
    }

    /// Brings back what `undo` holds, or why not, nothing changed then:
    /// only the panes it makes again are taken back, every other pane
    /// left as it is.
    fn undo_this(&mut self, undo: &Undo) -> Result<(), String> {
        let Undo {
            state,
            closed,
            whole,
            ..
        } = undo;
        // The panes as they are, put back whole when the undo is
        // refused: what it made ends, and what it changed on a pane that
        // ran on (made placeless again) is as it was, so a pane another
        // view shows never ends with a place this undo made.
        let kept = self.panes.keep();
        let mut made = Vec::new();
        for (id, stored) in &state.panes {
            // Only what the kill closed: a pane closed since another way
            // stays closed.
            if self.panes.contains_key(id) || !closed.contains(id) {
                continue;
            }
            let Some(instance) = self.make(&stored.component, Some(&stored.state)) else {
                self.panes.put_back(kept);
                return Err(format!("Cannot undo: no component {}", stored.component));
            };
            self.panes.insert(*id, Pane::restored(stored, instance));
            made.push(*id);
        }
        // A place the kill closed shows its pane again, while it runs; a
        // pane its places alone showed is shown by them alone again.
        for (place, pane) in &state.places {
            if closed.contains(place)
                && !self.panes.contains_key(place)
                && self.panes.place(*place, *pane)
            {
                made.push(*place);
                if state.tree.leaf(*pane).is_none()
                    && state.tree.float(*pane).is_none()
                    && !self.held_deleted(*pane)
                {
                    self.panes.set_placeless(*pane);
                }
            }
        }
        // A pane the kill closed the place of that runs on, shown by its
        // places alone: back in its own place.
        let shown_now = self.tree.panes();
        let revived: Vec<PaneId> = closed
            .iter()
            .copied()
            .filter(|id| {
                state.panes.contains_key(id)
                    && self.panes.contains_key(id)
                    && self.panes.pane_of(*id) == *id
                    && !shown_now.contains(id)
            })
            .collect();
        // Only what the kill closed goes back, where it was: beside the
        // pane it was beside, wherever that is now. The tree as it is
        // now stays (every workspace, float, move, delete and hide since),
        // and a pane only another view shows stays out of this one.
        let spots: Vec<ctm_core::ops::Spot> = state
            .tree
            .spots_of(closed, *whole)
            .iter()
            .filter_map(|spot| {
                spot.keeping(&mut |pane| {
                    (made.contains(&pane) || revived.contains(&pane))
                        && !self.tree.panes().contains(&pane)
                })
            })
            .collect();
        let tree = self.tree.clone();
        let now = self.tree.focus_state();
        for spot in &spots {
            self.tree.put_back(spot);
        }
        self.tree.tidy();
        if !self.fits() {
            self.tree = tree;
            self.panes.put_back(kept);
            return Err(Self::NO_ROOM.to_owned());
        }
        // Placed only when its own place came back: one still shown by
        // its places alone stays placeless, ending with the last of them.
        let shown_now = self.tree.panes();
        for id in revived {
            if shown_now.contains(&id) {
                self.panes.set_placed(id);
            }
        }
        self.focus_as_it_was(&state.tree, closed, &spots, &now);
        Ok(())
    }

    /// After an undo, the focus as `was` had it, read from it and never
    /// guessed from how the panes were closed: as it is now when the
    /// focused pane was not among them, else on a pane brought back
    /// (tiled or floating), shown fullscreen if it was, and the scope on
    /// the node holding what the scope held, if all of that came back.
    fn focus_as_it_was(
        &mut self,
        was: &crate::tree::Tree,
        closed: &[PaneId],
        spots: &[ctm_core::ops::Spot],
        now: &crate::tree::FocusState,
    ) {
        // The pane that had the focus was not closed: the focus, and a
        // pane shown fullscreen, stay as they are.
        if was
            .focused()
            .is_some_and(|pane| !closed.contains(&pane) && self.tree.panes().contains(&pane))
        {
            self.tree.restore_focus(now);
            return;
        }
        let back = |tree: &crate::tree::Tree, pane: &PaneId| {
            closed.contains(pane) && tree.panes().contains(pane)
        };
        let focused = was.focused().filter(|pane| back(&self.tree, pane));
        let Some(pane) = focused.or_else(|| spots.first().and_then(|spot| spot.shape.first()))
        else {
            return;
        };
        let n = was.workspace_of(pane);
        let ws = n.and_then(|n| was.workspace(n));
        if ws.and_then(|ws| ws.fullscreen) == Some(pane) && focused.is_some() {
            self.tree.put_fullscreen(pane);
        } else {
            self.tree.set_focus(pane);
        }
        if let Some(scope) = ws.and_then(|ws| ws.scope) {
            let held = was.panes_under(scope);
            if !held.is_empty()
                && held.iter().all(|pane| self.tree.leaf(*pane).is_some())
                && let Some(node) = self.tree.node_of(&held)
                && let Some(n) = self.tree.workspace_of_node(node)
            {
                self.tree.set_workspace_scope(n, Some(node));
            }
        }
    }

    /// Restores the offered session. One that cannot be restored stays
    /// offered: taken, nothing would keep the empty session from being
    /// written over the file it came from.
    fn restore_offered(&mut self) {
        let Some(state) = self.offered.clone() else {
            self.message = Some("Nothing saved yet".to_owned());
            return;
        };
        self.message = Some(match self.restore(state) {
            Ok(said) => {
                self.offered = None;
                // What changed while you were away, as the panes read.
                self.open_overlay(Box::new(crate::chrome::away::Away::default()));
                std::iter::once("Restored the last session".to_owned())
                    .chain(said)
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
            Err(why) => format!("Cannot restore: {why}"),
        });
    }

    /// `label TEXT`: names the focused node; an empty text takes the
    /// name away.
    pub(super) fn label(&mut self, text: &str) {
        let text = text.trim();
        let label = (!text.is_empty()).then(|| text.to_owned());
        if let Some(container) = self.tree.scoped_container() {
            self.tree.label_container(container, label);
        } else if let Some(pane) = self.tree.focused().and_then(|id| self.panes.get_mut(&id)) {
            pane.label = label;
        }
    }
}

/// What a command may change of the session, kept before it runs: put
/// back whole when the nesting gate refuses it ([`Manager::run`]).
/// A pane it made ends; one it ended (none that nests deeper does) stays
/// ended.
struct Before {
    tree: crate::tree::Tree,
    panes: super::panes::Kept,
    register: Option<super::register::Register>,
    jumps: super::Jumps,
    mode: String,
    mode_pane: Option<PaneId>,
    visual_from: Option<String>,
}

impl Before {
    fn of<A: App>(manager: &Manager<A>) -> Self {
        Self {
            tree: manager.tree.clone(),
            panes: manager.panes.keep(),
            register: manager.register.clone(),
            jumps: manager.jumps.clone(),
            mode: manager.mode.clone(),
            mode_pane: manager.mode_pane,
            visual_from: manager.visual_from.clone(),
        }
    }

    fn put_back<A: App>(self, manager: &mut Manager<A>) {
        manager.tree = self.tree;
        manager.panes.put_back(self.panes);
        // What is kept of a pane that ended goes with it.
        let panes = &manager.panes;
        manager.kept.retain(|id, _| panes.contains_key(id));
        manager.beside.retain(|id, _| panes.contains_key(id));
        manager.register = self.register;
        manager.jumps = self.jumps;
        manager.mode = self.mode;
        manager.mode_pane = self.mode_pane;
        manager.visual_from = self.visual_from;
    }
}

/// The way opposite `dir`: the side the focus comes in from.
const fn opposite(dir: crate::tree::Direction) -> crate::tree::Direction {
    use crate::tree::Direction;
    match dir {
        Direction::Left => Direction::Right,
        Direction::Right => Direction::Left,
        Direction::Up => Direction::Down,
        Direction::Down => Direction::Up,
    }
}
