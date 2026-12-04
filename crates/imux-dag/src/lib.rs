//! A DAG of tasks and the order to run them in: each task once the tasks
//! it needs have succeeded, as many at once as the plan allows.
//!
//! ```toml
//! [settings]
//! parallel = 4            # tasks running at once
//! on_failure = "stop"     # or "continue": what does not depend on a failure runs
//! keep = true             # a task's pane stays when it ends, saying how
//! layout = "cards"        # the tasks' panes: cards, tabbed, stacking, splitv, splith
//!
//! [task.fetch]
//! run = "git pull"
//!
//! [task.build]
//! run = "cargo build"
//! needs = ["fetch"]
//! retry = 1               # runs again once if it fails
//! timeout = "10m"         # interrupted after ten minutes: a failure
//! cwd = "~/src/app"
//! env = { RUST_LOG = "info" }
//! ```
//!
//! [`Plan::load`] reads and checks one; [`Scheduler`] says what to start
//! and takes what ended, a pure state machine the runner drives.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::Deserialize;

/// What to do when a task fails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnFailure {
    /// Start nothing more; what runs finishes.
    #[default]
    Stop,
    /// Go on with every task that does not depend on a failed one.
    Continue,
}

/// A plan's settings.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// How many tasks run at once.
    pub parallel: usize,
    /// What a failure does to the rest.
    pub on_failure: OnFailure,
    /// Whether a task's pane stays when it ends.
    pub keep: bool,
    /// How the tasks' panes are laid out.
    pub layout: String,
    /// The workspace they open on: the one shown when none.
    pub workspace: Option<u16>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            parallel: 4,
            on_failure: OnFailure::Stop,
            keep: true,
            layout: "cards".to_owned(),
            workspace: None,
        }
    }
}

/// A task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// The command, run by the shell.
    pub run: String,
    /// The tasks that must succeed first.
    #[serde(default)]
    pub needs: Vec<String>,
    /// Where it runs.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Added to its environment.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// How many times it runs again after a failure.
    #[serde(default)]
    pub retry: u32,
    /// How long it may run (`90s`, `10m`, `1h`).
    #[serde(default)]
    pub timeout: Option<String>,
}

impl Task {
    /// Its timeout, read.
    pub fn time_limit(&self) -> Result<Option<Duration>, String> {
        self.timeout.as_deref().map(duration).transpose()
    }
}

/// `90s`, `10m`, `1h`, `500ms`, or a number of seconds, as a duration.
pub fn duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let (number, unit) = text
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .map_or((text, "s"), |at| text.split_at(at));
    let number: f64 = number
        .parse()
        .map_err(|_| format!("{text:?} is no duration (90s, 10m, 1h)"))?;
    let seconds = match unit.trim() {
        "ms" => number / 1000.0,
        "s" | "" => number,
        "m" => number * 60.0,
        "h" => number * 3600.0,
        _ => return Err(format!("{text:?} is no duration (90s, 10m, 1h)")),
    };
    Duration::try_from_secs_f64(seconds).map_err(|_| format!("{text:?} is no duration"))
}

/// A DAG of tasks, checked: every need names a task, no task needs itself
/// through others.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Its settings.
    #[serde(default)]
    pub settings: Settings,
    /// Its tasks, by name.
    #[serde(rename = "task")]
    pub tasks: BTreeMap<String, Task>,
}

impl Plan {
    /// Reads and checks a plan written in TOML.
    pub fn load(text: &str) -> Result<Self, String> {
        let plan: Self = toml::from_str(text).map_err(|err| err.to_string())?;
        plan.check()?;
        Ok(plan)
    }

    /// Checks the plan: tasks to run, needs that name tasks, no cycle,
    /// readable timeouts.
    pub fn check(&self) -> Result<(), String> {
        if self.tasks.is_empty() {
            return Err("no tasks: add [task.NAME] tables with run = \"…\"".to_owned());
        }
        if self.settings.parallel == 0 {
            return Err("settings.parallel must be at least 1".to_owned());
        }
        for (name, task) in &self.tasks {
            if task.run.trim().is_empty() {
                return Err(format!("task {name}: nothing to run"));
            }
            for need in &task.needs {
                if !self.tasks.contains_key(need) {
                    return Err(format!("task {name} needs {need}, which is no task"));
                }
            }
            task.time_limit()
                .map_err(|err| format!("task {name}: {err}"))?;
        }
        self.levels().map(drop)
    }

