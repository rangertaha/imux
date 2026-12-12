//! The operator: how the person at the keyboard works, to show them where
//! time goes and to predict what they do next.
//!
//! Every action a person takes in imux counts, and how they took it: a
//! key, the mouse, the menu, the command line (the line as typed), a
//! finder. What is typed into a program (a terminal in INPUT) is never
//! seen here. From the actions:
//!
//! * **the next action**, two ways: a Markov chain over the actions (its
//!   transition probability matrix counted as they follow each other) and
//!   a [hidden Markov model](crate::hmm) refitted as they come; each
//!   guess is judged against what followed, so their accuracy shows.
//! * **slow paths**: actions done by the menu, the mouse or the command
//!   line that have a key.
//! * **slips**: keys bound to nothing, an Esc just after an action, an
//!   undo, a mode entered and left without acting in it.
//! * **time to act**: from the focus landing on a pane to the first
//!   action, from a pane failing to the focus reaching it, and the time
//!   spent in each mode.
//! * **the mouse**: clicks, scrolls and drags by what they land on, and
//!   how far it travels between clicks.
//!
//! Pure: the caller says what happened and when (milliseconds).

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::hmm::Hmm;
use crate::model::{Counts, Table};

/// How an action was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    /// A key or chord.
    Key,
    /// The mouse.
    Mouse,
    /// The menu.
    Menu,
    /// The `:` command line.
    Line,
    /// A finder, a chooser, the help or another overlay.
    Finder,
}

impl Via {
    /// Its name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Mouse => "mouse",
            Self::Menu => "menu",
            Self::Line => "line",
            Self::Finder => "finder",
        }
    }
}

/// One thing the person did, as it is published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// When, in milliseconds since 1970.
    pub at_ms: u64,
    /// What kind: `action`, `miss`, `slip`, `mouse`, `wait`.
    pub kind: String,
    /// What: the command (`split v`), the line typed, the key, `click
    /// pane`, `focus→act`.
    pub what: String,
    /// How: `key`, `mouse`, `menu`, `line`, `finder`; or a slip's kind.
    pub how: String,
    /// The mode it was in.
    pub mode: String,
    /// Milliseconds: since the action before, or the wait measured.
    pub ms: u64,
}

/// A slow path: an action taken some other way than its key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slow {
    /// How many times.
    pub times: u32,
    /// Its key.
    pub key: String,
    /// The ways it was taken, counted.
    pub via: Counts,
}

/// The mouse on one kind of target.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MouseUse {
    /// Left clicks.
    pub clicks: u32,
    /// Right clicks.
    pub right: u32,
    /// Wheel turns.
    pub scrolls: u32,
    /// Drags begun.
    pub drags: u32,
}

/// Recent waits of one kind, in milliseconds, for their median.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waits(pub VecDeque<u32>);

impl Waits {
    const KEPT: usize = 200;

    /// Adds a wait.
    pub fn push(&mut self, ms: u64) {
        if self.0.len() == Self::KEPT {
            self.0.pop_front();
        }
        self.0.push_back(u32::try_from(ms).unwrap_or(u32::MAX));
    }

    /// The median, none before any.
    #[must_use]
    pub fn median(&self) -> Option<u32> {
        let mut all: Vec<u32> = self.0.iter().copied().collect();
        all.sort_unstable();
        all.get(all.len() / 2).copied()
    }
}

/// A guesser's record: guesses judged, and right.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Guesses judged.
    pub tried: u32,
    /// Right first.
    pub hit: u32,
    /// Right among the first three.
    pub top3: u32,
}

impl Record {
    fn judge(&mut self, guesses: &[(String, f64)], actual: &str) {
        if guesses.is_empty() {
            return;
        }
        self.tried = self.tried.saturating_add(1);
        if guesses[0].0 == actual {
            self.hit = self.hit.saturating_add(1);
        }
        if guesses.iter().take(3).any(|(guess, _)| guess == actual) {
            self.top3 = self.top3.saturating_add(1);
        }
    }

    /// The share right first, none before any guess.
    #[must_use]
    pub fn accuracy(&self) -> Option<f64> {
        (self.tried > 0).then(|| f64::from(self.hit) / f64::from(self.tried))
    }
}

