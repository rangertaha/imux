//! `imux dag`: runs a DAG of tasks in an imux session, each task in a
//! pane of its own once the tasks it needs have succeeded.
//!
//! It is a program outside imux: it joins the session's kernel as a
//! service (through `imux service`), opens the tasks' panes, hears their
//! programs end (`pane.exited`), and publishes each task's state as
//! `dag.task` for other services to follow.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use crate::plumbing;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::{Ended, Plan, Scheduler, State};
use clap::Parser;
use imux_kernel::{FromKernel, ToKernel};
use imux_state::{Place, Slot};
use serde_json::{Value, json};

/// How often the run looks at its timeouts while nothing happens.
const TICK: Duration = Duration::from_millis(200);
/// How long a task interrupted at its timeout has to end before its pane
/// is closed.
const GRACE: Duration = Duration::from_secs(5);
/// How long a call into the session may take.
const CALL: Duration = Duration::from_secs(15);

/// Runs a DAG of tasks in an imux session.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The plan: a TOML file of [task.NAME] tables
    #[arg(required_unless_present = "serve")]
    plan: Option<PathBuf>,
    /// Serve the session as an extension: `:dag PLAN` runs a plan from its
    /// command line, its outcome a notice
    #[arg(long, conflicts_with = "plan")]
    serve: bool,
    /// The session [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target")]
    session: Option<String>,
    /// Print the plan's levels and stop
    #[arg(long, conflicts_with = "serve")]
    dry_run: bool,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

/// The session, as a service of its kernel.
use imux_kernel::client::Session;

/// What a run hears of the session: its panes, and its new name when it
/// is renamed (what the run's `imux -t` calls reach it by from then).
const TOPICS: [&str; 4] = ["pane.exited", "pane.closed", "pane.key", RENAMED];

/// The session renamed: `{"name"}`, its new name.
const RENAMED: &str = "session.renamed";

/// The session's new name, from a `session.renamed` event's `data`:
/// none when it gives no name.
fn renamed_to(data: &Value) -> Option<String> {
    data["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// Tells the session's other services of task `name`'s state.
/// A task's state on `dag.task`, as docs/dag.md lists them: every
/// task ends `Done`, `Failed` (`why` says when no exit code does) or
/// `Skipped`, and no other word is published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskState {
    Approving,
    Running,
    Retrying,
    Done,
    Failed,
    Skipped,
}

impl TaskState {
    const fn word(self) -> &'static str {
        match self {
            Self::Approving => "approving",
            Self::Running => "running",
            Self::Retrying => "retrying",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }
}

fn publish(session: &mut Session, run: &str, name: &str, state: TaskState, extra: &Value) {
    let mut data = json!({ "run": run, "task": name, "state": state.word() });
    if let (Some(data), Some(extra)) = (data.as_object_mut(), extra.as_object()) {
        data.extend(extra.clone());
    }
    let _ = session.publish("dag.task", data);
}

use imux_kernel::client::imux_program;

/// A path as the plan's caller writes it, `~` its owner's home: an
/// error when there is none.
fn expand(path: &str) -> Result<PathBuf, String> {
    imux_kernel::dirs::expand_home(path).ok_or_else(|| format!("{path}: no home folder"))
}

/// The command a task's pane runs: its `run` by the system's shell.
fn shell(run: &str) -> Vec<String> {
    if cfg!(windows) {
        vec!["cmd".to_owned(), "/C".to_owned(), run.to_owned()]
    } else {
        vec!["sh".to_owned(), "-c".to_owned(), run.to_owned()]
    }
}

/// Says a line of how the run goes: any control character in it (a
/// plan's words are checked for them; this is the backstop) shown
/// escaped, never acted on by the terminal, a tab kept.
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", shown(line));
    let _ = out.flush();
}

/// `line`, its control characters but tab escaped (`\u{1b}`, `\n`).
fn shown(line: &str) -> std::borrow::Cow<'_, str> {
    if !line.chars().any(|c| c.is_control() && c != '\t') {
        return std::borrow::Cow::Borrowed(line);
    }
    line.chars()
        .map(|c| {
            if c.is_control() && c != '\t' {
                c.escape_debug().to_string()
            } else {
                c.to_string()
            }
        })
        .collect::<String>()
        .into()
}

/// The run: the scheduler, the session, the tasks' panes and clocks.
struct Run {
    /// The run's name, unique: when it began, and the plan's.
    id: String,
    /// The plan's name: its file's.
    title: String,
    scheduler: Scheduler,
    session: Session,
    /// Set by a signal to end (Ctrl+C), for a plan run from a terminal.
    told_to_stop: Option<Arc<AtomicBool>>,
    /// Told to: no task starts any more, those running are ended.
    stopping: bool,
    /// The first task's pane: the rest open beside it.
    first: Option<u32>,
    /// When each running task started, and when it was interrupted.
    clocks: HashMap<String, (Instant, Option<Instant>)>,
    /// How long each finished task took.
    took: BTreeMap<String, Duration>,
    /// The imux program, and the session named: what the pipes' streams
    /// are opened with.
    imux: PathBuf,
    target: Option<String>,
    /// The groups' pipes, connected.
    plumbing: Vec<plumbing::Plumbing>,
    /// What every pipe carried, for a task tried again after its
    /// source's run is over.
    kept: plumbing::Kept,
    /// What the session refused that ends the run, not a task alone (the
    /// plan's layout).
    refused: Option<String>,
    /// The panes of the tasks that ended, kept (`keep`), the oldest
    /// first: closed, oldest first, when a task finds no room.
    finished: std::collections::VecDeque<u32>,
    /// Those kept panes by task, in the record: a kept pane is gated as
    /// it was opened, so a session brought back from its layout brings
    /// it back at its gate, which only the record leads the next dag
    /// extension to ([`finish_left`] closes it: its output is not kept,
    /// and its task never runs again).
    kept_panes: BTreeMap<String, u32>,
    /// The fleet, loaded once for the run's node tasks (its sources run
    /// once, not again for each task started).
    fleet: Option<imux_fleet::Fleet>,
    /// The run is over: its record, kept for its kept panes alone, says
    /// so ([`Self::write_record`]).
    over: bool,
    /// The run's record while it runs, served (`:dag`): what a dag
    /// extension started after this one ended finds, to close what it
    /// left running and tell of the run's end.
    record: Option<Slot>,
    /// The tasks whose panes are being opened, the scheduler not yet
    /// told: each pane once the session gave it (none before), in the
    /// record too, so a dag extension killed while a pane opens leaves
    /// no pane the record does not lead to.
    opening: BTreeMap<String, Option<u32>>,
}

/// Where a test stops a served run, as a kill would (`opened`: a task's
/// pane given, not yet recorded; `recorded`: recorded, its gate not yet
/// opened). Debug builds only: a build shipped never reads it.
#[cfg(debug_assertions)]
fn die_at(point: &str) {
    if std::env::var("IMUX_DAG_TEST_DIE_AT").is_ok_and(|at| at == point) {
        std::process::exit(9);
    }
}

#[cfg(not(debug_assertions))]
const fn die_at(_point: &str) {}

impl Run {
    /// Opens task `name`'s pane and starts it, the scheduler told: its
    /// pane. A served run's (one with a record) opens at its gate, is
    /// recorded, and only then is let run: its program never runs in a
    /// pane the record does not name, whenever this program is killed
    /// (the next dag extension closes what the record names,
    /// [`finish_left`]).
    fn start(&mut self, name: &str) -> Result<u32, String> {
        let gated = self.record.is_some();
        let pane = self.open(name, gated)?;
        self.started(name, pane);
        if gated {
            die_at("recorded");
            // Its pane closed: the task ends, as one that failed.
            if let Err(err) = self.open_gate(pane) {
                say(&format!("FAIL  {err}"));
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
            }
        }
        Ok(pane)
    }

    /// Opens pane `pane`'s gate: its program runs.
    fn open_gate(&mut self, pane: u32) -> Result<(), String> {
        let imux = self.imux.clone();
        by_name(&mut self.session, &mut self.target, |target| {
            imux_kernel::stream::Streams::new(&imux, target).open_gate(pane)
        })
    }

    /// Opens task `name`'s pane (its program waiting at a gate, when
    /// `gated`), the scheduler not yet told: a group's members are all
    /// opened, then all told, so a member that cannot open leaves none
    /// recorded as running. Recorded as opening before it is asked for,
    /// and with its pane once it is given.
    fn open(&mut self, name: &str, gated: bool) -> Result<u32, String> {
        self.opening.insert(name.to_owned(), None);
        self.write_record();
        let opened = self.open_pane(name, gated);
        match &opened {
            Ok(pane) => {
                die_at("opened");
                self.opening.insert(name.to_owned(), Some(*pane));
            }
            Err(_) => {
                self.opening.remove(name);
            }
        }
        self.write_record();
        opened
    }

