//! The model: what follows what, learned from counts as the person works.
//!
//! One mechanism, a [`Table`] of counts, at five levels:
//!
//! * **nodes**, a hidden Markov model: the hidden states are the nodes of
//!   the tree, where the focus sits; the observations are the actions
//!   taken (`focus`, `move`, `split`, …). Counted per step: the node the
//!   session starts on (the initial distribution), the node the focus is
//!   on after the action (the transition; the node itself when the focus
//!   stays) and the action taken at the node (the emission).
//!   [`Table::decode`] is Viterbi over a sequence of actions.
//! * **workspaces**, the same one level up.
//! * **commands** and **keys**, plain Markov chains: which command, and
//!   which key chord, follows which.
//! * **a component's own**, one table per pane, whose states the
//!   component names (a table's rows, say).
//!
//! A step the model itself suggested ([`PREDICT`]) counts its action but
//! not its transition, so the model does not learn from its own
//! suggestions. Before a transition is counted it is judged: was the
//! likeliest next state from here the one that followed? ([`Table::tried`],
//! [`Table::hit`].)
//!
//! Pure: states and actions are text, and nothing here knows the tree.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The action of a step taken to the pane the model predicted: its
/// transition is learned at neither the node nor the workspace level
/// (the pane may be on another workspace, and that was the model's
/// doing too).
pub const PREDICT: &str = "predict";
/// The action of a step taken to the workspace the model predicted: its
/// transition is learned at neither level (the focus lands on a pane
/// there, which was the model's doing too).
pub const PREDICT_WORKSPACE: &str = "predict-ws";
/// The action recorded for a step nothing named.
pub const COMMAND: &str = "command";
/// The action of a prefix (the leader, opened by Space or `$mod+o`): no
/// step of its own, as if nothing were named. The key that ends it names
/// the step, so `Space n p` is learned as `focus predicted` would be.
pub const PREFIX: &str = "prefix";

/// How many times each of some things was seen.
pub type Counts = BTreeMap<String, u32>;

/// The counts of one level, and where it is now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    /// The states a session started on.
    pub start: Counts,
    /// From a state, the states that followed it.
    pub transitions: BTreeMap<String, Counts>,
    /// At a state, the actions taken.
    pub emissions: BTreeMap<String, Counts>,
    /// The transitions judged: those from a state something had followed
    /// before.
    pub tried: u32,
    /// The judged transitions that went to the likeliest next state.
    pub hit: u32,
    /// The state it is in.
    pub at: Option<String>,
}

/// What one level has learned, in figures: what `stats` shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LevelStats {
    /// The level's name.
    pub level: String,
    /// The transitions counted.
    pub steps: u32,
    /// The states seen.
    pub states: usize,
    /// The transitions judged.
    pub tried: u32,
    /// Those of them that went to the likeliest next state.
    pub hit: u32,
    /// The state the figures below are from.
    pub from: Option<String>,
    /// The likeliest next states from there, with their probability.
    pub next: Vec<(String, f64)>,
    /// The states gone to most, with how often.
    pub most: Vec<(String, u32)>,
    /// The actions taken most, with how often.
    pub actions: Vec<(String, u32)>,
    /// More charts, each under its heading: what a level has to show
    /// beyond states and actions (the operator's slow paths, slips).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub charts: Vec<(String, Vec<(String, u32)>)>,
}

impl LevelStats {
    /// The share of judged transitions that went to the likeliest next
    /// state; none before any was judged.
    #[must_use]
    pub fn accuracy(&self) -> Option<f64> {
        (self.tried > 0).then(|| f64::from(self.hit) / f64::from(self.tried))
    }

    /// These figures with every state named by `name`.
    #[must_use]
    pub fn named(mut self, name: impl Fn(&str) -> String) -> Self {
        self.from = self.from.map(|state| name(&state));
        for (state, _) in &mut self.next {
            *state = name(state);
        }
        for (state, _) in &mut self.most {
            *state = name(state);
        }
        self
    }
}

fn bump(table: &mut BTreeMap<String, Counts>, from: &str, to: &str) {
    let count = table
        .entry(from.to_owned())
        .or_default()
        .entry(to.to_owned())
        .or_default();
    *count = count.saturating_add(1);
}