/// What the operator does, learned as they work: kept with the session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Operator {
    /// The actions as a Markov chain: which follows which.
    pub chain: Table,
    /// The hidden Markov model, refitted as actions come.
    pub hmm: Hmm,
    /// The chain's guesses judged.
    pub chain_record: Record,
    /// The model's guesses judged.
    pub hmm_record: Record,
    /// The latest actions, oldest first: what the model is fitted on.
    pub recent: VecDeque<String>,
    /// Actions by how they were taken.
    pub via: Counts,
    /// Actions taken another way than their key, by action.
    pub slow: BTreeMap<String, Slow>,
    /// Keys bound to nothing, by key.
    pub misses: Counts,
    /// Slips by kind: `esc`, `undo`, `idle mode`.
    pub slips: Counts,
    /// The mouse, by what it landed on.
    pub mouse: BTreeMap<String, MouseUse>,
    /// Cells the mouse travelled between clicks.
    pub travel: u64,
    /// From the focus landing on a pane to the first action.
    pub to_act: Waits,
    /// From a pane failing to the focus reaching it.
    pub to_failure: Waits,
    /// Milliseconds spent in each mode.
    pub in_mode: BTreeMap<String, u64>,
    /// When the last tip was given, and for what.
    #[serde(default)]
    pub tipped: BTreeMap<String, u64>,
    /// The events not yet published, oldest first.
    #[serde(skip)]
    pub unsent: Vec<Event>,
    /// Actions since the model was last fitted.
    #[serde(default)]
    pub since_fit: usize,
    /// The last action and when.
    #[serde(skip)]
    last: Option<(String, u64)>,
    /// Where the last click was.
    #[serde(skip)]
    last_click: Option<(u16, u16)>,
    /// When the focus landed where it is, if nothing was done since.
    #[serde(skip)]
    focus_at: Option<u64>,
    /// The mode it is in, since when, and whether anything was done.
    #[serde(skip)]
    mode_at: Option<(String, u64, bool)>,
    /// Where the model believes the person is: a probability per hidden
    /// state, stepped with each action.
    #[serde(skip)]
    belief: Vec<f64>,
}

impl Operator {
    /// The latest actions kept.
    const RECENT: usize = 1000;
    /// The latest actions the model is fitted on.
    const FIT: usize = 400;
    /// How many new actions before the model is fitted again.
    const REFIT: usize = 25;
    /// The events kept for publishing when nobody takes them.
    const UNSENT: usize = 2000;
    /// An Esc this soon after an action took it back.
    const ESC_MS: u64 = 2000;
    /// The least time between two tips.
    pub const TIP_GAP_MS: u64 = 5 * 60 * 1000;
    /// How often an action is taken the slow way before a tip names its key.
    pub const TIP_AFTER: u32 = 3;

    fn note(&mut self, kind: &str, what: &str, how: &str, mode: &str, ms: u64, now: u64) {
        if self.unsent.len() == Self::UNSENT {
            self.unsent.remove(0);
        }
        self.unsent.push(Event {
            at_ms: now,
            kind: kind.to_owned(),
            what: what.to_owned(),
            how: how.to_owned(),
            mode: mode.to_owned(),
            ms,
        });
    }

    /// The person took `action` by `via` in `mode`; `key` is the key it
    /// has, if any. Gives the slow path it is, when it is one.
    pub fn act(
        &mut self,
        action: &str,
        via: Via,
        mode: &str,
        key: Option<&str>,
        now: u64,
    ) -> Option<&Slow> {
        // Judged before it is learned: what each guessed would follow.
        if self.belief.len() != Hmm::STATES && self.hmm.fitted() {
            self.belief = self.hmm.belief(&self.window());
        }
        let hmm = self.hmm.predict_from(&self.belief);
        self.hmm_record.judge(&hmm, action);
        let chain = self.chain.next();
        self.chain_record.judge(&chain, action);
        self.chain.observe(action, None, true);
        // An action's text is a command's, with its words (`rename
        // workspace to …`): the least counted go, as the model's own
        // chain of commands lets them go.
        self.chain.cap(crate::model::Model::MOST_COMMANDS);
        if self.recent.len() == Self::RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(action.to_owned());
        self.since_fit = self.since_fit.saturating_add(1);
        self.belief = self.hmm.step(&self.belief, action);
        let count = self.via.entry(via.name().to_owned()).or_default();
        *count = count.saturating_add(1);
        let gap = self
            .last
            .as_ref()
            .map_or(0, |(_, at)| now.saturating_sub(*at));
        self.last = Some((action.to_owned(), now));
        if let Some(since) = self.focus_at.take() {
            self.to_act.push(now.saturating_sub(since));
        }
        if let Some((_, _, acted)) = &mut self.mode_at {
            *acted = true;
        }
        self.note("action", action, via.name(), mode, gap, now);
        let key = key.filter(|_| via != Via::Key)?;
        let slow = self.slow.entry(action.to_owned()).or_default();
        slow.times = slow.times.saturating_add(1);
        key.clone_into(&mut slow.key);
        let by = slow.via.entry(via.name().to_owned()).or_default();
        *by = by.saturating_add(1);
        Some(slow)
    }