    /// [`Self::open`]'s pane, asked of the session.
    fn open_pane(&mut self, name: &str, gated: bool) -> Result<u32, String> {
        let split = self.scheduler.plan().splits(name);
        let task = self.scheduler.plan().tasks[name].clone();
        let keep = self.scheduler.plan().settings.keep;
        let mut env: serde_json::Map<String, Value> = task
            .env
            .iter()
            .map(|(key, value)| (key.clone(), Value::from(value.clone())))
            .collect();
        env.insert("IMUX_DAG_TASK".to_owned(), name.into());
        // A task fed by a pipe reads it without echoing it back.
        let fed = self
            .scheduler
            .plan()
            .pipes
            .iter()
            .any(|pipe| pipe.to.is(name, "input"));
        let run = task.run.clone();
        // On a fleet node: over ssh, in its folder there, its variables
        // set there (`env K=V … sh -c`), not on the ssh run here.
        let command = match &task.node {
            Some(node) => {
                let mut words = vec!["env".to_owned()];
                for (key, value) in &env {
                    if key.is_empty()
                        || key.starts_with(|c: char| c.is_ascii_digit())
                        || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        return Err(format!("task {name}: {key:?} is no variable's name"));
                    }
                    words.push(format!("{key}={}", value.as_str().unwrap_or_default()));
                }
                words.extend(["sh".to_owned(), "-c".to_owned(), run]);
                if self.fleet.is_none() {
                    self.fleet = Some(imux_fleet::load_in(&mut self.session)?.0);
                }
                if self.told() {
                    return Err("stopped".to_owned());
                }
                self.fleet
                    .as_ref()
                    .ok_or("no fleet")?
                    .remote(node, &words, task.cwd.as_deref())?
            }
            None => shell(&run),
        };
        // Here, the folder found before the call: a missing home fails
        // the task, never sent on as something the session cannot read.
        let cwd = match task.cwd.as_deref() {
            Some(cwd) if task.node.is_none() => {
                Some(expand(cwd).map_err(|err| format!("task {name}: {err}"))?)
            }
            _ => None,
        };
        let asked = json!({
            "command": command,
            "cwd": cwd,
            "env": env,
            "hold": keep,
            "beside": self.first,
            "name": name,
            "split": split,
            "gate": gated,
            // A served run's pane brought back by its session waits at its
            // gate still, for the next dag extension to close it
            // ([`finish_left`]); one of a run that keeps no record comes
            // back running its task, nothing being there to open its gate.
            "restore_gated": gated && self.record.is_some(),
            "keeper": "dag",
            "no_echo": fed,
            // No room: the session makes it as tabs, the first task's
            // pane too (see `open_with_room`).
            "room": "tabs",
        });
        let opened = self.open_with_room(&asked)?;
        let pane = opened["pane"]
            .as_u64()
            .and_then(|pane| u32::try_from(pane).ok())
            .ok_or("pane.open gave no pane")?;
        if self.first.is_none() {
            self.first = Some(pane);
            // The tasks' panes in a container of their own, laid out:
            // the first task's pane named, never whatever has the focus.
            // A layout refused ends the run, as a workspace refused does;
            // the pane gone already (its task done, its pane not kept)
            // leaves nothing to lay out.
            let laid = self
                .scheduler
                .plan()
                .settings
                .layout_line()
                .and_then(|line| {
                    let layout = line.strip_prefix("layout ").unwrap_or(&line);
                    self.session
                        .call("pane.layout", json!({ "pane": pane, "layout": layout }))
                });
            if let Err(err) = laid
                && !err.ends_with(&format!("no pane {pane}"))
            {
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
                let err = format!("the layout: {err}");
                self.refused = Some(err.clone());
                return Err(err);
            }
        }
        Ok(pane)
    }

    /// `pane.open` with `asked`; the pane it is to be beside closed
    /// meanwhile (by hand, or its task done), beside another task's still
    /// there, else wherever the session puts one. Never a task failed for
    /// its neighbour's end.
    fn open_beside(&mut self, asked: &Value) -> Result<Value, String> {
        let mut asked = asked.clone();
        asked["beside"] = json!(self.first);
        // Each found gone, never tried again: a task may be taken to run
        // yet whose pane closed, its end not heard.
        let mut gone = BTreeSet::new();
        loop {
            match (self.first, self.session.call("pane.open", asked.clone())) {
                (Some(first), Err(err)) if err.contains("beside: no pane") => {
                    gone.insert(first);
                    self.finished.retain(|pane| *pane != first);
                    self.first = self
                        .scheduler
                        .states()
                        .values()
                        .find_map(|state| match state {
                            State::Running { pane, .. } if !gone.contains(pane) => Some(*pane),
                            _ => None,
                        })
                        .or_else(|| self.finished.back().copied());
                    asked["beside"] = json!(self.first);
                }
                (_, opened) => return opened,
            }
        }
    }

    /// `pane.open` with `asked`, room made when there is none: the
    /// tasks' container made tabs (which hold any number) by the session
    /// itself (`asked`'s `"room": "tabs"`, the first task's pane sharing
    /// the focused one's place), then, should that not do, the oldest
    /// finished task's kept pane closed, and the next, till the pane
    /// opens or none is left to close. What a closed pane showed is told
    /// already: its task's end, said and published.
    fn open_with_room(&mut self, asked: &Value) -> Result<Value, String> {
        loop {
            match self.open_beside(asked) {
                Err(err) if err.contains("no room") => {
                    let Some(oldest) = self.finished.pop_front() else {
                        return Err(err);
                    };
                    // The first pane, closed, leaves the rest to open
                    // beside the newest kept.
                    if self.first == Some(oldest) {
                        self.first = self.finished.back().copied();
                    }
                    let _ = self.session.call("pane.close", json!({ "pane": oldest }));
                    self.kept_panes.retain(|_, pane| *pane != oldest);
                    self.write_record();
                }
                opened => return opened,
            }
        }
    }

    /// Writes the run's record (served runs only): its name, its plan's,
    /// the tasks running, being opened and kept, by pane, and whether it
    /// is over.
    fn write_record(&self) {
        let Some(record) = &self.record else {
            return;
        };
        let running: BTreeMap<&String, u32> = self
            .scheduler
            .states()
            .iter()
            .filter_map(|(name, state)| match state {
                State::Running { pane, .. } => Some((name, *pane)),
                _ => None,
            })
            .collect();
        let asking: BTreeMap<String, u32> = self
            .scheduler
            .states()
            .iter()
            .filter_map(|(name, state)| match state {
                State::Approving { pane } => Some((approval(name), *pane)),
                _ => None,
            })
            .collect();
        keep_record(
            record,
            &json!({
                "run": self.id,
                "plan": self.title,
                "running": running,
                "asking": asking,
                "opening": self.opening,
                "kept": self.kept_panes,
                "over": self.over,
            }),
        );
    }

    /// Task `name` runs in pane `pane`: the scheduler told, and whoever
    /// listens.
    fn started(&mut self, name: &str, pane: u32) {
        let run = self.scheduler.plan().tasks[name].run.clone();
        self.scheduler.started(name, pane);
        self.opening.remove(name);
        self.write_record();
        self.clocks.insert(name.to_owned(), (Instant::now(), None));
        let attempt = match self.scheduler.states().get(name) {
            Some(State::Running { attempt, .. }) => *attempt,
            _ => 1,
        };
        let again = if attempt > 1 {
            format!(" (attempt {attempt})")
        } else {
            String::new()
        };
        say(&format!("start {name} in pane {pane}{again}: {run}"));
        publish(
            &mut self.session,
            &self.id,
            name,
            TaskState::Running,
            &json!({ "pane": pane, "attempt": attempt }),
        );
    }

    /// Starts `group` (tasks joined by pipes) together: each opened at a
    /// gate, the pipes connected, then every gate opened once its readers
    /// listen, so no output is lost.
    /// Nothing is recorded until every pane is open and every pipe
    /// connected: one that fails closes the panes opened, and the group
    /// is left as it was, to fail as a group not started (no gated pane
    /// left waiting for ever, the run with it).
    fn start_group(&mut self, group: &[String]) -> Result<(), String> {
        let mut panes = HashMap::new();
        let prepared = self.prepare_group(group, &mut panes);
        if let Err(err) = prepared {
            for pane in panes.values() {
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
            }
            self.opening.retain(|name, _| !group.contains(name));
            self.write_record();
            return Err(err);
        }
        for (name, &pane) in &panes {
            self.started(name, pane);
        }
        die_at("recorded");
        // The one step that cannot fail: the gates opened.
        for &pane in panes.values() {
            // Its pane closed: the task ends, as one that failed.
            if let Err(err) = self.open_gate(pane) {
                say(&format!("FAIL  {err}"));
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
            }
        }
        Ok(())
    }

    /// Opens `group`'s panes at their gates (into `panes`, as each
    /// opens) and connects its pipes, every source and gate read before
    /// it returns: nothing told to the scheduler.
    fn prepare_group(
        &mut self,
        group: &[String],
        panes: &mut HashMap<String, u32>,
    ) -> Result<(), String> {
        for name in group {
            let pane = self.open(name, true)?;
            panes.insert(name.clone(), pane);
        }
        // Each at its gate first: its terminal echoes nothing from then
        // on, so what it is given is not in its output.
        for &pane in panes.values() {
            imux_kernel::stream::Streams::wait_for(&mut self.session, pane, &["gate"], CALL)?;
        }
        // The pipes join them to the tasks running already too (the rest
        // of a group one of which is tried again).
        let mut ends = panes.clone();
        for (name, state) in self.scheduler.states() {
            if let State::Running { pane, .. } = state {
                ends.entry(name.clone()).or_insert(*pane);
            }
        }
        let pipes: Vec<crate::Pipe> = self
            .scheduler
            .plan()
            .pipes
            .iter()
            .filter(|pipe| {
                [pipe.from.task(), pipe.to.task()]
                    .into_iter()
                    .flatten()
                    .any(|task| group.iter().any(|name| name == task))
            })
            .cloned()
            .collect();
        let states = self.scheduler.states();
        let plumbing = by_name(&mut self.session, &mut self.target, |target| {
            let mut plumbing = plumbing::Plumbing::default();
            plumbing
                .connect(&self.imux, target, &pipes, &ends, states, &self.kept)
                .map(|()| plumbing)
        })?;
        self.plumbing.push(plumbing);
        // Every gate waited at, every source read, before any opens.
        let mut sources: HashMap<u32, Vec<String>> = HashMap::new();
        for pipe in &pipes {
            if let crate::End::Task { task, stream } = &pipe.from
                && let Some(&pane) = panes.get(task)
            {
                sources.entry(pane).or_default().push(stream.clone());
            }
        }
        for &pane in panes.values() {
            let mut wanted: Vec<&str> = sources
                .get(&pane)
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect();
            wanted.push("gate");
            imux_kernel::stream::Streams::wait_for(&mut self.session, pane, &wanted, CALL)?;
        }
        Ok(())
    }

    /// Whether task `name` has pipes into or out of it.
    fn piped(&self, name: &str) -> bool {
        self.scheduler
            .plan()
            .pipes
            .iter()
            .any(|pipe| pipe.from.task() == Some(name) || pipe.to.task() == Some(name))
    }

    /// Asks a person whether task `name` may start, in a pane of its own.
    fn ask(&mut self, name: &str) -> Result<(), String> {
        let question = self.scheduler.plan().tasks[name]
            .approve
            .clone()
            .unwrap_or_default();
        let opened = self.open_beside(
            &json!({ "kind": "feed", "name": approval(name), "beside": self.first }),
        )?;
        let pane = opened["pane"]
            .as_u64()
            .and_then(|pane| u32::try_from(pane).ok())
            .ok_or("pane.open gave no pane")?;
        let text = format!(
            "\x1b[1mApprove task {name}?\x1b[0m\r\n\r\n  {question}\r\n\r\n  \x1b[7m y \x1b[0m yes, start it   \x1b[7m n \x1b[0m no, fail it\r\n"
        );
        // A question no one can read is not asked: its pane goes.
        let imux = self.imux.clone();
        let fed = by_name(&mut self.session, &mut self.target, |target| {
            imux_kernel::stream::Streams::new(&imux, target).send(pane, "feed", text.as_bytes())
        });
        if let Err(err) = fed {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
            return Err(err);
        }
        let _ = self.session.call("pane.focus", json!({ "pane": pane }));
        if !self.scheduler.approving(name, pane) {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
            return Err(format!("task {name} is no longer waiting"));
        }
        self.write_record();
        say(&format!("ask   {name}: {question} (y/n in pane {pane})"));
        publish(
            &mut self.session,
            &self.id,
            name,
            TaskState::Approving,
            &json!({ "pane": pane }),
        );
        Ok(())
    }

    /// A key in pane `pane`: an approval's answer, if it asks one.
    fn answer(&mut self, pane: u32, key: &str) {
        let yes = match key {
            "y" | "Y" => true,
            "n" | "N" => false,
            _ => return,
        };
        if self.scheduler.asked_in(pane).is_some() {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
            self.decided(pane, yes);
        }
    }

    /// The person answered the task asked about in pane `pane` (`yes`, or
    /// no: a pane closed unanswered is a no, never a run left waiting).
    fn decided(&mut self, pane: u32, yes: bool) {
        let Some(name) = self.scheduler.asked_in(pane) else {
            return;
        };
        if yes {
            if self.scheduler.approved(&name) {
                say(&format!("ok    {name}: approved"));
            }
        } else if let Some(skipped) = self.scheduler.refused(&name) {
            say(&format!("FAIL  {name}: refused"));
            self.scheduler.failed_for(&name, "refused");
            publish(
                &mut self.session,
                &self.id,
                &name,
                TaskState::Failed,
                &json!({ "why": "refused" }),
            );
            for skip in skipped {
                say(&format!("skip  {skip}: needs {name}"));
                publish(
                    &mut self.session,
                    &self.id,
                    &skip,
                    TaskState::Skipped,
                    &json!({}),
                );
            }
        }
    }

    /// Task in pane `pane` ended as its pane closed (closed by someone, or
    /// past its timeout): no code, and no pane left to keep.
    fn closed(&mut self, pane: u32) {
        self.ended_by(pane, None, None, false);
    }

    /// Says that `tasks` are skipped, as they need `failed`.
    fn skipped(&mut self, tasks: &[String], failed: &str) {
        for skip in tasks {
            say(&format!("skip  {skip}: needs {failed}"));
            publish(
                &mut self.session,
                &self.id,
                skip,
                TaskState::Skipped,
                &json!({}),
            );
        }
    }

    /// Task in pane `pane` ended with `code`, or killed by `signal` (its
    /// name, as the session says it): a signal's end is said as one, its
    /// code no code of the task's own. `open`: its pane is still there,
    /// kept when the plan keeps them; one closed is never kept (nor
    /// recorded as kept, a gate nobody could open).
    fn ended_by(&mut self, pane: u32, code: Option<u32>, signal: Option<&str>, open: bool) {
        let how = signal.map_or_else(
            || {
                format!(
                    "exit {}",
                    code.map_or_else(|| "?".to_owned(), |code| code.to_string())
                )
            },
            |signal| format!("killed ({signal})"),
        );
        let code = if signal.is_some() { None } else { code };
        let timed_out = self
            .scheduler
            .task_in(pane)
            .and_then(|name| self.clocks.get(&name))
            .is_some_and(|(_, interrupted)| interrupted.is_some());
        let Some((name, ended)) = self.scheduler.ended(pane, code, timed_out) else {
            return;
        };
        // A finished task's pane, kept: closed first when room is short.
        if open && self.scheduler.plan().settings.keep && !matches!(ended, Ended::Retry(_)) {
            self.finished.push_back(pane);
            self.kept_panes.insert(name.clone(), pane);
        }
        self.write_record();
        let (started, interrupted) = self.clocks.remove(&name).unwrap_or((Instant::now(), None));
        let took = started.elapsed();
        self.took.insert(name.clone(), took);
        let timed_out = if self.stopping {
            ", stopped"
        } else if interrupted.is_some() {
            ", timed out"
        } else {
            ""
        };
        match ended {
            Ended::Done => {
                say(&format!("done  {name} in {:.1}s", took.as_secs_f32()));
                publish(
                    &mut self.session,
                    &self.id,
                    &name,
                    TaskState::Done,
                    &json!({ "pane": pane }),
                );
            }
            Ended::Retry(attempt) => {
                say(&format!(
                    "FAIL  {name}: {how}{timed_out}; trying again ({attempt})"
                ));
                publish(
                    &mut self.session,
                    &self.id,
                    &name,
                    TaskState::Retrying,
                    &json!({ "pane": pane, "code": code, "attempt": attempt }),
                );
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
                // Started again by the loop, as any task ready is: its
                // pipes connected again.
            }
            Ended::Failed(skipped) => {
                say(&format!("FAIL  {name}: {how}{timed_out}"));
                self.scheduler
                    .failed_for(&name, &format!("{how}{timed_out}"));
                let mut told = json!({ "pane": pane, "code": code });
                if signal.is_some() {
                    told["why"] = Value::from(how.as_str());
                }
                publish(&mut self.session, &self.id, &name, TaskState::Failed, &told);
                self.skipped(&skipped, &name);
            }
        }
    }

    /// Whether a signal to end came, not acted on yet.
    fn told(&self) -> bool {
        self.told_to_stop
            .as_ref()
            .is_some_and(|told| told.load(Ordering::Relaxed))
    }

    /// Told to end (Ctrl+C): every running task interrupted, its pane
    /// closed a grace later if it has not ended ([`Self::clocks`]), and
    /// nothing asked any more. Told again: their panes closed now.
    fn stop_if_told(&mut self) {
        if !self
            .told_to_stop
            .as_ref()
            .is_some_and(|told| told.swap(false, Ordering::Relaxed))
        {
            return;
        }
        let again = std::mem::replace(&mut self.stopping, true);
        let mut running = Vec::new();
        let mut asked = Vec::new();
        for (name, state) in self.scheduler.states() {
            match state {
                State::Running { pane, .. } => running.push((name.clone(), *pane)),
                State::Approving { pane } => asked.push(*pane),
                _ => {}
            }
        }
        for pane in asked {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
        }
        if !again {
            say("stop  the running tasks are interrupted; Ctrl+C again closes their panes");
        }
        for (name, pane) in running {
            // However many tries it has left.
            self.scheduler.stopped_by_hand(pane);
            if again {
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
                self.closed(pane);
                continue;
            }
            if let Some((_, interrupted)) = self.clocks.get_mut(&name) {
                interrupted.get_or_insert_with(Instant::now);
            }
            let _ = self
                .session
                .call("pane.keys", json!({ "pane": pane, "keys": ["Ctrl+c"] }));
        }
    }

    /// Interrupts tasks past their timeout, and closes the panes of
    /// those that did not end after it.
    fn clocks(&mut self) {
        let now = Instant::now();
        let mut interrupt = Vec::new();
        let mut close = Vec::new();
        for (name, (started, interrupted)) in &mut self.clocks {
            let limit = self.scheduler.plan().tasks[name]
                .time_limit()
                .ok()
                .flatten();
            // Told to stop, each was interrupted: closed after the same
            // grace, whether it had a limit or not.
            let Some(limit) = limit.or(self.stopping.then_some(Duration::MAX)) else {
                continue;
            };
            let Some(State::Running { pane, .. }) = self.scheduler.states().get(name) else {
                continue;
            };
            match interrupted {
                None if now.duration_since(*started) >= limit => {
                    *interrupted = Some(now);
                    interrupt.push((name.clone(), *pane));
                }
                Some(at) if now.duration_since(*at) >= GRACE => close.push(*pane),
                _ => {}
            }
        }
        for (name, pane) in interrupt {
            say(&format!("time  {name}: past its timeout, interrupted"));
            let _ = self
                .session
                .call("pane.keys", json!({ "pane": pane, "keys": ["Ctrl+c"] }));
        }
        for pane in close {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
            self.closed(pane);
        }
    }

    /// Runs the plan to its end: whether every task succeeded.
    /// Tells of the run and its graph, for whoever keeps history
    /// (imux store): its tasks, what each needs, its pipes.
    fn announce(&mut self) {
        let plan = self.scheduler.plan();
        let tasks: Vec<Value> = plan
            .tasks
            .iter()
            .map(|(name, task)| json!({ "task": name, "run": task.run, "needs": task.needs, "node": task.node }))
            .collect();
        let pipes: Vec<Value> = plan
            .pipes
            .iter()
            .map(|pipe| {
                // Each end as read: the store takes the task from here,
                // never by reading the text again.
                let end = |end: &crate::End| json!({ "task": end.task(), "text": end.to_string() });
                json!({ "from": end(&pipe.from), "to": end(&pipe.to) })
            })
            .collect();
        let _ = self.session.publish(
            "dag.run",
            json!({ "run": self.id, "plan": self.title, "state": "running", "tasks": tasks, "pipes": pipes }),
        );
    }

    /// Runs the plan, its end told whatever it comes to: done, failed,
    /// or the session gone; never left `running`.
    fn run(&mut self) -> Result<bool, String> {
        let result = self.run_tasks();
        let succeeded = matches!(result, Ok(true));
        // Every task yet to start, on any way out (a layout refused, the
        // session gone): skipped, said, never left waiting in the
        // history.
        let left: Vec<String> = self
            .scheduler
            .states()
            .iter()
            .filter(|(_, state)| state.pending())
            .map(|(name, _)| name.clone())
            .collect();
        for name in left {
            publish(
                &mut self.session,
                &self.id,
                &name,
                TaskState::Skipped,
                &json!({ "why": "the run ended" }),
            );
        }
        let _ = self.session.publish(
            "dag.run",
            json!({
                "run": self.id,
                "plan": self.title,
                "state": if succeeded { "done" } else { "failed" },
            }),
        );
        result
    }

    /// Starts `group` (one task or tasks joined by pipes), or asks for
    /// its approvals: a task that cannot start fails, its dependents
    /// skipped, and the plan runs on; only the session gone ends it.
    fn launch(&mut self, name: &str, group: &[String]) -> Result<(), String> {
        let asking: Vec<String> = group
            .iter()
            .filter(|member| self.scheduler.needs_approval(member))
            .cloned()
            .collect();
        let started = if !asking.is_empty() {
            asking.iter().try_for_each(|member| self.ask(member))
        } else if group.len() == 1 && !self.piped(name) {
            self.start(name).map(drop)
        } else {
            self.start_group(group)
        };
        let Err(err) = started else {
            return Ok(());
        };
        if self.session.gone() {
            return Err(err);
        }
        if self.told() {
            return Ok(());
        }
        if let Some(refused) = self.refused.take() {
            return Err(refused);
        }
        for member in group {
            // A member asked about already: its question is withdrawn,
            // so no answer comes for a task that failed.
            if let Some(State::Approving { pane }) = self.scheduler.states().get(member) {
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
            }
            say(&format!("FAIL  {member}: not started: {err}"));
            let skipped = self.scheduler.not_started(member);
            self.scheduler
                .failed_for(member, &format!("not started: {err}"));
            publish(
                &mut self.session,
                &self.id,
                member,
                TaskState::Failed,
                &json!({ "why": err, "skipped": skipped }),
            );
            self.skipped(&skipped, member);
        }
        Ok(())
    }

    fn run_tasks(&mut self) -> Result<bool, String> {
        self.announce();
        if let Some(line) = self.scheduler.plan().settings.workspace_line()? {
            self.session.call("command.run", json!({ "line": line }))?;
        }
        loop {
            self.stop_if_told();
            if self.stopping && self.scheduler.running() == 0 {
                // What the tasks wrote as they ended still arrives.
                self.drain();
                return Err("stopped".to_owned());
            }
            // One group at a time, what is ready read again after each:
            // one that fails to start may stop the plan, or free room.
            for _ in 0..self.scheduler.states().len() {
                if self.stopping || self.told() {
                    break;
                }
                let Some(group) = self.scheduler.ready().into_iter().next() else {
                    break;
                };
                let Some(name) = group.first().cloned() else {
                    break;
                };
                self.launch(&name, &group)?;
            }
            if !self.stopping && self.scheduler.over() {
                for (name, asked) in self.scheduler.take_left() {
                    if let Some(pane) = asked {
                        let _ = self.session.call("pane.close", json!({ "pane": pane }));
                    }
                    say(&format!("skip  {name}: the plan is over"));
                    publish(
                        &mut self.session,
                        &self.id,
                        &name,
                        TaskState::Skipped,
                        &json!({}),
                    );
                }
                break;
            }
            match self.session.event(TICK) {
                Some((topic, data)) if topic == "pane.exited" => {
                    let pane = data["pane"]
                        .as_u64()
                        .and_then(|pane| u32::try_from(pane).ok());
                    let code = data["code"]
                        .as_u64()
                        .and_then(|code| u32::try_from(code).ok());
                    if let Some(pane) = pane {
                        // Killed by a signal, when the session says so.
                        self.ended_by(pane, code, data["signal"].as_str(), true);
                    }
                }
                // A task's pane closed before its program was heard to end.
                Some((topic, data)) if topic == "pane.closed" => {
                    // Whatever task owns the pane: a running one ended, one
                    // asked about refused.
                    if let Some(pane) = data["pane"]
                        .as_u64()
                        .and_then(|pane| u32::try_from(pane).ok())
                    {
                        if self.scheduler.task_in(pane).is_some() {
                            // Closed by someone (a timeout's own close was
                            // heard before, by [`Self::clocks`]): stopped,
                            // never tried again.
                            self.scheduler.stopped_by_hand(pane);
                            self.closed(pane);
                        } else if !self.stopping {
                            // Told to stop, this closed it: nobody refused,
                            // the task is skipped with the rest.
                            self.decided(pane, false);
                        }
                        // A finished task's kept pane closed while the run
                        // runs: kept no more, its record told (the lock
                        // held, [`kept_pane_closed`] leaves it alone).
                        if self.kept_panes.values().any(|kept| *kept == pane) {
                            self.kept_panes.retain(|_, kept| *kept != pane);
                            self.finished.retain(|kept| *kept != pane);
                            self.write_record();
                        }
                    }
                }
                // Renamed: the run's streams are reached by the new name.
                Some((topic, data)) if topic == RENAMED => {
                    if let Some(name) = renamed_to(&data) {
                        self.target = Some(name);
                    }
                }
                Some((topic, data)) if topic == "pane.key" => {
                    if let (Some(pane), Some(key)) = (
                        data["pane"]
                            .as_u64()
                            .and_then(|pane| u32::try_from(pane).ok()),
                        data["key"].as_str(),
                    ) {
                        self.answer(pane, key);
                    }
                }
                Some(_) => {}
                None => {
                    if self.session.gone() {
                        return Err("the session went".to_owned());
                    }
                }
            }
            self.clocks();
            // Pipes drained close as their sources' runs end: a source
            // tried again leaves its target to its next run's pipes.
            for plumbing in &self.plumbing {
                plumbing.settle(self.scheduler.states());
            }
        }
        self.drain();
        self.outcome()
    }

    /// Whether the plan went well, every task's run over: not when what a
    /// pipe carried to a file was lost.
    fn outcome(&self) -> Result<bool, String> {
        match self.kept.lost() {
            Some(why) if self.scheduler.succeeded() => Err(why),
            why => {
                if let Some(why) = why {
                    say(&format!("FAIL  {why}"));
                }
                Ok(self.scheduler.succeeded())
            }
        }
    }

    /// What the pipes carry arrives before the run is over.
    fn drain(&mut self) {
        for plumbing in &mut self.plumbing {
            plumbing.finish(GRACE, self.scheduler.states());
        }
    }

    /// The run's end, a line a task.
    fn summary(&self) {
        say("");
        for (name, state) in self.scheduler.states() {
            let took = self
                .took
                .get(name)
                .map(|took| format!(" {:.1}s", took.as_secs_f32()))
                .unwrap_or_default();
            let state = ending(state, self.scheduler.why_failed(name));
            say(&format!("{name:<20} {state}{took}"));
        }
    }
}

