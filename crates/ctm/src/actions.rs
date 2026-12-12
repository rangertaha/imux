//! The action registry: a widget's actions, each said once.
//!
//! An action is a name (`row-down`), its keys and help, the mode it is
//! bound in, and what it does: a handler, a plain function of the widget,
//! the [`Act`] and the pane. A name may mean another thing in another
//! mode (`row-down` in a settings panel moves its cursor): the handler
//! bound with it in the mode the pane is in does it, else the last one
//! given for the name. [`Actions`] holds them; from it come the
//! widget's [`Keymaps`] (which help, the leader's panel, menus and the
//! config's `map` lines all read) and the dispatch of an act to its
//! handler ([`Actions::run`]). A key and what it does are written in one
//! place, so they cannot drift apart, and [`Actions::unhandled`] finds a
//! key bound to an action nothing does.
//!
//! ```
//! use ctm::actions::Actions;
//! use ctm::{Act, Bind, ModeMap, Outcome, PaneCtx};
//!
//! struct Counter {
//!     n: usize,
//! }
//!
//! fn up(counter: &mut Counter, act: &Act, _: &mut PaneCtx<'_>) -> Outcome {
//!     counter.n += act.times();
//!     Outcome::Handled
//! }
//!
//! let actions: Actions<Counter> = Actions::new("counter")
//!     .mode(ModeMap::new("normal", "NORMAL").counts())
//!     .bind(Bind::act("k", "up", "count one up"), up)
//!     .also(Bind::act("Up", "up", "count one up"));
//! assert!(actions.unhandled().is_empty());
//! let keymaps = actions.keymaps();
//! assert_eq!(keymaps.modes[0].binds.len(), 2);
//! assert!(actions.handles("up"));
//! ```

use std::collections::HashMap;

use crate::app::{App, NoApp};
use crate::component::{Outcome, PaneCtx};
use crate::keymap::{Act, Bind, Keymaps, ModeMap};

/// What an action does: to the widget, for the act, in its pane.
pub type Handler<W, A = NoApp> = fn(&mut W, &Act, &mut PaneCtx<'_>) -> Outcome<A>;

/// A widget's actions: its modes and keys, and what each action does.
pub struct Actions<W, A: App = NoApp> {
    component: String,
    modes: Vec<ModeMap>,
    handlers: HashMap<String, Handler<W, A>>,
    /// Each action's handler in the mode it was bound in, by the mode's
    /// name and the action's.
    in_mode: HashMap<(String, String), Handler<W, A>>,
    /// The mode keys are bound in now: the one last started or gone back
    /// to ([`Actions::mode`]).
    current: usize,
}

impl<W, A: App> std::fmt::Debug for Actions<W, A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut names: Vec<&String> = self.handlers.keys().collect();
        names.sort();
        f.debug_struct("Actions")
            .field("component", &self.component)
            .field("modes", &self.modes.len())
            .field("actions", &names)
            .field("in_modes", &self.in_mode.len())
            .field("current", &self.current)
            .finish()
    }
}

impl<W, A: App> Actions<W, A> {
    /// No actions yet, for component `component` (as `map` names it).
    #[must_use]
    pub fn new(component: &str) -> Self {
        Self {
            component: component.to_owned(),
            modes: Vec::new(),
            handlers: HashMap::new(),
            in_mode: HashMap::new(),
            current: 0,
        }
    }

    /// Starts mode `mode` (its binds added to it): the keys bound after
    /// are its. The first mode is the default. A mode of a name started
    /// before is gone back to, as it was started (its counts, its text),
    /// the keys after added to it: never a second of that name, whose
    /// keys the first, found by its name, would hide.
    #[must_use]
    pub fn mode(mut self, mode: ModeMap) -> Self {
        if let Some(at) = self.modes.iter().position(|had| had.name == mode.name) {
            self.modes[at].binds.extend(mode.binds);
            self.current = at;
        } else {
            self.modes.push(mode);
            self.current = self.modes.len() - 1;
        }
        self
    }

    /// Binds `bind` in the mode last started, its action done by
    /// `handler` in that mode, and wherever else it is bound without a
    /// handler of its own (the last one given stands).
    #[must_use]
    pub fn bind(mut self, bind: Bind, handler: Handler<W, A>) -> Self {
        let action = bind.action.clone();
        self.handlers.insert(action.clone(), handler);
        self.add(bind);
        if let Some(mode) = self.modes.get(self.current) {
            self.in_mode.insert((mode.name.clone(), action), handler);
        }
        self
    }

    /// Binds `bind` in the mode last started to an action already bound
    /// (another key for it, or the same action in another mode).
    #[must_use]
    pub fn also(mut self, bind: Bind) -> Self {
        self.add(bind);
        self
    }

    /// Binds every one of `binds` to `handler`: actions done alike
    /// (motions, a handler reading [`Act::action`]).
    #[must_use]
    pub fn bind_all(
        mut self,
        binds: impl IntoIterator<Item = Bind>,
        handler: Handler<W, A>,
    ) -> Self {
        for bind in binds {
            self = self.bind(bind, handler);
        }
        self
    }

