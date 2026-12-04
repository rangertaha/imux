//! `imux-dag`: runs a DAG of tasks in an imux session, each task in a
//! pane of its own once the tasks it needs have succeeded.
//!
//! It is a program outside imux: it joins the session's kernel as a
//! service (through `imux service`), opens the tasks' panes, hears their
//! programs end (`pane.exited`), and publishes each task's state as
//! `dag.task` for other services to follow.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

mod plumbing;

use clap::Parser;
use imux_dag::{Ended, Plan, Scheduler, State};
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
    #[arg(long)]
    dry_run: bool,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

/// The session, as a service of its kernel.
struct Session {
    child: Child,
    input: ChildStdin,
    messages: mpsc::Receiver<FromKernel>,
    next: u64,
    /// Events heard while waiting for a reply.
    events: Vec<(String, Value)>,
}

impl Session {
    /// Joins session `target` through `imux service`.
    fn join(imux: &PathBuf, target: Option<&str>, name: &str) -> Result<Self, String> {
        let mut command = Command::new(imux);
        command.arg("service").arg(name);
        if let Some(target) = target {
            command.args(["-t", target]);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|err| format!("{}: {err}", imux.display()))?;
        let input = child.stdin.take().ok_or("no way to the session")?;
        let output = child.stdout.take().ok_or("no way from the session")?;
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            while let Ok(Some(message)) = imux_kernel::wire::read_from_kernel(&mut reader) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        let mut session = Self {
            child,
            input,
            messages,
            next: 0,
            events: Vec::new(),
        };
        match session.messages.recv_timeout(CALL) {
            Ok(FromKernel::Welcome { .. }) => {}
            Ok(other) => return Err(format!("the session said {other:?} first")),
            Err(_) => {
                return Err("the session did not answer: is it running? (imux ls)".to_owned());
            }
        }
        session.send(&ToKernel::Subscribe {
            topics: vec![
                "pane.exited".to_owned(),
                "pane.closed".to_owned(),
                "pane.key".to_owned(),
            ],
        })?;
        Ok(session)
    }

    fn send(&mut self, message: &ToKernel) -> Result<(), String> {
        imux_kernel::wire::write(&mut self.input, message)
            .map_err(|err| format!("the session: {err}"))
    }