/// How a task ended, as the run's summary says it: a task failed for
/// good with the reason its FAIL line gave (`killed (Killed)`,
/// `exit 1, timed out`, `refused`), its code when none was told.
fn ending(state: &State, why: Option<&str>) -> String {
    match state {
        State::Done => "done".to_owned(),
        State::Failed(code) => match (why, code) {
            (Some(why), _) => format!("failed ({why})"),
            (None, Some(code)) => format!("failed (exit {code})"),
            (None, None) => "failed (exit ?)".to_owned(),
        },
        State::Skipped => "skipped".to_owned(),
        State::Waiting => "never started".to_owned(),
        State::Approving { .. } => "never approved".to_owned(),
        State::Running { .. } => "still running".to_owned(),
        State::Retrying { .. } => "never tried again".to_owned(),
    }
}

/// Runs `plan` in session `target`: whether every task succeeded.
fn run_plan(plan: Plan, title: &str, imux: &Path, target: Option<&str>) -> Result<bool, String> {
    run_plan_recorded(plan, title, imux, target, None)
}

/// Whether this program was started ignoring a hangup, as `nohup` starts
/// one: false where the system does not tell (all but Linux).
#[cfg(unix)]
fn hangup_ignored() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let mask = status
                .lines()
                .find_map(|line| line.strip_prefix("SigIgn:"))?;
            u64::from_str_radix(mask.trim(), 16).ok()
        })
        .is_some_and(|ignored| ignored & (1 << (signal_hook::consts::SIGHUP - 1)) != 0)
}