    /// A key bound to nothing was pressed.
    pub fn miss(&mut self, key: &str, mode: &str, now: u64) {
        let count = self.misses.entry(key.to_owned()).or_default();
        *count = count.saturating_add(1);
        self.note("miss", key, "key", mode, 0, now);
    }

    /// Esc was pressed: a slip when it came just after an action.
    pub fn escaped(&mut self, mode: &str, now: u64) {
        if let Some((action, at)) = &self.last
            && now.saturating_sub(*at) < Self::ESC_MS
        {
            let action = action.clone();
            self.slip("esc", &action, mode, now);
        }
    }

    /// A slip of `kind` (`esc`, `undo`, `idle mode`) after `what`.
    pub fn slip(&mut self, kind: &str, what: &str, mode: &str, now: u64) {
        let count = self.slips.entry(kind.to_owned()).or_default();
        *count = count.saturating_add(1);
        self.note("slip", what, kind, mode, 0, now);
    }

    /// The mouse: `kind` (`click`, `right`, `scroll`, `drag`) on `target`
    /// (`pane`, `tab`, `bar`, `menu`, …) at a cell.
    pub fn mouse(&mut self, kind: &str, target: &str, at: (u16, u16), mode: &str, now: u64) {
        let used = self.mouse.entry(target.to_owned()).or_default();
        let count = match kind {
            "click" => &mut used.clicks,
            "right" => &mut used.right,
            "scroll" => &mut used.scrolls,
            _ => &mut used.drags,
        };
        *count = count.saturating_add(1);
        let mut moved = 0;
        if matches!(kind, "click" | "right") {
            if let Some((x, y)) = self.last_click {
                moved = u64::from(x.abs_diff(at.0)) + u64::from(y.abs_diff(at.1));
                self.travel = self.travel.saturating_add(moved);
            }
            self.last_click = Some(at);
        }
        self.note(
            "mouse",
            &format!("{kind} {target}"),
            "mouse",
            mode,
            moved,
            now,
        );
    }

    /// The focus landed on another pane.
    pub fn focused(&mut self, now: u64) {
        self.focus_at = Some(now);
    }

    /// The focus reached a pane that failed `ms` ago.
    pub fn reached_failure(&mut self, ms: u64, mode: &str, now: u64) {
        self.to_failure.push(ms);
        self.note("wait", "failure→focus", "focus", mode, ms, now);
    }

    /// The mode is `mode` now: the time in the one before counts, and a
    /// mode left without acting in it is a slip.
    pub fn moded(&mut self, mode: &str, now: u64) {
        if self.mode_at.as_ref().is_some_and(|(was, ..)| was == mode) {
            return;
        }
        if let Some((was, since, acted)) = self.mode_at.take() {
            let time = self.in_mode.entry(was.clone()).or_default();
            *time = time.saturating_add(now.saturating_sub(since));
            // COMMAND and INPUT are where one stays; another left idle
            // was entered by mistake.
            if !acted && !matches!(was.as_str(), "default" | "input") {
                self.slip("idle mode", &was, mode, now);
            }
        }
        self.mode_at = Some((mode.to_owned(), now, false));
    }

    /// The next action's likeliest, by the model, falling back on the
    /// chain where the model knows nothing.
    #[must_use]
    pub fn predict(&self) -> Vec<(String, f64)> {
        let hmm = self.hmm.predict(&self.window());
        if hmm.is_empty() {
            self.chain.next()
        } else {
            hmm
        }
    }

    /// The next action's likeliest as the model believes now (stepped
    /// with each action: no pass over the window), falling back on the
    /// chain before the model is fitted. Cheap: for speculation.
    #[must_use]
    pub fn guesses(&self) -> Vec<(String, f64)> {
        if self.hmm.fitted() && self.belief.len() == Hmm::STATES {
            let guesses = self.hmm.predict_from(&self.belief);
            if !guesses.is_empty() {
                return guesses;
            }
        }
        self.chain.next()
    }

