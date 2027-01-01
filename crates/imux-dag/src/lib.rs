//! A DAG of tasks and the order to run them in: each task once the tasks
//! it needs have succeeded, as many at once as the plan allows.
//!
//! ```toml
//! [settings]
//! parallel = 4            # tasks running at once
//! on_failure = "stop"     # or "continue": what does not depend on a failure runs
//! keep = true             # a task's pane stays when it ends, saying how
//! layout = "cards"        # the tasks' panes: cards, carousel, tabbed, stacking, splitv, splith
//! workspace = 2           # where they open, 1 to 10: the one shown when none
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
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod cli;
mod plumbing;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use i3tui_core::command::Command;
use i3tui_core::tree::Tree;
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

impl Settings {
    /// The command that lays the tasks' panes out, read by the session's
    /// own reader and written back as it reads it: the plan's check and
    /// the run send one line. A layout it does not know is an error.
    pub fn layout_line(&self) -> Result<String, String> {
        match format!("layout {}", self.layout).parse::<Command>() {
            Ok(command @ Command::Layout(_)) => Ok(command.to_string()),
            _ => Err(format!(
                "settings.layout {:?}: no layout; cards, carousel, tabbed, stacking, splitv \
                 or splith",
                self.layout
            )),
        }
    }

    /// The command that shows the workspace the tasks open on, if the
    /// plan names one: 1 to [`Tree::WORKSPACES`], as the session has.
    pub fn workspace_line(&self) -> Result<Option<String>, String> {
        let Some(n) = self.workspace else {
            return Ok(None);
        };
        if (1..=Tree::WORKSPACES).contains(&n) {
            Ok(Some(format!("workspace {n}")))
        } else {
            Err(format!(
                "settings.workspace {n}: no workspace; they are 1 to {}",
                Tree::WORKSPACES
            ))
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
    /// Its stdout and stderr each a stream of its own (`task.stdout`,
    /// `task.stderr`); set by itself when a pipe reads either.
    #[serde(default)]
    pub split: bool,
    /// A question a person answers yes before it starts (a rollout's
    /// approval gate); no, and it fails.
    #[serde(default)]
    pub approve: Option<String>,
    /// A fleet node it runs on, over ssh (`fleet.toml`); here when none.
    #[serde(default)]
    pub node: Option<String>,
}

/// One end of a pipe: a task's stream, this program's stdout, or a file.
/// Read once, as the plan is: nothing matches a pipe's end as text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum End {
    /// Stream `stream` of task `task`.
    Task {
        /// The task.
        task: String,
        /// The stream: `output`, `stdout`, `stderr`, `events`, `input`, or
        /// a channel's name.
        stream: String,
    },
    /// `-`: what this program prints.
    Print,
    /// `file:PATH`: appended to a file.
    File(String),
}

/// Whether `name` does for a task: letters, digits, `-` and `_`. Never
/// a `.`, which ends a task's name in a pipe's end (`build.output`), nor
/// a space or `,`, which part names on a command line: a name is read
/// back as it was written wherever it goes.
fn check_task_name(name: &str) -> Result<(), String> {
    let fine = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if fine {
        Ok(())
    } else {
        Err(format!(
            "task {name:?}: a task's name is letters, digits, - and _"
        ))
    }
}

impl End {
    /// Reads `text` as a pipe's end.
    pub fn read(text: &str) -> Result<Self, String> {
        if text == "-" {
            return Ok(Self::Print);
        }
        let unread = || format!("{text:?}: a pipe's end is TASK.STREAM, \"-\" or file:PATH");
        if let Some(path) = text.strip_prefix("file:") {
            if path.is_empty() {
                return Err(unread());
            }
            return Ok(Self::File(path.to_owned()));
        }
        let (task, stream) = text.split_once('.').ok_or_else(unread)?;
        if stream.is_empty() {
            return Err(unread());
        }
        check_task_name(task).map_err(|_| unread())?;
        Ok(Self::Task {
            task: task.to_owned(),
            stream: stream.to_owned(),
        })
    }

    /// The task it is a stream of, if it is one.
    #[must_use]
    pub fn task(&self) -> Option<&str> {
        match self {
            Self::Task { task, .. } => Some(task),
            Self::Print | Self::File(_) => None,
        }
    }

    /// Whether it is stream `stream` of task `task`.
    #[must_use]
    pub fn is(&self, task: &str, stream: &str) -> bool {
        matches!(self, Self::Task { task: t, stream: s } if t == task && s == stream)
    }
}

impl TryFrom<String> for End {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::read(&text)
    }
}

impl std::fmt::Display for End {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Task { task, stream } => write!(f, "{task}.{stream}"),
            Self::Print => f.write_str("-"),
            Self::File(path) => write!(f, "file:{path}"),
        }
    }
}

/// A pipe: one task's stream into another's (or printed, or a file).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pipe {
    /// Where it reads: `TASK.output`, `TASK.stdout`, `TASK.stderr`,
    /// `TASK.events`, `TASK.CHANNEL`.
    pub from: End,
    /// Where it writes: `TASK.input`, `TASK.CHANNEL`, `-`, `file:PATH`.
    pub to: End,
    /// Only the lines holding this.
    #[serde(default, rename = "match")]
    pub filter: Option<String>,
    /// When what it reads ends, so does the target's input (Ctrl+D).
    #[serde(default)]
    pub eof: bool,
}

impl Task {
    /// Its timeout, read.
    pub fn time_limit(&self) -> Result<Option<Duration>, String> {
        self.timeout.as_deref().map(duration).transpose()
    }
}

/// `90s`, `10m`, `1h`, `500ms`, or a number of seconds, as a duration:
/// read as everywhere in imux.
pub use imux_kernel::duration::parse as duration;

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
    /// Its pipes: streams from task to task.
    #[serde(default, rename = "pipe")]
    pub pipes: Vec<Pipe>,
}

/// A plan's pipe groups (tasks joined by pipes start together, as
/// one): each group once, in order, and each task's group by number.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Groups {
    /// The groups, each its tasks in order.
    pub list: Vec<Vec<String>>,
    /// Each task's group: its place in `list`.
    pub of: BTreeMap<String, usize>,
}

impl Groups {
    /// Task `name`'s group (itself too); none, no task by that name.
    #[must_use]
    pub fn of(&self, name: &str) -> &[String] {
        self.of
            .get(name)
            .and_then(|&n| self.list.get(n))
            .map_or(&[][..], Vec::as_slice)
    }
}

impl Plan {
    /// Reads and checks a plan written in TOML.
    pub fn load(text: &str) -> Result<Self, String> {
        let plan: Self = toml::from_str(text).map_err(|err| err.to_string())?;
        plan.check()?;
        Ok(plan)
    }