/// Set each time this program is told to end (Ctrl+C, a hangup, a
/// `SIGTERM`).
fn told_to_stop() -> Result<Arc<AtomicBool>, String> {
    let told = Arc::new(AtomicBool::new(false));
    let signals = [
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
        #[cfg(unix)]
        signal_hook::consts::SIGHUP,
    ];
    for signal in signals {
        // Ignored from the start, it stays so: `nohup imux dag` outlives
        // its terminal.
        #[cfg(unix)]
        if signal == signal_hook::consts::SIGHUP && hangup_ignored() {
            continue;
        }
        // The fleet's sources too, asked for a task on a node.
        for flag in [&told, &*imux_fleet::ENDING] {
            signal_hook::flag::register(signal, Arc::clone(flag))
                .map_err(|err| format!("signal {signal}: {err}"))?;
        }
    }
    Ok(told)
}

/// Runs `plan` as [`run_plan`] does, its record kept among `records`
/// while it runs, when given.
fn run_plan_recorded(
    plan: Plan,
    title: &str,
    imux: &Path,
    target: Option<&str>,
    records: Option<&Runs>,
) -> Result<bool, String> {
    // Served, it ends with the session or by its extension; run from a
    // terminal, by whoever is at it.
    let (told_to_stop, mut session) = if records.is_some() {
        (None, Session::join(imux, target, "dag", &TOPICS)?)
    } else {
        let session = Session::join_apart(imux, target, "dag", &TOPICS)?;
        (Some(told_to_stop()?), session)
    };
    let began = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    // Its id claimed (its lock made new), never one another run of a
    // plan of the same name, begun the same millisecond, has: a run
    // kept no record (`imux dag PLAN`) claims its id the same way.
    let claims = records
        .cloned()
        .or_else(|| session_id(&mut session).and_then(|id| Runs::here(&id)))
        .map(|runs| runs.dir());
    let (id, alive) = match &claims {
        Some(dir) => claim_id(dir, &format!("{title}-{began}")),
        None => (format!("{title}-{began}-{}", std::process::id()), None),
    };
    let record = records.map(|runs| runs.slot(&id));
    let mut run = Run {
        id,
        title: title.to_owned(),
        scheduler: Scheduler::new(plan),
        session,
        told_to_stop,
        stopping: false,
        first: None,
        clocks: HashMap::new(),
        took: BTreeMap::new(),
        imux: imux.to_path_buf(),
        target: target.map(str::to_owned),
        plumbing: Vec::new(),
        kept: plumbing::Kept::default(),
        refused: None,
        finished: std::collections::VecDeque::new(),
        kept_panes: BTreeMap::new(),
        fleet: None,
        over: false,
        record,
        opening: BTreeMap::new(),
    };
    run.write_record();
    let result = run.run();
    // The session gone mid-run (it crashed, or was killed): its record is
    // kept, its lock let go, for the dag extension of the session brought
    // back from its layout to end the run with ([`finish_left`]); the
    // session ended on purpose forgets it.
    let cut_off = result.is_err() && gone_within(&mut run.session, GONE);
    // Over: its record kept while it keeps panes, as over, for the dag
    // extension of a session brought back to close them by.
    if let Some(record) = run.record.clone().filter(|_| !cut_off) {
        if run.kept_panes.is_empty() {
            forget_record(&record);
        } else {
            run.over = true;
            run.write_record();
        }
    }
    if let (Some(dir), Some(_)) = (&claims, &alive) {
        let _ = std::fs::remove_file(dir.join(format!("{}.lock", run.id)));
    }
    drop(alive);
    run.summary();
    result
}

