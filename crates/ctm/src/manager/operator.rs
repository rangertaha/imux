//! The operator, as the manager sees them ([`ctm_core::operator`]): each
//! event the person makes says how it came (a key, the mouse, the menu,
//! the command line, a finder), and every command it runs counts as
//! their action, taken that way. Commands a script, a host or the kernel
//! runs come with no event and are not the person's. What is typed into
//! a program never reaches here.
//!
//! Off with `operator off` in the config.

use super::{Manager, Target};
use crate::app::App;
use crate::command::Command;
use ctm_core::operator::Via;
use ctm_core::usage::now_ms;
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

/// What the host was told the person would do next, and how often the
/// person then did one of those.
#[derive(Debug, Default)]
pub(crate) struct Speculation {
    /// The action (its time) the host was last told after.
    told_for: Option<u64>,
    /// The actions it was told of, not yet judged.
    offered: Vec<String>,
    /// Times told.
    told: u32,
    /// Times the person's next action was one told of.
    right: u32,
}

impl Speculation {
    /// How long the person pauses after an action before the host is
    /// told: never on a key's path.
    const PAUSE_MS: u64 = 150;
    /// The model's guesses judged before it is trusted.
    const LEAST_JUDGED: u32 = 40;
    /// The share of actions among the model's first three guesses
    /// before it is trusted.
    const LEAST_TOP3: f64 = 0.45;
    /// The least chance of a guess the host is told of.
    const LEAST_CHANCE: f64 = 0.15;

    /// Whether the model has been right often enough to act on.
    fn trusted(record: &ctm_core::operator::Record) -> bool {
        record.tried >= Self::LEAST_JUDGED
            && f64::from(record.top3) / f64::from(record.tried) >= Self::LEAST_TOP3
    }

    /// The person did `action`: right when it was one told of.
    fn judge(&mut self, action: &str) {
        if self.offered.is_empty() {
            return;
        }
        if self.offered.iter().any(|offered| offered == action) {
            self.right = self.right.saturating_add(1);
        }
        self.offered.clear();
    }
}

impl<A: App> Manager<A> {
    /// Whether the person's actions are learned from.
    pub(crate) const fn operating(&self) -> bool {
        self.config.operator
    }

    /// How an event of the person's came in: the overlay up takes it, by
    /// its kind; else a key, or the mouse.
    pub(crate) fn via_of(&self, mouse: bool) -> Via {
        match &self.overlay {
            Some(overlay) => overlay.via(),
            None if mouse => Via::Mouse,
            None => Via::Key,
        }
    }

    /// Counts `command` as the person's action, when an event of theirs
    /// ran it.
    pub(crate) fn operator_ran(&mut self, command: &Command) {
        let Some(via) = self.via.filter(|_| self.operating()) else {
            return;
        };
        let action = command.to_string();
        self.speculation.judge(&action);
        let key = self.key_of(command);
        let mode = self.mode.clone();
        let now = now_ms();
        let slow = self
            .model
            .operator
            .act(&action, via, &mode, key.as_deref(), now)
            .is_some();
        if matches!(command, Command::Undo) {
            self.model.operator.slip("undo", &action, &mode, now);
        }
        if slow && self.config.hints {
            self.tip = self.model.operator.tip(&action, now);
        }
    }

    /// A key that did nothing.
    pub(crate) fn operator_missed(&mut self, key: &str) {
        if self.operating() {
            let mode = self.mode.clone();
            self.model.operator.miss(key, &mode, now_ms());
        }
    }

    /// Esc, in any mode but INPUT (where it is the program's).
    pub(crate) fn operator_escaped(&mut self) {
        if self.operating() && self.mode != crate::config::INPUT_MODE {
            let mode = self.mode.clone();
            self.model.operator.escaped(&mode, now_ms());
        }
    }