/// The counts added up, stopping at the largest a count holds rather
/// than overflowing: a long history, or a stored one, can reach it.
fn sum<'a>(counts: impl IntoIterator<Item = &'a u32>) -> u32 {
    counts
        .into_iter()
        .fold(0, |total, count| total.saturating_add(*count))
}

/// The entries of `counts`, the largest first, equal ones by name.
fn ranked(counts: &Counts) -> Vec<(&String, u32)> {
    let mut entries: Vec<(&String, u32)> =
        counts.iter().map(|(name, count)| (name, *count)).collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    entries
}

/// Every count of `rows` added up by its inner name.
fn totals(rows: &BTreeMap<String, Counts>) -> Counts {
    let mut out = Counts::new();
    for row in rows.values() {
        for (name, count) in row {
            let total = out.entry(name.clone()).or_default();
            *total = total.saturating_add(*count);
        }
    }
    out
}

impl Table {
    /// The smoothing Viterbi adds to every count, so a step never seen is
    /// unlikely, not impossible.
    const SMOOTHING: f64 = 1e-3;

    /// Counts one step: the level is in `state` now, after `action`.
    ///
    /// The first step of a session counts where it starts. Every later
    /// one counts the action at the state it left and, when `learn`, the
    /// transition, judged first. True when a step was counted, false for
    /// a start.
    pub fn observe(&mut self, state: &str, action: Option<&str>, learn: bool) -> bool {
        let Some(from) = self.at.replace(state.to_owned()) else {
            let count = self.start.entry(state.to_owned()).or_default();
            *count = count.saturating_add(1);
            return false;
        };
        if let Some(action) = action {
            bump(&mut self.emissions, &from, action);
        }
        if learn {
            self.judge(&from, state);
            bump(&mut self.transitions, &from, state);
        }
        true
    }

    /// Was the likeliest next state from `from` the one that followed?
    fn judge(&mut self, from: &str, to: &str) {
        let Some((best, _)) = self
            .transitions
            .get(from)
            .and_then(|row| ranked(row).into_iter().next())
        else {
            return;
        };
        self.tried = self.tried.saturating_add(1);
        if best == to {
            self.hit = self.hit.saturating_add(1);
        }
    }

    /// The level is in no state: the next step starts a session.
    pub fn leave(&mut self) {
        self.at = None;
    }

    /// The probability of each state that has followed `from`, the
    /// likeliest first.
    #[must_use]
    pub fn following(&self, from: &str) -> Vec<(String, f64)> {
        let Some(row) = self.transitions.get(from) else {
            return Vec::new();
        };
        let total = sum(row.values());
        ranked(row)
            .into_iter()
            .map(|(state, count)| (state.clone(), f64::from(count) / f64::from(total.max(1))))
            .collect()
    }

    /// The likeliest next states from the state it is in.
    #[must_use]
    pub fn next(&self) -> Vec<(String, f64)> {
        self.at
            .as_deref()
            .map(|at| self.following(at))
            .unwrap_or_default()
    }

    /// The likeliest state to follow `from` among those `allowed` admits;
    /// none when nothing admitted has followed it.
    #[must_use]
    pub fn predict(&self, from: &str, allowed: impl Fn(&str) -> bool) -> Option<(String, f64)> {
        self.following(from)
            .into_iter()
            .find(|(state, _)| allowed(state))
    }

    /// The transitions counted.
    #[must_use]
    pub fn steps(&self) -> u32 {
        sum(self.transitions.values().flat_map(Counts::values))
    }

    /// Forgets every state `live` does not admit.
    pub fn retain(&mut self, live: impl Fn(&str) -> bool) {
        self.start.retain(|state, _| live(state));
        self.emissions.retain(|state, _| live(state));
        self.transitions.retain(|state, _| live(state));
        for row in self.transitions.values_mut() {
            row.retain(|state, _| live(state));
        }
        if self.at.as_deref().is_some_and(|at| !live(at)) {
            self.at = None;
        }
    }