/// `reach` done with the session's name as the run knows it (`target`),
/// and once more with its name now, when that failed and the session was
/// renamed meanwhile: a rename the run has not heard of yet (it comes as
/// an event, `session.renamed`) never fails what it does.
fn by_name<T>(
    session: &mut Session,
    target: &mut Option<String>,
    mut reach: impl FnMut(Option<&str>) -> Result<T, String>,
) -> Result<T, String> {
    match reach(target.as_deref()) {
        Err(err) => match session.name_now() {
            Some(name) if target.as_deref() != Some(name.as_str()) => {
                *target = Some(name);
                reach(target.as_deref())
            }
            _ => Err(err),
        },
        done => done,
    }
}

/// How long a run that failed waits to see whether the session went: a
/// call refused as the session dies comes before its connection is seen
/// to end.
const GONE: Duration = Duration::from_secs(1);

/// Whether `session` went, or goes within `within`.
fn gone_within(session: &mut Session, within: Duration) -> bool {
    let since = Instant::now();
    loop {
        if session.gone() {
            return true;
        }
        if since.elapsed() >= within {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A run's id in runs folder `dir`, `base` when it is free, else
/// `base-2`, `base-3`, …: the first whose lock could be made new, held
/// (locked) while the run runs, so a record whose lock is free is one
/// its run left. No lock when none could be made (the id `base`, as
/// before, its record unlocked).
fn claim_id(dir: &Path, base: &str) -> (String, Option<std::fs::File>) {
    // The session's folder is made as its first run claims an id: none
    // for a session that never runs a plan.
    if imux_kernel::dirs::private_dir(dir).is_err() {
        return (format!("{base}-{}", std::process::id()), None);
    }
    for n in 1..=1000_u32 {
        let id = if n == 1 {
            base.to_owned()
        } else {
            format!("{base}-{n}")
        };
        match imux_kernel::dirs::private_file(
            &dir.join(format!("{id}.lock")),
            imux_kernel::dirs::Private::New,
        ) {
            Ok(lock) => {
                let locked = lock.try_lock().is_ok();
                return (id, locked.then_some(lock));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => break,
        }
    }
    (format!("{base}-{}", std::process::id()), None)
}

/// Why a run left in a record ended.
const ENDED_MID_RUN: &str = "the dag extension ended mid-run";

/// The session's id (`session_id` of `session.metrics`): random, given
/// as it started, kept through renames. None from a build that does not
/// say, or one that is not plainly an id.
fn session_id(session: &mut Session) -> Option<String> {
    let mut metrics = session.call("session.metrics", json!({}));
    // Asked for again while it is slow to answer: busy starting.
    for _ in 0..4 {
        if metrics.is_ok() || session.gone() {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        metrics = session.call("session.metrics", json!({}));
    }
    let metrics = metrics
        .map_err(|err| imux_kernel::complain!("imux dag: which session this is: {err}"))
        .ok()?;
    let id = metrics["session_id"].as_str()?;
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| id.to_owned())
}

/// One session's runs: the records of the served ones, in imux's own
/// database (`dag/runs/ID/RUN.json` in the state folder with no
/// keychain), and in that folder, `dag/runs/ID`, their locks, which only
/// a file can be. By the session's id ([`session_id`]), never its name,
/// which a session before it may have had (its pane numbers, and titles,
/// given again since) and which it may change.
#[derive(Debug, Clone)]
struct Runs {
    place: Place,
    id: String,
}

/// The kind of text a run's record is kept as, named `ID/RUN`.
const RECORDS: &str = "dag";

impl Runs {
    /// Session `id`'s, on this machine.
    fn here(id: &str) -> Option<Self> {
        Some(Self::of(&Place::here()?, id))
    }

    fn of(place: &Place, id: &str) -> Self {
        Self {
            place: place.clone(),
            id: id.to_owned(),
        }
    }

    /// The folder of their locks. Made only as a run claims its id there
    /// ([`claim_id`]).
    fn dir(&self) -> PathBuf {
        self.place.folder().join(RUNS).join(&self.id)
    }

    /// Where run `run`'s record is kept.
    fn slot(&self, run: &str) -> Slot {
        let name = format!("{}/{run}", self.id);
        let file = format!("{RUNS}/{name}.json");
        self.place.slot(RECORDS, &name, &file)
    }

    /// The runs a record is kept of: those in the database, and those in
    /// files (an older imux's, or with no keychain).
    fn recorded(&self) -> Result<BTreeSet<String>, String> {
        let mut runs: BTreeSet<String> = self
            .place
            .names(RECORDS)?
            .into_iter()
            .filter_map(|(name, _)| {
                Some(name.strip_prefix(&self.id)?.strip_prefix('/')?.to_owned())
            })
            .collect();
        for path in files_in(&self.dir(), "json") {
            runs.extend(
                path.file_stem()
                    .and_then(|run| run.to_str())
                    .map(str::to_owned),
            );
        }
        Ok(runs)
    }

    /// Whether run `run`'s lock is held: it still runs.
    fn held(&self, run: &str) -> bool {
        lock_file_held(&self.dir().join(format!("{run}.lock")))
    }

    /// Whether any run still runs.
    fn any_held(&self) -> bool {
        files_in(&self.dir(), "lock")
            .iter()
            .any(|lock| lock_file_held(lock))
    }

    /// Every record deleted, and the folder with its locks. A record an
    /// older imux left there, moved to the database since (`.moved`), is
    /// the person's to delete: the folder stays with it.
    fn forget(&self) -> Result<(), String> {
        for run in self.recorded()? {
            self.slot(&run).forget()?;
        }
        let dir = self.dir();
        // A folder of this user's, never a link followed.
        if !std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
            return Ok(());
        }
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "moved") {
                let _ = std::fs::remove_file(path);
            }
        }
        let _ = std::fs::remove_dir(&dir);
        Ok(())
    }
}

/// The records and locks of session `id`'s runs deleted: the session
/// ended on purpose, or its layout was forgotten. Nothing is while one of
/// them still runs.
pub fn forget_runs(place: &Place, id: &str) -> Result<(), String> {
    let runs = Runs::of(place, id);
    if runs.any_held() {
        return Ok(());
    }
    runs.forget()
}

/// The files in `dir` with extension `ext`.
fn files_in(dir: &Path, ext: &str) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some(ext))
        .collect()
}