    /// Checks the plan: tasks to run, needs that name tasks, no cycle,
    /// readable timeouts, a layout and workspace the session has.
    pub fn check(&self) -> Result<(), String> {
        if self.tasks.is_empty() {
            return Err("no tasks: add [task.NAME] tables with run = \"…\"".to_owned());
        }
        if self.settings.parallel == 0 {
            return Err("settings.parallel must be at least 1".to_owned());
        }
        self.check_plain()?;
        self.settings.layout_line()?;
        self.settings.workspace_line()?;
        for (name, task) in &self.tasks {
            check_task_name(name)?;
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
        // On a node a task runs in a terminal there (ssh -t): its stdout
        // and stderr are one, so neither is a stream of its own here.
        for name in self.tasks.keys() {
            if self.tasks[name].node.is_some() && self.splits(name) {
                return Err(format!(
                    "task {name}: on a node its stdout and stderr are one stream (its \
                     terminal there): pipe {name}.output, to a file or a channel"
                ));
            }
        }
        for pipe in &self.pipes {
            let End::Task { task, stream } = &pipe.from else {
                return Err(format!("pipe from {}: it reads a task's stream", pipe.from));
            };
            // Into its own input: what it writes comes back to it, without
            // end.
            if matches!(&pipe.to, End::Task { task: to, .. } if to == task) {
                return Err(format!(
                    "pipe from {} to {}: a task fed itself",
                    pipe.from, pipe.to
                ));
            }
            if !self.tasks.contains_key(task) {
                return Err(format!("pipe from {}: no task {task}", pipe.from));
            }
            if matches!(stream.as_str(), "input" | "gate" | "feed") {
                return Err(format!(
                    "pipe from {}: {stream} is written, not read",
                    pipe.from
                ));
            }
            if let End::Task { task: to, stream } = &pipe.to {
                if !self.tasks.contains_key(to) {
                    return Err(format!("pipe to {}: no task {to}", pipe.to));
                }
                if matches!(
                    stream.as_str(),
                    "output" | "stdout" | "stderr" | "events" | "gate"
                ) {
                    return Err(format!(
                        "pipe to {}: {stream} is read, not written",
                        pipe.to
                    ));
                }
                // A terminal's output (its line ends \r\n, its colours)
                // typed into another's terminal ends each line twice.
                if let End::Task {
                    task: from,
                    stream: read,
                } = &pipe.from
                    && read == "output"
                    && stream == "input"
                {
                    let instead = if self.tasks[from].node.is_some() {
                        format!(
                            "on a node it is all there is: pipe it to a file, or to a channel of {to}"
                        )
                    } else {
                        format!("pipe {from}.stdout")
                    };
                    return Err(format!(
                        "pipe from {}: a terminal's output typed into {} ends each line twice; \
                         {instead}",
                        pipe.from, pipe.to
                    ));
                }
            }
        }
        self.group_levels().map(drop)
    }

    /// Refuses a control character (an escape, a bell, a carriage
    /// return…) in any of the plan's words that is printed as it is or
    /// sent on: one would act on the terminal that shows it (clear it,
    /// set its clipboard) rather than be read. A tab is fine where words
    /// are. A `run` is a script, never printed but escaped (`say`): any
    /// control character but NUL (which no program's arguments can
    /// hold) is its own, lines (`\r\n` too) and `printf "\e[32m"`. An
    /// env value is never printed, only given to its program: it may be
    /// anything but NUL (lines of a certificate, of JSON).
    fn check_plain(&self) -> Result<(), String> {
        fn plain(what: &str, text: &str, script: bool) -> Result<(), String> {
            let fine = |c: char| !c.is_control() || c == '\t' || (script && c != '\0');
            if text.chars().all(fine) {
                Ok(())
            } else {
                Err(format!(
                    "{what} {text:?}: holds a control character (escape them, or leave them out)"
                ))
            }
        }
        plain("settings.layout", &self.settings.layout, false)?;
        for (name, task) in &self.tasks {
            let what = |field: &str| format!("task {name:?}: {field}");
            plain(&what("run"), &task.run, true)?;
            for need in &task.needs {
                plain(&what("needs"), need, false)?;
            }
            for (field, text) in [
                ("cwd", &task.cwd),
                ("timeout", &task.timeout),
                ("approve", &task.approve),
                ("node", &task.node),
            ] {
                if let Some(text) = text {
                    plain(&what(field), text, false)?;
                }
            }
            for (key, value) in &task.env {
                plain(&what("env"), key, false)?;
                plain(&what(&format!("env {key:?}")), value, true)?;
            }
        }
        for pipe in &self.pipes {
            for end in [&pipe.from, &pipe.to] {
                match end {
                    End::Task { stream, .. } => plain("pipe end", stream, false)?,
                    End::File(path) => plain("pipe end", path, false)?,
                    End::Print => {}
                }
            }
            if let Some(filter) = &pipe.filter {
                plain("pipe match", filter, false)?;
            }
        }
        Ok(())
    }

    /// The pipe groups (tasks joined by pipes start together, as one) in
    /// levels: each level's groups need only earlier levels'. The graph
    /// the scheduler runs, checked as it runs it, and the one the dry run
    /// shows. A task needing itself, or one of its own group (it would
    /// start with it, its need unmet), or groups needing each other round
    /// a circle, is an error. Each group and need is looked at once (a
    /// group's level is one past its latest need's), however long the
    /// plan's chains.
    fn group_levels(&self) -> Result<Vec<Vec<Vec<String>>>, String> {
        // The groups in order, each a number.
        let Groups { list: groups, of } = self.groups();
        let number: BTreeMap<&str, usize> =
            of.iter().map(|(name, &n)| (name.as_str(), n)).collect();
        let mut needed_by: Vec<Vec<usize>> = vec![Vec::new(); groups.len()];
        let mut waits = vec![0_usize; groups.len()];
        for (name, task) in &self.tasks {
            let at = number[name.as_str()];
            for need in &task.needs {
                if need == name {
                    return Err(format!("task {name} needs itself"));
                }
                let Some(&from) = number.get(need.as_str()) else {
                    return Err(format!("task {name} needs {need}, which is no task"));
                };
                if from == at {
                    return Err(format!(
                        "task {name} needs {need}, but a pipe joins them: tasks joined by \
                         pipes start together, so one cannot wait for the other"
                    ));
                }
                needed_by[from].push(at);
                waits[at] += 1;
            }
        }
        // Kahn's: a group is levelled once all it waits on are.
        let mut level = vec![0_usize; groups.len()];
        let mut free: Vec<usize> = (0..groups.len()).filter(|&n| waits[n] == 0).collect();
        let mut levelled = 0;
        while let Some(at) = free.pop() {
            levelled += 1;
            for &next in &needed_by[at] {
                level[next] = level[next].max(level[at] + 1);
                waits[next] -= 1;
                if waits[next] == 0 {
                    free.push(next);
                }
            }
        }
        if levelled < groups.len() {
            let stuck: Vec<bool> = waits.iter().map(|&waits| waits > 0).collect();
            let stuck: Vec<&Vec<String>> = on_cycles(&needed_by, &stuck)
                .into_iter()
                .map(|n| &groups[n])
                .collect();
            let joined = if stuck.iter().any(|group| group.len() > 1) {
                " (tasks joined by + are joined by pipes, and start together)"
            } else {
                ""
            };
            let stuck: Vec<String> = stuck.iter().map(|group| group.join("+")).collect();
            return Err(format!("a cycle among: {}{joined}", stuck.join(", ")));
        }
        let mut levels: Vec<Vec<Vec<String>>> =
            vec![Vec::new(); level.iter().max().map_or(0, |most| most + 1)];
        for (n, group) in groups.into_iter().enumerate() {
            levels[level[n]].push(group);
        }
        Ok(levels)
    }

    /// Every task's group (see [`Plan::group`]), found in one pass over
    /// the pipes: each pipe joins its ends' groups. Each group is kept
    /// once, its members pointing at it, so a long chain of pipes costs
    /// its length, not its square.
    #[must_use]
    pub fn groups(&self) -> Groups {
        let names: Vec<&String> = self.tasks.keys().collect();
        let number: BTreeMap<&str, usize> = names
            .iter()
            .enumerate()
            .map(|(n, name)| (name.as_str(), n))
            .collect();
        // Each task's group's head, found by following heads to the top.
        let mut head: Vec<usize> = (0..names.len()).collect();
        for pipe in &self.pipes {
            let ends: Vec<usize> = [pipe.from.task(), pipe.to.task()]
                .into_iter()
                .flatten()
                .filter_map(|task| number.get(task).copied())
                .collect();
            if let [from, to] = ends[..] {
                let (from, to) = (top(&mut head, from), top(&mut head, to));
                head[from.max(to)] = from.min(to);
            }
        }
        // A group's head is its first member: the groups come in the
        // order of their first members, each member's in order.
        let mut at_head: BTreeMap<usize, usize> = BTreeMap::new();
        let mut groups = Groups::default();
        for (n, name) in names.iter().enumerate() {
            let at = top(&mut head, n);
            let next = groups.list.len();
            let group = *at_head.entry(at).or_insert(next);
            if group == next {
                groups.list.push(Vec::new());
            }
            groups.list[group].push((*name).clone());
            groups.of.insert((*name).clone(), group);
        }
        groups
    }

    /// Whether task `name`'s stdout and stderr are streams apart: it says
    /// so, or a pipe reads either.
    #[must_use]
    pub fn splits(&self, name: &str) -> bool {
        self.tasks.get(name).is_some_and(|task| task.split)
            || self
                .pipes
                .iter()
                .any(|pipe| pipe.from.is(name, "stdout") || pipe.from.is(name, "stderr"))
    }

    /// The group task `name` starts with: every task joined to it by
    /// pipes, itself included, in order.
    #[must_use]
    pub fn group(&self, name: &str) -> Vec<String> {
        let groups = self.groups();
        let group = groups.of(name);
        if group.is_empty() {
            vec![name.to_owned()]
        } else {
            group.to_vec()
        }
    }

    /// The tasks in levels, as the scheduler starts them: each level's
    /// tasks need only earlier levels', and tasks joined by pipes are in
    /// one level, the level the latest of their needs puts the group in
    /// (see [`Plan::group`]). A cycle is an error naming the tasks in it.
    pub fn levels(&self) -> Result<Vec<Vec<String>>, String> {
        Ok(self
            .group_levels()?
            .into_iter()
            .map(|level| level.concat())
            .collect())
    }

    /// The tasks that need each task, directly, by name: every need
    /// looked at once.
    fn needed_by(&self) -> BTreeMap<&str, BTreeSet<&str>> {
        let mut needed_by: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (name, task) in &self.tasks {
            for need in &task.needs {
                needed_by
                    .entry(need.as_str())
                    .or_default()
                    .insert(name.as_str());
            }
        }
        needed_by
    }

    /// The tasks that need `name`, directly or through others.
    #[must_use]
    pub fn dependents(&self, name: &str) -> BTreeSet<String> {
        let needed_by = self.needed_by();
        let mut found = BTreeSet::new();
        let mut look = vec![name];
        while let Some(at) = look.pop() {
            for &other in needed_by.get(at).into_iter().flatten() {
                if found.insert(other.to_owned()) {
                    look.push(other);
                }
            }
        }
        found
    }

    /// How many tasks need each task, directly or through others: what
    /// [`Plan::dependents`] counts, for every task in one pass. Each
    /// task's dependents are a set of bits made from those of the tasks
    /// that need it, latest first (each let go once every task it needs
    /// has taken it), so a long chain costs its length, not its square.
    /// A task on a cycle (a plan not checked) counts none.
    #[must_use]
    pub fn dependent_counts(&self) -> BTreeMap<String, usize> {
        let names: Vec<&String> = self.tasks.keys().collect();
        let number: BTreeMap<&str, usize> = names
            .iter()
            .enumerate()
            .map(|(n, name)| (name.as_str(), n))
            .collect();
        let n = names.len();
        // Each task's needs, and the tasks that need it, by number, once.
        let needs: Vec<BTreeSet<usize>> = names
            .iter()
            .map(|name| {
                self.tasks[*name]
                    .needs
                    .iter()
                    .filter_map(|need| number.get(need.as_str()).copied())
                    .collect()
            })
            .collect();
        let mut needed_by: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (at, wants) in needs.iter().enumerate() {
            for &need in wants {
                needed_by[need].push(at);
            }
        }
        // Latest first: a task once every task that needs it is done.
        let mut waits: Vec<usize> = needed_by.iter().map(Vec::len).collect();
        let mut free: Vec<usize> = (0..n).filter(|&at| waits[at] == 0).collect();
        // A task's dependents' bits, kept until each task it needs took them.
        let mut bits: Vec<Option<Vec<u64>>> = vec![None; n];
        let mut left: Vec<usize> = needs.iter().map(BTreeSet::len).collect();
        let mut counts = vec![0_usize; n];
        let words = n.div_ceil(64);
        while let Some(at) = free.pop() {
            let mut mine: Option<Vec<u64>> = None;
            for &by in &needed_by[at] {
                let set = mine.get_or_insert_with(|| vec![0; words]);
                set[by / 64] |= 1 << (by % 64);
                if let Some(theirs) = &bits[by] {
                    for (word, their) in set.iter_mut().zip(theirs) {
                        *word |= their;
                    }
                }
                left[by] -= 1;
                if left[by] == 0 {
                    bits[by] = None;
                }
            }
            counts[at] = mine.as_ref().map_or(0, |set| {
                set.iter()
                    .map(|word| usize::try_from(word.count_ones()).unwrap_or(0))
                    .sum()
            });
            if left[at] > 0 {
                bits[at] = mine;
            }
            for &need in &needs[at] {
                waits[need] -= 1;
                if waits[need] == 0 {
                    free.push(need);
                }
            }
        }
        names
            .into_iter()
            .zip(counts)
            .map(|(name, count)| (name.clone(), count))
            .collect()
    }

    /// Its relative paths taken from `dir` (the plan file's folder), and
    /// `~` its owner's home: a task's `cwd` here (one on a node is the
    /// node's), and a pipe's `file:PATH`. Wherever the plan is run from
    /// (`imux dag`, `:dag` in any pane), they name the same folder and
    /// file. A path that needs a home there is not is left, to fail as
    /// it would.
    ///
    /// # Errors
    ///
    /// One whose folder's name is not UTF-8, which a plan can't say.
    pub fn resolve_paths(&mut self, dir: &std::path::Path) -> Result<(), String> {
        let resolve = |path: &str| -> Result<String, String> {
            let Some(full) = imux_kernel::dirs::expand_home(path) else {
                return Ok(path.to_owned());
            };
            let full = if full.is_relative() {
                dir.join(full)
            } else {
                full
            };
            full.to_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{path}: in a folder whose name is not UTF-8"))
        };
        for task in self.tasks.values_mut() {
            if task.node.is_none()
                && let Some(cwd) = &mut task.cwd
            {
                *cwd = resolve(cwd)?;
            }
        }
        for pipe in &mut self.pipes {
            if let End::File(path) = &mut pipe.to {
                *path = resolve(path)?;
            }
        }
        Ok(())
    }
}

/// Of the groups `stuck` (left by Kahn's: on a cycle, or waiting on
/// one), those on a cycle: in a strongly connected part of more than
/// one (a group needing itself is refused before). `next` is each
/// group's dependents. Kosaraju's, without recursion, so a long cycle
/// costs its length.
fn on_cycles(next: &[Vec<usize>], stuck: &[bool]) -> Vec<usize> {
    let count = next.len();
    let mut back: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (from, tos) in next.iter().enumerate() {
        for &to in tos {
            if stuck[from] && stuck[to] {
                back[to].push(from);
            }
        }
    }
    // Each stuck group in the order its search finished.
    let mut seen = vec![false; count];
    let mut finished = Vec::new();
    for start in (0..count).filter(|&n| stuck[n]) {
        if seen[start] {
            continue;
        }
        seen[start] = true;
        let mut path = vec![(start, 0_usize)];
        while let Some((at, edge)) = path.last_mut() {
            let at = *at;
            if let Some(&to) = next[at].get(*edge) {
                *edge += 1;
                if stuck[to] && !seen[to] {
                    seen[to] = true;
                    path.push((to, 0));
                }
            } else {
                finished.push(at);
                path.pop();
            }
        }
    }
    // Backwards from the last finished: each search one part.
    let mut part = vec![usize::MAX; count];
    let mut size = Vec::new();
    for &start in finished.iter().rev() {
        if part[start] != usize::MAX {
            continue;
        }
        let this = size.len();
        size.push(0_usize);
        part[start] = this;
        let mut look = vec![start];
        while let Some(at) = look.pop() {
            size[this] += 1;
            for &from in &back[at] {
                if part[from] == usize::MAX {
                    part[from] = this;
                    look.push(from);
                }
            }
        }
    }
    (0..count)
        .filter(|&n| stuck[n] && size[part[n]] > 1)
        .collect()
}

/// The head of `at`'s group: its heads followed to the top, the way
/// halved for the next look.
fn top(head: &mut [usize], mut at: usize) -> usize {
    while head[at] != at {
        head[at] = head[head[at]];
        at = head[at];
    }
    at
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
    /// Failed its `attempt`th run, waiting to be started again: by the
    /// same way as any task ready (its pipes connected again), never
    /// started on the side.
    Retrying {
        /// The runs it had.
        attempt: u32,
    },
    /// Waiting for a person to approve it, asked in pane `pane`: the pane
    /// is the task's, as a running task's is, so one look finds the task
    /// of any pane (a key, a pane closed).
    Approving {
        /// Where it is asked.
        pane: u32,
    },
    /// It succeeded.
    Done,
    /// It failed, with this exit code (none: unknown, timed out, or
    /// refused).
    Failed(Option<u32>),
    /// A task it needs failed, or the plan stopped first.
    Skipped,
}

impl State {
    /// Whether the task is yet to start (again): waiting, to be tried
    /// again, or put to a person. The one list of these states: a plan
    /// that ends or a need that fails takes every one of them, none
    /// missed.
    #[must_use]
    pub const fn pending(&self) -> bool {
        matches!(
            self,
            Self::Waiting | Self::Retrying { .. } | Self::Approving { .. }
        )
    }