    /// Keeps at most `most` states: the least counted (every count at,
    /// to and from it) forgotten with their rows, never the state it is
    /// in. A level whose states are not a fixed few is held to this.
    pub fn cap(&mut self, most: usize) {
        let mut weight = totals(&self.transitions);
        let mut add = |state: &String, count: u32| {
            let total = weight.entry(state.clone()).or_default();
            *total = total.saturating_add(count);
        };
        for (state, count) in &self.start {
            add(state, *count);
        }
        for (state, row) in self.transitions.iter().chain(&self.emissions) {
            add(state, sum(row.values()));
        }
        if weight.len() <= most {
            return;
        }
        let mut light = ranked(&weight);
        light.reverse();
        let gone: BTreeSet<String> = light
            .into_iter()
            .map(|(state, _)| state)
            .filter(|state| self.at.as_ref() != Some(*state))
            .take(weight.len() - most)
            .cloned()
            .collect();
        self.retain(|state| !gone.contains(state));
    }

    /// What the level has learned, in figures, the next states taken from
    /// `from`.
    #[must_use]
    pub fn stats(&self, level: &str, from: Option<&str>) -> LevelStats {
        let visits = totals(&self.transitions);
        let top = |counts: &Counts, n: usize| -> Vec<(String, u32)> {
            ranked(counts)
                .into_iter()
                .take(n)
                .map(|(name, count)| (name.clone(), count))
                .collect()
        };
        let states: BTreeSet<&String> = self
            .start
            .keys()
            .chain(self.transitions.keys())
            .chain(visits.keys())
            .collect();
        LevelStats {
            level: level.to_owned(),
            steps: self.steps(),
            states: states.len(),
            tried: self.tried,
            hit: self.hit,
            from: from.map(str::to_owned),
            next: from
                .map(|from| self.following(from))
                .unwrap_or_default()
                .into_iter()
                .take(3)
                .collect(),
            most: top(&visits, 5),
            actions: top(&totals(&self.emissions), 5),
            charts: Vec::new(),
        }
    }

    /// Viterbi: the most likely path through `states` for a sequence of
    /// `actions`, the counts smoothed.
    #[must_use]
    pub fn decode(&self, states: &[String], actions: &[&str]) -> Vec<String> {
        let Some((first, rest)) = actions.split_first() else {
            return Vec::new();
        };
        if states.is_empty() {
            return Vec::new();
        }
        let mut alphabet: BTreeSet<&str> = actions.iter().copied().collect();
        alphabet.extend(
            self.emissions
                .values()
                .flat_map(Counts::keys)
                .map(String::as_str),
        );
        let log = |row: Option<&Counts>, key: &str, total: f64| -> f64 {
            let count = row.and_then(|row| row.get(key)).copied().unwrap_or(0);
            ((f64::from(count) + Self::SMOOTHING) / total).ln()
        };
        let total = |row: Option<&Counts>, keys: &mut dyn Iterator<Item = &str>| -> f64 {
            keys.map(|key| {
                f64::from(row.and_then(|row| row.get(key)).copied().unwrap_or(0)) + Self::SMOOTHING
            })
            .sum()
        };
        let names = || states.iter().map(String::as_str);
        let start_total = total(Some(&self.start), &mut names());
        let emit = |state: &str, action: &str| {
            let row = self.emissions.get(state);
            log(row, action, total(row, &mut alphabet.iter().copied()))
        };
        let step = |from: &str, to: &str| {
            let row = self.transitions.get(from);
            log(row, to, total(row, &mut names()))
        };
        let mut score: Vec<f64> = names()
            .map(|s| log(Some(&self.start), s, start_total) + emit(s, first))
            .collect();
        let mut back: Vec<Vec<usize>> = Vec::with_capacity(rest.len());
        for action in rest {
            let mut next = Vec::with_capacity(states.len());
            let mut from = Vec::with_capacity(states.len());
            for to in names() {
                let (best, best_score) = names()
                    .enumerate()
                    .map(|(i, state)| {
                        (
                            i,
                            score.get(i).copied().unwrap_or(f64::MIN) + step(state, to),
                        )
                    })
                    .fold((0, f64::NEG_INFINITY), |a, b| if b.1 > a.1 { b } else { a });
                next.push(best_score + emit(to, action));
                from.push(best);
            }
            score = next;
            back.push(from);
        }
        let mut last = score
            .iter()
            .enumerate()
            .fold(
                (0, f64::NEG_INFINITY),
                |a, (i, s)| if *s > a.1 { (i, *s) } else { a },
            )
            .0;
        let mut path = vec![last];
        for from in back.iter().rev() {
            last = from.get(last).copied().unwrap_or(0);
            path.push(last);
        }
        path.iter()
            .rev()
            .filter_map(|i| states.get(*i).cloned())
            .collect()
    }
}