    /// The tasks in levels: each level's tasks need only earlier levels'.
    /// A cycle is an error naming the tasks in it.
    pub fn levels(&self) -> Result<Vec<Vec<String>>, String> {
        let mut done: BTreeSet<&str> = BTreeSet::new();
        let mut levels = Vec::new();
        while done.len() < self.tasks.len() {
            let level: Vec<String> = self
                .tasks
                .iter()
                .filter(|(name, task)| {
                    !done.contains(name.as_str())
                        && task.needs.iter().all(|need| done.contains(need.as_str()))
                })
                .map(|(name, _)| name.clone())
                .collect();
            if level.is_empty() {
                let stuck: Vec<&str> = self
                    .tasks
                    .keys()
                    .map(String::as_str)
                    .filter(|name| !done.contains(name))
                    .collect();
                return Err(format!("a cycle among: {}", stuck.join(", ")));
            }
            for name in &level {
                if let Some((name, _)) = self.tasks.get_key_value(name) {
                    done.insert(name);
                }
            }
            levels.push(level);
        }
        Ok(levels)
    }

    /// The tasks that need `name`, directly or through others.
    #[must_use]
    pub fn dependents(&self, name: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut look = vec![name.to_owned()];
        while let Some(at) = look.pop() {
            for (other, task) in &self.tasks {
                if task.needs.contains(&at) && found.insert(other.clone()) {
                    look.push(other.clone());
                }
            }
        }
        found
    }
}

/// Where a task is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Waiting for what it needs, or for room.
    Waiting,
    /// Running in pane `pane`, its `attempt`th run (the first is 1).
    Running {
        /// Its pane.
        pane: u32,
        /// Which run this is.
        attempt: u32,
    },
    /// It succeeded.
    Done,
    /// It failed, with this exit code (none: unknown, or timed out).
    Failed(Option<u32>),
    /// A task it needs failed, or the plan stopped first.
    Skipped,
}

/// What a task's end comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// It succeeded.
    Done,
    /// It failed and runs again: its next attempt.
    Retry(u32),
    /// It failed for good; these tasks are skipped.
    Failed(Vec<String>),
}

/// Runs a plan: says which tasks to start, takes how they ended.
#[derive(Debug, Clone)]
pub struct Scheduler {
    plan: Plan,
    states: BTreeMap<String, State>,
    /// A failure stopped the plan: nothing more starts.
    stopped: bool,
}

impl Scheduler {
    /// A scheduler with every task of `plan` waiting.
    #[must_use]
    pub fn new(plan: Plan) -> Self {
        let states = plan
            .tasks
            .keys()
            .map(|name| (name.clone(), State::Waiting))
            .collect();
        Self {
            plan,
            states,
            stopped: false,
        }
    }

    /// The plan.
    #[must_use]
    pub const fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Each task and where it is.
    #[must_use]
    pub const fn states(&self) -> &BTreeMap<String, State> {
        &self.states
    }

    /// How many tasks run now.
    #[must_use]
    pub fn running(&self) -> usize {
        self.states
            .values()
            .filter(|state| matches!(state, State::Running { .. }))
            .count()
    }

    /// The tasks to start now: waiting, all they need done, as many as
    /// there is room for; the ones the most tasks wait on first.
    #[must_use]
    pub fn ready(&self) -> Vec<String> {
        if self.stopped {
            return Vec::new();
        }
        let room = self.plan.settings.parallel.saturating_sub(self.running());
        let mut ready: Vec<(usize, &String)> = self
            .states
            .iter()
            .filter(|(_, state)| **state == State::Waiting)
            .filter(|(name, _)| {
                self.plan.tasks[*name]
                    .needs
                    .iter()
                    .all(|need| self.states.get(need) == Some(&State::Done))
            })
            .map(|(name, _)| (self.plan.dependents(name).len(), name))
            .collect();
        ready.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        ready
            .into_iter()
            .take(room)
            .map(|(_, name)| name.clone())
            .collect()
    }