    /// Puts `bind` in the mode last started; a mode is made when none was.
    fn add(&mut self, bind: Bind) {
        if self.modes.is_empty() {
            self.modes.push(ModeMap::new("normal", "NORMAL"));
            self.current = 0;
        }
        if let Some(mode) = self.modes.get_mut(self.current) {
            mode.binds.push(bind);
        }
    }

    /// Its keymaps: the modes with their keys, as help, the leader's
    /// panel, menus and `map` lines read them.
    #[must_use]
    pub fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: self.component.clone(),
            modes: self.modes.clone(),
        }
    }

    /// Whether action `name` is done by a handler.
    #[must_use]
    pub fn handles(&self, name: &str) -> bool {
        self.handlers.contains_key(name)
    }

    /// Does `act` to `widget`: by the handler bound with it in the
    /// pane's mode, else its last; [`Outcome::Ignored`] for an action it
    /// has no handler of.
    pub fn run(&self, widget: &mut W, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let handler = self
            .in_mode
            .get(&(pane.mode().to_owned(), act.action.clone()))
            .or_else(|| self.handlers.get(&act.action));
        match handler {
            Some(handler) => handler(widget, act, pane),
            None => Outcome::Ignored,
        }
    }

    /// Each key bound to an action no handler does, as `mode: keys
    /// action`: what a test asserts is empty.
    #[must_use]
    pub fn unhandled(&self) -> Vec<String> {
        self.modes
            .iter()
            .flat_map(|mode| {
                mode.binds
                    .iter()
                    .filter(|bind| !self.handlers.contains_key(&bind.action))
                    .map(move |bind| format!("{}: {} {}", mode.name, bind.keys_text(), bind.action))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lamp {
        on: bool,
    }

    fn switch(lamp: &mut Lamp, _act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome {
        lamp.on = !lamp.on;
        Outcome::Handled
    }

    fn actions() -> Actions<Lamp> {
        Actions::new("lamp")
            .mode(ModeMap::new("normal", "NORMAL"))
            .bind(Bind::act("s", "switch", "on or off"), switch)
            .also(Bind::act("Enter", "switch", "on or off"))
            .mode(ModeMap::new("visual", "VISUAL"))
            .also(Bind::act("s", "switch", "on or off"))
            .also(Bind::act("x", "explode", "nothing does this"))
    }

    #[test]
    fn keymaps_come_from_the_registry_mode_by_mode() {
        let keymaps = actions().keymaps();
        assert_eq!(keymaps.component, "lamp");
        let keys: Vec<Vec<String>> = keymaps
            .modes
            .iter()
            .map(|mode| mode.binds.iter().map(Bind::keys_text).collect())
            .collect();
        assert_eq!(
            keys,
            [vec!["s", "Return"], vec!["s", "x"]],
            "Enter is written Return"
        );
    }

    #[test]
    fn an_act_runs_its_handler_and_an_unknown_one_is_ignored() {
        let actions = actions();
        let mut lamp = Lamp { on: false };
        let mut model = crate::model::Table::default();
        let (mut message, mut mode) = (None, "normal".to_owned());
        let mut pane = PaneCtx {
            id: crate::tree::Tree::new().new_pane(),
            name: "lamp 1",
            model: &mut model,
            message: &mut message,
            mode: &mut mode,
            failed: None,
        };
        assert!(matches!(
            actions.run(&mut lamp, &Act::named("switch"), &mut pane),
            Outcome::Handled
        ));
        assert!(lamp.on);
        assert!(matches!(
            actions.run(&mut lamp, &Act::named("explode"), &mut pane),
            Outcome::Ignored
        ));
        assert_eq!(actions.unhandled(), ["visual: x explode"]);
    }

    fn dim(lamp: &mut Lamp, _act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome {
        lamp.on = false;
        Outcome::Handled
    }

    #[test]
    fn a_name_bound_with_its_own_handler_in_a_mode_does_that_there() {
        // `switch` in VISUAL dims; NORMAL's still switches.
        let actions = actions()
            .mode(ModeMap::new("settings", "SETTINGS"))
            .bind(Bind::act("s", "switch", "off"), dim);
        let mut lamp = Lamp { on: true };
        let mut model = crate::model::Table::default();
        let (mut message, mut mode) = (None, "settings".to_owned());
        let mut pane = PaneCtx {
            id: crate::tree::Tree::new().new_pane(),
            name: "lamp 1",
            model: &mut model,
            message: &mut message,
            mode: &mut mode,
            failed: None,
        };
        let _ = actions.run(&mut lamp, &Act::named("switch"), &mut pane);
        assert!(!lamp.on, "settings' own: off");
        let _ = actions.run(&mut lamp, &Act::named("switch"), &mut pane);
        assert!(!lamp.on, "off again, not switched");
        *pane.mode = "normal".to_owned();
        let _ = actions.run(&mut lamp, &Act::named("switch"), &mut pane);
        assert!(lamp.on, "NORMAL's: switched on");
    }
}