/// The model of a session: the node and workspace levels, and the chains
/// of commands and keys. Each pane's own table is kept with the pane.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// Which node the focus goes to from which, and the actions taken
    /// there.
    pub nodes: Table,
    /// Which workspace is shown after which.
    pub workspaces: Table,
    /// Which command follows which.
    pub commands: Table,
    /// Which key chord follows which.
    pub keys: Table,
    /// The steps counted at the node or the workspace level.
    pub steps: u32,
    /// How much each key chord has been pressed, as frecency.
    #[serde(default, skip_serializing_if = "is_empty_book")]
    pub key_use: crate::usage::Book,
    /// How much each command has been run, as frecency.
    #[serde(default, skip_serializing_if = "is_empty_book")]
    pub command_use: crate::usage::Book,
    /// What was picked in each finder (`find:picker`, `find:help`), by
    /// what it is called there, as frecency: what ranks it first next
    /// time.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pick_use: std::collections::BTreeMap<String, crate::usage::Book>,
    /// The person's own actions, keys, the mouse, the menu and the
    /// command line: their chain, a hidden Markov model, slips and waits.
    #[serde(default, skip_serializing_if = "crate::operator::Operator::is_empty")]
    pub operator: crate::operator::Operator,
}

fn is_empty_book(book: &crate::usage::Book) -> bool {
    book.0.is_empty()
}

impl Model {
    /// Counts one step at the node and the workspace level: after
    /// `action`, the focused node is `node` and the workspace showing is
    /// `workspace`. A step nothing named is counted only when one of
    /// them changed, as [`COMMAND`].
    pub fn observe(&mut self, node: Option<&str>, workspace: &str, action: Option<&str>) {
        let moved =
            node != self.nodes.at.as_deref() || Some(workspace) != self.workspaces.at.as_deref();
        let action = action.filter(|action| *action != PREFIX);
        if action.is_none() && !moved {
            return;
        }
        let action = action.unwrap_or(COMMAND);
        let learn = !matches!(action, PREDICT | PREDICT_WORKSPACE);
        let mut counted = self.workspaces.observe(workspace, Some(action), learn);
        match node {
            Some(node) => counted |= self.nodes.observe(node, Some(action), learn),
            None => self.nodes.leave(),
        }
        if counted {
            self.steps = self.steps.saturating_add(1);
        }
    }

    /// The most commands the chain of commands holds: a command's text
    /// is not one of a fixed few (`rename workspace to …`), so the least
    /// counted go.
    pub const MOST_COMMANDS: usize = 256;

    /// Counts a command that ran: a person's (a key, the mouse, the
    /// command line) in the chain of commands too, which is what the
    /// command line ranks by. A script's or a client's is not the
    /// person's next step.
    pub fn ran(&mut self, command: &str, by_person: bool) {
        self.command_use.used(command, crate::usage::now_ms());
        if by_person {
            self.commands.observe(command, None, true);
            self.commands.cap(Self::MOST_COMMANDS);
        }
    }

    /// Counts a key chord that was pressed and did something.
    pub fn pressed(&mut self, chord: &str) {
        self.key_use.used(chord, crate::usage::now_ms());
        self.keys.observe(chord, None, true);
    }

    /// Forgets the nodes and workspaces that no longer exist.
    pub fn retain(&mut self, node: impl Fn(&str) -> bool, workspace: impl Fn(&str) -> bool) {
        self.nodes.retain(node);
        self.workspaces.retain(workspace);
    }