    /// Whether the task's runs are over: it succeeded, failed for good,
    /// or was skipped; no run of it is left to come. The one rule for
    /// it: a pipe's target ends when its sources' runs are over, and a
    /// task tried again is given what they carried by the same word.
    #[must_use]
    pub const fn run_over(&self) -> bool {
        matches!(self, Self::Done | Self::Failed(_) | Self::Skipped)
    }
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
    /// The tasks the plan's end skipped, each with the pane that asked
    /// for its approval, if one did: to be told, and the question
    /// withdrawn.
    left: Vec<(String, Option<u32>)>,
    /// The tasks a person approved.
    approved: BTreeSet<String>,
    /// Each task's group (the tasks pipes join to it, itself too), found
    /// once from the plan, not again each time the scheduler looks.
    groups: Groups,
    /// How many tasks wait on each, directly or through others: the
    /// most waited on start first.
    waited_on: BTreeMap<String, usize>,
    /// Why each task that failed for good failed, as its run said it
    /// (`exit 2`, `killed (Killed)`, `refused`): for the run's summary.
    why: BTreeMap<String, String>,
    /// The tasks whose pane someone closed: stopped, never tried again.
    stopped_by_hand: BTreeSet<String>,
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
        let groups = plan.groups();
        let waited_on = plan.dependent_counts();
        Self {
            plan,
            states,
            stopped: false,
            stopped_by_hand: BTreeSet::new(),
            left: Vec::new(),
            approved: BTreeSet::new(),
            groups,
            waited_on,
            why: BTreeMap::new(),
        }
    }