/// The folder in the state folder every session's runs folder is in.
const RUNS: &str = "dag/runs";

/// How long a session's runs are kept untouched, their locks
/// not held, before a dag extension of another session removes it: the
/// session it was kept for is gone (killed, or ended by a crash and
/// started afresh), or has run no plan since. Never one a saved layout
/// names, or a live session's ([`imux_kernel::kept::may_forget`]): that
/// session brought back comes back to it, however old.
const KEPT_FOR: Duration = Duration::from_hours(7 * 24);

/// Forgets the runs of each session but `own`, this one's, whose records
/// and folder were not touched in [`KEPT_FOR`], none of whose runs still
/// runs, and whose records may go ([`imux_kernel::kept::may_forget`]).
fn sweep_runs(place: &Place, own: &str) {
    // The last a record of each session was written; asked of a keychain
    // that is locked: another time.
    let Ok(names) = place.names(RECORDS) else {
        return;
    };
    let mut written = BTreeMap::<String, u64>::new();
    for (name, at_ms) in names {
        if let Some((id, _)) = name.split_once('/') {
            let last = written.entry(id.to_owned()).or_default();
            *last = at_ms.max(*last);
        }
    }
    let state = place.folder();
    for entry in std::fs::read_dir(state.join(RUNS))
        .into_iter()
        .flatten()
        .flatten()
    {
        // A folder of this user's, never a link followed.
        let is_dir = std::fs::symlink_metadata(entry.path()).is_ok_and(|meta| meta.is_dir());
        if let Some(id) = entry.file_name().to_str().filter(|_| is_dir) {
            written.entry(id.to_owned()).or_default();
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    for (id, at_ms) in written {
        let runs = Runs::of(place, &id);
        let dir = runs.dir();
        if id != own
            && now.saturating_sub(Duration::from_millis(at_ms)) >= KEPT_FOR
            && (!dir.exists() || untouched_for(&dir, KEPT_FOR))
            && imux_kernel::kept::may_forget(state, &id, false)
            && !runs.any_held()
        {
            let _ = runs.forget();
        }
    }
}

/// Whether neither folder `dir` nor any file in it was changed in `age`.
fn untouched_for(dir: &Path, age: Duration) -> bool {
    let old = |path: &Path| {
        std::fs::symlink_metadata(path)
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|since| since >= age))
    };
    old(dir)
        && std::fs::read_dir(dir).is_ok_and(|files| files.flatten().all(|file| old(&file.path())))
}

/// The runs a dag extension before this one left unfinished (killed, it
/// wrote no end): each task it left running stopped, its pane closed
/// when it is still that task's and still running; each such task, and
/// the run, told failed. A task it was opening is ended too: its pane,
/// when the record names it (waiting at its gate, or let run), else
/// (killed before the session's answer came) the pane named for it that
/// still waits at its gate, which no run still running names. What is
/// said of them.
fn finish_left(session: &mut Session, runs: &Runs) -> Vec<String> {
    let recorded = match runs.recorded() {
        Ok(recorded) => recorded,
        // Left for the next dag extension, their locks with them.
        Err(why) => return vec![format!("dag: the runs left could not be read: {why}")],
    };
    let mut said = Vec::new();
    remove_bare_locks(&runs.dir(), &recorded);
    // Not known, they are never taken for gone: the runs are left for the
    // next dag extension.
    let panes = match session.call("pane.list", json!({})) {
        Ok(panes) => panes,
        Err(why) => return vec![format!("dag: the runs left are not ended: {why}")],
    };
    let listed: Vec<&Value> = panes.as_array().into_iter().flatten().collect();
    let records: Vec<(String, bool)> = recorded
        .into_iter()
        .map(|run| {
            let held = runs.held(&run);
            (run, held)
        })
        .collect();
    // The panes runs still running name: never taken for one left.
    let live: BTreeSet<u64> = records
        .iter()
        .filter(|(_, held)| *held)
        .filter_map(|(run, _)| read_record(&runs.slot(run)))
        .flat_map(|record| record_panes(&record))
        .collect();
    for (name, held) in records {
        if held {
            continue;
        }
        let slot = runs.slot(&name);
        let Some(record) = read_record(&slot) else {
            continue;
        };
        let _ = std::fs::remove_file(runs.dir().join(format!("{name}.lock")));
        forget_record(&slot);
        let (Some(run), Some(plan)) = (record["run"].as_str(), record["plan"].as_str()) else {
            continue;
        };
        // Its kept panes: those brought back at their gate closed, those
        // showing their task's end (this extension alone came anew) kept,
        // the record with them, as over.
        let showing = close_kept_at_gate(session, &record, &listed);
        if !showing.is_empty() {
            keep_record(
                &slot,
                &json!({ "run": run, "plan": plan, "kept": showing, "over": true }),
            );
        }
        if record["over"] == true {
            continue;
        }
        // Its questions: no one is left to hear their answers.
        for (title, pane) in record["asking"].as_object().into_iter().flatten() {
            if listed
                .iter()
                .any(|listed| listed["pane"] == *pane && listed["title"] == title.as_str())
            {
                let _ = session.call("pane.close", json!({ "pane": pane }));
            }
        }
        let named = record_panes(&record);
        let tasks = record["running"]
            .as_object()
            .into_iter()
            .chain(record["opening"].as_object())
            .flatten();
        for (task, pane) in tasks {
            // Its pane, if it is still the task's (named for it) and its
            // program (or the wrapper at its gate) still runs: never
            // another pane that took its number.
            let still = |listed: &&&Value| {
                listed["title"].as_str() == Some(task.as_str())
                    && listed["status"]["exited"] == false
            };
            let pane = match pane.as_u64() {
                Some(pane) => listed
                    .iter()
                    .filter(still)
                    .any(|listed| listed["pane"].as_u64() == Some(pane))
                    .then_some(pane),
                // Asked for, no answer heard: the one named for it, at
                // its gate still, that no run names.
                None => listed
                    .iter()
                    .filter(still)
                    .filter_map(|listed| listed["pane"].as_u64())
                    .filter(|pane| !live.contains(pane) && !named.contains(pane))
                    .find(|&pane| at_gate(session, pane)),
            };
            if let Some(pane) = pane {
                let _ = session.call("pane.close", json!({ "pane": pane }));
            }
            publish(
                session,
                run,
                task,
                TaskState::Failed,
                &json!({ "pane": pane, "why": ENDED_MID_RUN }),
            );
        }
        let _ = session.publish(
            "dag.run",
            json!({ "run": run, "plan": plan, "state": "failed", "why": ENDED_MID_RUN }),
        );
        said.push(format!("dag: {plan} failed: {ENDED_MID_RUN}"));
    }
    close_forgotten(session, &live);
    said
}

/// Closes the tasks' panes the saved layout brought back that no run
/// still running names (`live`): one whose task had ended, or was tried
/// again, just before the session was killed, its record gone on without
/// it. Nothing would ever open its gate.
fn close_forgotten(session: &mut Session, live: &BTreeSet<u64>) {
    let Ok(panes) = session.call("pane.list", json!({})) else {
        return;
    };
    for listed in panes.as_array().into_iter().flatten() {
        let status = &listed["status"];
        if status["gate_keeper"] == "dag"
            && status["exited"] == false
            && let Some(pane) = listed["pane"].as_u64()
            && !live.contains(&pane)
        {
            let _ = session.call("pane.close", json!({ "pane": pane }));
        }
    }
}

