//! The tour (`tour`): five steps on the command line, each the key to
//! press as it is bound and the command it runs, the next once it is
//! done: open, split, focus, a workspace, then INPUT mode (`keys i3`) or
//! the menu (`keys simple`, where typing is the pane's from the start).
//! `tour stop` ends it.

use crate::app::App;
use crate::command::Command;
use crate::manager::Manager;

/// What the command line's row says to someone new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Guide {
    /// The start hint, until a first `$mod` key or an overlay.
    Greeting,
    /// The tour, at this step.
    Touring(usize),
    /// Nothing: greeted, or the tour done or stopped.
    Quiet,
}

impl Guide {
    /// A `$mod` key was pressed or an overlay opened: the start hint goes
    /// for good (a tour goes on).
    pub(crate) fn greeted(&mut self) {
        if *self == Self::Greeting {
            *self = Self::Quiet;
        }
    }
}

/// Each step: what to do, the command whose key it shows, and the kind
/// of command ([`Command::action`]) that does it.
pub(crate) const STEPS: [(&str, &str, &str); 5] = [
    ("open a terminal", "open", "new"),
    (
        "split: the next opens below, then open one",
        "split v",
        "split",
    ),
    ("move the focus between them", "focus up", "focus"),
    (
        "go to workspace 2 (and back with the same key and 1)",
        "workspace 2",
        "workspace",
    ),
    (
        "INPUT mode: type into the pane, {back} back to COMMAND",
        "mode input",
        "mode",
    ),
];

/// The tour's steps with `keys simple`: the last is the menu, where
/// every other action is, as there is no mode to go into.
pub(crate) const SIMPLE_STEPS: [(&str, &str, &str); 5] = [
    STEPS[0],
    STEPS[1],
    STEPS[2],
    STEPS[3],
    (
        "the menu: every other action, with its own key",
        "leader",
        crate::model::PREFIX,
    ),
];

impl<A: App> Manager<A> {
    /// The tour's steps, as the keys a session starts with have it.
    fn steps(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        if self.config().home == crate::INPUT_MODE {
            &SIMPLE_STEPS
        } else {
            &STEPS
        }
    }

    /// The tour's step while it runs (`tour`), from 0.
    #[must_use]
    pub const fn tour(&self) -> Option<usize> {
        match self.guide {
            Guide::Touring(step) => Some(step),
            Guide::Greeting | Guide::Quiet => None,
        }
    }

    /// Moves the tour on when `command` does its step; says so when it
    /// was the last.
    pub(crate) fn tour_step(&mut self, command: &Command) {
        let Some(step) = self.tour() else {
            return;
        };
        // A step is done by its kind of command (any focus, any
        // workspace), but a mode only by that mode: RESIZE is not INPUT.
        let done = self.steps().get(step).is_some_and(|(_, text, action)| {
            command.action() == *action
                && (!matches!(command, Command::Mode(_) | Command::ModeOnce(_))
                    || text
                        .parse::<Command>()
                        .is_ok_and(|wanted| wanted == *command))
        });
        if !done {
            return;
        }
        if step + 1 < self.steps().len() {
            self.guide = Guide::Touring(step + 1);
        } else {
            self.guide = Guide::Quiet;
            let help = self
                .key_of(&Command::Help)
                .unwrap_or_else(|| ":help".to_owned());
            self.message = Some(format!(
                "tour done: {help} lists every key, {} on the bar is the menu",
                self.menu_name()
            ));
        }
    }

    /// What the command line says while the tour runs.
    pub(crate) fn tour_line(&self) -> Option<String> {
        let step = self.tour()?;
        let (what, text, _) = self.steps().get(step)?;
        let command: Command = text.parse().ok()?;
        let key = self
            .key_of(&command)
            .map_or_else(|| format!(":{command}"), |key| format!("{key}  :{command}"));
        Some(format!(
            " tour {}/{} · {} · {key}   (:tour stop ends it)",
            step + 1,
            self.steps().len(),
            self.show_keys(what)
                .replace("{back}", &self.input_way_back())
        ))
    }

    /// The key that leaves INPUT for COMMAND: bound in INPUT alone, so
    /// looked for there (typed `:` would go to the pane).
    pub(crate) fn input_way_back(&self) -> String {
        self.config()
            .chords_in(
                crate::INPUT_MODE,
                &Command::Mode(crate::DEFAULT_MODE.to_owned()),
            )
            .first()
            .map_or_else(
                || self.show_keys("$mod+Escape"),
                |chord| self.show_chord(*chord),
            )
    }
}