    /// Task `name`, failed for good, failed for `why` (as its FAIL line
    /// said it): kept for the run's end. A task not failed is left.
    pub fn failed_for(&mut self, name: &str, why: &str) {
        if matches!(self.states.get(name), Some(State::Failed(_))) {
            self.why.insert(name.to_owned(), why.to_owned());
        }
    }

    /// Why task `name` failed, if it failed and was told why.
    #[must_use]
    pub fn why_failed(&self, name: &str) -> Option<&str> {
        self.why.get(name).map(String::as_str)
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

    /// The tasks to start now, by group (the tasks pipes join start
    /// together): waiting, all they need done, as many as there is room
    /// for; the groups the most tasks wait on first.
    #[must_use]
    pub fn ready(&self) -> Vec<Vec<String>> {
        if self.stopped {
            return Vec::new();
        }
        let mut room = self.plan.settings.parallel.saturating_sub(self.running());
        // A group starts whole: every member waiting, all they need done
        // (never a task of its own group: the plan refuses that).
        let mut ready: Vec<(usize, &[String])> = Vec::new();
        let mut seen = BTreeSet::new();
        for name in self.states.keys() {
            if seen.contains(name) {
                continue;
            }
            let group = self.groups.of(name);
            seen.extend(group.iter());
            let startable = group.iter().all(|member| {
                self.states.get(member) == Some(&State::Waiting)
                    && self.plan.tasks[member]
                        .needs
                        .iter()
                        .all(|need| self.states.get(need) == Some(&State::Done))
            });
            if startable {
                let waiting_on = group
                    .iter()
                    .map(|member| self.waited_on.get(member).copied().unwrap_or(0))
                    .sum();
                ready.push((waiting_on, group));
            }
        }
        // A task to try again starts alone, the rest of its group
        // running still: what it needs ran already.
        for (name, state) in &self.states {
            if matches!(state, State::Retrying { .. }) {
                ready.push((usize::MAX, std::slice::from_ref(name)));
            }
        }
        ready.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        let idle = self.running() == 0;
        let mut out: Vec<Vec<String>> = Vec::new();
        for (_, group) in ready {
            // A task tried again whose group runs still takes its group's
            // place: its readers hold the room it needs and wait for it,
            // so waiting for room would never end (a group larger than
            // `parallel`, started alone).
            let mates_run = matches!(group, [name]
            if matches!(self.states.get(name), Some(State::Retrying { .. }))
                && self.groups.of(name).iter().any(|mate| {
                    mate != name
                        && matches!(self.states.get(mate), Some(State::Running { .. }))
                }));
            // A group larger than the room starts alone, when nothing runs.
            if group.len() <= room || (idle && out.is_empty()) || mates_run {
                room = room.saturating_sub(group.len());
                out.push(group.to_vec());
            }
        }
        out
    }

    /// Whether task `name` waits for a person's approval before it
    /// starts.
    #[must_use]
    pub fn needs_approval(&self, name: &str) -> bool {
        self.plan
            .tasks
            .get(name)
            .is_some_and(|task| task.approve.is_some())
            && !self.approved.contains(name)
    }

    /// Task `name`, waiting, is put to a person in pane `pane`. Every
    /// change of a task's state goes from the states it may come from
    /// only: one from any other is refused (false), never made.
    pub fn approving(&mut self, name: &str, pane: u32) -> bool {
        self.change(
            name,
            |state| *state == State::Waiting,
            State::Approving { pane },
        )
    }

    /// The task asked about in pane `pane`, if any.
    #[must_use]
    pub fn asked_in(&self, pane: u32) -> Option<String> {
        self.states.iter().find_map(|(name, state)| {
            matches!(state, State::Approving { pane: at } if *at == pane).then(|| name.clone())
        })
    }

    /// A person approved task `name`: it waits for its turn again. An
    /// answer to a task no longer asked about (failed since, say) is
    /// refused.
    pub fn approved(&mut self, name: &str) -> bool {
        let changed = self.change(
            name,
            |state| matches!(state, State::Approving { .. }),
            State::Waiting,
        );
        if changed {
            self.approved.insert(name.to_owned());
        }
        changed
    }

    /// A person refused task `name` (or closed where it was asked): it
    /// fails, its dependents skipped. None when it was not being asked.
    pub fn refused(&mut self, name: &str) -> Option<Vec<String>> {
        matches!(self.states.get(name), Some(State::Approving { .. }))
            .then(|| self.fail(name, None))
    }

    /// Task `name` becomes `to`, if its state now is one `from` allows.
    fn change(&mut self, name: &str, from: impl Fn(&State) -> bool, to: State) -> bool {
        match self.states.get_mut(name) {
            Some(state) if from(state) => {
                *state = to;
                true
            }
            _ => false,
        }
    }

    /// Task `name` could not start (its folder, its node, a pane the
    /// session would not open): it fails, its dependents skipped, the
    /// rest of the plan run on; a task already running is left to end.
    pub fn not_started(&mut self, name: &str) -> Vec<String> {
        if matches!(self.states.get(name), Some(State::Running { .. })) {
            return Vec::new();
        }
        self.fail(name, None)
    }

    /// The task in pane `pane` was stopped by someone (its pane closed by
    /// hand): its end, heard next, fails it, however many tries it has
    /// left. Closing its pane is how a person stops one task.
    pub fn stopped_by_hand(&mut self, pane: u32) {
        if let Some(name) = self.task_in(pane) {
            self.stopped_by_hand.insert(name);
        }
    }

    /// Task `name` started in pane `pane`.
    pub fn started(&mut self, name: &str, pane: u32) {
        let attempt = match self.states.get(name) {
            Some(State::Retrying { attempt }) => attempt.saturating_add(1),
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
    /// it was stopped), `timed_out` when it was interrupted past its
    /// timeout: what it comes to. A timeout is a failure whatever the
    /// code (`ping` ends 0 on Ctrl+c).
    pub fn ended(
        &mut self,
        pane: u32,
        code: Option<u32>,
        timed_out: bool,
    ) -> Option<(String, Ended)> {
        let name = self.task_in(pane)?;
        let Some(State::Running { attempt, .. }) = self.states.get(&name).cloned() else {
            return None;
        };
        if code == Some(0) && !timed_out {
            self.states.insert(name.clone(), State::Done);
            return Some((name, Ended::Done));
        }
        if attempt <= self.plan.tasks[&name].retry
            && !self.stopped
            && !self.stopped_by_hand.contains(&name)
        {
            // Ready again, its attempts counted by the next start.
            self.states
                .insert(name.clone(), State::Retrying { attempt });
            return Some((name, Ended::Retry(attempt.saturating_add(1))));
        }
        // Interrupted at its timeout, its code is Ctrl+c's, not its own.
        let skipped = self.fail(&name, if timed_out { None } else { code });
        Some((name, Ended::Failed(skipped)))
    }

    /// Task `name` failed for good with `code`: its dependents waiting
    /// are skipped (theirs returned), and a plan that stops on failure
    /// stops.
    fn fail(&mut self, name: &str, code: Option<u32>) -> Vec<String> {
        self.states.insert(name.to_owned(), State::Failed(code));
        let mut skipped = Vec::new();
        for dependent in self.plan.dependents(name) {
            if self.states.get(&dependent).is_some_and(State::pending) {
                self.states.insert(dependent.clone(), State::Skipped);
                skipped.push(dependent);
            }
        }
        if self.plan.settings.on_failure == OnFailure::Stop {
            self.stopped = true;
            // Nothing starts again once stopped: a task waiting to be
            // tried again is skipped now (told with the plan's end, as
            // `over` tells what it skips), its run over, so what its
            // pipes feed is ended, never left waiting on a run that will
            // not come.
            for (name, state) in &mut self.states {
                if matches!(state, State::Retrying { .. }) {
                    self.left.push((name.clone(), None));
                    *state = State::Skipped;
                }
            }
        }
        skipped
    }

    /// Whether the plan is over: nothing runs, and nothing more will
    /// start (a question asked waits for its answer, unless the plan
    /// stopped). What is yet to start ([`State::pending`]: waiting, asked
    /// about, or to be tried again) is then skipped, and kept for
    /// [`Scheduler::take_left`].
    pub fn over(&mut self) -> bool {
        let approving = self
            .states
            .values()
            .any(|state| matches!(state, State::Approving { .. }));
        if self.running() > 0 || (approving && !self.stopped) || !self.ready().is_empty() {
            return false;
        }
        for (name, state) in &mut self.states {
            if state.pending() {
                let asked = match state {
                    State::Approving { pane } => Some(*pane),
                    _ => None,
                };
                self.left.push((name.clone(), asked));
                *state = State::Skipped;
            }
        }
        true
    }

    /// The tasks the plan's end skipped, and the panes that asked about
    /// them.
    pub fn take_left(&mut self) -> Vec<(String, Option<u32>)> {
        std::mem::take(&mut self.left)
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
    fn a_long_chain_is_planned_at_once() {
        use std::fmt::Write as _;
        let mut text = String::from("[task.t0]\nrun = \"true\"\n");
        for n in 1..10_000 {
            let _ = write!(
                text,
                "[task.t{n}]\nrun = \"true\"\nneeds = [\"t{}\"]\n",
                n - 1
            );
        }
        let plan: Plan = match toml::from_str(&text) {
            Ok(plan) => plan,
            Err(err) => panic!("the plan reads: {err}"),
        };
        // Checked, levelled, and its scheduler made: no step looks at
        // every task again for each task.
        let since = std::time::Instant::now();
        assert_eq!(plan.check(), Ok(()));
        let levels = plan.levels().unwrap_or_default();
        let run = Scheduler::new(plan);
        let took = since.elapsed();
        // Room for a busy machine and a debug build: a step looking at
        // every task for each would take many seconds here, not one.
        assert!(took < Duration::from_secs(2), "planned in {took:?}");
        assert_eq!(levels.len(), 10_000);
        assert_eq!(levels[0], ["t0"]);
        assert_eq!(run.waited_on["t0"], 9_999);
        assert_eq!(run.waited_on["t9999"], 0);
        assert_eq!(run.ready(), [["t0"]]);
    }

    #[test]
    fn a_long_pipe_chain_keeps_each_group_once() {
        use std::fmt::Write as _;
        let mut text = String::new();
        for n in 0..20_000 {
            let _ = write!(text, "[task.t{n:05}]\nrun = \"cat\"\n");
        }
        for n in 1..20_000 {
            let _ = write!(
                text,
                "[[pipe]]\nfrom = \"t{:05}.stdout\"\nto = \"t{n:05}.input\"\n",
                n - 1
            );
        }
        let plan: Plan = match toml::from_str(&text) {
            Ok(plan) => plan,
            Err(err) => panic!("the plan reads: {err}"),
        };
        let since = std::time::Instant::now();
        assert_eq!(plan.check(), Ok(()));
        let groups = plan.groups();
        let levels = plan.levels().unwrap_or_default();
        let run = Scheduler::new(plan);
        let took = since.elapsed();
        assert!(took < Duration::from_secs(2), "planned in {took:?}");
        assert_eq!(groups.list.len(), 1, "one group, kept once");
        assert_eq!(groups.list[0].len(), 20_000);
        assert_eq!(groups.of("t12345").len(), 20_000);
        assert_eq!(levels.len(), 1);
        assert_eq!(run.ready().len(), 1);
    }

    #[test]
    fn a_cycle_names_only_the_tasks_on_it() {
        let refused = |text: &str| Plan::load(text).err().unwrap_or_default();
        // a → c → b → a, and x (needing a) and y (needed by nothing on
        // it) waiting on it: only a, b and c are named.
        let text = "[task.a]\nrun = \"x\"\nneeds = [\"c\"]\n\
                    [task.b]\nrun = \"x\"\nneeds = [\"a\"]\n\
                    [task.c]\nrun = \"x\"\nneeds = [\"b\"]\n\
                    [task.x]\nrun = \"x\"\nneeds = [\"a\"]\n\
                    [task.y]\nrun = \"x\"\nneeds = [\"x\"]\n";
        assert_eq!(refused(text), "a cycle among: a, b, c");
        // Two cycles, a task between them on neither.
        let text = "[task.a]\nrun = \"x\"\nneeds = [\"b\"]\n\
                    [task.b]\nrun = \"x\"\nneeds = [\"a\"]\n\
                    [task.m]\nrun = \"x\"\nneeds = [\"a\"]\n\
                    [task.p]\nrun = \"x\"\nneeds = [\"m\", \"q\"]\n\
                    [task.q]\nrun = \"x\"\nneeds = [\"p\"]\n";
        assert_eq!(refused(text), "a cycle among: a, b, p, q");
    }

    #[test]
    fn control_characters_in_a_plans_words_are_refused() {
        let refused = |text: &str| Plan::load(text).err().unwrap_or_default();
        for field in [
            r#"approve = "ok?\u001b]52;c;aGk=\u0007\u001b[2J""#,
            r#"cwd = "a\u001bb""#,
            r#"timeout = "1s\r""#,
            r#"node = "n\u0007""#,
            r#"env = { "K\u001b" = "v" }"#,
            r#"env = { "K\n" = "v" }"#,
            r#"env = { K = "v\u0000w" }"#,
        ] {
            let text = format!("[task.a]\nrun = \"true\"\n{field}\n");
            assert!(
                refused(&text).contains("control character"),
                "{field}: {}",
                refused(&text)
            );
            assert!(
                !refused(&text).contains('\u{1b}'),
                "the error itself escaped"
            );
        }
        assert!(refused("[task.a]\nrun = \"echo \\u0000\"").contains("control character"));
        assert!(
            refused(
                "[task.a]\nrun = \"true\"\n[[pipe]]\nfrom = \"a.stdout\"\nto = \"file:x\\u001by\""
            )
            .contains("control character")
        );
        // A script's lines and tabs are fine; so is a tab in a question.
        let fine = "[task.a]\nrun = \"\"\"\nset -e\n\techo hi\n\"\"\"\napprove = \"go?\\tnow\"\n";
        assert_eq!(Plan::load(fine).err(), None);
    }

    #[test]
    fn a_scripts_escapes_and_an_env_values_lines_are_fine() {
        for fine in [
            // An escape a script prints, as `printf` would.
            "[task.a]\nrun = \"printf '\\u001b[32mok\\u001b[0m'\"\n",
            // A plan written with CRLF, its script of lines.
            "[task.a]\r\nrun = \"\"\"\r\nset -e\r\necho hi\r\n\"\"\"\r\n",
            "[task.a]\nrun = \"echo hi\\r\\necho there\"\n",
            // A certificate, JSON: never printed, only given.
            "[task.a]\nrun = \"true\"\nenv = { CERT = \"\"\"\n-----BEGIN-----\nMIIB\n-----END-----\n\"\"\", J = \"{\\n \\\"a\\\": 1\\n}\\u001b\" }\n",
        ] {
            assert_eq!(Plan::load(fine).err(), None, "{fine:?}");
        }
    }

    #[test]
    fn every_tasks_dependents_are_counted_as_they_are_found() {
        let diamond = Plan::load(
            "[task.a]\nrun = \"x\"\n[task.b]\nrun = \"x\"\nneeds = [\"a\"]\n\
             [task.c]\nrun = \"x\"\nneeds = [\"a\", \"a\"]\n\
             [task.d]\nrun = \"x\"\nneeds = [\"b\", \"c\"]\n[task.e]\nrun = \"x\"\n",
        );
        for plan in [plan(), diamond.unwrap_or_else(|err| panic!("{err}"))] {
            let counts = plan.dependent_counts();
            for name in plan.tasks.keys() {
                assert_eq!(counts[name], plan.dependents(name).len(), "{name}");
            }
        }
    }

    #[test]
    fn a_task_that_needs_itself_is_told_so() {
        let refused = Plan::load("[task.a]\nrun = \"x\"\nneeds = [\"a\"]\n")
            .err()
            .unwrap_or_default();
        assert_eq!(refused, "task a needs itself");
    }

    #[test]
    fn a_plans_paths_are_taken_from_its_folder() {
        let Ok(mut plan) = Plan::load(
            "[task.a]\nrun = \"x\"\ncwd = \"sub\"\n\
             [task.b]\nrun = \"x\"\ncwd = \"/abs\"\n\
             [task.c]\nrun = \"x\"\ncwd = \"there\"\nnode = \"web1\"\n\
             [task.d]\nrun = \"x\"\ncwd = \"~/home-d\"\n\
             [[pipe]]\nfrom = \"a.output\"\nto = \"file:out.log\"\n\
             [[pipe]]\nfrom = \"b.output\"\nto = \"file:~/b.log\"\n",
        ) else {
            panic!("the plan reads");
        };
        let plans = std::path::Path::new("/plans");
        assert!(plan.resolve_paths(plans).is_ok());
        let sub = plans.join("sub").display().to_string();
        assert_eq!(plan.tasks["a"].cwd.as_deref(), Some(sub.as_str()));
        assert_eq!(plan.tasks["b"].cwd.as_deref(), Some("/abs"));
        // A node's folder is the node's.
        assert_eq!(plan.tasks["c"].cwd.as_deref(), Some("there"));
        let home = imux_kernel::dirs::home().unwrap_or_default();
        assert_eq!(plan.tasks["d"].cwd.as_deref(), home.join("home-d").to_str());
        assert_eq!(
            plan.pipes[0].to,
            End::File(plans.join("out.log").display().to_string())
        );
        assert_eq!(
            plan.pipes[1].to,
            End::File(home.join("b.log").display().to_string())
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
    fn a_task_timed_out_fails_though_it_exits_0() {
        let mut run = Scheduler::new(plan());
        run.started("fetch", 1);
        let ended = run.ended(1, Some(0), true);
        assert!(
            matches!(ended, Some((_, Ended::Failed(_) | Ended::Retry(_)))),
            "{ended:?}"
        );
        assert_ne!(run.states()["fetch"], State::Done);
        assert!(
            !run.ready().concat().contains(&"build".to_owned()),
            "what needs it does not run"
        );
    }

    #[test]
    fn a_layout_or_workspace_the_session_refuses_is_refused_when_read() {
        let refused = |settings: &str| {
            Plan::load(&format!(
                "[settings]\n{settings}\n[task.a]\nrun = \"true\"\n"
            ))
            .err()
            .unwrap_or_default()
        };
        assert!(refused("layout = \"tabs\"").contains("no layout"));
        assert!(refused("layout = \"cards; exec rm x\"").contains("no layout"));
        assert!(refused("workspace = 11").contains("no workspace"));
        assert!(refused("workspace = 0").contains("no workspace"));
        // What reads is sent as the session writes it.
        let Ok(plan) = Plan::load(
            "[settings]\nlayout = \"tabbed  top\"\nworkspace = 10\n[task.a]\nrun = \"true\"\n",
        ) else {
            panic!("the plan reads");
        };
        assert_eq!(plan.settings.layout_line().as_deref(), Ok("layout tabbed"));
        assert_eq!(
            plan.settings.workspace_line(),
            Ok(Some("workspace 10".to_owned()))
        );
    }

    #[test]
    fn a_timed_out_task_fails_with_no_exit_code() {
        // `ping` ends 0 on the Ctrl+c its timeout sends: that 0 is not
        // the task's own word.
        let Ok(plan) = Plan::load("[task.a]\nrun = \"ping x\"\ntimeout = \"1s\"\n") else {
            panic!("the plan reads");
        };
        let mut run = Scheduler::new(plan);
        run.started("a", 1);
        run.ended(1, Some(0), true);
        assert_eq!(run.states()["a"], State::Failed(None));
    }

    #[test]
    fn the_levels_are_what_the_scheduler_starts_together() {
        // b, piped into c which needs a, starts with c: after a.
        let Ok(plan) = Plan::load(
            "[task.a]\nrun = \"x\"\n[task.b]\nrun = \"y\"\n\
             [task.c]\nrun = \"z\"\nneeds = [\"a\"]\n\
             [[pipe]]\nfrom = \"b.stdout\"\nto = \"c.input\"\n",
        ) else {
            panic!("the plan reads");
        };
        let levels = plan.levels();
        assert_eq!(
            levels,
            Ok(vec![
                vec!["a".to_owned()],
                vec!["b".to_owned(), "c".to_owned()]
            ])
        );
        let mut run = Scheduler::new(plan);
        assert_eq!(run.ready().concat(), ["a"]);
        run.started("a", 1);
        run.ended(1, Some(0), false);
        assert_eq!(run.ready().concat(), ["b", "c"]);
    }

    #[test]
    fn a_node_task_split_and_a_task_fed_itself_are_refused() {
        let node = Plan::load("[task.a]\nrun = \"make\"\nnode = \"web1\"\nsplit = true\n");
        assert!(node.is_err_and(|err| err.contains("one stream")));
        // Nor is its one output piped into another task, said without naming
        // a stream it has not.
        let node = Plan::load(
            "[task.a]\nrun = \"x\"\nnode = \"web1\"\n[task.b]\nrun = \"y\"\n\
             [[pipe]]\nfrom = \"a.output\"\nto = \"b.input\"\n",
        );
        assert!(node.is_err_and(|err| err.contains("channel of b") && !err.contains("stdout")));
        let itself = Plan::load(
            "[task.a]\nrun = \"cat\"\n[[pipe]]\nfrom = \"a.stdout\"\nto = \"a.input\"\n",
        );
        assert!(itself.is_err_and(|err| err.contains("fed itself")));
    }

    #[test]
    fn a_pane_closed_by_hand_fails_its_task_with_tries_left() {
        let mut run = Scheduler::new(plan());
        run.started("fetch", 1);
        let _ = run.ended(1, Some(0), false);
        run.started("build", 2);
        // build has a try left; its pane closed by someone: stopped.
        run.stopped_by_hand(2);
        assert!(matches!(
            run.ended(2, None, false),
            Some((name, Ended::Failed(_))) if name == "build"
        ));
    }

    #[test]
    fn a_plan_stopped_fails_a_task_waiting_to_be_tried_again() {
        let plan = Plan::load(&PLAN.replace("parallel = 2", "parallel = 2\non_failure = \"stop\""));
        let Ok(plan) = plan else {
            panic!("the plan reads: {plan:?}");
        };
        let mut run = Scheduler::new(plan);
        run.started("fetch", 1);
        let _ = run.ended(1, Some(0), false);
        run.started("build", 2);
        run.started("lint", 3);
        assert!(matches!(
            run.ended(2, Some(1), false),
            Some((_, Ended::Retry(2)))
        ));
        // lint fails for good: the plan stops, and build, waiting for
        // its next try, will never get it: skipped at once, its run over.
        let _ = run.ended(3, Some(1), false);
        assert_eq!(run.states()["build"], State::Skipped);
        assert!(run.over());
        assert!(run.take_left().iter().any(|(name, _)| name == "build"));
    }

    #[test]
    fn tasks_start_when_their_needs_succeed_within_the_room() {
        let mut run = Scheduler::new(plan());
        assert_eq!(run.ready().concat(), ["fetch"]);
        run.started("fetch", 1);
        assert!(run.ready().concat().is_empty(), "build waits for fetch");
        assert_eq!(
            run.ended(1, Some(0), false),
            Some(("fetch".to_owned(), Ended::Done))
        );
        // build first: more wait on it.
        assert_eq!(run.ready().concat(), ["build", "lint"]);
        run.started("build", 2);
        run.started("lint", 3);
        assert!(
            run.ready().concat().is_empty(),
            "no room, and test waits for build"
        );
        // build fails once: it runs again.
        assert_eq!(
            run.ended(2, Some(1), false),
            Some(("build".to_owned(), Ended::Retry(2)))
        );
        // Ready again by the one way tasks start, no pane of its own yet.
        assert_eq!(run.states()["build"], State::Retrying { attempt: 1 });
        assert_eq!(run.ready().concat(), ["build"]);
        run.started("build", 4);
        assert_eq!(
            run.states()["build"],
            State::Running {
                pane: 4,
                attempt: 2
            }
        );
        assert_eq!(
            run.ended(3, Some(0), false),
            Some(("lint".to_owned(), Ended::Done))
        );
        assert_eq!(
            run.ended(4, Some(0), false),
            Some(("build".to_owned(), Ended::Done))
        );
        assert_eq!(run.ready().concat(), ["test"]);
        run.started("test", 5);
        assert_eq!(
            run.ended(5, Some(0), false),
            Some(("test".to_owned(), Ended::Done))
        );
        run.started("ship", 6);
        assert!(!run.over());
        assert_eq!(
            run.ended(6, Some(0), false),
            Some(("ship".to_owned(), Ended::Done))
        );
        assert!(run.over());
        assert!(run.succeeded());
    }

    #[test]
    fn a_task_that_cannot_start_fails_and_the_rest_runs_on() {
        let Ok(plan) = Plan::load(
            "[settings]\non_failure = \"continue\"\n\
             [task.a]\nrun = \"x\"\n[task.b]\nrun = \"y\"\nneeds = [\"a\"]\n[task.c]\nrun = \"z\"\n",
        ) else {
            panic!("the plan reads");
        };
        let mut run = Scheduler::new(plan);
        assert_eq!(run.not_started("a"), ["b"]);
        assert_eq!(run.states()["a"], State::Failed(None));
        assert_eq!(run.states()["b"], State::Skipped);
        assert_eq!(run.ready().concat(), ["c"]);
        // One already running is left to end as it does.
        run.started("c", 3);
        assert_eq!(run.not_started("c"), Vec::<String>::new());
        assert!(matches!(run.states()["c"], State::Running { .. }));
    }

    #[test]
    fn a_source_tried_again_starts_while_its_readers_hold_all_the_room() {
        // One task at a time, a group of two started alone: its source
        // failing waits for no room its own reader holds.
        let Ok(plan) = Plan::load(
            "[settings]\nparallel = 1\n\
             [task.p]\nrun = \"false\"\nretry = 1\n\
             [task.c]\nrun = \"cat\"\n\
             [[pipe]]\nfrom = \"p.stdout\"\nto = \"c.input\"\neof = true\n",
        ) else {
            panic!("the plan reads");
        };
        let mut run = Scheduler::new(plan);
        assert_eq!(run.ready(), vec![vec!["c".to_owned(), "p".to_owned()]]);
        run.started("c", 2);
        run.started("p", 1);
        assert_eq!(
            run.ended(1, Some(1), false),
            Some(("p".to_owned(), Ended::Retry(2)))
        );
        assert_eq!(run.ready(), vec![vec!["p".to_owned()]]);
    }

    #[test]
    fn a_failure_skips_its_dependents_and_stops_the_rest() {
        let mut run = Scheduler::new(plan());
        run.started("fetch", 1);
        run.ended(1, Some(0), false);
        run.started("build", 2);
        run.started("lint", 3);
        assert_eq!(
            run.ended(2, Some(2), false),
            Some(("build".to_owned(), Ended::Retry(2)))
        );
        run.started("build", 4);
        assert_eq!(
            run.ended(4, Some(2), false),
            Some((
                "build".to_owned(),
                Ended::Failed(vec!["ship".to_owned(), "test".to_owned()])
            ))
        );
        assert!(run.ready().concat().is_empty(), "stopped");
        assert!(!run.over(), "lint still runs");
        run.ended(3, Some(0), false);
        assert!(run.over());
        assert!(!run.succeeded());
        assert_eq!(run.states()["build"], State::Failed(Some(2)));
        assert_eq!(run.states()["ship"], State::Skipped);
    }

    #[test]
    fn a_task_to_try_again_when_the_plan_stops_is_skipped_never_left_pending() {
        let mut run = Scheduler::new(plan());
        run.started("fetch", 1);
        run.ended(1, Some(0), false);
        run.started("build", 2);
        run.started("lint", 3);
        // Both end before the runner asks what is ready.
        run.ended(2, Some(1), false);
        run.ended(3, Some(1), false);
        assert!(run.over());
        assert_eq!(run.states()["build"], State::Skipped);
        assert!(run.states().values().all(|state| !state.pending()));
    }

    #[test]
    fn continue_runs_what_does_not_depend_on_a_failure() {
        let text = PLAN.replace("parallel = 2", "parallel = 2\non_failure = \"continue\"");
        let Ok(plan) = Plan::load(&text) else {
            panic!("the plan reads");
        };
        let mut run = Scheduler::new(plan);
        run.started("fetch", 1);
        run.ended(1, Some(0), false);
        run.started("lint", 2);
        assert_eq!(
            run.ended(2, Some(1), false),
            Some(("lint".to_owned(), Ended::Failed(vec!["ship".to_owned()])))
        );
        assert_eq!(run.ready().concat(), ["build"], "build does not need lint");
    }

    #[test]
    fn pipes_join_tasks_into_groups_that_start_together() {
        let text = r#"
            [settings]
            parallel = 4
            [task.fetch]
            run = "true"
            [task.produce]
            run = "seq 100"
            needs = ["fetch"]
            [task.filter]
            run = "grep 7"
            [task.report]
            run = "cat"
            approve = "Publish the report?"
            needs = ["filter"]
            [[pipe]]
            from = "produce.stdout"
            to = "filter.input"
            eof = true
            [[pipe]]
            from = "filter.output"
            to = "-"
            match = "7"
        "#;
        let Ok(plan) = Plan::load(text) else {
            panic!("the plan reads");
        };
        assert_eq!(plan.group("filter"), ["filter", "produce"]);
        assert!(plan.splits("produce") && !plan.splits("filter"));
        let mut run = Scheduler::new(plan);
        assert_eq!(
            run.ready().concat(),
            ["fetch"],
            "the group waits for what produce needs"
        );
        run.started("fetch", 1);
        run.ended(1, Some(0), false);
        assert_eq!(
            run.ready().concat(),
            ["filter", "produce"],
            "the group starts whole"
        );
        run.started("filter", 2);
        run.started("produce", 3);
        run.ended(3, Some(0), false);
        run.ended(2, Some(0), false);
        assert_eq!(run.ready().concat(), ["report"]);
        assert!(run.needs_approval("report"));
        assert!(run.approving("report", 9));
        assert!(
            run.ready().concat().is_empty() && !run.over(),
            "a person is asked"
        );
        assert!(run.approved("report"));
        assert!(!run.needs_approval("report"));
        assert_eq!(run.ready().concat(), ["report"]);
    }

    #[test]
    fn a_stopped_plan_withdraws_its_questions_and_tells_what_it_skipped() {
        let text = "[settings]\non_failure = \"stop\"\n[task.a]\nrun = \"false\"\n[task.b]\nrun = \"true\"\napprove = \"go?\"\n[task.c]\nrun = \"true\"\nneeds = [\"b\"]\n";
        let Ok(plan) = Plan::load(text) else {
            panic!("the plan reads");
        };
        let mut run = Scheduler::new(plan);
        run.started("a", 1);
        assert!(run.approving("b", 9));
        run.ended(1, Some(1), false);
        assert!(run.over(), "a question asked does not hold a stopped plan");
        assert_eq!(
            run.take_left(),
            [("b".to_owned(), Some(9)), ("c".to_owned(), None)]
        );
    }

    #[test]
    fn a_refused_approval_fails_the_task() {
        let text = "[task.deploy]\nrun = \"true\"\napprove = \"Deploy?\"\n[task.after]\nrun = \"true\"\nneeds = [\"deploy\"]\n";
        let Ok(plan) = Plan::load(text) else {
            panic!("the plan reads");
        };
        let mut run = Scheduler::new(plan);
        assert!(run.approving("deploy", 9));
        assert_eq!(run.asked_in(9).as_deref(), Some("deploy"));
        assert_eq!(run.refused("deploy"), Some(vec!["after".to_owned()]));
        // A late answer to a task no longer asked about changes nothing.
        assert!(!run.approved("deploy"));
        assert_eq!(run.refused("deploy"), None);
        assert!(run.over());
        assert_eq!(run.states()["deploy"], State::Failed(None));
    }

    #[test]
    fn bad_pipes_are_refused() {
        let refused = |pipe: &str| {
            Plan::load(&format!(
                "[task.a]\nrun = \"x\"\n[task.b]\nrun = \"y\"\n[[pipe]]\n{pipe}\n"
            ))
            .err()
            .unwrap_or_default()
        };
        assert!(refused("from = \"a.input\"\nto = \"b.input\"").contains("written, not read"));
        assert!(refused("from = \"a.output\"\nto = \"b.output\"").contains("read, not written"));
        assert!(refused("from = \"z.output\"\nto = \"-\"").contains("no task z"));
        assert!(refused("from = \"a.output\"\nto = \"b.input\"").contains("pipe a.stdout"));
        assert!(refused("from = \"-\"\nto = \"b.input\"").contains("reads a task's stream"));
        assert!(refused("from = \"aoutput\"\nto = \"-\"").contains("TASK.STREAM"));
        // An end with nothing on one side of its `.` or `:` is none.
        for end in ["a.", ".output", "file:"] {
            assert!(
                refused(&format!("from = \"a.output\"\nto = \"{end}\"")).contains("TASK.STREAM"),
                "to = {end:?}"
            );
        }
        assert!(refused("from = \"a.\"\nto = \"-\"").contains("TASK.STREAM"));
        // A task's name is read back as written: no `.` (a pipe's end
        // would be cut at it), no space.
        for bad in ["build.docs", "a b", ""] {
            assert!(
                Plan::load(&format!("[task.\"{bad}\"]\nrun = \"x\"\n"))
                    .err()
                    .unwrap_or_default()
                    .contains("a task's name is"),
                "{bad:?}"
            );
        }
        // A cycle only through a pipe group: a needs b, c needs a, and a
        // pipe joins b and c (so b starts with c, which waits for a).
        assert!(
            Plan::load(
                "[task.a]\nrun = \"x\"\nneeds = [\"b\"]\n[task.b]\nrun = \"y\"\n\
                 [task.c]\nrun = \"z\"\nneeds = [\"a\"]\n\
                 [[pipe]]\nfrom = \"b.stdout\"\nto = \"c.input\"\n"
            )
            .err()
            .unwrap_or_default()
            .contains("a cycle among: a, b+c (tasks joined by +")
        );
        // A need on a task a pipe joins it to: they start together.
        assert!(
            Plan::load(
                "[task.a]\nrun = \"x\"\n[task.b]\nrun = \"y\"\nneeds = [\"a\"]\n\
                 [[pipe]]\nfrom = \"a.stdout\"\nto = \"b.input\"\n"
            )
            .err()
            .unwrap_or_default()
            .contains("a pipe joins them")
        );
    }
}