/// The kept panes run record `record` names (`kept`, by task) that are
/// that task's still: each brought back at its gate (its program, the
/// wrapper at the gate, not ended) closed; those showing their task's end
/// returned.
fn close_kept_at_gate(
    session: &mut Session,
    record: &Value,
    listed: &[&Value],
) -> BTreeMap<String, u64> {
    let mut showing = BTreeMap::new();
    let kept = record["kept"].as_object().into_iter().flatten();
    for (task, pane) in kept {
        let Some(pane) = pane.as_u64() else {
            continue;
        };
        let Some(found) = listed.iter().find(|listed| {
            listed["pane"].as_u64() == Some(pane) && listed["title"] == task.as_str()
        }) else {
            continue;
        };
        if found["status"]["exited"] == false {
            let _ = session.call("pane.close", json!({ "pane": pane }));
        } else {
            showing.insert(task.clone(), pane);
        }
    }
    showing
}

/// A kept pane closed (`pane.closed`, pane `pane`): the records of runs
/// over among `runs` let go of it, and each that then keeps no pane
/// removed.
fn kept_pane_closed(runs: &Runs, pane: u64) {
    // No run ever claimed an id here: nothing to ask the database.
    if !runs.dir().exists() {
        return;
    }
    for run in runs.recorded().unwrap_or_default() {
        let slot = runs.slot(&run);
        let Some(mut record) = read_record(&slot) else {
            continue;
        };
        if record["over"] != true || runs.held(&run) {
            continue;
        }
        let Some(kept) = record["kept"].as_object_mut() else {
            continue;
        };
        let before = kept.len();
        kept.retain(|_, kept| kept.as_u64() != Some(pane));
        if kept.is_empty() {
            forget_record(&slot);
        } else if kept.len() != before {
            keep_record(&slot, &record);
        }
    }
}

/// Run record `record` kept in `slot`, whole or not at all.
fn keep_record(slot: &Slot, record: &Value) {
    if let Err(err) = slot.keep(&record.to_string()) {
        imux_kernel::complain!("imux dag: a run's record: {err}");
    }
}

/// The run record in `slot` deleted.
fn forget_record(slot: &Slot) {
    if let Err(err) = slot.forget() {
        imux_kernel::complain!("imux dag: a run's record: {err}");
    }
}

/// The run record in `slot`: nothing in it when it is no record, none
/// when it could not be read (a locked keychain), and is left as it is.
fn read_record(slot: &Slot) -> Option<Value> {
    match slot.read() {
        Ok(text) => Some(
            text.and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default(),
        ),
        Err(err) => {
            imux_kernel::complain!("imux dag: a run's record: {err}");
            None
        }
    }
}

/// Whether lock `lock` is held: the run that claimed it still runs.
fn lock_file_held(lock: &Path) -> bool {
    std::fs::File::open(lock)
        .is_ok_and(|file| matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
}

/// How long a lock is let be after it is made before one not held is
/// taken for one left: a run claims its id by making the lock, then
/// holding it.
const CLAIMING: Duration = Duration::from_secs(60);

/// Removes the locks in `dir` of no run `recorded` and none running:
/// those a run that keeps no record (`imux dag PLAN`, from the command
/// line) left, killed. Its tasks' panes are not closed: no record says
/// which they are, and a pane is never closed on its title alone.
fn remove_bare_locks(dir: &Path, recorded: &BTreeSet<String>) {
    for lock in files_in(dir, "lock") {
        let bare = lock
            .file_stem()
            .and_then(|run| run.to_str())
            .is_none_or(|run| !recorded.contains(run));
        let settled = std::fs::symlink_metadata(&lock)
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|since| since >= CLAIMING));
        if bare && settled && !lock_file_held(&lock) {
            let _ = std::fs::remove_file(&lock);
        }
    }
}

/// The title of the pane asking whether task `name` may start.
fn approval(name: &str) -> String {
    format!("approve {name}")
}

/// The panes run record `record` names: running, being opened, and kept.
fn record_panes(record: &Value) -> Vec<u64> {
    record["running"]
        .as_object()
        .into_iter()
        .chain(record["opening"].as_object())
        .chain(record["kept"].as_object())
        .chain(record["asking"].as_object())
        .flatten()
        .filter_map(|(_, pane)| pane.as_u64())
        .collect()
}

/// Whether pane `pane`'s program waits at its gate still (its wrapper
/// reads the gate).
fn at_gate(session: &mut Session, pane: u64) -> bool {
    session
        .call("pane.streams", json!({ "pane": pane }))
        .is_ok_and(|streams| {
            streams["open"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|open| open["stream"] == "gate")
        })
}

/// What a dag extension does as it starts serving: the runs an earlier
/// one left unfinished ended (the methods are this one's, so that one is
/// gone), other sessions' folders long left removed, and the person told.
/// This session's runs.
fn take_over(session: &mut Session) -> Option<Runs> {
    let own = session_id(session);
    let runs = own.as_deref().and_then(Runs::here);
    if let Some(runs) = &runs {
        sweep_runs(&runs.place, &runs.id);
    }
    let left = runs
        .as_ref()
        .map(|runs| finish_left(session, runs))
        .unwrap_or_default();
    for run in left {
        notice(session, "warn", &run);
    }
    runs
}

/// Posts a notice: what became of a run nobody may be watching.
fn notice(session: &mut Session, level: &str, text: &str) {
    if let Err(err) = session.call("notice.send", json!({ "level": level, "text": text })) {
        imux_kernel::complain!("imux dag: {text}: not posted: {err}");
    }
}

/// Serves the session as an extension: `:dag PLAN` runs a plan, a run at
/// a time on a thread of its own, its outcome a notice.
fn serve(imux: &Path, target: Option<&str>) -> Result<(), String> {
    let mut session = Session::join(imux, target, "dag", &TOPICS)?;
    imux_fleet::end_with_sources()?;
    // The name runs join the session by: its new one once it is renamed.
    let mut target = target.map(str::to_owned);
    session.send(&ToKernel::Provide {
        methods: vec!["command.dag".to_owned()],
        roles: std::collections::BTreeMap::new(),
    })?;
    session.call(
        "command.register",
        json!({ "name": "dag", "help": "runs a plan of tasks: dag PLAN.toml" }),
    )?;
    let records = take_over(&mut session);
    // Each run's outcome, told back here, whose link to the session it is
    // posted by: its level, and what is said.
    let (outcomes, told) = std::sync::mpsc::channel::<(&'static str, String)>();
    loop {
        while let Ok((level, outcome)) = told.try_recv() {
            notice(&mut session, level, &outcome);
        }
        let Some(message) = session.next(Duration::from_secs(1)) else {
            if session.gone() {
                return Err("the session ended".to_owned());
            }
            continue;
        };
        let (id, params) = match message {
            FromKernel::Call { id, params, .. } => (id, params),
            FromKernel::Event { topic, data } if topic == RENAMED => {
                if let Some(name) = renamed_to(&data) {
                    target = Some(name);
                }
                continue;
            }
            FromKernel::Event { topic, data } if topic == "pane.closed" => {
                if let (Some(runs), Some(pane)) = (&records, data["pane"].as_u64()) {
                    kept_pane_closed(runs, pane);
                }
                continue;
            }
            _ => continue,
        };
        let given = imux_kernel::params::text(&params, "args");
        let path = given
            .as_ref()
            .ok()
            .and_then(|args| args.as_deref())
            .unwrap_or_default()
            .trim()
            .to_owned();
        // A plan named from a pane is found from that pane's folder.
        let from = imux_kernel::params::text(&params, "cwd")
            .ok()
            .flatten()
            .map(PathBuf::from);
        let answer = match given
            .map(drop)
            .and_then(|()| {
                if path.is_empty() {
                    Err("dag PLAN.toml: which plan?".to_owned())
                } else {
                    expand(&path)
                }
            })
            .map(|file| match &from {
                Some(from) if file.is_relative() => from.join(file),
                _ => file,
            })
            .and_then(|file| read_plan(&file).map_err(|err| format!("{path}: {err}")))
        {
            Ok(plan) => {
                let (imux, target) = (imux.to_path_buf(), target.clone());
                let records = records.clone();
                let outcomes = outcomes.clone();
                let tasks = plan.tasks.len();
                let said = format!("running {path}: {tasks} tasks");
                imux_kernel::process::thread(move || {
                    let title = Path::new(&path).file_stem().map_or_else(
                        || "plan".to_owned(),
                        |stem| stem.to_string_lossy().into_owned(),
                    );
                    let outcome = match run_plan_recorded(
                        plan,
                        &title,
                        &imux,
                        target.as_deref(),
                        records.as_ref(),
                    ) {
                        Ok(true) => ("info", format!("dag: {path} done")),
                        Ok(false) => ("error", format!("dag: {path} FAILED")),
                        Err(err) => ("error", format!("dag: {path}: {err}")),
                    };
                    let _ = outcomes.send(outcome);
                })
                .map(|_| Value::from(said))
            }
            Err(err) => Err(err),
        };
        session.send(&ToKernel::Reply { id, result: answer })?;
    }
}

/// Reads and checks the plan in file `path`, its relative paths taken
/// from its folder ([`Plan::resolve_paths`]): the folder it is named in
/// (a link to a plan is taken as where the link is). A plan that is no
/// file (`/dev/stdin`, `<(…)`, a FIFO) has no folder of its own: its
/// paths are taken from the current folder.
fn read_plan(path: &Path) -> Result<Plan, String> {
    let text = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
    let mut plan = Plan::load(&text)?;
    plan.resolve_paths(&plan_folder(path)?)?;
    Ok(plan)
}

/// The folder a plan read from `path` takes its relative paths from
/// (see [`read_plan`]).
fn plan_folder(path: &Path) -> Result<PathBuf, String> {
    let here = || std::env::current_dir().map_err(|err| err.to_string());
    if !std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
        return here();
    }
    let path = std::path::absolute(path).map_err(|err| err.to_string())?;
    // A here-document is a file with no name, read as `/dev/stdin`.
    let named = path.to_string_lossy();
    let open = named == "/dev/stdin" || named.starts_with("/dev/fd/");
    if open || (named.starts_with("/proc/") && named.contains("/fd/")) {
        return here();
    }
    path.parent().map_or_else(here, |dir| Ok(dir.to_path_buf()))
}