    /// The mouse: a click, right click, wheel turn or drag begun, by what
    /// it lands on.
    pub(crate) fn operator_mouse(&mut self, mouse: MouseEvent) {
        if !self.operating() {
            return;
        }
        let kind = match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => "click",
            MouseEventKind::Down(MouseButton::Right) => "right",
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => "scroll",
            MouseEventKind::Drag(MouseButton::Left)
                if !matches!(
                    self.mouse_held,
                    Some(super::Gesture::Pick(_) | super::Gesture::Float(..))
                ) =>
            {
                "drag"
            }
            _ => return,
        };
        let at = ratatui::layout::Position::new(mouse.column, mouse.row);
        let target = if let Some(overlay) = &self.overlay {
            overlay.kind().to_owned()
        } else {
            match self.hits.at(at) {
                Some(Target::Workspace(_)) => "workspace".to_owned(),
                Some(Target::Tab(_)) => "tab".to_owned(),
                Some(Target::Pane(_)) => "pane".to_owned(),
                Some(Target::Menu) => "menu".to_owned(),
                Some(Target::Notices) => "notices".to_owned(),
                Some(Target::Group(_)) => "group".to_owned(),
                Some(Target::Reach(_) | Target::Monitor) => "monitor".to_owned(),
                None => "chrome".to_owned(),
            }
        };
        let mode = self.mode.clone();
        self.model
            .operator
            .mouse(kind, &target, (mouse.column, mouse.row), &mode, now_ms());
    }

    /// While the person pauses (a second since their last action), the
    /// model is fitted again if enough came since: never on a key.
    pub(crate) fn operator_idle(&mut self) {
        const PAUSE_MS: u64 = 1000;
        let op = &mut self.model.operator;
        if self.config.operator
            && op.refit_due()
            && op
                .last_at()
                .is_none_or(|at| now_ms().saturating_sub(at) >= PAUSE_MS)
        {
            let _span = crate::trace::span("ctm.operator.fit");
            op.refit();
        }
    }

    /// While the person pauses after an action, and the model has been
    /// right often enough: the host told what they will likely do next
    /// ([`crate::Components::speculate`]), once per action. Each tick,
    /// the host's early work let go when old.
    pub(crate) fn speculate_idle(&mut self) {
        self.components.settle();
        if !(self.config.speculate && self.operating()) {
            return;
        }
        let op = &self.model.operator;
        let Some(at) = op.last_at() else {
            return;
        };
        if self.speculation.told_for == Some(at)
            || now_ms().saturating_sub(at) < Speculation::PAUSE_MS
        {
            return;
        }
        self.speculation.told_for = Some(at);
        if !Speculation::trusted(&op.hmm_record) {
            return;
        }
        let _span = crate::trace::span("ctm.speculate");
        let guesses: Vec<(String, f64)> = op
            .guesses()
            .into_iter()
            .take(3)
            .filter(|(_, p)| *p >= Speculation::LEAST_CHANCE)
            .collect();
        if guesses.is_empty() {
            return;
        }
        self.speculation.offered = guesses.iter().map(|(action, _)| action.clone()).collect();
        self.speculation.told = self.speculation.told.saturating_add(1);
        self.components.speculate(&guesses);
    }

    /// After an event: the mode it left the person in, and a tip due.
    pub(crate) fn operator_after(&mut self) {
        self.via = None;
        if !self.operating() {
            return;
        }
        let mode = self.mode.clone();
        self.model.operator.moded(&mode, now_ms());
        if let Some(tip) = self.tip.take() {
            self.message = Some(tip);
        }
    }

    /// The focus landed on another pane: waiting for the first action
    /// there, and, when it failed since the focus was last there, how
    /// long the failure waited.
    pub(crate) fn operator_focused(&mut self, id: crate::tree::PaneId) {
        if !self.operating() {
            return;
        }
        let now = now_ms();
        self.model.operator.focused(now);
        let failed = self
            .panes
            .get_mut(&id)
            .and_then(|pane| pane.failed_at.take());
        if let Some(at) = failed
            && self.pane_errors(id) > 0
        {
            let ms = u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX);
            let mode = self.mode.clone();
            self.model.operator.reached_failure(ms, &mode, now);
        }
    }

    /// Notes when each pane's failures last rose: how long one waits for
    /// the person counts from there.
    pub(crate) fn note_failures(&mut self) {
        for pane in self.panes.values_mut() {
            let failures = pane.instance.failures();
            if failures > pane.failures_seen {
                pane.failures_seen = failures;
                pane.failed_at.get_or_insert_with(std::time::Instant::now);
            }
        }
    }

    /// What the person's actions show, for a host to publish or answer
    /// (`operator.read`): the next action's likeliest by the hidden
    /// Markov model and by the chain, how right each has been, slow
    /// paths, slips, the mouse, the waits.
    #[must_use]
    pub fn operator_report(&self) -> serde_json::Value {
        use serde_json::json;
        let op = &self.model.operator;
        let recent = op.window();
        let top = |guesses: Vec<(String, f64)>| -> Vec<serde_json::Value> {
            guesses
                .into_iter()
                .take(5)
                .map(|(action, p)| json!({ "action": action, "p": (p * 1000.0).round() / 1000.0 }))
                .collect()
        };
        let record = |r: &ctm_core::operator::Record| json!({ "tried": r.tried, "hit": r.hit, "top3": r.top3, "accuracy": r.accuracy() });
        let mut slow: Vec<(&String, &ctm_core::operator::Slow)> = op.slow.iter().collect();
        slow.sort_by_key(|(_, s)| std::cmp::Reverse(s.times));
        json!({
            "on": self.operating(),
            "actions": op.recent.len(),
            "last": op.recent.back(),
            "next": {
                "hmm": top(op.hmm.predict(&recent)),
                "chain": top(op.chain.next()),
            },
            "accuracy": { "hmm": record(&op.hmm_record), "chain": record(&op.chain_record) },
            "speculation": {
                "on": self.config.speculate && self.operating(),
                "trusted": Speculation::trusted(&op.hmm_record),
                "told": self.speculation.told,
                "right": self.speculation.right,
            },
            "hmm": {
                "states": ctm_core::hmm::Hmm::STATES,
                "vocabulary": op.hmm.vocabulary,
                "transitions": op.hmm.transitions,
                "belief": op.hmm.belief(&recent),
            },
            "via": op.via,
            "slow": slow.into_iter().take(20).map(|(action, s)| json!({
                "action": action, "times": s.times, "key": s.key, "via": s.via,
            })).collect::<Vec<_>>(),
            "misses": op.misses,
            "slips": op.slips,
            "mouse": op.mouse,
            "travel": op.travel,
            "wait_ms": {
                "focus_to_act": op.to_act.median(),
                "failure_to_focus": op.to_failure.median(),
            },
            "mode_ms": op.in_mode,
        })
    }

    /// The person's events not yet published, taken: for a host to
    /// publish (`operator.events`).
    pub fn take_operator_events(&mut self) -> Vec<ctm_core::operator::Event> {
        self.model.operator.take_unsent()
    }
}

#[cfg(test)]
mod speculation_tests {
    use super::Speculation;
    use ctm_core::operator::Record;

    #[test]
    fn the_model_is_trusted_only_once_right_often_enough() {
        let record = |tried, top3| Record {
            tried,
            hit: 0,
            top3,
        };
        assert!(!Speculation::trusted(&record(39, 39)));
        assert!(!Speculation::trusted(&record(100, 44)));
        assert!(Speculation::trusted(&record(100, 45)));
    }

    #[test]
    fn a_guess_told_is_judged_by_the_next_action_once() {
        let mut speculation = Speculation {
            offered: vec!["open".to_owned(), "split v".to_owned()],
            ..Speculation::default()
        };
        speculation.judge("split v");
        speculation.judge("split v");
        assert_eq!(speculation.right, 1);
        speculation.offered = vec!["open".to_owned()];
        speculation.judge("kill");
        assert_eq!(speculation.right, 1);
    }
}