    /// The latest actions the model is fitted on, oldest first.
    #[must_use]
    pub fn window(&self) -> Vec<String> {
        let skip = self.recent.len().saturating_sub(Self::FIT);
        self.recent.iter().skip(skip).cloned().collect()
    }

    /// Whether enough new actions came for the model to be fitted again.
    #[must_use]
    pub fn refit_due(&self) -> bool {
        self.recent.len() >= 2 && (!self.hmm.fitted() || self.since_fit >= Self::REFIT)
    }

    /// Fits the model again to the latest actions, and puts the belief
    /// where they leave the person: costly (milliseconds), so done when
    /// the person pauses, never on a key.
    pub fn refit(&mut self) {
        let window = self.window();
        self.hmm.fit(&window);
        self.belief = self.hmm.belief(&window);
        self.since_fit = 0;
    }

    /// When the last action was, if one was this session.
    #[must_use]
    pub fn last_at(&self) -> Option<u64> {
        self.last.as_ref().map(|(_, at)| *at)
    }

    /// The tip due for `action`'s slow path at `now`, if one is: it was
    /// taken the slow way often enough, and no tip came lately.
    pub fn tip(&mut self, action: &str, now: u64) -> Option<String> {
        let slow = self.slow.get(action)?;
        if slow.times < Self::TIP_AFTER || slow.key.is_empty() {
            return None;
        }
        let last = self.tipped.values().copied().max().unwrap_or(0);
        if now.saturating_sub(last) < Self::TIP_GAP_MS || self.tipped.contains_key(action) {
            return None;
        }
        let ways: Vec<String> = slow
            .via
            .iter()
            .map(|(via, n)| format!("{via} {n}×"))
            .collect();
        let tip = format!(
            "tip: {} is {} (done by {})",
            slow.key,
            action,
            ways.join(", ")
        );
        self.tipped.insert(action.to_owned(), now);
        Some(tip)
    }