    /// A session begins: every level is in no state, and the first step
    /// counts where it starts.
    pub fn begin_session(&mut self) {
        for table in [
            &mut self.nodes,
            &mut self.workspaces,
            &mut self.commands,
            &mut self.keys,
        ] {
            table.leave();
        }
        self.operator.begin_session();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(table: &mut Table, states: &[&str]) {
        for state in states {
            table.observe(state, Some("go"), true);
        }
    }

    #[test]
    fn a_prefix_is_no_step_of_its_own() {
        let mut model = Model::default();
        model.observe(Some("p1"), "1", Some("new"));
        let steps = model.steps;
        model.observe(Some("p1"), "1", Some(PREFIX));
        assert_eq!(model.steps, steps, "the leader opened: nothing learned");
        model.observe(Some("p2"), "1", Some("focus"));
        assert_eq!(model.nodes.following("p1"), [("p2".to_owned(), 1.0)]);
    }

    #[test]
    fn the_first_step_of_a_session_counts_where_it_starts() {
        let mut table = Table::default();
        assert!(!table.observe("a", Some("go"), true));
        assert!(table.observe("b", Some("go"), true));
        assert_eq!(table.start.get("a"), Some(&1));
        assert_eq!(table.steps(), 1);
        assert_eq!(table.at.as_deref(), Some("b"));
        table.leave();
        table.observe("b", Some("go"), true);
        assert_eq!(table.start.get("b"), Some(&1));
        assert_eq!(table.steps(), 1);
    }

    #[test]
    fn probabilities_are_the_counts_shared_out_the_likeliest_first() {
        let mut table = Table::default();
        walk(&mut table, &["a", "b", "a", "b", "a", "c", "a"]);
        let next = table.next();
        assert_eq!(next.len(), 2);
        assert_eq!(next[0].0, "b");
        assert!((next[0].1 - 2.0 / 3.0).abs() < 1e-9);
        assert!((next[1].1 - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(table.following("nowhere"), Vec::new());
    }

    #[test]
    fn a_prediction_is_the_likeliest_state_allowed() {
        let mut table = Table::default();
        walk(&mut table, &["a", "b", "a", "b", "a", "c", "a"]);
        assert_eq!(
            table.predict("a", |_| true).map(|(state, _)| state),
            Some("b".to_owned())
        );
        assert_eq!(
            table
                .predict("a", |state| state != "b")
                .map(|(state, _)| state),
            Some("c".to_owned())
        );
        assert_eq!(table.predict("a", |_| false), None);
        assert_eq!(table.predict("z", |_| true), None);
    }

    #[test]
    fn a_predicted_step_counts_its_action_but_not_its_transition() {
        let mut table = Table::default();
        walk(&mut table, &["a", "b", "a"]);
        table.observe("b", Some(PREDICT), false);
        assert_eq!(table.steps(), 2);
        assert_eq!(
            table.emissions.get("a").and_then(|row| row.get(PREDICT)),
            Some(&1)
        );
        assert_eq!((table.tried, table.hit), (0, 0));
    }

    #[test]
    fn each_transition_is_judged_against_the_likeliest_before_it_is_counted() {
        let mut table = Table::default();
        walk(&mut table, &["a", "b"]);
        assert_eq!(
            (table.tried, table.hit),
            (0, 0),
            "nothing had followed a yet"
        );
        walk(&mut table, &["a", "b"]);
        assert_eq!(
            (table.tried, table.hit),
            (1, 1),
            "a to b again: b had followed a"
        );
        walk(&mut table, &["a", "c"]);
        assert_eq!(
            (table.tried, table.hit),
            (3, 2),
            "b to a was the guess, a to c was not"
        );
        let stats = table.stats("letters", Some("a"));
        assert_eq!(stats.accuracy(), Some(2.0 / 3.0));
        assert_eq!((stats.steps, stats.states), (5, 3));
        assert_eq!(stats.most.first(), Some(&("a".to_owned(), 2)));
        assert_eq!(stats.actions, vec![("go".to_owned(), 5)]);
    }

    #[test]
    fn retain_forgets_a_state_everywhere() {
        let mut table = Table::default();
        walk(&mut table, &["a", "b", "c", "a"]);
        table.retain(|state| state != "a");
        assert!(table.start.is_empty());
        assert_eq!(table.at, None);
        assert_eq!(table.steps(), 1, "only b to c is left");
    }

    #[test]
    fn viterbi_finds_the_path_the_actions_were_taken_on() {
        // In the list, `open` leads to the detail; there, `read` stays and
        // `close` leads back.
        let mut table = Table::default();
        table.observe("list", None, true);
        for _ in 0..5 {
            table.observe("detail", Some("open"), true);
            table.observe("detail", Some("read"), true);
            table.observe("detail", Some("read"), true);
            table.observe("list", Some("close"), true);
        }
        let states = ["detail".to_owned(), "list".to_owned()];
        assert_eq!(
            table.decode(&states, &["open", "read", "read", "close"]),
            ["list", "detail", "detail", "detail"],
            "the states each action was taken in"
        );
        assert_eq!(table.decode(&states, &[]), Vec::<String>::new());
        assert_eq!(table.decode(&[], &["open"]), Vec::<String>::new());
    }

    #[test]
    fn viterbi_gives_a_path_even_for_actions_never_seen() {
        let table = Table::default();
        let states = ["a".to_owned(), "b".to_owned()];
        assert_eq!(table.decode(&states, &["x", "y"]).len(), 2);
    }

    #[test]
    fn the_session_model_counts_a_step_once_whichever_levels_moved() {
        let mut model = Model::default();
        model.observe(Some("p1"), "1", Some("new"));
        assert_eq!(model.steps, 0, "a start at both levels");
        model.observe(Some("p2"), "1", Some("focus"));
        model.observe(Some("p2"), "1", None);
        assert_eq!(
            model.steps, 1,
            "nothing named and nothing moved: not a step"
        );
        model.observe(Some("p3"), "2", None);
        assert_eq!(model.steps, 2);
        assert_eq!(
            model
                .nodes
                .emissions
                .get("p2")
                .and_then(|row| row.get(COMMAND)),
            Some(&1)
        );
        model.observe(None, "3", Some("workspace"));
        assert_eq!(
            model.nodes.at, None,
            "an empty workspace has no focused node"
        );
        model.observe(Some("p3"), "2", Some(PREDICT_WORKSPACE));
        assert_eq!(
            model.workspaces.transitions.get("3"),
            None,
            "a predicted workspace is not learned"
        );
        assert_eq!(model.nodes.start.get("p3"), Some(&1));
    }

    #[test]
    fn a_predicted_step_is_learned_at_neither_level() {
        let mut model = Model::default();
        model.observe(Some("p1"), "1", Some("new"));
        // The predicted pane is on another workspace.
        model.observe(Some("p3"), "2", Some(PREDICT));
        assert_eq!(model.nodes.transitions.get("p1"), None);
        assert_eq!(
            model.workspaces.transitions.get("1"),
            None,
            "the workspace it is on was the model's pick too"
        );
        // The predicted workspace puts the focus on a pane there.
        model.observe(Some("p5"), "3", Some(PREDICT_WORKSPACE));
        assert_eq!(model.workspaces.transitions.get("2"), None);
        assert_eq!(
            model.nodes.transitions.get("p3"),
            None,
            "the pane it lands on was the model's pick too"
        );
        assert_eq!(model.steps, 2, "the actions still count");
    }

    #[test]
    fn the_chain_of_commands_keeps_its_most_counted_and_no_more() {
        let mut model = Model::default();
        for _ in 0..5 {
            model.ran("focus left", true);
            model.ran("focus right", true);
        }
        for i in 0..600 {
            model.ran(&format!("rename workspace to w{i}"), true);
        }
        let table = &model.commands;
        let states: BTreeSet<&String> = table
            .start
            .keys()
            .chain(table.transitions.keys())
            .chain(table.emissions.keys())
            .chain(table.transitions.values().flat_map(Counts::keys))
            .collect();
        assert!(states.len() <= Model::MOST_COMMANDS, "{}", states.len());
        assert_eq!(table.at.as_deref(), Some("rename workspace to w599"));
        assert_eq!(
            table.following("focus left"),
            [("focus right".to_owned(), 1.0)],
            "the most counted kept"
        );
    }

    #[test]
    fn a_new_session_starts_every_level_afresh() {
        let mut model = Model::default();
        model.observe(Some("p1"), "1", Some("new"));
        model.ran("open", true);
        model.pressed("$mod+Return");
        model.begin_session();
        model.ran("kill", true);
        assert_eq!(model.commands.steps(), 0);
        assert_eq!(model.commands.start.len(), 2);
        assert_eq!(model.keys.at, None);
    }
}
