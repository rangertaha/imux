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
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use crate::{Ended, Plan, Scheduler, State};
use clap::Parser;
use imux_kernel::{FromKernel, ToKernel};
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
    /// command line, its progress on the bar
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

/// The topics a run hears.
const TOPICS: [&str; 3] = ["pane.exited", "pane.closed", "pane.key"];

/// Tells the session's other services of task `name`'s state.
/// A task's state on `dag.task`, as docs/extensions.md lists them: every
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

/// Says a line of how the run goes.
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// The run: the scheduler, the session, the tasks' panes and clocks.
struct Run {
    /// The run's name, unique: when it began, and the plan's.
    id: String,
    /// The plan's name: its file's.
    title: String,
    scheduler: Scheduler,
    session: Session,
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
}

impl Run {
    /// Opens task `name`'s pane and starts it, the scheduler told: its
    /// pane.
    fn start(&mut self, name: &str) -> Result<u32, String> {
        let pane = self.open(name, false)?;
        self.started(name, pane);
        Ok(pane)
    }

    /// Opens task `name`'s pane (its program waiting at a gate, when
    /// `gated`), the scheduler not yet told: a group's members are all
    /// opened, then all told, so a member that cannot open leaves none
    /// recorded as running.
    fn open(&mut self, name: &str, gated: bool) -> Result<u32, String> {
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
        // On a fleet node: over ssh, in its folder there.
        let command = match &task.node {
            Some(node) => imux_fleet::load_default()?.remote(
                node,
                &["sh".to_owned(), "-c".to_owned(), run],
                task.cwd.as_deref(),
            )?,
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
        let opened = self.session.call(
            "pane.open",
            json!({
                "command": command,
                "cwd": cwd,
                "env": env,
                "hold": keep,
                "beside": self.first,
                "name": name,
                "split": split,
                "gate": gated,
                "no_echo": fed,
            }),
        )?;
        let pane = opened["pane"]
            .as_u64()
            .and_then(|pane| u32::try_from(pane).ok())
            .ok_or("pane.open gave no pane")?;
        if self.first.is_none() {
            self.first = Some(pane);
            // The tasks' panes in a container of their own, laid out: a
            // layout refused ends the run, as a workspace refused does.
            let _ = self
                .session
                .call("command.run", json!({ "line": "split v" }));
            let laid = self
                .scheduler
                .plan()
                .settings
                .layout_line()
                .and_then(|line| self.session.call("command.run", json!({ "line": line })));
            if let Err(err) = laid {
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
                let err = format!("the layout: {err}");
                self.refused = Some(err.clone());
                return Err(err);
            }
        }
        Ok(pane)
    }

    /// Task `name` runs in pane `pane`: the scheduler told, and whoever
    /// listens.
    fn started(&mut self, name: &str, pane: u32) {
        let run = self.scheduler.plan().tasks[name].run.clone();
        self.scheduler.started(name, pane);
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
            return Err(err);
        }
        for (name, &pane) in &panes {
            self.started(name, pane);
        }
        // The one step that cannot fail: the gates opened.
        let streams = imux_kernel::stream::Streams::new(&self.imux, self.target.as_deref());
        for &pane in panes.values() {
            // Its pane closed: the task ends, as one that failed.
            if let Err(err) = streams.open_gate(pane) {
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
        let mut plumbing = plumbing::Plumbing::default();
        let states = self.scheduler.states();
        plumbing.connect(
            &self.imux,
            self.target.as_deref(),
            &pipes,
            &ends,
            states,
            &self.kept,
        )?;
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
        let opened = self.session.call(
            "pane.open",
            json!({ "kind": "feed", "name": format!("approve {name}"), "beside": self.first }),
        )?;
        let pane = opened["pane"]
            .as_u64()
            .and_then(|pane| u32::try_from(pane).ok())
            .ok_or("pane.open gave no pane")?;
        let text = format!(
            "\x1b[1mApprove task {name}?\x1b[0m\r\n\r\n  {question}\r\n\r\n  \x1b[7m y \x1b[0m yes, start it   \x1b[7m n \x1b[0m no, fail it\r\n"
        );
        // A question no one can read is not asked: its pane goes.
        let fed = imux_kernel::stream::Streams::new(&self.imux, self.target.as_deref()).send(
            pane,
            "feed",
            text.as_bytes(),
        );
        if let Err(err) = fed {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
            return Err(err);
        }
        let _ = self.session.call("pane.focus", json!({ "pane": pane }));
        if !self.scheduler.approving(name, pane) {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
            return Err(format!("task {name} is no longer waiting"));
        }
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

    /// Task in pane `pane` ended with `code`.
    fn ended(&mut self, pane: u32, code: Option<u32>) {
        let timed_out = self
            .scheduler
            .task_in(pane)
            .and_then(|name| self.clocks.get(&name))
            .is_some_and(|(_, interrupted)| interrupted.is_some());
        let Some((name, ended)) = self.scheduler.ended(pane, code, timed_out) else {
            return;
        };
        let (started, interrupted) = self.clocks.remove(&name).unwrap_or((Instant::now(), None));
        let took = started.elapsed();
        self.took.insert(name.clone(), took);
        let timed_out = if interrupted.is_some() {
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
                    "FAIL  {name}: exit {}{timed_out}; trying again ({attempt})",
                    code.map_or_else(|| "?".to_owned(), |code| code.to_string())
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
                say(&format!(
                    "FAIL  {name}: exit {}{timed_out}",
                    code.map_or_else(|| "?".to_owned(), |code| code.to_string())
                ));
                publish(
                    &mut self.session,
                    &self.id,
                    &name,
                    TaskState::Failed,
                    &json!({ "pane": pane, "code": code }),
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
            let Some(limit) = limit else {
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
            self.ended(pane, None);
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
            publish(
                &mut self.session,
                &self.id,
                member,
                TaskState::Failed,
                &json!({ "why": err, "skipped": skipped }),
            );
        }
        Ok(())
    }

    fn run_tasks(&mut self) -> Result<bool, String> {
        self.announce();
        if let Some(line) = self.scheduler.plan().settings.workspace_line()? {
            self.session.call("command.run", json!({ "line": line }))?;
        }
        loop {
            // One group at a time, what is ready read again after each:
            // one that fails to start may stop the plan, or free room.
            for _ in 0..self.scheduler.states().len() {
                let Some(group) = self.scheduler.ready().into_iter().next() else {
                    break;
                };
                let Some(name) = group.first().cloned() else {
                    break;
                };
                self.launch(&name, &group)?;
            }
            if self.scheduler.over() {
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
                        self.ended(pane, code);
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
                            self.ended(pane, None);
                        } else {
                            self.decided(pane, false);
                        }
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
        // What the pipes carry arrives before the run is over.
        for plumbing in &mut self.plumbing {
            plumbing.finish(GRACE, self.scheduler.states());
        }
        Ok(self.scheduler.succeeded())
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
            let state = match state {
                State::Done => "done".to_owned(),
                State::Failed(code) => format!(
                    "failed (exit {})",
                    code.map_or_else(|| "?".to_owned(), |code| code.to_string())
                ),
                State::Skipped => "skipped".to_owned(),
                State::Waiting => "never started".to_owned(),
                State::Approving { .. } => "never approved".to_owned(),
                State::Running { .. } => "still running".to_owned(),
                State::Retrying { .. } => "never tried again".to_owned(),
            };
            say(&format!("{name:<20} {state}{took}"));
        }
    }
}

/// Runs `plan` in session `target`: whether every task succeeded.
fn run_plan(plan: Plan, title: &str, imux: &Path, target: Option<&str>) -> Result<bool, String> {
    let session = Session::join(imux, target, "dag", &TOPICS)?;
    let began = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    let mut run = Run {
        id: format!("{title}-{began}"),
        title: title.to_owned(),
        scheduler: Scheduler::new(plan),
        session,
        first: None,
        clocks: HashMap::new(),
        took: BTreeMap::new(),
        imux: imux.to_path_buf(),
        target: target.map(str::to_owned),
        plumbing: Vec::new(),
        kept: plumbing::Kept::default(),
        refused: None,
    };
    let result = run.run();
    run.summary();
    result
}

/// Serves the session as an extension: `:dag PLAN` runs a plan, a run at
/// a time on a thread of its own, its outcome on the bar.
fn serve(imux: &Path, target: Option<&str>) -> Result<(), String> {
    let mut session = Session::join(imux, target, "dag", &TOPICS)?;
    session.send(&ToKernel::Provide {
        methods: vec!["command.dag".to_owned()],
        roles: std::collections::BTreeMap::new(),
    })?;
    session.call(
        "command.register",
        json!({ "name": "dag", "help": "runs a plan of tasks: dag PLAN.toml" }),
    )?;
    session.call("bar.set", json!({ "segment": "dag", "text": "dag: ready" }))?;
    // Each run's outcome, told back here: the bar's segment is this
    // service's, so only it may set it.
    let (outcomes, told) = std::sync::mpsc::channel::<String>();
    loop {
        while let Ok(outcome) = told.try_recv() {
            let _ = session.call("bar.set", json!({ "segment": "dag", "text": outcome }));
        }
        let Some(message) = session.next(Duration::from_secs(1)) else {
            if session.gone() {
                return Err("the session ended".to_owned());
            }
            continue;
        };
        let FromKernel::Call { id, params, .. } = message else {
            continue;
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
            .and_then(|file| std::fs::read_to_string(file).map_err(|err| format!("{path}: {err}")))
            .and_then(|text| Plan::load(&text).map_err(|err| format!("{path}: {err}")))
        {
            Ok(plan) => {
                let (imux, target) = (imux.to_path_buf(), target.map(str::to_owned));
                let outcomes = outcomes.clone();
                let tasks = plan.tasks.len();
                let said = format!("running {path}: {tasks} tasks");
                std::thread::spawn(move || {
                    let title = Path::new(&path).file_stem().map_or_else(
                        || "plan".to_owned(),
                        |stem| stem.to_string_lossy().into_owned(),
                    );
                    let outcome = match run_plan(plan, &title, &imux, target.as_deref()) {
                        Ok(true) => format!("dag: {path} done"),
                        Ok(false) => format!("dag: {path} FAILED"),
                        Err(err) => format!("dag: {err}"),
                    };
                    let _ = outcomes.send(outcome);
                });
                Ok(Value::from(said))
            }
            Err(err) => Err(err),
        };
        session.send(&ToKernel::Reply { id, result: answer })?;
    }
}

/// `imux dag ARGS` (`args` its words, the first the program's name).
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = Cli::parse_from(args);
    let imux = imux_program(cli.imux.clone());
    let target = cli.session.or_else(|| std::env::var("IMUX_SESSION").ok());
    if cli.serve {
        return match serve(&imux, target.as_deref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("imux dag: {err}");
                ExitCode::FAILURE
            }
        };
    }
    let Some(path) = cli.plan else {
        eprintln!("imux dag: a plan, or --serve");
        return ExitCode::FAILURE;
    };
    let plan = match std::fs::read_to_string(&path)
        .map_err(|err| err.to_string())
        .and_then(|text| Plan::load(&text))
    {
        Ok(plan) => plan,
        Err(err) => {
            eprintln!("imux dag: {}: {err}", path.display());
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
            eprintln!("imux dag: {err}");
            ExitCode::FAILURE
        }
    }
}