    /// Calls `method` and waits for its answer.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        self.send(&ToKernel::Call {
            id,
            method: method.to_owned(),
            params,
        })?;
        let since = Instant::now();
        while since.elapsed() < CALL {
            match self.messages.recv_timeout(CALL) {
                Ok(FromKernel::Reply {
                    id: answered,
                    result,
                }) if answered == id => {
                    return result.map_err(|err| format!("{method}: {err}"));
                }
                Ok(FromKernel::Event { topic, data }) => self.events.push((topic, data)),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        Err(format!("{method}: the session did not answer"))
    }

    /// The next event, waiting at most `wait`.
    fn event(&mut self, wait: Duration) -> Option<(String, Value)> {
        if !self.events.is_empty() {
            return Some(self.events.remove(0));
        }
        let since = Instant::now();
        while let Some(left) = wait.checked_sub(since.elapsed()) {
            match self.messages.recv_timeout(left) {
                Ok(FromKernel::Event { topic, data }) => return Some((topic, data)),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }

    /// Tells the session's other services of task `name`'s state.
    fn publish(&mut self, name: &str, state: &str, extra: &Value) {
        let mut data = json!({ "task": name, "state": state });
        if let (Some(data), Some(extra)) = (data.as_object_mut(), extra.as_object()) {
            data.extend(extra.clone());
        }
        let _ = self.send(&ToKernel::Publish {
            topic: "dag.task".to_owned(),
            data,
        });
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The imux program: the one named, else beside this one, else on PATH.
fn imux_program(named: Option<PathBuf>) -> PathBuf {
    named
        .or_else(|| {
            let here = std::env::current_exe().ok()?;
            let beside = here.with_file_name(format!("imux{}", std::env::consts::EXE_SUFFIX));
            beside.is_file().then_some(beside)
        })
        .unwrap_or_else(|| PathBuf::from("imux"))
}

/// A directory as the plan writes it, `~` its owner's home.
fn expand(path: &str) -> String {
    match (path.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_owned(),
    }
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
    /// The panes asking a person to approve a task, and the task.
    approvals: HashMap<u32, String>,
}

impl Run {
    /// Opens task `name`'s pane and starts it (at a gate, when `gated`):
    /// its pane.
    fn start(&mut self, name: &str, gated: bool) -> Result<u32, String> {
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
            .any(|pipe| pipe.to == format!("{name}.input"));
        let run = task.run.clone();
        let opened = self.session.call(
            "pane.open",
            json!({
                "command": shell(&run),
                "cwd": task.cwd.as_deref().map(expand),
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
            // The tasks' panes in a container of their own, laid out.
            let layout = self.scheduler.plan().settings.layout.clone();
            let _ = self
                .session
                .call("command.run", json!({ "line": "split v" }));
            let _ = self
                .session
                .call("command.run", json!({ "line": format!("layout {layout}") }));
        }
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
        say(&format!("start {name} in pane {pane}{again}: {}", task.run));
        self.session.publish(
            name,
            "running",
            &json!({ "pane": pane, "attempt": attempt }),
        );
        Ok(pane)
    }

    /// Starts `group` (tasks joined by pipes) together: each opened at a
    /// gate, the pipes connected, then every gate opened once its readers
    /// listen, so no output is lost.
    fn start_group(&mut self, group: &[String]) -> Result<(), String> {
        let mut panes = HashMap::new();
        for name in group {
            panes.insert(name.clone(), self.start(name, true)?);
        }
        let pipes: Vec<imux_dag::Pipe> = self
            .scheduler
            .plan()
            .pipes
            .iter()
            .filter(|pipe| {
                let task_of = |end: &str| end.split_once('.').map(|(task, _)| task.to_owned());
                [task_of(&pipe.from), task_of(&pipe.to)]
                    .iter()
                    .flatten()
                    .any(|task| group.contains(task))
            })
            .cloned()
            .collect();
        let mut plumbing = plumbing::Plumbing::default();
        plumbing.connect(&self.imux, self.target.as_deref(), &pipes, &panes)?;
        self.plumbing.push(plumbing);
        // Every gate waited at, every source read, before any opens.
        let mut sources: HashMap<u32, Vec<String>> = HashMap::new();
        for pipe in &pipes {
            if let Some((task, stream)) = pipe.from.split_once('.')
                && let Some(&pane) = panes.get(task)
            {
                sources.entry(pane).or_default().push(stream.to_owned());
            }
        }
        let since = Instant::now();
        for &pane in panes.values() {
            let mut wanted = sources.get(&pane).cloned().unwrap_or_default();
            wanted.push("gate".to_owned());
            loop {
                let open = self.session.call("pane.streams", json!({ "pane": pane }))?;
                let reading: Vec<&str> = open["open"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|stream| stream["stream"].as_str())
                    .collect();
                if wanted
                    .iter()
                    .all(|stream| reading.contains(&stream.as_str()))
                {
                    break;
                }
                if since.elapsed() > CALL {
                    return Err(format!("pane {pane}'s streams were not connected in time"));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        for &pane in panes.values() {
            let mut gate = Command::new(&self.imux);
            gate.arg("stream").arg("--send");
            if let Some(target) = &self.target {
                gate.args(["-t", target]);
            }
            let mut gate = gate
                .args(["-p", &pane.to_string(), "gate"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .map_err(|err| format!("{}: {err}", self.imux.display()))?;
            if let Some(mut stdin) = gate.stdin.take() {
                let _ = stdin.write_all(b"go\n");
            }
            let _ = gate.wait();
        }
        Ok(())
    }

    /// Whether task `name` has pipes into or out of it.
    fn piped(&self, name: &str) -> bool {
        let prefix = format!("{name}.");
        self.scheduler
            .plan()
            .pipes
            .iter()
            .any(|pipe| pipe.from.starts_with(&prefix) || pipe.to.starts_with(&prefix))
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
        let mut feed = Command::new(&self.imux);
        feed.arg("stream").arg("--send");
        if let Some(target) = &self.target {
            feed.args(["-t", target]);
        }
        let mut feed = feed
            .args(["-p", &pane.to_string(), "feed"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|err| format!("{}: {err}", self.imux.display()))?;
        if let Some(mut stdin) = feed.stdin.take() {
            let text = format!(
                "\x1b[1mApprove task {name}?\x1b[0m\r\n\r\n  {question}\r\n\r\n  \x1b[7m y \x1b[0m yes, start it   \x1b[7m n \x1b[0m no, fail it\r\n"
            );
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = feed.wait();
        let _ = self.session.call("pane.focus", json!({ "pane": pane }));
        self.scheduler.approving(name);
        self.approvals.insert(pane, name.to_owned());
        say(&format!("ask   {name}: {question} (y/n in pane {pane})"));
        self.session
            .publish(name, "approving", &json!({ "pane": pane }));
        Ok(())
    }

    /// A key in pane `pane`: an approval's answer, if it asks one.
    fn answer(&mut self, pane: u32, key: &str) {
        let Some(name) = self.approvals.get(&pane).cloned() else {
            return;
        };
        let yes = match key {
            "y" | "Y" => true,
            "n" | "N" => false,
            _ => return,
        };
        self.approvals.remove(&pane);
        let _ = self.session.call("pane.close", json!({ "pane": pane }));
        if yes {
            say(&format!("ok    {name}: approved"));
            self.scheduler.approved(&name);
        } else {
            say(&format!("FAIL  {name}: refused"));
            self.session.publish(&name, "refused", &json!({}));
            for skip in self.scheduler.refused(&name) {
                say(&format!("skip  {skip}: needs {name}"));
                self.session.publish(&skip, "skipped", &json!({}));
            }
        }
    }

    /// Task in pane `pane` ended with `code`.
    fn ended(&mut self, pane: u32, code: Option<u32>) -> Result<(), String> {
        let Some((name, ended)) = self.scheduler.ended(pane, code) else {
            return Ok(());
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
                self.session
                    .publish(&name, "done", &json!({ "pane": pane }));
            }
            Ended::Retry(attempt) => {
                say(&format!(
                    "FAIL  {name}: exit {}{timed_out}; trying again ({attempt})",
                    code.map_or_else(|| "?".to_owned(), |code| code.to_string())
                ));
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
                self.start(&name, false)?;
            }
            Ended::Failed(skipped) => {
                say(&format!(
                    "FAIL  {name}: exit {}{timed_out}",
                    code.map_or_else(|| "?".to_owned(), |code| code.to_string())
                ));
                self.session
                    .publish(&name, "failed", &json!({ "pane": pane, "code": code }));
                for skip in skipped {
                    say(&format!("skip  {skip}: needs {name}"));
                    self.session.publish(&skip, "skipped", &json!({}));
                }
            }
        }
        Ok(())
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
            let _ = self.ended(pane, None);
        }
    }

    /// Runs the plan to its end: whether every task succeeded.
    fn run(&mut self) -> Result<bool, String> {
        if let Some(n) = self.scheduler.plan().settings.workspace {
            self.session
                .call("command.run", json!({ "line": format!("workspace {n}") }))?;
        }
        loop {
            let ready = self.scheduler.ready();
            let mut handled: Vec<String> = Vec::new();
            for name in &ready {
                if handled.contains(name) {
                    continue;
                }
                let group: Vec<String> = self
                    .scheduler
                    .plan()
                    .group(name)
                    .into_iter()
                    .filter(|member| ready.contains(member))
                    .collect();
                handled.extend(group.iter().cloned());
                let asking: Vec<String> = group
                    .iter()
                    .filter(|member| self.scheduler.needs_approval(member))
                    .cloned()
                    .collect();
                if !asking.is_empty() {
                    for member in asking {
                        self.ask(&member)?;
                    }
                } else if group.len() == 1 && !self.piped(name) {
                    self.start(name, false)?;
                } else {
                    self.start_group(&group)?;
                }
            }
            if self.scheduler.over() {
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
                        self.ended(pane, code)?;
                    }
                }
                // A task's pane closed before its program was heard to end.
                Some((topic, data)) if topic == "pane.closed" => {
                    if let Some(pane) = data["pane"]
                        .as_u64()
                        .and_then(|pane| u32::try_from(pane).ok())
                        && self.scheduler.task_in(pane).is_some()
                    {
                        self.ended(pane, None)?;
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
                    if self.session.child.try_wait().ok().flatten().is_some() {
                        return Err("the session went".to_owned());
                    }
                }
            }
            self.clocks();
        }
        // What the pipes carry arrives before the run is over.
        for plumbing in &mut self.plumbing {
            plumbing.finish(GRACE);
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
                State::Approving => "never approved".to_owned(),
                State::Running { .. } => "still running".to_owned(),
            };
            say(&format!("{name:<20} {state}{took}"));
        }
    }
}

/// Runs `plan` in session `target`: whether every task succeeded.
fn run_plan(plan: Plan, imux: &PathBuf, target: Option<&str>) -> Result<bool, String> {
    let session = Session::join(imux, target, "dag")?;
    let mut run = Run {
        scheduler: Scheduler::new(plan),
        session,
        first: None,
        clocks: HashMap::new(),
        took: BTreeMap::new(),
        imux: imux.clone(),
        target: target.map(str::to_owned),
        plumbing: Vec::new(),
        approvals: HashMap::new(),
    };
    let result = run.run();
    run.summary();
    result
}

/// Serves the session as an extension: `:dag PLAN` runs a plan, a run at
/// a time on a thread of its own, its outcome on the bar.
fn serve(imux: &PathBuf, target: Option<&str>) -> Result<(), String> {
    let mut session = Session::join(imux, target, "dag")?;
    session.send(&ToKernel::Provide {
        methods: vec!["command.dag".to_owned()],
    })?;
    session.call(
        "command.register",
        json!({ "name": "dag", "help": "runs a plan of tasks: dag PLAN.toml" }),
    )?;
    session.call("bar.set", json!({ "segment": "dag", "text": "dag: ready" }))?;
    loop {
        let message = session
            .messages
            .recv()
            .map_err(|_| "the session ended".to_owned())?;
        let FromKernel::Call { id, params, .. } = message else {
            continue;
        };
        let path = params["args"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let answer = match std::fs::read_to_string(expand(&path))
            .map_err(|err| format!("{path}: {err}"))
            .and_then(|text| Plan::load(&text).map_err(|err| format!("{path}: {err}")))
        {
            Ok(plan) => {
                let (imux, target) = (imux.clone(), target.map(str::to_owned));
                let tasks = plan.tasks.len();
                let said = format!("running {path}: {tasks} tasks");
                std::thread::spawn(move || {
                    let outcome = match run_plan(plan, &imux, target.as_deref()) {
                        Ok(true) => format!("dag: {path} done"),
                        Ok(false) => format!("dag: {path} FAILED"),
                        Err(err) => format!("dag: {err}"),
                    };
                    if let Ok(mut session) = Session::join(&imux, target.as_deref(), "dag-bar") {
                        let _ =
                            session.call("bar.set", json!({ "segment": "dag", "text": outcome }));
                    }
                });
                Ok(Value::from(said))
            }
            Err(err) => Err(err),
        };
        session.send(&ToKernel::Reply { id, result: answer })?;
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let imux = imux_program(cli.imux.clone());
    let target = cli.session.or_else(|| std::env::var("IMUX_SESSION").ok());
    if cli.serve {
        return match serve(&imux, target.as_deref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("imux-dag: {err}");
                ExitCode::FAILURE
            }
        };
    }
    let Some(path) = cli.plan else {
        eprintln!("imux-dag: a plan, or --serve");
        return ExitCode::FAILURE;
    };
    let plan = match std::fs::read_to_string(&path)
        .map_err(|err| err.to_string())
        .and_then(|text| Plan::load(&text))
    {
        Ok(plan) => plan,
        Err(err) => {
            eprintln!("imux-dag: {}: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };
    if cli.dry_run {
        for (n, level) in plan.levels().unwrap_or_default().iter().enumerate() {
            say(&format!("level {}: {}", n + 1, level.join(", ")));
        }
        return ExitCode::SUCCESS;
    }
    match run_plan(plan, &imux, target.as_deref()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("imux-dag: {err}");
            ExitCode::FAILURE
        }
    }
}