/// `imux dag ARGS` (`args` its words, the first the program's name).
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = Cli::parse_from(args);
    let imux = imux_program(cli.imux.clone());
    let target = cli.session;
    if cli.serve {
        let served = serve(&imux, target.as_deref());
        imux_fleet::stop_sources();
        return match served {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                imux_kernel::complain!("imux dag: {err}");
                ExitCode::FAILURE
            }
        };
    }
    let Some(path) = cli.plan else {
        imux_kernel::complain!("imux dag: a plan, or --serve");
        return ExitCode::FAILURE;
    };
    let plan = match read_plan(&path) {
        Ok(plan) => plan,
        Err(err) => {
            imux_kernel::complain!("imux dag: {}: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };
    if cli.dry_run {
        for (n, level) in plan.levels().unwrap_or_default().iter().enumerate() {
            say(&format!("level {}: {}", n + 1, level.join(", ")));
        }
        return ExitCode::SUCCESS;
    }
    let title = path.file_stem().map_or_else(
        || "plan".to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    match run_plan(plan, &title, &imux, target.as_deref()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            imux_kernel::complain!("imux dag: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn a_plan_that_is_no_file_takes_its_paths_from_the_current_folder() {
        use std::path::Path;
        let folder = |path: &Path| super::plan_folder(path).ok();
        let here = std::env::current_dir().ok();
        assert_eq!(folder(Path::new("/dev/stdin")), here);
        assert_eq!(folder(Path::new("/dev/null")), here);
        let dir = std::env::temp_dir().join(format!("imux-dag-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let made = std::fs::create_dir_all(dir.join("real"))
            .and_then(|()| std::fs::write(dir.join("real/plan.toml"), ""))
            .and_then(|()| {
                std::os::unix::fs::symlink(dir.join("real/plan.toml"), dir.join("link.toml"))
            });
        assert!(made.is_ok(), "{made:?}");
        assert_eq!(folder(&dir.join("real/plan.toml")), Some(dir.join("real")));
        assert_eq!(
            folder(&dir.join("link.toml")),
            Some(dir.clone()),
            "where the link is"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_summary_says_why_a_task_failed() {
        use super::State;
        let failed = State::Failed(None);
        assert_eq!(
            super::ending(&failed, Some("killed (Killed)")),
            "failed (killed (Killed))"
        );
        assert_eq!(super::ending(&failed, Some("refused")), "failed (refused)");
        assert_eq!(
            super::ending(&State::Failed(Some(2)), None),
            "failed (exit 2)"
        );
    }

    #[test]
    fn what_is_said_shows_control_characters_escaped() {
        assert_eq!(
            super::shown("ask  a: ok?\u{1b}]52;c;aGk=\u{7}"),
            "ask  a: ok?\\u{1b}]52;c;aGk=\\u{7}"
        );
        assert_eq!(super::shown("a\tb"), "a\tb");
    }

    #[test]
    fn runs_of_one_plan_begun_together_each_claim_an_id_of_their_own() {
        let dir = std::env::temp_dir().join(format!("imux-dag-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let (first, first_lock) = super::claim_id(&dir, "slow-1765432100000");
        let (second, second_lock) = super::claim_id(&dir, "slow-1765432100000");
        assert_eq!(first, "slow-1765432100000");
        assert_eq!(second, "slow-1765432100000-2");
        assert!(first_lock.is_some() && second_lock.is_some(), "each held");
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// `path`'s modified time set `ago` back.
    fn age(path: &std::path::Path, ago: std::time::Duration) {
        let at = std::time::SystemTime::now() - ago;
        // A file or a folder. Unix sets its time through any handle;
        // Windows only through one opened to write, a folder's with
        // FILE_FLAG_BACKUP_SEMANTICS.
        let mut options = std::fs::OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            options.write(true).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        options.read(true);
        let file = options.open(path).unwrap_or_else(|err| panic!("{err}"));
        assert!(file.set_modified(at).is_ok());
    }

    #[test]
    fn a_run_claims_its_session_s_folder_only_as_it_runs() {
        let home = std::env::temp_dir().join(format!("imux-dag-lazy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let dir = home.join("session");
        assert!(!dir.exists(), "none before a run");
        let (id, lock) = super::claim_id(&dir, "plan-1");
        assert_eq!(id, "plan-1");
        assert!(lock.is_some() && dir.join("plan-1.lock").is_file());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn other_sessions_folders_long_left_are_removed_held_or_own_ones_kept() {
        let week = std::time::Duration::from_hours(8 * 24);
        let state = std::env::temp_dir().join(format!("imux-dag-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let home = state.join(super::RUNS);
        // A saved layout names session `named`: brought back, it comes
        // back to its runs, however old.
        assert!(std::fs::create_dir_all(&home).is_ok());
        assert!(std::fs::write(state.join("g4.json"), r#"{"id":"named"}"#).is_ok());
        for name in ["old", "own", "held", "new", "named", "moved"] {
            assert!(std::fs::create_dir_all(home.join(name)).is_ok());
            let file = home.join(name).join("r.lock");
            assert!(std::fs::write(&file, "").is_ok());
            if name != "new" {
                age(&file, week);
                age(&home.join(name), week);
            }
        }
        let moved = home.join("moved/r.json.moved");
        assert!(std::fs::write(&moved, "{}").is_ok());
        age(&moved, week);
        age(&home.join("moved"), week);
        let held =
            std::fs::File::open(home.join("held/r.lock")).unwrap_or_else(|err| panic!("{err}"));
        assert!(held.try_lock().is_ok());
        super::sweep_runs(&imux_state::Place::files(&state), "own");
        assert!(!home.join("old").exists(), "untouched a week, no lock held");
        assert!(!home.join("moved/r.lock").exists() && moved.exists());
        assert!(home.join("own").exists(), "this session's");
        assert!(home.join("held").exists(), "a run still runs");
        assert!(home.join("new").exists(), "touched lately");
        assert!(home.join("named").exists(), "a saved layout names it");
        drop(held);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn records_are_of_their_own_session_and_an_older_one_s_file_moves_in() {
        use imux_kernel::keychain::Keychain;
        let state = std::env::temp_dir().join(format!("imux-dag-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let place = imux_state::Place::of(&state, |state| {
            Some(Keychain::Folder(state.join("keychain")))
        });
        let (ours, theirs) = (
            super::Runs::of(&place, "ab"),
            super::Runs::of(&place, "abc"),
        );
        let record = serde_json::json!({ "run": "p-1", "over": true, "kept": { "t": 4, "u": 5 } });
        super::keep_record(&theirs.slot("p-1"), &record);
        assert!(!theirs.slot("p-1").file().exists(), "in the database");
        assert_eq!(ours.recorded(), Ok([].into()));
        // An older imux's.
        assert!(std::fs::create_dir_all(ours.dir()).is_ok());
        assert!(std::fs::write(ours.dir().join("p-2.json"), record.to_string()).is_ok());
        assert_eq!(ours.recorded(), Ok(["p-2".to_owned()].into()));
        super::kept_pane_closed(&ours, 4);
        assert!(ours.dir().join("p-2.json.moved").exists());
        let left = super::read_record(&ours.slot("p-2")).unwrap_or_default();
        assert_eq!(super::record_panes(&left), [5]);
        super::kept_pane_closed(&ours, 5);
        assert_eq!(ours.recorded(), Ok([].into()), "it keeps no pane");

        // One still running keeps them all.
        let (_, lock) = super::claim_id(&theirs.dir(), "p-1");
        assert!(super::forget_runs(&place, "abc").is_ok());
        assert_eq!(theirs.recorded(), Ok(["p-1".to_owned()].into()));
        drop(lock);
        // A program another test starts holds a copy of it until it runs.
        for _ in 0..500 {
            assert!(super::forget_runs(&place, "abc").is_ok());
            if theirs.recorded() == Ok([].into()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(theirs.recorded() == Ok([].into()) && !theirs.dir().exists());
        imux_state::kept::close();
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn a_lock_a_killed_command_line_run_left_is_removed() {
        let hour = std::time::Duration::from_hours(1);
        let dir = std::env::temp_dir().join(format!("imux-dag-bare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        for name in ["left", "held", "beside", "claiming"] {
            assert!(std::fs::write(dir.join(format!("{name}.lock")), "").is_ok());
            if name != "claiming" {
                age(&dir.join(format!("{name}.lock")), hour);
            }
        }
        let held = std::fs::File::open(dir.join("held.lock")).unwrap_or_else(|err| panic!("{err}"));
        assert!(held.try_lock().is_ok());
        super::remove_bare_locks(&dir, &["beside".to_owned()].into());
        assert!(!dir.join("left.lock").exists(), "left, not held");
        assert!(dir.join("held.lock").exists(), "its run runs");
        assert!(
            dir.join("beside.lock").exists(),
            "a record's, ended with it"
        );
        assert!(dir.join("claiming.lock").exists(), "just made");
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