    /// Task `name` started in pane `pane`.
    pub fn started(&mut self, name: &str, pane: u32) {
        let attempt = match self.states.get(name) {
            Some(State::Running { attempt, .. }) => attempt + 1,
            _ => 1,
        };
        self.states
            .insert(name.to_owned(), State::Running { pane, attempt });
    }

    /// The task running in pane `pane`, if any.
    #[must_use]
    pub fn task_in(&self, pane: u32) -> Option<String> {
        self.states.iter().find_map(|(name, state)| {
            matches!(state, State::Running { pane: at, .. } if *at == pane).then(|| name.clone())
        })
    }

    /// The task running in pane `pane` ended with exit code `code` (none:
    /// it was stopped, or timed out): what it comes to.
    pub fn ended(&mut self, pane: u32, code: Option<u32>) -> Option<(String, Ended)> {
        let name = self.task_in(pane)?;
        let Some(State::Running { attempt, .. }) = self.states.get(&name).cloned() else {
            return None;
        };
        if code == Some(0) {
            self.states.insert(name.clone(), State::Done);
            return Some((name, Ended::Done));
        }
        if attempt <= self.plan.tasks[&name].retry && !self.stopped {
            // Waiting again, its attempts counted by the next start.
            self.states
                .insert(name.clone(), State::Running { pane: 0, attempt });
            return Some((name, Ended::Retry(attempt + 1)));
        }
        self.states.insert(name.clone(), State::Failed(code));
        let mut skipped = Vec::new();
        for dependent in self.plan.dependents(&name) {
            if self.states.get(&dependent) == Some(&State::Waiting) {
                self.states.insert(dependent.clone(), State::Skipped);
                skipped.push(dependent);
            }
        }
        if self.plan.settings.on_failure == OnFailure::Stop {
            self.stopped = true;
        }
        Some((name, Ended::Failed(skipped)))
    }

    /// Whether the plan is over: nothing runs, and nothing more will
    /// start. What never started is then skipped.
    pub fn over(&mut self) -> bool {
        if self.running() > 0 || !self.ready().is_empty() {
            return false;
        }
        for state in self.states.values_mut() {
            if *state == State::Waiting {
                *state = State::Skipped;
            }
        }
        true
    }

    /// Whether every task succeeded.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        self.states.values().all(|state| *state == State::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"
        [settings]
        parallel = 2

        [task.fetch]
        run = "git pull"

        [task.lint]
        run = "cargo clippy"
        needs = ["fetch"]

        [task.build]
        run = "cargo build"
        needs = ["fetch"]
        retry = 1

        [task.test]
        run = "cargo test"
        needs = ["build"]
        timeout = "10m"

        [task.ship]
        run = "make ship"
        needs = ["lint", "test"]
    "#;

    fn plan() -> Plan {
        match Plan::load(PLAN) {
            Ok(plan) => plan,
            Err(err) => panic!("the plan reads: {err}"),
        }
    }

    #[test]
    fn a_plan_reads_into_levels() {
        let plan = plan();
        assert_eq!(
            plan.levels(),
            Ok(vec![
                vec!["fetch".to_owned()],
                vec!["build".to_owned(), "lint".to_owned()],
                vec!["test".to_owned()],
                vec!["ship".to_owned()],
            ])
        );
        assert_eq!(plan.settings.parallel, 2);
        assert!(plan.settings.keep);
        assert_eq!(
            plan.tasks["test"].time_limit(),
            Ok(Some(Duration::from_mins(10)))
        );
        assert_eq!(
            plan.dependents("build"),
            ["ship".to_owned(), "test".to_owned()].into()
        );
    }