    /// The events not yet published, taken.
    pub fn take_unsent(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.unsent)
    }

    /// A session begins: the chain starts afresh, and nothing is pending.
    pub fn begin_session(&mut self) {
        self.chain.leave();
        self.last = None;
        self.focus_at = None;
        self.mode_at = None;
    }

    /// What the operator's actions show, as the `stats` pane draws
    /// levels: the next action by the hidden Markov model and by the
    /// chain, each with how right it has been; then where time goes.
    #[must_use]
    pub fn stats(&self) -> Vec<crate::model::LevelStats> {
        use crate::model::LevelStats;
        let recent = self.window();
        let top = |counts: &Counts, n: usize| -> Vec<(String, u32)> {
            let mut all: Vec<(String, u32)> = counts.iter().map(|(k, v)| (k.clone(), *v)).collect();
            all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            all.truncate(n);
            all
        };
        let steps = u32::try_from(self.recent.len()).unwrap_or(u32::MAX);
        let last = self.recent.back().cloned();
        let hmm = LevelStats {
            level: "operator · next action (hidden Markov model)".to_owned(),
            steps,
            states: Hmm::STATES,
            tried: self.hmm_record.tried,
            hit: self.hmm_record.hit,
            from: last.clone(),
            next: self.hmm.predict(&recent).into_iter().take(3).collect(),
            most: Vec::new(),
            actions: Vec::new(),
            charts: vec![("done by".to_owned(), top(&self.via, 6))],
        };
        let mut chain = self
            .chain
            .stats("operator · next action (Markov chain)", last.as_deref());
        chain.tried = self.chain_record.tried;
        chain.hit = self.chain_record.hit;
        let mut slow: Vec<(String, u32)> = self
            .slow
            .iter()
            .map(|(action, s)| (format!("{action} → {}", s.key), s.times))
            .collect();
        slow.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        slow.truncate(8);
        let mouse: Counts = self
            .mouse
            .iter()
            .map(|(target, m)| {
                (
                    target.clone(),
                    m.clicks
                        .saturating_add(m.right)
                        .saturating_add(m.scrolls)
                        .saturating_add(m.drags),
                )
            })
            .collect();
        let mut waits = Vec::new();
        if let Some(ms) = self.to_act.median() {
            waits.push(("focus → first action".to_owned(), ms));
        }
        if let Some(ms) = self.to_failure.median() {
            waits.push(("failure → focus".to_owned(), ms));
        }
        let modes: Vec<(String, u32)> = {
            let mut all: Vec<(String, u32)> = self
                .in_mode
                .iter()
                .map(|(mode, ms)| {
                    (
                        crate::config::mode_word(mode),
                        u32::try_from(ms / 1000).unwrap_or(u32::MAX),
                    )
                })
                .collect();
            all.sort_by_key(|entry| std::cmp::Reverse(entry.1));
            all
        };
        let habits = LevelStats {
            level: "operator · where time goes".to_owned(),
            steps: 0,
            states: 0,
            tried: 0,
            hit: 0,
            from: None,
            next: Vec::new(),
            most: Vec::new(),
            actions: Vec::new(),
            charts: vec![
                ("slow paths: done another way · its key".to_owned(), slow),
                ("keys bound to nothing".to_owned(), top(&self.misses, 6)),
                ("slips".to_owned(), top(&self.slips, 4)),
                ("the mouse, by what it lands on".to_owned(), top(&mouse, 6)),
                ("waits, median ms".to_owned(), waits),
                ("time in each mode, s".to_owned(), modes),
            ],
        };
        vec![hmm, chain, habits]
    }

    /// Whether nothing has been learned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.recent.is_empty() && self.misses.is_empty() && self.mouse.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_path_is_counted_and_tipped_once() {
        let mut op = Operator::default();
        for n in 0..3 {
            op.act("split v", Via::Menu, "default", Some("s"), 1000 * n);
        }
        assert_eq!(op.slow["split v"].times, 3);
        let tip = op.tip("split v", Operator::TIP_GAP_MS + 10_000);
        assert_eq!(tip.as_deref(), Some("tip: s is split v (done by menu 3×)"));
        assert_eq!(op.tip("split v", 3 * Operator::TIP_GAP_MS), None, "once");
        // By its key it is no slow path.
        assert!(
            op.act("open", Via::Key, "default", Some("Return"), 9)
                .is_none()
        );
    }

    #[test]
    fn actions_of_ever_new_words_keep_the_chain_held() {
        let mut op = Operator::default();
        for n in 0..2000 {
            op.act(
                &format!("rename workspace to w{n}"),
                Via::Line,
                "default",
                None,
                n,
            );
        }
        assert!(
            op.chain.transitions.len() <= crate::model::Model::MOST_COMMANDS,
            "{}",
            op.chain.transitions.len()
        );
    }

    #[test]
    fn guesses_are_judged_before_they_are_learned() {
        let mut op = Operator::default();
        for n in 0..60 {
            let action = if n % 2 == 0 {
                "focus left"
            } else {
                "focus right"
            };
            op.act(action, Via::Key, "default", None, n);
            if op.refit_due() {
                op.refit();
            }
        }
        // Once it has seen the routine, both guess it.
        op.chain_record = Record::default();
        op.hmm_record = Record::default();
        for n in 60..80 {
            let action = if n % 2 == 0 {
                "focus left"
            } else {
                "focus right"
            };
            op.act(action, Via::Key, "default", None, n);
            if op.refit_due() {
                op.refit();
            }
        }
        assert_eq!(op.chain_record.hit, 20, "{:?}", op.chain_record);
        assert_eq!(op.hmm_record.hit, 20, "{:?}", op.hmm_record);
        assert_eq!(op.predict()[0].0, "focus left");
    }

    #[test]
    fn slips_misses_mouse_and_waits() {
        let mut op = Operator::default();
        op.moded("default", 0);
        op.focused(100);
        op.act("split v", Via::Key, "default", None, 400);
        assert_eq!(op.to_act.median(), Some(300));
        op.escaped("default", 900);
        assert_eq!(op.slips["esc"], 1);
        op.moded("resize", 1000);
        op.moded("default", 2000);
        assert_eq!(op.slips["idle mode"], 1);
        assert_eq!(op.in_mode["resize"], 1000);
        op.miss("x", "default", 2100);
        op.mouse("click", "pane", (0, 0), "default", 2200);
        op.mouse("click", "tab", (3, 4), "default", 2300);
        assert_eq!(op.travel, 7);
        assert_eq!(op.mouse["pane"].clicks, 1);
        let kinds: Vec<&str> = op.unsent.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["action", "slip", "slip", "miss", "mouse", "mouse"]);
        assert!(op.take_unsent().len() == 6 && op.unsent.is_empty());
    }
}