    #[test]
    fn bad_plans_are_refused_with_why() {
        let refused = |text: &str| Plan::load(text).err().unwrap_or_default();
        assert!(
            refused("[task.a]\nrun = \"x\"\nneeds = [\"b\"]").contains("needs b, which is no task")
        );
        assert!(
            refused(
                "[task.a]\nrun = \"x\"\nneeds = [\"b\"]\n[task.b]\nrun = \"y\"\nneeds = [\"a\"]"
            )
            .contains("a cycle among: a, b")
        );
        assert!(refused("[task.a]\nrun = \"\"").contains("nothing to run"));
        assert!(refused("[task.a]\nrun = \"x\"\ntimeout = \"soon\"").contains("no duration"));
        assert!(refused("[task.a]\nrun = \"x\"\nneed = [\"b\"]").contains("unknown field"));
        assert!(refused("").contains("missing field"));
    }

    #[test]
    fn tasks_start_when_their_needs_succeed_within_the_room() {
        let mut run = Scheduler::new(plan());
        assert_eq!(run.ready(), ["fetch"]);
        run.started("fetch", 1);
        assert!(run.ready().is_empty(), "build waits for fetch");
        assert_eq!(
            run.ended(1, Some(0)),
            Some(("fetch".to_owned(), Ended::Done))
        );
        // build first: more wait on it.
        assert_eq!(run.ready(), ["build", "lint"]);
        run.started("build", 2);
        run.started("lint", 3);
        assert!(run.ready().is_empty(), "no room, and test waits for build");
        // build fails once: it runs again.
        assert_eq!(
            run.ended(2, Some(1)),
            Some(("build".to_owned(), Ended::Retry(2)))
        );
        run.started("build", 4);
        assert_eq!(
            run.states()["build"],
            State::Running {
                pane: 4,
                attempt: 2
            }
        );
        assert_eq!(
            run.ended(3, Some(0)),
            Some(("lint".to_owned(), Ended::Done))
        );
        assert_eq!(
            run.ended(4, Some(0)),
            Some(("build".to_owned(), Ended::Done))
        );
        assert_eq!(run.ready(), ["test"]);
        run.started("test", 5);
        assert_eq!(
            run.ended(5, Some(0)),
            Some(("test".to_owned(), Ended::Done))
        );
        run.started("ship", 6);
        assert!(!run.over());
        assert_eq!(
            run.ended(6, Some(0)),
            Some(("ship".to_owned(), Ended::Done))
        );
        assert!(run.over());
        assert!(run.succeeded());
    }

    #[test]
    fn a_failure_skips_its_dependents_and_stops_the_rest() {
        let mut run = Scheduler::new(plan());
        run.started("fetch", 1);
        run.ended(1, Some(0));
        run.started("build", 2);
        run.started("lint", 3);
        assert_eq!(
            run.ended(2, Some(2)),
            Some(("build".to_owned(), Ended::Retry(2)))
        );
        run.started("build", 4);
        assert_eq!(
            run.ended(4, Some(2)),
            Some((
                "build".to_owned(),
                Ended::Failed(vec!["ship".to_owned(), "test".to_owned()])
            ))
        );
        assert!(run.ready().is_empty(), "stopped");
        assert!(!run.over(), "lint still runs");
        run.ended(3, Some(0));
        assert!(run.over());
        assert!(!run.succeeded());
        assert_eq!(run.states()["build"], State::Failed(Some(2)));
        assert_eq!(run.states()["ship"], State::Skipped);
    }

    #[test]
    fn continue_runs_what_does_not_depend_on_a_failure() {
        let text = PLAN.replace("parallel = 2", "parallel = 2\non_failure = \"continue\"");
        let Ok(plan) = Plan::load(&text) else {
            panic!("the plan reads");
        };
        let mut run = Scheduler::new(plan);
        run.started("fetch", 1);
        run.ended(1, Some(0));
        run.started("lint", 2);
        assert_eq!(
            run.ended(2, Some(1)),
            Some(("lint".to_owned(), Ended::Failed(vec!["ship".to_owned()])))
        );
        assert_eq!(run.ready(), ["build"], "build does not need lint");
    }

    #[test]
    fn durations_read() {
        assert_eq!(duration("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(duration("10m"), Ok(Duration::from_mins(10)));
        assert_eq!(duration("1.5h"), Ok(Duration::from_mins(90)));
        assert_eq!(duration("250ms"), Ok(Duration::from_millis(250)));
        assert_eq!(duration("30"), Ok(Duration::from_secs(30)));
        assert!(duration("x").is_err());
    }
}
