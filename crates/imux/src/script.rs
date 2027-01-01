//! Scripting in Rune: `init.rn` and the plugins in `plugins/*.rn`, under
//! imux's config folder, configure a session and add to it.
//!
//! Each script's `pub fn main()` runs when the session starts. Through
//! the `imux` module it can
//!
//! - tell whether the session came back from a saved layout
//!   (`imux::restored()`), and leave its panes be;
//! - run i3tui's commands (`imux::command("split v")`), open terminals
//!   (`imux::open(["htop"])`), type into the focused one (`imux::send`)
//!   say something on the command line (`imux::notify`) and post a
//!   notice, counted on the bar (`imux::notice("warn", "disk 90%")`);
//! - add config lines (`imux::config`) and bind keys to its functions
//!   (`imux::bind("$mod+p", || ...)`), while the session starts;
//! - add commands to the command line (`imux::define("name", |args| ...)`);
//! - add segments to the panes' status line (`imux::segment("name",
//!   |pane| ...)`), named in the config's `statusline`;
//! - hook the session's events (`imux::on("focus", |title| ...)`) and
//!   watch the terminals' output (`imux::on_output("error", |line| ...)`);
//! - add panes of its own, drawn by its functions (`imux::pane(#{..})`);
//! - be a service of the session's kernel (`imux::service(#{..})`:
//!   topics heard, methods answered, [`crate::script_service`]) and
//!   publish events (`imux::publish(topic, data)`);
//! - show its progress on the monitor (`imux::progress("build", #{ value:
//!   40, text: "linking" })`, `imux::done("build")`);
//! - call any kernel method (`imux::call("pane.list", #{}, |answer,
//!   error| ...)`), its answer to a function later;
//! - register actions, messages with parameters (`imux::action(#{ name:
//!   "deploy", params: #{ env: "string" } })`), trigger them
//!   (`imux::trigger`), and listen to them or to the kernel's topics
//!   (`imux::listen("deploy", |params| ...)`);
//! - run functions later (`imux::after(ms, f)`, `imux::every(ms, f)`);
//! - start programs beside the session (`imux::spawn(#{..})`, `imux::run`),
//!   read their output a line at a time and write to their stdin, a line
//!   of theirs that is a request to imux done ([`crate::script_program`]).
//!
//! Every script runs on the server's thread. A script's calls are queued
//! and done after it returns, so a script never runs inside i3tui; each is
//! queued with the role in effect as the script ran ([`acting`]: the
//! caller's, when a call or a command line ran it), and done held to it.

mod widgets;

use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use i3tui_tiles::{Chord, Component, Outcome, PaneCtx, PaneView};
use imux_kernel::Role;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use rune::runtime::{Function, Object, Value};
use rune::termcolor::Buffer as Diagnosed;
use rune::{Context, Diagnostics, Module, Source, Sources, Vm};

/// What a script asked the session to do, done after it returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    /// One of i3tui's commands, and the chain it was asked in: a `trigger`
    /// in it is as deep, in the same chain.
    Command(String, Chain),
    /// A terminal running this (the shell when empty), in this folder
    /// (the session's when none), kept once it ended or not.
    Open(Vec<String>, Option<PathBuf>, bool, Chain),
    /// Text typed into the focused terminal.
    Send(String, Chain),
    /// Something to say on the command line.
    Say(String),
    /// A notice posted, as `notice.send` posts one: its level, its text;
    /// about no pane. And the chain it was asked in: its `notice.posted`
    /// is heard one deeper in it.
    Notice(String, String, Chain),
    /// An event published outside a service's functions (a hook's, a
    /// key's): from the session, under a topic none of its own; and the
    /// chain it was published in: its listeners run one deeper in it
    /// ([`causing`]).
    Publish(String, serde_json::Value, Chain),
    /// A kernel method called (`imux::call`, a program's `call`): its
    /// answer handed back by number ([`answer`]).
    Call {
        /// The method.
        method: String,
        /// Its parameters.
        params: serde_json::Value,
        /// The number its answer is waited for by.
        id: u64,
        /// The chain it was made in: an action it triggers
        /// (`action.trigger`) is as deep, in the same chain.
        chain: Chain,
    },
    /// An action triggered: its name, its parameters (checked when done),
    /// and the chain it was asked in (0 deep: by no listener; one asked
    /// by a listener of a trigger `n` deep is `n + 1`, refused past
    /// [`MOST_DEPTH`]).
    Trigger(String, serde_json::Value, Chain),
}

impl Action {
    /// About how many bytes it holds: its texts, its values'.
    fn bytes(&self) -> usize {
        match self {
            Self::Command(text, _) | Self::Send(text, _) | Self::Say(text) => text.len(),
            Self::Open(words, ..) => words.iter().map(String::len).sum(),
            Self::Notice(level, text, _) => level.len() + text.len(),
            Self::Publish(topic, data, _) => topic.len() + json_bytes(data),
            Self::Call { method, params, .. } => method.len() + json_bytes(params),
            Self::Trigger(name, params, _) => name.len() + json_bytes(params),
        }
    }

    /// What asked for it, as a script wrote it.
    pub(crate) fn what(&self) -> String {
        match self {
            Self::Command(line, _) => format!("imux::command({line:?})"),
            Self::Open(..) => "imux::open".to_owned(),
            Self::Send(..) => "imux::send".to_owned(),
            Self::Say(_) => "imux::notify".to_owned(),
            Self::Notice(..) => "imux::notice".to_owned(),
            Self::Publish(topic, ..) => format!("imux::publish({topic:?})"),
            Self::Call { method, .. } => format!("imux::call({method:?})"),
            Self::Trigger(name, ..) => format!("imux::trigger({name:?})"),
        }
    }
}

/// A script: its name (its file's, `.rn` left off: `deploy` for
/// `plugins/deploy.rn`) and its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Script {
    /// Its name: whose a task, an action or a program is.
    pub(crate) name: String,
    /// Its folder: where its programs start, unless told.
    pub(crate) dir: PathBuf,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            name: "script".to_owned(),
            dir: PathBuf::from("."),
        }
    }
}

/// A function a script gave, with the script that gave it: while it runs,
/// what it registers, shows or starts is that script's. It runs held to
/// the role in effect when it was given, whenever it runs (a hook, an
/// output watch, a command, a segment, a pane's): a function given while
/// an operator's call ran never runs as the session's own.
#[derive(Clone)]
pub(crate) struct Callback {
    f: Rc<Function>,
    script: Rc<Script>,
    role: Option<Role>,
}

impl Callback {
    /// `f`, given by the script running now, in the role in effect now.
    fn of(r: &Registry, f: Function) -> Self {
        Self {
            f: Rc::new(f),
            script: Rc::clone(&r.script),
            role: r.role,
        }
    }
}

/// A pane a script defined: drawn by its `render`, its keys to `key`.
#[derive(Clone)]
struct PaneDef {
    name: String,
    title: String,
    render: Callback,
    key: Option<Callback>,
    /// Told a click on a part of what `render` drew as widgets: its id
    /// and what was clicked.
    click: Option<Callback>,
    every: Option<Duration>,
}

/// The type of an action's parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    Bool,
    Any,
}

impl Kind {
    /// The type named `name`.
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "string" => Self::Text,
            "number" => Self::Number,
            "bool" => Self::Bool,
            "any" => Self::Any,
            _ => return None,
        })
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Text => "string",
            Self::Number => "number",
            Self::Bool => "bool",
            Self::Any => "any",
        }
    }

    /// Whether `value` is of it.
    fn holds(self, value: &serde_json::Value) -> bool {
        match self {
            Self::Text => value.is_string(),
            Self::Number => value.is_number(),
            Self::Bool => value.is_boolean(),
            Self::Any => true,
        }
    }

    /// `word`, typed on a command line, as a value of it: a number's
    /// digits a number, `true` a bool; `any` reads JSON, else text.
    fn read(self, word: &str) -> Result<serde_json::Value, String> {
        let json = || serde_json::from_str::<serde_json::Value>(word);
        match self {
            Self::Text => Ok(serde_json::Value::String(word.to_owned())),
            Self::Number => json()
                .ok()
                .filter(serde_json::Value::is_number)
                .ok_or_else(|| format!("{word:?} is no number")),
            Self::Bool => match word {
                "true" => Ok(serde_json::Value::Bool(true)),
                "false" => Ok(serde_json::Value::Bool(false)),
                _ => Err(format!("{word:?}: true or false")),
            },
            Self::Any => Ok(json().unwrap_or_else(|_| serde_json::Value::String(word.to_owned()))),
        }
    }
}

/// A parameter an action takes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Param {
    name: String,
    kind: Kind,
    /// Must be given (its type written without a `?`).
    required: bool,
}

/// An action a script registered: a message with parameters, triggered
/// by name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActionDef {
    name: String,
    description: String,
    params: Vec<Param>,
    /// The script that registered it.
    script: String,
}

/// What a listener hands what it hears to.
#[derive(Clone)]
enum Target {
    /// A script's function: an action's parameters, a topic's `#{ topic,
    /// data }`.
    Function(Callback),
    /// A program's stdin, a JSON line: `{"action","params"}`,
    /// `{"event","data"}`.
    Program(u64),
}

/// What listens to an action's triggers or a kernel topic's events.
#[derive(Clone)]
struct Listener {
    /// The action, or the topic (or pattern: `build.*`).
    name: String,
    to: Target,
    /// The role in effect as it began to listen: it runs held to it.
    role: Option<Role>,
}

/// Something a script said is in progress: a row of the monitor.
#[derive(Debug, Clone, PartialEq)]
struct Task {
    /// The script whose it is: its chip.
    script: String,
    name: String,
    /// How far, 0 to 100; none: busy, no measure.
    value: Option<f64>,
    text: String,
    /// When it was last told.
    at: Instant,
    /// The program that told it, if one did: it goes with the program.
    program: Option<u64>,
}

/// What waits for a call's answer.
enum Answer {
    /// A script's function: `|answer, error|`.
    Function(Callback),
    /// A program, its answer written to its stdin with its `id`.
    Program {
        program: u64,
        id: crate::script_program::CallId,
    },
}

/// A function a script runs later, once or every so often.
struct Timer {
    id: u64,
    due: Instant,
    every: Option<Duration>,
    f: Callback,
    role: Option<Role>,
    /// The chain it was made in: its function runs in it, as deep, each
    /// time, so a listener triggering by a timer is as deep as one
    /// triggering at once, however often the timer runs.
    chain: Chain,
    /// Whether it runs again and again: an `imux::every`, or a timer made
    /// by a timer's own function (a chain of `imux::after`s). One made in
    /// a chain (above 0 deep) is a source of chains: see [`timer`].
    repeats: bool,
}

/// A program a script started, with what hears it.
struct Running {
    process: crate::script_program::Process,
    /// Its name: its progress's, its row's in `:services`.
    name: String,
    script: Rc<Script>,
    parse: crate::script_program::Parse,
    on_line: Option<Callback>,
    on_error: Option<Callback>,
    on_exit: Option<Callback>,
    /// `imux::run`'s and `imux::task`'s: its output kept (at most
    /// [`crate::script_program::MOST_OUTPUT`], whether it was cut), and
    /// the function it is handed to with its exit code, if any.
    collect: Option<(String, bool, Option<Callback>)>,
    /// `imux::task`'s: a progress row while it runs, a notice as it
    /// ends (done, or failed with its last line).
    task: bool,
    /// The role in effect as it started: what it asks is held to it.
    role: Option<Role>,
    /// Its stderr lines written to the log with no `on_error` to hear
    /// them: a few, then counted.
    logged: u64,
    /// Whether its writes dropped were said.
    said_dropped: bool,
    /// How many triggers deep what it was last told came, and when: what
    /// it triggers soon after is as deep, so a program that answers what
    /// it hears with the same stops where a listener would
    /// ([`MOST_DEPTH`]); what it says on its own later is as deep as what
    /// started it ([`Running::chain_now`]).
    told: Chain,
    told_at: Option<Instant>,
    /// The chain what started it ran in: 0 deep at load time, more in a
    /// listener. Nothing it says is shallower, so a listener spawning a
    /// program that triggers what it hears stops as one triggering at
    /// once would, however slow the program.
    started_at: Chain,
}

/// How long a program's lines count as answers to what it was last told.
pub(crate) const TOLD_FOR: Duration = Duration::from_secs(1);

impl Running {
    /// The chain what it says now is in: what it was told's, within
    /// [`TOLD_FOR`] of it; as deep as what started it, after (and never
    /// shallower).
    fn chain_now(&self) -> Chain {
        match self.told_at {
            Some(at) if at.elapsed() < TOLD_FOR && self.told.depth >= self.started_at.depth => {
                self.told
            }
            _ => self.started_at,
        }
    }
}

/// A program a script started, as `:services` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProgramRow {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) script: String,
    pub(crate) command: Vec<String>,
    pub(crate) pid: u32,
    pub(crate) lines_in: u64,
    pub(crate) lines_out: u64,
    pub(crate) dropped: u64,
}

/// A script's handle on a program it started (`imux::spawn`): `p.write`,
/// `p.send`, `p.close`, `p.kill`, `p.id`. One that never started (refused,
/// failed) has the number 0, and each does nothing.
#[derive(rune::Any, Debug, Clone, Copy, PartialEq, Eq)]
#[rune(item = ::imux)]
pub(crate) struct Program {
    id: u64,
}

/// A topic the scripts' services published, waiting to be
/// heard back ([`Registry::publishing`]).
struct Publishing {
    topic: String,
    /// The service that published it.
    by: String,
    /// The chain it was published in.
    chain: Chain,
    /// What of the scripts' hears it and has not yet: their listening
    /// service, their services, by name.
    hearers: Vec<String>,
}

/// Where in a chain of triggers what runs is: how deep, and which chain.
/// A chain begins where something in none (a person's or a shell's
/// trigger, load time, a timer made then, a publish from outside, a
/// program speaking on its own) sets a listener running, 1 deep, with a
/// root of its own; all its listeners set off after (triggers, publishes,
/// timers, calls, commands, programs, services' events) carry that root,
/// each listener one deeper. Two plugins' chains, both from a person, are
/// never taken for one ([`looping`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Chain {
    /// How many triggers deep: 0 outside a listener.
    pub(crate) depth: usize,
    /// Which chain: 0 when 0 deep, else the same all through it.
    pub(crate) root: u64,
}

impl Chain {
    /// None: what runs outside a listener.
    pub(crate) const NONE: Self = Self { depth: 0, root: 0 };

    /// The chain a listener of what runs in this one runs in: one deeper,
    /// a new chain when this is none.
    pub(crate) fn deeper(self) -> Self {
        static LAST_ROOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            depth: self.depth + 1,
            root: if self.depth == 0 {
                LAST_ROOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
            } else {
                self.root
            },
        }
    }

    /// A chain `depth` deep, for a test: a new one.
    #[cfg(test)]
    pub(crate) fn deep(depth: usize) -> Self {
        let mut chain = Self::default();
        for _ in 0..depth {
            chain = chain.deeper();
        }
        chain
    }
}

/// Everything the scripts registered, and what they asked for.
#[derive(Default)]
struct Registry {
    /// Whether the session is still starting: config lines count.
    starting: bool,
    /// Whether the session came back from a saved layout.
    restored: bool,
    session: String,
    config: Vec<String>,
    binds: Vec<Callback>,
    commands: Vec<(String, Callback)>,
    /// Status-line segments, by name: each gives its text for a pane.
    segments: Vec<(String, Callback)>,
    hooks: Vec<(String, Callback)>,
    watches: Vec<(String, Callback)>,
    panes: Vec<PaneDef>,
    /// The services the scripts declared.
    services: Vec<crate::script_service::ServiceDef>,
    /// The service whose function runs now, if one does: what it
    /// publishes is the service's.
    serving: Option<String>,
    /// What a service's function published, for it to send.
    published: Vec<(String, serde_json::Value)>,
    /// What the scripts' services published and is not yet heard back
    /// by all of the scripts' that hear it, oldest first (a service's
    /// publish goes out after its function, out of its chain; the
    /// scripts' own are heard in theirs, [`causing`]): its
    /// listeners, and services' events, run one deeper in its chain (a
    /// listener publishing what it hears, or one and a service answering
    /// each other, stop at [`MOST_DEPTH`] as a trigger would). The
    /// kernel routes a service's publish before the call that made it
    /// returns, so what is not heard by then never will be (refused,
    /// dropped): one refused is forgotten at once ([`publish_refused`]),
    /// all at the end of the turn ([`turn_over`]), never left to make a
    /// later event of its topic deeper.
    publishing: std::collections::VecDeque<Publishing>,
    /// What the scripts asked for, each with the role in effect as it was
    /// asked: done held to it, however late.
    actions: Vec<(Action, Option<Role>)>,
    /// The role the script running now acts with: none for the session's
    /// own (its `main`, a hook, a key), else its caller's ([`acting`]).
    role: Option<Role>,
    /// What went wrong, to say.
    errors: Errors,
    /// When each error was last said: the same one (a segment failing at
    /// every draw) is said again only a minute later.
    told: std::collections::HashMap<String, Instant>,
    /// The output lines skipped for each pattern since last said: more
    /// came at once than are watched ([`crate::shell::WATCHED_MOST`]).
    skipped: std::collections::BTreeMap<String, u64>,
    /// When skipped lines were last said.
    skipped_told: Option<Instant>,
    /// The script running now: what is registered, shown or started is
    /// its.
    script: Rc<Script>,
    /// The actions the scripts registered.
    defined: Vec<ActionDef>,
    /// What listens to actions and topics.
    listeners: Vec<Listener>,
    /// What the scripts said is in progress.
    tasks: Vec<Task>,
    /// Calls waiting for their answers, by number: what hears it, the
    /// method, the role it was called as, and the chain it was called
    /// in (its answer heard in it).
    waiting: std::collections::HashMap<u64, (Answer, String, Option<Role>, Chain)>,
    /// Calls dropped unasked ([`MOST_QUEUED`] waiting): answered with an
    /// error at the next turn, their waiting freed.
    dropped_calls: Vec<u64>,
    /// The last number given (a call, a timer, a program): each new.
    last_id: u64,
    timers: Vec<Timer>,
    /// The chain what runs now is in: 0 deep, or one more than the
    /// trigger whose listener runs ([`fire`]).
    chain: Chain,
    /// What the scripts asked for and was dropped, more than
    /// [`MOST_QUEUED`] waiting: counted until said.
    dropped: u64,
    /// The bytes handed to imux not yet taken (the actions waiting, the
    /// config lines, what a service published): copies outside the
    /// scripts' own allowance, held to [`MOST_HANDED`] ([`Registry::hand`]).
    handed: usize,
    /// When dropped asks were last said.
    dropped_told: Option<Instant>,
    /// How many times a task was set: with how many there are, whether
    /// the tasks changed since the monitor was last given them.
    tasks_set: u64,
    /// How many times the scripts ran: a pane drawn by an earlier run's
    /// is drawn again.
    started: u64,
    /// When the panes drawn every so often are due again, by name: each
    /// put here as it is drawn, so one out of sight wakes nothing.
    panes_due: std::collections::HashMap<String, Instant>,
    /// The timer whose function runs now, if one does: an `imux::after`
    /// it makes waits [`SHORTEST_EVERY`] at least.
    in_timer: Option<u64>,
    /// The timer whose function was refused a trigger for its depth
    /// ([`MOST_DEPTH`]), if one was: it is not run again ([`run_timers`]).
    refused_timer: Option<u64>,
    /// The programs the scripts started, by number.
    programs: std::collections::BTreeMap<u64, Running>,
    /// `imux::run`'s that never started: each function, why, and the
    /// role and chain it was asked in; told at the next turn (`(why, -1)`).
    unstarted: Vec<(Callback, String, Option<Role>, Chain)>,
    /// The chain of what a script asked that the session does now (its
    /// command, its call, its publish), if it does one: the events it
    /// causes are heard one deeper in it ([`causing`]).
    caused: Option<Chain>,
    /// What is left of each listener's, hook's, watcher's, service
    /// `event` function's and program's budget ([`within_budget`]).
    runs: std::collections::HashMap<Ran, Left>,
    /// How many times the scripts acted (asked the session for something,
    /// published, made a timer, started or wrote to a program): a run
    /// that did none of it is not charged to its budget ([`charged`]).
    acted: u64,
    /// The status-line segment whose function runs now, if one does: it
    /// only gives its text, and what it asks for is refused
    /// ([`Registry::refused_in_segment`]).
    segment: Option<String>,
}

/// What a run of the scripts' is counted against ([`within_budget`]):
/// a function, by where it lives; a program, by its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Ran {
    Function(usize),
    Program(u64),
}

impl Ran {
    fn of(f: &Callback) -> Self {
        Self::Function(Rc::as_ptr(&f.f).addr())
    }
}

/// How often a listener, hook, watcher, service `event` function or
/// program told may run: `burst` times at once, and `rate` times a second
/// on and on ([`within_budget`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Budget {
    pub(crate) burst: u64,
    pub(crate) rate: u64,
}

/// What one listener (`imux::listen`), hook (`imux::on`), service `event`
/// function, or program told events may run: past it, its runs are
/// skipped till it slows, and that said. A backstop under the chains
/// ([`MOST_DEPTH`]): a loop the session failed to carry a chain through
/// runs no faster than this, while a person's typing (tens a second), the
/// session's own events (each at most once a turn) and a script's burst
/// (a trigger for each of a few hundred panes) never come near it.
pub(crate) const RUNS: Budget = Budget {
    burst: 1000,
    rate: 200,
};

/// [`RUNS`] for an `imux::on_output` watcher: a flood of output it
/// matches comes [`crate::shell::WATCHED_MOST`] lines a turn at most,
/// many turns a second.
pub(crate) const WATCHER_RUNS: Budget = Budget {
    burst: 4096,
    rate: 2048,
};

/// What is left of a [`Budget`] for one of the scripts' functions.
#[derive(Debug, Clone, Copy)]
struct Left {
    /// When it was last filled.
    at: Instant,
    /// Runs left, in thousandths.
    thousandths: u128,
    /// Whether it is being skipped now (said once till it runs again).
    skipping: bool,
}

/// A run, in the thousandths a budget is counted in ([`Left`]).
const ONE_RUN: u128 = 1000;

/// Whether `ran`, as `what`, may run again now, held to `budget`: a run
/// takes one, and they come back `rate` a second up to `burst`. The
/// first one skipped is said (and said again a minute later at the
/// soonest, as each error is). A program told is charged at once
/// (`take`: what it does after cannot be told); a function only once it
/// ran, and only if it acted ([`charged`]): one that only counts what it
/// hears cannot loop, and hears every one of a flood.
fn within_budget(ran: Ran, budget: Budget, what: &str, take: bool) -> bool {
    /// The most kept at once: past it, those not run for a while are let
    /// go of.
    const MOST_KEPT: usize = 4096;
    const ONE: u128 = ONE_RUN;
    let full = u128::from(budget.burst) * ONE;
    with(|r| {
        let now = Instant::now();
        if r.runs.len() >= MOST_KEPT {
            r.runs
                .retain(|_, kept| now.duration_since(kept.at) < Duration::from_secs(10));
        }
        let kept = r.runs.entry(ran).or_insert(Left {
            at: now,
            thousandths: full,
            skipping: false,
        });
        // Thousandths of a run a microsecond: `rate` a second.
        let gained = now.duration_since(kept.at).as_micros() * u128::from(budget.rate) / ONE;
        if gained > 0 {
            kept.thousandths = (kept.thousandths + gained).min(full);
            kept.at = now;
        }
        if kept.thousandths >= ONE {
            if take {
                kept.thousandths -= ONE;
            }
            kept.skipping = false;
            return true;
        }
        if !kept.skipping {
            kept.skipping = true;
            let Budget { burst, rate } = budget;
            r.errors.push(format!(
                "{what}: ran {burst} times at once, or {rate} a second on and on: its runs skipped till it slows (answering what it hears?)"
            ));
        }
        false
    })
}

/// Whether `f`, as `what`, may run again now ([`within_budget`]).
pub(crate) fn may_run(f: &Callback, what: &str) -> bool {
    within_budget(Ran::of(f), RUNS, what, false)
}

/// Runs `run`, a run of `f`'s, charged to `f`'s budget if it acted
/// ([`Registry::acted`]): asked the session for something, published,
/// made a timer, started or wrote to a program.
fn charged<T>(f: &Callback, run: impl FnOnce() -> T) -> T {
    let before = with(|r| r.acted);
    let done = run();
    with(|r| {
        if r.acted != before
            && let Some(kept) = r.runs.get_mut(&Ran::of(f))
        {
            kept.thousandths = kept.thousandths.saturating_sub(ONE_RUN);
        }
    });
    done
}

impl Registry {
    /// The most of the services' publishes that wait to be heard back:
    /// past it the oldest is heard as one from outside.
    const MOST_PUBLISHING: usize = 256;

    /// `topic` published in the chain now by service `by` (never told
    /// its own), kept for what of the scripts' hears it: their
    /// listeners ([`crate::script_service::LISTENING`]) and their
    /// services with an `event` function subscribed to it. Not kept when
    /// none does.
    fn publishing_now(&mut self, topic: &str, by: &str) {
        let mut hearers: Vec<String> = self
            .services
            .iter()
            .filter(|def| {
                def.name != by
                    && def.event.is_some()
                    && def
                        .subscribe
                        .iter()
                        .any(|pattern| imux_kernel::matches(pattern, topic))
            })
            .map(|def| def.name.clone())
            .collect();
        if self
            .listeners
            .iter()
            .any(|listener| imux_kernel::matches(&listener.name, topic))
        {
            hearers.push(crate::script_service::LISTENING.to_owned());
        }
        if hearers.is_empty() {
            return;
        }
        while self.publishing.len() >= Self::MOST_PUBLISHING {
            self.publishing.pop_front();
        }
        self.publishing.push_back(Publishing {
            topic: topic.to_owned(),
            by: by.to_owned(),
            chain: self.chain,
            hearers,
        });
    }

    /// The chain `topic` was published in by a script's service, when it was one of theirs `hearer` has not heard yet (the oldest
    /// such): `hearer` has heard it now.
    fn published_at(&mut self, topic: &str, hearer: &str) -> Option<Chain> {
        let at = self.publishing.iter().position(|said| {
            said.topic == topic && said.hearers.iter().any(|name| name == hearer)
        })?;
        let said = &mut self.publishing[at];
        said.hearers.retain(|name| name != hearer);
        let chain = said.chain;
        if said.hearers.is_empty() {
            self.publishing.remove(at);
        }
        Some(chain)
    }

    /// Queues `action`, held to the role in effect; dropped, counted,
    /// with [`MOST_QUEUED`] waiting already.
    fn queue(&mut self, action: Action) {
        if self.refused_in_segment(&action.what()) {
            if let Action::Call { id, .. } = action {
                self.waiting.remove(&id);
            }
            return;
        }
        if !self.hand(&action.what(), action.bytes()) {
            if let Action::Call { id, .. } = action {
                self.waiting.remove(&id);
            }
            return;
        }
        self.acted += 1;
        if self.actions.len() >= MOST_QUEUED {
            // Dropped, never taken: its bytes given back now.
            self.taken(action.bytes());
            self.dropped += 1;
            if let Action::Call { id, .. } = action {
                self.dropped_calls.push(id);
            }
        } else {
            self.actions.push((action, self.role));
        }
    }

    /// `bytes` handed to imux by `what`, or refused (and said) past
    /// [`MOST_HANDED`] not yet taken: a script's string copied out of its
    /// allowance again and again would hold the machine's memory, not the
    /// scripts'. Given back as imux takes it ([`Registry::taken`]).
    fn hand(&mut self, what: &str, bytes: usize) -> bool {
        if self.handed.saturating_add(bytes) > MOST_HANDED {
            self.errors.push(format!(
                "{what}: refused: the scripts hand imux at most {} MiB not yet taken",
                MOST_HANDED >> 20
            ));
            return false;
        }
        self.handed += bytes;
        true
    }

    /// `bytes` handed before taken by imux: given back.
    const fn taken(&mut self, bytes: usize) {
        self.handed = self.handed.saturating_sub(bytes);
    }

    /// Whether `what` (`imux::send`, a timer, a program) is asked by a
    /// status-line segment's function, and so refused, and said (once a
    /// minute, as each error is): a segment runs at every draw, outside
    /// any chain, so one that acts (types into a pane, whose output
    /// draws again) would loop for ever. A segment only gives its text.
    /// Whether the role in effect may stop what runs (a program killed or
    /// closed, a timer cancelled), said if not: a viewer's call does no
    /// more than read and say, as it starts nothing ([`may_start`]).
    fn may_stop(&mut self, what: &str) -> bool {
        match self.role {
            Some(role) if role < Role::Operator => {
                self.errors.push(format!(
                    "{what} needs the operator role; its caller is {}",
                    role.name()
                ));
                false
            }
            _ => true,
        }
    }

    fn refused_in_segment(&mut self, what: &str) -> bool {
        let Some(segment) = &self.segment else {
            return false;
        };
        self.errors.push(format!(
            "segment {segment:?}: {what} refused: a segment only gives its text"
        ));
        true
    }

    /// Says that `name`, registered by `what` while the scripts load, was
    /// registered before: the later one is kept (two plugins naming the
    /// same, or one loaded twice). Changed later by a callback, it is the
    /// script's own doing, not said.
    fn duplicate(&mut self, what: &str, name: &str) {
        if self.starting {
            self.errors.push(format!(
                "{what}({name:?}): registered before, by this script or another; the later one kept"
            ));
        }
    }

    /// Whether a new `name` is refused, `held` of its kind kept already
    /// ([`MOST_HOOKS`]): said when it is.
    fn full(&mut self, what: &str, name: &str, held: usize) -> bool {
        let full = held >= MOST_HOOKS;
        if full {
            self.errors
                .push(format!("{what}({name:?}): {MOST_HOOKS} already"));
        }
        full
    }
}

/// How long the same error is not said again.
const TOLD_AGAIN: Duration = Duration::from_secs(60);

/// How often lines skipped are said, while a program floods.
const SKIPPED_AGAIN: Duration = Duration::from_secs(5);

thread_local! {
    /// The session's scripts: all of them run on the server's thread.
    static REGISTRY: RefCell<Registry> = RefCell::new(Registry::default());
}

fn with<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    REGISTRY.with(|registry| f(&mut registry.borrow_mut()))
}

/// The host command a key bound by a script runs.
pub(crate) const BIND: &str = "rune-bind";

/// The events `imux::on` hooks.
pub(crate) const EVENTS: &[&str] = &[
    "attach",
    "detach",
    "focus",
    "pane-open",
    "pane-exit",
    "rename",
];

// The `imux` module's functions.

fn command(line: &str) {
    with(|r| r.queue(Action::Command(line.to_owned(), r.chain)));
}

fn open(command: Vec<String>) {
    with(|r| {
        let chain = r.chain;
        r.queue(Action::Open(command, None, false, chain));
    });
}

fn send(text: &str) {
    with(|r| {
        let chain = r.chain;
        r.queue(Action::Send(text.to_owned(), chain));
    });
}

fn notify(text: &str) {
    with(|r| r.queue(Action::Say(text.to_owned())));
}

fn notice(level: &str, text: &str) {
    with(|r| {
        let chain = r.chain;
        r.queue(Action::Notice(level.to_owned(), text.to_owned(), chain));
    });
}

fn session() -> String {
    with(|r| r.session.clone())
}

fn restored() -> bool {
    with(|r| r.restored)
}

fn config(line: &str) {
    with(|r| {
        if r.refused_in_segment("imux::config") {
            return;
        }
        if r.starting {
            if r.hand("imux::config", line.len()) {
                r.config.push(line.to_owned());
            }
        } else {
            r.errors.push(format!(
                "imux::config({line:?}): only while the session starts"
            ));
        }
    });
}

fn bind(keys: &str, f: Function) {
    with(|r| {
        if r.refused_in_segment("imux::bind") {
            return;
        }
        if !r.starting {
            r.errors.push(format!(
                "imux::bind({keys:?}): only while the session starts"
            ));
            return;
        }
        let n = r.binds.len();
        let f = Callback::of(r, f);
        r.binds.push(f);
        r.config.push(format!("bindsym {keys} host {BIND} {n}"));
    });
}

fn define(name: &str, f: Function) {
    with(|r| {
        if r.refused_in_segment("imux::define") {
            return;
        }
        let name = name.trim().to_owned();
        // The rule an extension's command.register keeps too.
        if let Some(why) = crate::server::command_name_refused(&name) {
            r.errors.push(format!("imux::define({name:?}): {why}"));
            return;
        }
        let known = r.commands.iter().any(|(known, _)| *known == name);
        if !known && r.full("imux::define", &name, r.commands.len()) {
            return;
        }
        if known {
            r.duplicate("imux::define", &name);
        }
        r.commands.retain(|(known, _)| *known != name);
        let f = Callback::of(r, f);
        r.commands.push((name, f));
    });
}

fn segment(name: &str, f: Function) {
    with(|r| {
        if r.refused_in_segment("imux::segment") {
            return;
        }
        let name = name.trim().to_owned();
        // The rule an extension's bar.set keeps too.
        if let Some(why) = crate::server::segment_name_refused(&name) {
            r.errors.push(format!("imux::segment: {why}"));
            return;
        }
        let known = r.segments.iter().any(|(known, _)| *known == name);
        if !known && r.full("imux::segment", &name, r.segments.len()) {
            return;
        }
        if known {
            r.duplicate("imux::segment", &name);
        }
        r.segments.retain(|(known, _)| *known != name);
        let f = Callback::of(r, f);
        r.segments.push((name, f));
    });
}

fn on(event: &str, f: Function) {
    with(|r| {
        if r.refused_in_segment("imux::on") {
            return;
        }
        if r.hooks.len() >= MOST_HOOKS {
            r.errors
                .push(format!("imux::on({event:?}): {MOST_HOOKS} hooks already"));
        } else if EVENTS.contains(&event) {
            let f = Callback::of(r, f);
            r.hooks.push((event.to_owned(), f));
        } else {
            r.errors.push(format!(
                "imux::on({event:?}): no such event; there are {}",
                EVENTS.join(", ")
            ));
        }
    });
}

fn on_output(pattern: &str, f: Function) {
    with(|r| {
        if r.refused_in_segment("imux::on_output") {
            return;
        }
        if r.watches.len() >= MOST_HOOKS {
            r.errors.push(format!(
                "imux::on_output({pattern:?}): {MOST_HOOKS} output watches already"
            ));
        // Every line holds the empty text: it would tell of all output.
        } else if pattern.trim().is_empty() {
            r.errors
                .push("imux::on_output(\"\"): a pattern is some text to find".to_owned());
        } else {
            let f = Callback::of(r, f);
            r.watches.push((pattern.to_owned(), f));
        }
    });
}

/// The field `key` of `object`, as `T`: read from a copy of its strings,
/// lists and objects ([`fresh`]), so one the script holds elsewhere too
/// (`name: task.name`, still in its `state`) is read, never refused.
fn field<T: rune::FromValue>(object: &Object, key: &str) -> Result<Option<T>, String> {
    object
        .get(key)
        .map(|value| rune::from_value::<T>(fresh(value, 0)).map_err(|err| format!("{key}: {err}")))
        .transpose()
}

/// How deep [`fresh`] copies: past it, a value is handed as it is.
const FRESH_DEPTH: usize = 32;

/// `value` as one of its own: its strings, lists and objects copied, the
/// rest (numbers, functions) as they are. `rune::from_value` takes the
/// value it reads, and refuses one the script still holds elsewhere: a
/// copy is read in its place.
fn fresh(value: &Value, depth: usize) -> Value {
    use rune::TypeHash as _;
    let copied = || -> Option<Value> {
        if depth > FRESH_DEPTH {
            return None;
        }
        let hash = value.type_hash();
        if hash == rune::alloc::String::HASH {
            let text = value.borrow_string_ref().ok()?;
            rune::to_value((*text).to_owned()).ok()
        } else if hash == rune::runtime::Vec::HASH {
            let items = value.borrow_ref::<rune::runtime::Vec>().ok()?;
            let mut copy = rune::runtime::Vec::with_capacity(items.len()).ok()?;
            for item in items.iter() {
                copy.push(fresh(item, depth + 1)).ok()?;
            }
            rune::to_value(copy).ok()
        } else if hash == Object::HASH {
            let object = value.borrow_ref::<Object>().ok()?;
            let mut copy = Object::new();
            for (key, item) in object.iter() {
                let key = rune::alloc::String::try_from(key.as_str()).ok()?;
                copy.insert(key, fresh(item, depth + 1)).ok()?;
            }
            rune::to_value(copy).ok()
        } else {
            None
        }
    };
    copied().unwrap_or_else(|| value.clone())
}

fn pane(def: &Object) {
    let (script, role) = with(|r| (Rc::clone(&r.script), r.role));
    let callback = |f: Function| Callback {
        f: Rc::new(f),
        script: Rc::clone(&script),
        role,
    };
    let read = || -> Result<PaneDef, String> {
        let name: String = field(def, "name")?.ok_or("a pane needs a name")?;
        let render: Function = field(def, "render")?.ok_or("a pane needs a render function")?;
        let title: Option<String> = field(def, "title")?;
        let key: Option<Function> = field(def, "key")?;
        let click: Option<Function> = field(def, "click")?;
        let every: Option<i64> = field(def, "every")?;
        Ok(PaneDef {
            title: title.unwrap_or_else(|| name.clone()),
            name,
            render: callback(render),
            key: key.map(callback),
            click: click.map(callback),
            every: every
                .and_then(|ms| u64::try_from(ms).ok())
                .filter(|ms| *ms > 0)
                .map(|ms| Duration::from_millis(ms).max(SHORTEST_EVERY)),
        })
    };
    with(|r| match read() {
        _ if r.refused_in_segment("imux::pane") => {}
        Ok(def) if let Some(why) = crate::server::pane_name_refused(&def.name) => {
            r.errors.push(format!("imux::pane: {why}"));
        }
        Ok(def) => {
            let known = r.panes.iter().any(|known| known.name == def.name);
            if !known && r.full("imux::pane", &def.name, r.panes.len()) {
                return;
            }
            if known {
                r.duplicate("imux::pane", &def.name);
            }
            r.panes.retain(|known| known.name != def.name);
            r.panes.push(def);
        }
        Err(why) => r.errors.push(format!("imux::pane: {why}")),
    });
}

fn service(def: &Object) {
    let (script, role) = with(|r| (Rc::clone(&r.script), r.role));
    let callback = |f: Function| Callback {
        f: Rc::new(f),
        script: Rc::clone(&script),
        role,
    };
    let read = || -> Result<crate::script_service::ServiceDef, String> {
        let name: String = field(def, "name")?.ok_or("a service needs a name")?;
        if !crate::paths::valid_name(&name) {
            return Err(format!("{name:?}: a name is letters, digits, - and _"));
        }
        if name == crate::script_service::LISTENING {
            return Err(format!(
                "{name:?}: the service that hears the topics the scripts listen to"
            ));
        }
        let subscribe: Vec<String> = field(def, "subscribe")?.unwrap_or_default();
        for topic in &subscribe {
            imux_kernel::pattern_allowed(topic)?;
        }
        let provide: Option<Object> = field(def, "provide")?;
        let mut methods = Vec::new();
        for (method, f) in provide.iter().flat_map(|provide| provide.iter()) {
            let method = method.as_str().to_owned();
            // The session's own stay its own: a plugin adds, never
            // replaces what imux answers.
            if crate::api::find(&method).is_some() {
                return Err(format!("{method}: the session's own method"));
            }
            let f = rune::from_value::<Function>(f.clone())
                .map_err(|err| format!("{method}: {err}"))?;
            methods.push((method, callback(f)));
        }
        let event: Option<Function> = field(def, "event")?;
        Ok(crate::script_service::ServiceDef {
            name,
            subscribe,
            methods,
            event: event.map(callback),
        })
    };
    with(|r| match read() {
        _ if r.refused_in_segment("imux::service") => {}
        Ok(def) if !r.starting => r.errors.push(format!(
            "imux::service({:?}): only while the session starts",
            def.name
        )),
        Ok(def) => {
            if r.services.iter().any(|known| known.name == def.name) {
                r.duplicate("imux::service", &def.name);
            }
            r.services.retain(|known| known.name != def.name);
            r.services.push(def);
        }
        Err(why) => r.errors.push(format!("imux::service: {why}")),
    });
}

/// How deep a value crossing to JSON may nest (and how deep a script's
/// source may): deeper, or a value holding itself, is refused, never
/// followed until the stack is gone. Rune's own operations that follow a
/// value (`==`, `<`, hashing, `{:?}`) stop at the same depth (its patch,
/// `vendor/README.md`).
const MOST_NESTING: usize = 256;

/// How many values a value crossing to JSON may hold, counted as they
/// are written: a list shared at every level (`n = [v, v]; v = n`) is
/// written whole each time it is met, 2^depth values for a few dozen
/// held, so the count, not the depth, is what bounds it.
const MOST_VALUES: usize = 100_000;

/// How much text a value crossing to JSON may write (strings and keys,
/// and a few bytes a value): what one kernel message may carry
/// ([`imux_kernel::read::MOST_LINE`]).
const MOST_BYTES: usize = imux_kernel::read::MOST_LINE;

/// `value` as JSON, written as Rune's own serialization writes it (unit
/// and `None` null, a character a string, a tuple a list, bytes a list of
/// numbers): refused when it nests deeper than [`MOST_NESTING`] (a list
/// holding itself nests for ever), holds more than [`MOST_VALUES`] values
/// or writes more than [`MOST_BYTES`].
pub(crate) fn json_of(value: &Value) -> Result<serde_json::Value, String> {
    Written::default().json(value, 0)
}

/// What a value written as JSON has written so far.
#[derive(Default)]
struct Written {
    values: usize,
    bytes: usize,
}

impl Written {
    /// `n` more bytes written: refused past [`MOST_BYTES`].
    fn bytes(&mut self, n: usize) -> Result<(), String> {
        self.bytes = self.bytes.saturating_add(n);
        if self.bytes > MOST_BYTES {
            return Err(format!(
                "more than {} MiB as JSON: refused",
                MOST_BYTES >> 20
            ));
        }
        Ok(())
    }

    /// `value`, at `depth`, as JSON.
    fn json(&mut self, value: &Value, depth: usize) -> Result<serde_json::Value, String> {
        use rune::TypeHash as _;
        use serde_json::Value as Json;
        if depth > MOST_NESTING {
            return Err(format!(
                "nested more than {MOST_NESTING} deep, or holds itself"
            ));
        }
        self.values += 1;
        if self.values > MOST_VALUES {
            return Err(format!(
                "more than {MOST_VALUES} values (a list held in many places is counted in each)"
            ));
        }
        // A value's punctuation, at least.
        self.bytes(8)?;
        let hash = value.type_hash();
        let gone = |err: rune::runtime::RuntimeError| err.to_string();
        let items = |items: &[Value], written: &mut Self| {
            items
                .iter()
                .map(|item| written.json(item, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Json::Array)
        };
        if hash == rune::runtime::Vec::HASH {
            let vec = value.borrow_ref::<rune::runtime::Vec>().map_err(gone)?;
            items(&vec, self)
        } else if hash == rune::runtime::OwnedTuple::HASH {
            let tuple = value.borrow_tuple_ref().map_err(gone)?;
            // `()` is the empty tuple: unit, null as elsewhere.
            if tuple.is_empty() {
                Ok(Json::Null)
            } else {
                items(&tuple, self)
            }
        } else if hash == Object::HASH {
            let object = value.borrow_ref::<Object>().map_err(gone)?;
            let mut map = serde_json::Map::new();
            for (key, item) in object.iter() {
                self.bytes(key.len())?;
                map.insert(key.as_str().to_owned(), self.json(item, depth + 1)?);
            }
            Ok(Json::Object(map))
        } else if hash == Option::<Value>::HASH {
            let option = value.borrow_ref::<Option<Value>>().map_err(gone)?;
            match &*option {
                Some(inner) => self.json(inner, depth + 1),
                None => Ok(Json::Null),
            }
        } else if hash == rune::alloc::String::HASH {
            let text = value.borrow_string_ref().map_err(gone)?;
            self.bytes(text.len())?;
            Ok(Json::String((*text).to_owned()))
        } else if hash == rune::runtime::Bytes::HASH {
            let bytes = value.borrow_ref::<rune::runtime::Bytes>().map_err(gone)?;
            self.bytes(bytes.len().saturating_mul(4))?;
            Ok(Json::Array(
                bytes.as_slice().iter().map(|b| Json::from(*b)).collect(),
            ))
        } else if let Ok(b) = value.as_bool() {
            Ok(Json::Bool(b))
        } else if let Ok(n) = value.as_signed() {
            Ok(Json::from(n))
        } else if let Ok(n) = value.as_unsigned() {
            Ok(Json::from(n))
        } else if let Ok(x) = value.as_float() {
            // As serde_json writes a float it cannot: NaN and the
            // infinities are null.
            Ok(Json::from(x))
        } else if let Ok(c) = value.as_char() {
            Ok(Json::String(c.to_string()))
        } else if value.into_unit().is_ok() {
            Ok(Json::Null)
        } else {
            Err(format!("a {} is not told as JSON", value.type_info()))
        }
    }
}

/// How deep `source`'s brackets nest, at most (strings and comments not
/// told apart: a bound, not a parse).
fn nesting(source: &str) -> usize {
    let (mut depth, mut most) = (0_usize, 0_usize);
    for c in source.chars() {
        match c {
            '(' | '[' | '{' => {
                depth += 1;
                most = most.max(depth);
            }
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    most
}

// Rune hands its functions their arguments by value.
#[allow(clippy::needless_pass_by_value)]
fn publish(topic: &str, data: Value) {
    let data = match json_of(&data) {
        Ok(data) => data,
        Err(err) => {
            with(|r| r.errors.push(format!("imux::publish({topic:?}): {err}")));
            return;
        }
    };
    with(|r| {
        if r.refused_in_segment("imux::publish") {
            return;
        }
        if let Err(why) = imux_kernel::topic_allowed(topic) {
            r.errors.push(format!("imux::publish: {why}"));
        } else if let Some(service) = r.serving.clone() {
            // The kernel refuses a service the session's own topics: none
            // is heard, none kept.
            if !imux_kernel::HOST_TOPICS
                .iter()
                .any(|prefix| topic.starts_with(prefix))
            {
                r.publishing_now(topic, &service);
            }
            if !r.hand("imux::publish", json_bytes(&data)) {
                return;
            }
            r.acted += 1;
            r.published.push((topic.to_owned(), data));
        } else {
            // Heard in its chain when the session publishes it, if it
            // does ([`causing`]): one refused or dropped leaves nothing.
            let chain = r.chain;
            r.queue(Action::Publish(topic.to_owned(), data, chain));
        }
    });
}

/// Service `service`'s publish of `topic` refused by the kernel (a topic
/// kept for another extension, one of the session's own): never heard,
/// so it leaves no mark on the next event of its topic; `why` is said.
pub(crate) fn publish_refused(service: &str, topic: &str, why: &str) {
    with(|r| {
        r.errors.push(format!("{service}: imux::publish: {why}"));
        if let Some(at) = r
            .publishing
            .iter()
            .rposition(|said| said.topic == topic && said.by == service)
        {
            r.publishing.remove(at);
        }
    });
}

/// The session's turn is over: every service's publish was routed by
/// now, and what was not heard (dropped, refused) never will be.
pub(crate) fn turn_over() {
    with(|r| r.publishing.clear());
}

/// The services the scripts declared.
pub(crate) fn services() -> Vec<crate::script_service::ServiceDef> {
    with(|r| r.services.clone())
}

/// Service `name`'s function runs now, or none does.
pub(crate) fn serving(name: Option<&str>) {
    with(|r| r.serving = name.map(str::to_owned));
}

/// The chain service `service`'s `event` function runs in, hearing
/// `topic`: one deeper than the chain it was published in, when one of
/// the scripts (or their services) published it, else the chain now (one
/// from outside: none). None, and that said, when that is
/// [`MOST_DEPTH`] deep: a listener and a service answering each other
/// stop as a listener publishing what it hears does.
pub(crate) fn service_hears(service: &str, topic: &str) -> Option<Chain> {
    with(|r| {
        let chain = r
            .published_at(topic, service)
            .or(r.caused)
            .map_or(r.chain, Chain::deeper);
        if chain.depth >= MOST_DEPTH {
            r.errors.push(format!(
                "service {service}: topic {topic}: heard {MOST_DEPTH} publishes and triggers deep, its event function not run (answering what it hears?)"
            ));
            return None;
        }
        Some(chain)
    })
}

/// What a service's function published.
pub(crate) fn take_published() -> Vec<(String, serde_json::Value)> {
    with(|r| {
        let published = std::mem::take(&mut r.published);
        r.taken(published.iter().map(|(_, data)| json_bytes(data)).sum());
        published
    })
}

/// Keeps `why` to say: something a script did went wrong.
pub(crate) fn fail(why: String) {
    with(|r| r.errors.push(why));
}

/// How long a task no one told of again stays: then it is dropped, its
/// script gone quiet (a loop that failed before its `done`).
pub(crate) const TASK_STALE: Duration = Duration::from_secs(60);

/// The most tasks the scripts show at once.
const MOST_TASKS: usize = 64;

/// The most characters of a task's name, and of its text (its first line
/// only): the rest cut. The monitor shows a row of each.
const MOST_TASK_NAME: usize = 64;
const MOST_TASK_TEXT: usize = 256;

/// The most of what the scripts asked for that waits to be done: more
/// is dropped, counted and said, so a script asking without end (a
/// listener triggering what it hears, twice) never takes the memory.
pub(crate) const MOST_QUEUED: usize = 4096;

/// The most bytes the scripts hand imux not yet taken ([`Registry::hand`]).
const MOST_HANDED: usize = 64 << 20;

/// About how many bytes `value` holds: its texts and keys, a few for
/// each of the rest.
fn json_bytes(value: &serde_json::Value) -> usize {
    use serde_json::Value;
    match value {
        Value::String(text) => text.len(),
        Value::Array(items) => items.iter().map(json_bytes).sum::<usize>() + 8,
        Value::Object(map) => {
            map.iter()
                .map(|(key, value)| key.len() + json_bytes(value))
                .sum::<usize>()
                + 8
        }
        _ => 8,
    }
}

/// The most the session does of what the scripts asked for a turn: the
/// rest waits for the next, the loop woken for it.
pub(crate) const MOST_A_TURN: usize = 1024;

/// How many triggers deep a listener may trigger again: deeper is
/// refused, so a listener triggering what it hears stops.
pub(crate) const MOST_DEPTH: usize = 8;

/// The most calls waiting for their answers at once.
const MOST_WAITING: usize = 1024;

/// The most listeners, and the most timers, the scripts hold at once.
const MOST_LISTENERS: usize = 1024;

/// The most of each kind the scripts register: hooks (`imux::on`),
/// output watches (`imux::on_output`), and commands, segments, panes and
/// actions of new names. A hook that adds one each time it runs is
/// refused there, never doubling until a focus freezes the session:
/// their memory is the session's, not the scripts' own counted.
const MOST_HOOKS: usize = 1024;

/// The most errors kept between two turns: past that, counted and said
/// as a count (a loop failing a million times holds no million lines).
const MOST_ERRORS: usize = 256;

/// What went wrong since last said, held to [`MOST_ERRORS`].
#[derive(Default)]
struct Errors {
    said: Vec<String>,
    over: u64,
}

impl Errors {
    fn push(&mut self, error: String) {
        if self.said.len() < MOST_ERRORS {
            self.said.push(error);
        } else {
            self.over += 1;
        }
    }
}
const MOST_TIMERS: usize = 256;

/// The most programs the scripts run at once.
const MOST_PROGRAMS: usize = 32;

/// The shortest `imux::every`: a timer more often is run this often.
const SHORTEST_EVERY: Duration = Duration::from_millis(50);

/// The most lines a program hands its script a turn: the rest wait,
/// its readers with them, so a flood never holds the session.
const LINES_A_TURN: usize = 256;

/// The most stderr lines of a program with no `on_error` written to the
/// log: the rest counted.
const MOST_LOGGED: u64 = 20;

/// `()`, as a script compares it (`error == ()`).
fn unit() -> Value {
    rune::to_value(()).unwrap_or_else(|_| Value::empty())
}

/// A new number: a call's, a timer's, a program's.
fn next_id(r: &mut Registry) -> u64 {
    r.last_id += 1;
    r.last_id
}

/// `value` as JSON, or why not, said as `what`'s.
fn json_for(what: &str, value: &Value) -> Result<serde_json::Value, String> {
    json_of(value).map_err(|err| format!("{what}: {err}"))
}

// Rune hands its functions their arguments by value.
#[allow(clippy::needless_pass_by_value)]
fn progress(name: &str, state: Value) {
    let read = || -> Result<(Option<f64>, String), String> {
        let state = json_for("imux::progress", &state)?;
        let state = match state {
            serde_json::Value::Null => serde_json::json!({}),
            state @ serde_json::Value::Object(_) => state,
            _ => return Err("its state is #{ value, text }".to_owned()),
        };
        let value = match &state["value"] {
            serde_json::Value::Null => None,
            serde_json::Value::Number(n) => n.as_f64().map(|n| n.clamp(0.0, 100.0)),
            _ => return Err("value: 0 to 100, or () when busy with no measure".to_owned()),
        };
        let text = match &state["text"] {
            serde_json::Value::Null => String::new(),
            serde_json::Value::String(text) => text.clone(),
            _ => return Err("text: a string".to_owned()),
        };
        Ok((value, text))
    };
    let told = read();
    with(|r| match told {
        // Each draw would set it again, and the monitor draw again.
        _ if r.refused_in_segment("imux::progress") => {}
        Ok((value, text)) => {
            let script = r.script.name.clone();
            set_task(r, &script, name, value, text, None);
        }
        Err(why) => r.errors.push(format!("imux::progress({name:?}): {why}")),
    });
}

/// `text`'s first line, at most `most` characters of it.
fn first_line(text: &str, most: usize) -> &str {
    let line = text.lines().next().unwrap_or_default();
    line.char_indices()
        .nth(most)
        .map_or(line, |(end, _)| &line[..end])
}

/// Task `name` of `script` set: made when new, told again when not; its
/// name and text cut to a row's ([`MOST_TASK_NAME`], [`MOST_TASK_TEXT`]).
fn set_task(
    r: &mut Registry,
    script: &str,
    name: &str,
    value: Option<f64>,
    text: String,
    program: Option<u64>,
) {
    let name = first_line(name, MOST_TASK_NAME);
    let text = if text.len() > MOST_TASK_TEXT || text.contains(['\n', '\r']) {
        first_line(&text, MOST_TASK_TEXT).to_owned()
    } else {
        text
    };
    let at = Instant::now();
    if let Some(task) = r.tasks.iter_mut().find(|task| {
        task.script == script
                && task.name == name
                // Two runs of one name: a row each, each going with its own.
                && (program.is_none() || task.program.is_none() || task.program == program)
    }) {
        task.value = value;
        task.text = text;
        task.at = at;
        // Told of by name while its program runs: still that program's.
        task.program = program.or(task.program);
        r.tasks_set += 1;
        return;
    }
    if r.tasks.len() >= MOST_TASKS {
        // One error for all its tasks refused: said once.
        r.errors.push(format!(
            "{script}: imux::progress: {MOST_TASKS} tasks in progress already; more refused until some are done"
        ));
        return;
    }
    r.tasks_set += 1;
    r.tasks.push(Task {
        script: script.to_owned(),
        name: name.to_owned(),
        value,
        text,
        at,
        program,
    });
}

fn done(name: &str) {
    // As set: cut as it was.
    let name = first_line(name, MOST_TASK_NAME);
    with(|r| {
        if r.refused_in_segment("imux::done") {
            return;
        }
        let script = r.script.name.clone();
        r.tasks
            .retain(|task| !(task.script == script && task.name == name));
    });
}

/// Drops the tasks no one told of again for [`TASK_STALE`]: never one a
/// program still running holds (an `imux::task` says nothing as it
/// runs; it goes as its program ends).
fn retain_live_tasks(r: &mut Registry) {
    let programs = &r.programs;
    r.tasks.retain(|task| {
        task.at.elapsed() < TASK_STALE || task.program.is_some_and(|id| programs.contains_key(&id))
    });
}

/// A task: its script (the monitor's chip), name, value (none: busy),
/// text, and how long since it was told.
pub(crate) type TaskRow = (String, String, Option<f64>, String, Duration);

/// The tasks in progress, the stale dropped first.
pub(crate) fn tasks() -> Vec<TaskRow> {
    with(|r| {
        retain_live_tasks(r);
        task_rows(r)
    })
}

/// The tasks in progress, the stale dropped first, if they changed since
/// `seen` (how many there were, how many times one was set) was taken:
/// none when not, nothing copied.
pub(crate) fn tasks_changed(seen: &mut (usize, u64)) -> Option<Vec<TaskRow>> {
    with(|r| {
        retain_live_tasks(r);
        // Any task gone or made changes how many; one told again, how
        // many times one was set.
        let now = (r.tasks.len(), r.tasks_set);
        if now == *seen {
            return None;
        }
        *seen = now;
        Some(task_rows(r))
    })
}

fn task_rows(r: &Registry) -> Vec<TaskRow> {
    r.tasks
        .iter()
        .map(|task| {
            (
                task.script.clone(),
                task.name.clone(),
                task.value,
                task.text.clone(),
                task.at.elapsed(),
            )
        })
        .collect()
}

#[allow(clippy::needless_pass_by_value)]
fn call_method(method: &str, params: Value, f: Function) {
    let params = json_for(&format!("imux::call({method:?})"), &params);
    with(|r| {
        let params = match params {
            Ok(serde_json::Value::Null) => serde_json::json!({}),
            Ok(params) => params,
            Err(why) => {
                r.errors.push(why);
                return;
            }
        };
        let f = Callback::of(r, f);
        queue_call(r, method, params, Answer::Function(f));
    });
}

/// Queues a call of `method`, its answer for `answer`, as the role in
/// effect.
fn queue_call(r: &mut Registry, method: &str, params: serde_json::Value, answer: Answer) {
    if r.waiting.len() >= MOST_WAITING {
        r.errors.push(format!(
            "imux::call({method:?}): {MOST_WAITING} calls wait for their answers already"
        ));
        // A program is told: it may wait on the number it gave.
        if let Answer::Program { program, id } = answer
            && let Some(running) = r.programs.get_mut(&program)
        {
            let why = Err("too many calls wait for their answers".to_owned());
            running
                .process
                .write(crate::script_program::reply(&id, &why).into_bytes());
        }
        return;
    }
    let id = next_id(r);
    r.waiting
        .insert(id, (answer, method.to_owned(), r.role, r.chain));
    r.queue(Action::Call {
        method: method.to_owned(),
        params,
        id,
        chain: r.chain,
    });
}

/// The answer to call `id` (an [`Action::Call`]): handed to the function
/// waiting for it (`|answer, error|`: the answer and none, or `()` and
/// `Some(why)`; as the role it was called as) or
/// written to the program that asked.
pub(crate) fn answer(id: u64, result: Result<serde_json::Value, String>) {
    let Some((waiting, method, role, chain)) = with(|r| r.waiting.remove(&id)) else {
        return;
    };
    in_chain(chain, || answer_waiting(waiting, &method, role, result));
}

/// [`answer`]'s work, at the depth the call was made.
fn answer_waiting(
    waiting: Answer,
    method: &str,
    role: Option<Role>,
    result: Result<serde_json::Value, String>,
) {
    match waiting {
        Answer::Function(f) => {
            let (answer, error) = match result {
                Ok(value) => (crate::script_service::rune_of(value), None),
                Err(why) => (unit(), Some(why)),
            };
            acting(role, || {
                let _: Option<Value> =
                    call(&format!("imux::call({method:?})"), &f, (answer, error));
            });
        }
        Answer::Program { program, id } => {
            let line = crate::script_program::reply(&id, &result);
            write_to(program, line.into_bytes());
        }
    }
}

/// Why `name` may not name an action, if it may not: lowercase words
/// (letters, digits, `_`) between dots or dashes, none of imux's commands.
pub(crate) fn action_name_refused(name: &str) -> Option<String> {
    let word = |word: &str| {
        !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    if !name.split(['.', '-']).all(word) {
        return Some(format!(
            "{name:?} is no action name: lowercase words, dots or dashes between them"
        ));
    }
    // A listener of the session's topic would hear the action instead.
    if let Some(prefix) = imux_kernel::HOST_TOPICS
        .iter()
        .find(|prefix| name.starts_with(**prefix))
    {
        return Some(format!(
            "{name:?}: {prefix}* are the session's topics, listened to as such"
        ));
    }
    crate::server::command_name_refused(name)
}

fn action(def: &Object) {
    let read = || -> Result<(String, String, Vec<Param>), String> {
        let name: String = field(def, "name")?.ok_or("an action needs a name")?;
        if let Some(why) = action_name_refused(&name) {
            return Err(why);
        }
        let description: Option<String> = field(def, "description")?;
        let given: Option<Object> = field(def, "params")?;
        let mut params = Vec::new();
        for (param, kind) in given.iter().flat_map(|given| given.iter()) {
            let param = param.as_str().to_owned();
            let kind: String =
                rune::from_value(kind.clone()).map_err(|err| format!("{param}: {err}"))?;
            let (kind, required) = match kind.strip_suffix('?') {
                Some(kind) => (kind, false),
                None => (kind.as_str(), true),
            };
            let kind = Kind::named(kind).ok_or_else(|| {
                format!("{name}: {param}: {kind:?}: string, number, bool or any (a ? after it: may be left out)")
            })?;
            params.push(Param {
                name: param,
                kind,
                required,
            });
        }
        params.sort_by(|a, b| a.name.cmp(&b.name));
        Ok((name, description.unwrap_or_default(), params))
    };
    let read = read();
    with(|r| match read {
        _ if r.refused_in_segment("imux::action") => {}
        Ok((name, description, params)) => {
            let script = r.script.name.clone();
            if let Some(known) = r.defined.iter().find(|known| known.name == name)
                && known.script != script
            {
                let why = format!(
                    "imux::action({name:?}): script {} registered it",
                    known.script
                );
                r.errors.push(why);
                return;
            }
            if !r.defined.iter().any(|known| known.name == name)
                && r.full("imux::action", &name, r.defined.len())
            {
                return;
            }
            r.defined.retain(|known| known.name != name);
            r.defined.push(ActionDef {
                name,
                description,
                params,
                script,
            });
        }
        Err(why) => r.errors.push(format!("imux::action: {why}")),
    });
}

#[allow(clippy::needless_pass_by_value)]
fn listen(name: &str, to: Value) {
    let target = if let Ok(program) = to.borrow_ref::<Program>() {
        Ok(Target::Program(program.id))
    } else {
        rune::from_value::<Function>(to)
            .map_err(|_| "a function, or a program imux::spawn started".to_owned())
            .map(|f| with(|r| Target::Function(Callback::of(r, f))))
    };
    with(|r| {
        if r.refused_in_segment("imux::listen") {
            return;
        }
        let why = match target {
            Err(why) => why,
            Ok(_) if r.listeners.len() >= MOST_LISTENERS => {
                format!("{MOST_LISTENERS} listeners already")
            }
            Ok(to) => match imux_kernel::pattern_allowed(name) {
                Ok(()) => {
                    r.listeners.push(Listener {
                        name: name.to_owned(),
                        to,
                        role: r.role,
                    });
                    return;
                }
                Err(why) => why,
            },
        };
        r.errors.push(format!("imux::listen({name:?}): {why}"));
    });
}

#[allow(clippy::needless_pass_by_value)]
fn trigger(name: &str, params: Value) {
    let params = json_for(&format!("imux::trigger({name:?})"), &params);
    with(|r| {
        match params {
            // One error for all, said once: a fan-out reaches it many times.
            // A timer refused so is cancelled ([`run_timers`]): it would
            // be refused each time.
            Ok(_) if r.chain.depth >= MOST_DEPTH => {
                r.refused_timer = r.refused_timer.or(r.in_timer);
                r.errors.push(format!(
                    "imux::trigger: refused {MOST_DEPTH} triggers deep (a listener triggering what it hears?)"
                ));
            }
            Ok(params) => r.queue(Action::Trigger(name.to_owned(), params, r.chain)),
            Err(why) => r.errors.push(why),
        }
    });
}

/// The actions the scripts registered, as `action.list` gives them:
/// name, description, parameters (each its type, `?` after one that may
/// be left out) and the script that registered it.
pub(crate) fn actions() -> Vec<serde_json::Value> {
    with(|r| {
        r.defined
            .iter()
            .map(|def| {
                let params: serde_json::Map<String, serde_json::Value> = def
                    .params
                    .iter()
                    .map(|param| {
                        let kind = param.kind.name();
                        let kind = if param.required {
                            kind.to_owned()
                        } else {
                            format!("{kind}?")
                        };
                        (param.name.clone(), serde_json::Value::String(kind))
                    })
                    .collect();
                serde_json::json!({
                    "name": def.name,
                    "description": def.description,
                    "params": params,
                    "script": def.script,
                })
            })
            .collect()
    })
}

/// `params` checked against action `name`'s: an object (null is none),
/// each required one given, none it does not take, each of its type; a
/// string given for a number or a bool (a command line's words) read as
/// one. The parameters as checked, or why not.
pub(crate) fn checked(
    name: &str,
    params: serde_json::Value,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let def = with(|r| r.defined.iter().find(|def| def.name == name).cloned())
        .ok_or_else(|| format!("no action {name}"))?;
    let mut given = match params {
        serde_json::Value::Null => serde_json::Map::new(),
        serde_json::Value::Object(given) => given,
        _ => return Err(format!("{name}: its parameters are an object")),
    };
    if let Some(unknown) = given
        .keys()
        .find(|key| !def.params.iter().any(|param| param.name == **key))
    {
        let takes: Vec<&str> = def.params.iter().map(|param| param.name.as_str()).collect();
        return Err(format!(
            "{name} takes no {unknown}; it takes {}",
            if takes.is_empty() {
                "nothing".to_owned()
            } else {
                takes.join(", ")
            }
        ));
    }
    for param in &def.params {
        match given.get_mut(&param.name) {
            None | Some(serde_json::Value::Null) if param.required => {
                return Err(format!(
                    "{name} needs {} (a {})",
                    param.name,
                    param.kind.name()
                ));
            }
            None | Some(serde_json::Value::Null) => {}
            Some(value) if param.kind.holds(value) => {}
            Some(serde_json::Value::String(word)) => {
                *value_of(&mut given, &param.name) = param
                    .kind
                    .read(word)
                    .map_err(|why| format!("{name}: {}: {why}", param.name))?;
            }
            Some(value) => {
                return Err(format!(
                    "{name}: {}: a {}, not {value}",
                    param.name,
                    param.kind.name()
                ));
            }
        }
    }
    Ok(given)
}

/// Whether `role` (none: the session's own) may trigger action `name`
/// with `params`: an operator may (an action runs code), its parameters
/// checked ([`checked`]). The parameters as checked, or why not.
pub(crate) fn may_trigger(
    name: &str,
    params: serde_json::Value,
    role: Option<Role>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    if let Some(role) = role
        && role < Role::Operator
    {
        return Err(format!(
            "triggering {name} needs the operator role; the caller is {}",
            role.name()
        ));
    }
    checked(name, params)
}

/// The value of `key` in `map`, there already.
fn value_of<'a>(
    map: &'a mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> &'a mut serde_json::Value {
    map.entry(key).or_insert(serde_json::Value::Null)
}

/// `words` (`env=prod force=true`, `msg="two words"`) as action `name`'s
/// parameters, each read as its type.
pub(crate) fn words_of(
    name: &str,
    words: &str,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let def = with(|r| r.defined.iter().find(|def| def.name == name).cloned());
    let mut given = serde_json::Map::new();
    for word in imux_kernel::params::split_line(words) {
        let (key, value) = word
            .split_once('=')
            .ok_or_else(|| format!("{word:?}: a parameter is key=value"))?;
        // An `any` reads as JSON (`n=[1,2]`), else as text; the others
        // as their types, when checked.
        let any = def.as_ref().is_some_and(|def| {
            def.params
                .iter()
                .any(|param| param.name == key && param.kind == Kind::Any)
        });
        let value = if any {
            Kind::Any.read(value)?
        } else {
            serde_json::Value::String(value.to_owned())
        };
        given.insert(key.to_owned(), value);
    }
    checked(name, serde_json::Value::Object(given))
}

/// What host command `command` (`trigger`) completes `rest`, the words
/// after it, to: an action's name while it is typed, then the
/// parameters not given yet (`trigger deploy env=`), each with a note.
pub(crate) fn complete(command: &str, rest: &str) -> Vec<(String, String)> {
    let defined = with(|r| r.defined.clone());
    let Some((name, given)) = rest.split_once(' ') else {
        return defined
            .iter()
            .filter(|def| def.name.starts_with(rest))
            .map(|def| (format!("{command} {} ", def.name), def.description.clone()))
            .collect();
    };
    let Some(def) = defined.iter().find(|def| def.name == name) else {
        return Vec::new();
    };
    // Inside a quote a value is being typed: a completion would end it.
    if given.matches('"').count() % 2 == 1 {
        return Vec::new();
    }
    // A last word half typed (`fo`, no `=` yet) is a parameter's name
    // begun: completed in its place.
    // A value being typed (`env=pr`): nothing to offer.
    let (done, begun) = match given.rsplit_once(' ') {
        _ if given.is_empty() || given.ends_with(' ') => (given.trim_end(), ""),
        Some((done, last)) if !last.contains('=') => (done.trim_end(), last),
        None if !given.contains('=') => ("", given),
        _ => return Vec::new(),
    };
    let words = imux_kernel::params::split_line(done);
    def.params
        .iter()
        .filter(|param| {
            param.name.starts_with(begun)
                && !words.iter().any(|word| {
                    word.split_once('=')
                        .is_some_and(|(key, _)| key == param.name)
                })
        })
        .map(|param| {
            let line = if done.is_empty() {
                format!("{command} {name} {}=", param.name)
            } else {
                format!("{command} {name} {done} {}=", param.name)
            };
            let note = if param.required {
                param.kind.name().to_owned()
            } else {
                format!("{}, may be left out", param.kind.name())
            };
            (line, note)
        })
        .collect()
}

/// Action `name` triggered with `params` (checked), in `chain`
/// ([`Action::Trigger`]): its listeners run, each held to the role it
/// listened with and `role`, the trigger's, one deeper in the chain (a
/// new one when `chain` is 0 deep). A program listening is written a line, and from then on acts
/// as `role` at most ([`heard_by_program`]). How many heard it.
pub(crate) fn fire(
    name: &str,
    params: &serde_json::Map<String, serde_json::Value>,
    role: Option<Role>,
    chain: Chain,
) -> usize {
    let listeners: Vec<Listener> = with(|r| {
        r.listeners
            .iter()
            .filter(|listener| listener.name == name)
            .cloned()
            .collect()
    });
    let chain = chain.deeper();
    in_chain(chain, || fired(name, params, role, chain, &listeners));
    listeners.len()
}

/// [`fire`]'s work: `listeners` told, in `chain`.
fn fired(
    name: &str,
    params: &serde_json::Map<String, serde_json::Value>,
    role: Option<Role>,
    chain: Chain,
    listeners: &[Listener],
) {
    let params = serde_json::Value::Object(params.clone());
    let what = format!("listen {name:?}");
    for listener in listeners {
        match &listener.to {
            Target::Function(f) if !may_run(f, &what) => {}
            Target::Function(f) => acting(role, || {
                acting(listener.role, || {
                    let _: Option<Value> =
                        call(&what, f, (crate::script_service::rune_of(params.clone()),));
                });
            }),
            Target::Program(program)
                if !within_budget(Ran::Program(*program), RUNS, &what, true) => {}
            Target::Program(program) => {
                // As a function's run is: the caller's role, narrowed to
                // the one the listener was registered with.
                let role = acting(role, || acting(listener.role, || with(|r| r.role)));
                heard_by_program(*program, role, chain, &format!("action {name}"));
                let line = serde_json::json!({ "action": name, "params": params });
                write_to(*program, format!("{line}\n").into_bytes());
            }
        }
    }
}

/// Program `program` is told `what`, from a caller of role `by` (none:
/// the session's own): what it asks from then on is held to `by` too.
/// What a program asks cannot be tied to what it was told, so the least
/// role that ever told it anything is the most it acts as; said when it
/// is lowered. Told something shallower within [`TOLD_FOR`] of something
/// deeper (a topic of no chain between a ping-pong's pings), it keeps
/// the deeper, and when it was told it: its answers to either cannot be
/// told apart, and the shallower must not start its loop afresh.
fn heard_by_program(program: u64, by: Option<Role>, chain: Chain, what: &str) {
    with(|r| {
        if let Some(running) = r.programs.get_mut(&program) {
            let deeper_kept = running
                .told_at
                .is_some_and(|at| at.elapsed() < TOLD_FOR && running.told.depth > chain.depth);
            if !deeper_kept {
                running.told = chain;
                running.told_at = Some(Instant::now());
            }
        }
    });
    let Some(by) = by else {
        return;
    };
    with(|r| {
        let Some(running) = r.programs.get_mut(&program) else {
            return;
        };
        if running.role.is_some_and(|role| role <= by) {
            return;
        }
        running.role = Some(by);
        let why = format!(
            "program {}: acts as {} from now: it heard {what} from one",
            running.name,
            by.name()
        );
        r.errors.push(why);
    });
}

/// Whether topic `topic`'s events come from the session alone: one of
/// its own topics (only an admin publishes them), never an action's
/// (`action.`), published for whoever triggered it.
fn host_published(topic: &str) -> bool {
    !topic.starts_with("action.")
        && imux_kernel::HOST_TOPICS
            .iter()
            .any(|prefix| topic.starts_with(prefix))
}

/// The topics the scripts listen to, for the kernel to send them: every
/// name listened to, an action's too, so a topic published under an
/// action's name is heard and said ([`heard`]).
pub(crate) fn topics() -> std::collections::BTreeSet<String> {
    with(|r| {
        r.listeners
            .iter()
            .map(|listener| listener.name.clone())
            .collect()
    })
}

/// The kernel's event `topic` heard: told to each listener of a pattern
/// it matches (`#{ topic, data }`), as the role it listened with and at
/// most an operator's, whoever published it (any operator may), unless
/// the session alone publishes it ([`host_published`]); a program told
/// acts as that from then on. A topic named as an action is the action's:
/// its listeners hear the action's triggers, not the topic, and that is
/// said.
pub(crate) fn heard(topic: &str, data: &serde_json::Value) {
    let listeners: Vec<Listener> = with(|r| {
        if let Some(def) = r.defined.iter().find(|def| def.name == topic) {
            let why = format!(
                "topic {topic} published, but {topic} is script {}'s action: its listeners hear the action's triggers, not the topic's events (one of the two wants another name)",
                def.script
            );
            r.errors.push(why);
        }
        r.listeners
            .iter()
            .filter(|listener| {
                imux_kernel::matches(&listener.name, topic)
                    && !r.defined.iter().any(|def| def.name == listener.name)
            })
            .cloned()
            .collect()
    });
    let by = (!host_published(topic)).then_some(Role::Operator);
    // One the scripts published, or the session's own a script's command
    // caused: heard one deeper than it was said, in its chain.
    let deeper = with(|r| {
        r.published_at(topic, crate::script_service::LISTENING)
            .or(r.caused)
    })
    .map(Chain::deeper);
    if let Some(chain) = deeper
        && chain.depth >= MOST_DEPTH
        && !listeners.is_empty()
    {
        with(|r| {
            r.errors.push(format!(
                "topic {topic}: heard {MOST_DEPTH} publishes and triggers deep, its listeners not run (answering what they hear?)"
            ));
        });
        return;
    }
    in_chain(deeper.unwrap_or_else(chain), || {
        heard_by(topic, data, by, listeners);
    });
}

/// `listeners` told of `topic`'s `data`, as `by`, at the depth now.
fn heard_by(topic: &str, data: &serde_json::Value, by: Option<Role>, listeners: Vec<Listener>) {
    for listener in listeners {
        let what = format!("listen {:?}", listener.name);
        match &listener.to {
            Target::Function(f) if !may_run(f, &what) => {}
            Target::Function(f) => acting(by, || {
                acting(listener.role, || {
                    let event = serde_json::json!({ "topic": topic, "data": data });
                    let _: Option<Value> = call(&what, f, (crate::script_service::rune_of(event),));
                });
            }),
            Target::Program(program)
                if !within_budget(Ran::Program(*program), RUNS, &what, true) => {}
            Target::Program(program) => {
                let by = acting(by, || acting(listener.role, || with(|r| r.role)));
                heard_by_program(*program, by, chain(), &format!("topic {topic}"));
                let line = serde_json::json!({ "event": topic, "data": data });
                write_to(*program, format!("{line}\n").into_bytes());
            }
        }
    }
}

fn after(ms: i64, f: Function) -> i64 {
    timer("imux::after", ms, None, f)
}

fn every(ms: i64, f: Function) -> i64 {
    let every = Duration::from_millis(u64::try_from(ms).unwrap_or(0)).max(SHORTEST_EVERY);
    timer("imux::every", ms, Some(every), f)
}

/// A timer of `f` due in `ms`, and every `every` after if given: its
/// number, 0 when refused. One made by a timer's function waits
/// [`SHORTEST_EVERY`] at least: `imux::after(0, ..)` chained from itself
/// runs as often as `imux::every` may, never as fast as the loop turns.
fn timer(what: &str, ms: i64, every: Option<Duration>, f: Function) -> i64 {
    with(|r| {
        if r.refused_in_segment(what) {
            return 0;
        }
        r.acted += 1;
        let Ok(ms) = u64::try_from(ms) else {
            r.errors.push(format!(
                "{what}({ms}): a time to wait is 0 or more milliseconds"
            ));
            return 0;
        };
        if r.timers.len() >= MOST_TIMERS {
            r.errors
                .push(format!("{what}: {MOST_TIMERS} timers already"));
            return 0;
        }
        let id = next_id(r);
        let f = Callback::of(r, f);
        let mut wait = Duration::from_millis(ms);
        // Made by a timer or a listener: never at once, so a chain through
        // timers waits between its turns rather than spinning.
        if r.in_timer.is_some() || r.chain.depth > 0 {
            wait = wait.max(SHORTEST_EVERY);
        }
        let repeats = every.is_some() || r.in_timer.is_some();
        if repeats && r.chain.depth > 0 && looping(r, what) {
            return 0;
        }
        r.timers.push(Timer {
            id,
            due: Instant::now() + wait,
            every,
            f,
            role: r.role,
            chain: r.chain,
            repeats,
        });
        i64::try_from(id).unwrap_or(0)
    })
}

/// Whether a timer that repeats, made now (in a chain, `r.chain` deep),
/// would be one a shallower such timer of the same chain makes: then it
/// is refused and those are cancelled, and that said. Each of their ticks
/// would make another (a listener making an `imux::every` that triggers
/// what it hears): the depth alone stops each tick's chain, not the
/// timers piling up. A chain only gets deeper, so one made deeper in a
/// chain while one made shallower in it repeats is taken as made by it.
/// Another chain's timers are never touched: periodic work made at load
/// time (0 deep), or by a listener of a person's trigger, goes on
/// whatever another plugin's chains make.
fn looping(r: &mut Registry, what: &str) -> bool {
    let Chain { depth, root } = r.chain;
    let before = r.timers.len();
    r.timers.retain(|timer| {
        !(timer.repeats
            && timer.chain.root == root
            && timer.chain.depth > 0
            && timer.chain.depth < depth)
    });
    let cancelled = before - r.timers.len();
    if cancelled == 0 {
        return false;
    }
    r.errors.push(format!(
        "{what}: refused {depth} triggers deep, and {cancelled} timer(s) made shallower in a chain cancelled: each of their ticks made another (a listener making a timer that triggers what it hears?)"
    ));
    true
}

fn cancel(id: i64) {
    with(|r| {
        if !r.refused_in_segment("imux::cancel") && r.may_stop("imux::cancel") {
            r.timers.retain(|timer| i64::try_from(timer.id) != Ok(id));
        }
    });
}

/// When the scripts want the session's loop next, if they do: now, with
/// what they asked left for the next turn ([`take_some`]), else when the
/// next timer is due, or a pane drawn every so often.
pub(crate) fn next_due() -> Option<Instant> {
    with(|r| {
        if !r.actions.is_empty() {
            return Some(Instant::now());
        }
        let timers = r.timers.iter().map(|timer| timer.due);
        let due = timers.chain(r.panes_due.values().copied()).min();
        if !r.panes_due.is_empty() {
            // Said once: drawn, it is due again.
            let now = Instant::now();
            r.panes_due.retain(|_, at| *at > now);
        }
        due
    })
}

/// Runs the timers due: each as the role it was made with; one every so
/// often due again then, one once forgotten. Each is looked up as its
/// turn comes, so one cancelled by another due with it does not run. One
/// every so often whose function ran out of its budget is cancelled,
/// and that said: it would take the whole budget each time.
pub(crate) fn run_timers() {
    let now = Instant::now();
    let due: Vec<u64> = with(|r| {
        r.timers
            .iter()
            .filter(|timer| timer.due <= now)
            .map(|timer| timer.id)
            .collect()
    });
    for id in due {
        let Some((f, role, every, chain)) = with(|r| {
            let at = r.timers.iter().position(|timer| timer.id == id)?;
            let timer = &mut r.timers[at];
            // In what made it, each time: an every made at load time ticks
            // 0 deep (each tick's listeners a chain of their own), one made
            // in a chain goes on in it, as deep.
            let found = (timer.f.clone(), timer.role, timer.every, timer.chain);
            match timer.every {
                Some(every) => timer.due = now + every,
                None => drop(r.timers.remove(at)),
            }
            Some(found)
        }) else {
            continue;
        };
        let what = format!("timer {id}");
        let made_before = with(|r| r.last_id);
        let ran = acting(role, || {
            in_chain(chain, || {
                with(|r| r.in_timer = Some(id));
                let ran = try_call(&what, &f, ());
                with(|r| r.in_timer = None);
                ran
            })
        });
        with(|r| {
            // Refused a trigger for its depth: it would be each time, so
            // it, and what it set to run again, stop.
            if r.refused_timer.take() == Some(id) {
                let before = r.timers.len();
                r.timers
                    .retain(|timer| !(timer.id == id || (timer.id > made_before && timer.repeats)));
                if r.timers.len() < before {
                    r.errors.push(format!(
                        "{what}: refused a trigger {MOST_DEPTH} deep: it, and what it set to run again, cancelled"
                    ));
                }
            }
        });
        if let Err(why) = ran {
            with(|r| {
                if every.is_some() && why.ends_with(SPENT) {
                    r.timers.retain(|timer| timer.id != id);
                    r.errors.push(format!("{why}; imux::every cancelled"));
                } else {
                    r.errors.push(why);
                }
            });
        }
    }
}

/// The waker of the session's loop: a program's lines wake it.
pub(crate) fn set_waker(waker: i3tui_data::waker::Waker) {
    WAKER.with(|kept| *kept.borrow_mut() = Some(waker));
}

thread_local! {
    /// What wakes the session's loop as a program's lines come.
    static WAKER: RefCell<Option<i3tui_data::waker::Waker>> = const { RefCell::new(None) };
}

/// Why the role in effect may not start a program, if it may not: a
/// viewer's call does no more than read and say.
fn may_start(r: &Registry) -> Result<(), String> {
    match r.role {
        Some(role) if role < Role::Operator => Err(format!(
            "starting a program needs the operator role; its caller is {}",
            role.name()
        )),
        _ if r.programs.len() >= MOST_PROGRAMS => {
            Err(format!("{MOST_PROGRAMS} programs run already"))
        }
        _ => Ok(()),
    }
}

fn spawn(def: &Object) -> Program {
    let read = || -> Result<_, String> {
        let command: Vec<String> = field(def, "command")?.ok_or("a program needs a command")?;
        let first = command.first().ok_or("a program needs a command")?;
        let name: Option<String> = field(def, "name")?;
        let name = name.unwrap_or_else(|| {
            Path::new(first)
                .file_name()
                .map_or_else(|| first.clone(), |name| name.to_string_lossy().into_owned())
        });
        let cwd: Option<String> = field(def, "cwd")?;
        let env: Option<Object> = field(def, "env")?;
        let mut vars = Vec::new();
        for (key, value) in env.iter().flat_map(|env| env.iter()) {
            if key.is_empty() || key.contains(['=', '\0']) {
                return Err(format!(
                    "env {key:?}: a variable's name, never empty, without '='"
                ));
            }
            let value: String =
                rune::from_value(value.clone()).map_err(|err| format!("env {key}: {err}"))?;
            if value.contains('\0') {
                return Err(format!("env {key}: a value without NUL"));
            }
            vars.push((key.as_str().to_owned(), value));
        }
        let parse: Option<String> = field(def, "parse")?;
        let parse = parse.map_or(Ok(crate::script_program::Parse::Auto), |parse| {
            crate::script_program::Parse::named(&parse)
        })?;
        let on_line: Option<Function> = field(def, "on_line")?;
        let on_error: Option<Function> = field(def, "on_error")?;
        let on_exit: Option<Function> = field(def, "on_exit")?;
        Ok((command, name, cwd, vars, parse, on_line, on_error, on_exit))
    };
    let read = read();
    with(|r| {
        if r.refused_in_segment("imux::spawn") {
            return Program { id: 0 };
        }
        r.acted += 1;
        let started = read.and_then(
            |(command, name, cwd, vars, parse, on_line, on_error, on_exit)| {
                may_start(r)?;
                let mut running = start_program(r, &command, cwd.as_deref(), &vars)?;
                running.name = name;
                running.parse = parse;
                running.on_line = on_line.map(|f| Callback::of(r, f));
                running.on_error = on_error.map(|f| Callback::of(r, f));
                running.on_exit = on_exit.map(|f| Callback::of(r, f));
                let id = next_id(r);
                r.programs.insert(id, running);
                Ok(id)
            },
        );
        match started {
            Ok(id) => Program { id },
            Err(why) => {
                r.errors.push(format!("imux::spawn: {why}"));
                Program { id: 0 }
            }
        }
    })
}

/// Starts `command` for the script running now: in `cwd` (its folder
/// when none, or a relative one's base), `vars` added to its environment.
fn start_program(
    r: &Registry,
    command: &[String],
    cwd: Option<&str>,
    vars: &[(String, String)],
) -> Result<Running, String> {
    let dir = cwd.map_or_else(|| r.script.dir.clone(), |cwd| r.script.dir.join(cwd));
    if !dir.is_dir() {
        return Err(format!("no such folder: {}", dir.display()));
    }
    let waker = WAKER.with(|waker| waker.borrow().clone());
    let process = crate::script_program::Process::start(command, &dir, vars, waker)?;
    Ok(Running {
        process,
        name: String::new(),
        script: Rc::clone(&r.script),
        parse: crate::script_program::Parse::Lines,
        on_line: None,
        on_error: None,
        on_exit: None,
        collect: None,
        task: false,
        role: r.role,
        logged: 0,
        said_dropped: false,
        told: r.chain,
        told_at: None,
        started_at: r.chain,
    })
}

/// Runs `command` once, its stdin closed (it reads its end at once): its
/// output and exit code handed to `f`; one that never started handed
/// why, and -1, at the next turn.
#[allow(clippy::needless_pass_by_value)]
fn run(command: Vec<String>, f: Function) {
    with(|r| {
        // Refused whole: its function, told later, would act outside the
        // segment.
        if r.refused_in_segment("imux::run") {
            return;
        }
        r.acted += 1;
        let f = Callback::of(r, f);
        let started = may_start(r).and_then(|()| {
            let mut running = start_program(r, &command, None, &[])?;
            running.process.close();
            running.name = command.first().cloned().unwrap_or_default();
            running.collect = Some((String::new(), false, Some(f.clone())));
            Ok(running)
        });
        match started {
            Ok(running) => {
                let id = next_id(r);
                r.programs.insert(id, running);
            }
            Err(why) => {
                // Said, as imux::spawn's is, and its function told.
                let why = format!("imux::run: {why}");
                r.errors.push(why.clone());
                r.unstarted.push((f, why, r.role, r.chain));
                if let Some(waker) = WAKER.with(|waker| waker.borrow().clone()) {
                    waker.wake();
                }
            }
        }
    });
}

/// `imux::task(#{ name, command, cwd, pane, done })`: `command` (a
/// list, or a line the system's shell runs: `sh -c`, `cmd /C`) run as a
/// task. Beside the session (by
/// default): a progress row while it runs, a notice as it ends (done,
/// or failed with its exit code and last line), and `done(output,
/// code)` told. In a pane (`pane: true`): a terminal of its own running
/// it, to watch and type into.
fn task(def: &Object) {
    let read = || -> Result<_, String> {
        let command = def.get("command").ok_or("a task needs a command")?;
        // A line: the system's shell runs it, and it is what is shown.
        let (command, shown): (Vec<String>, String) = if let Ok(line) = command.borrow_string_ref()
        {
            (crate::shell::script(&line), (*line).to_owned())
        } else {
            let words: Vec<String> =
                rune::from_value(fresh(command, 0)).map_err(|err| format!("command: {err}"))?;
            let shown = words.join(" ");
            (words, shown)
        };
        if command.is_empty() || command.iter().all(|word| word.trim().is_empty()) {
            return Err("a task needs a command".to_owned());
        }
        let name: Option<String> = field(def, "name")?;
        let name = name.unwrap_or_else(|| first_line(&shown, MOST_TASK_NAME).to_owned());
        // Where the session runs, else home when that place is gone.
        let cwd: Option<String> = field(def, "cwd")?.or_else(|| {
            std::env::current_dir()
                .is_err()
                .then(|| std::env::var("HOME").ok())
                .flatten()
        });
        let pane: Option<bool> = field(def, "pane")?;
        let done: Option<Function> = field(def, "done")?;
        Ok((command, name, cwd, pane.unwrap_or(false), done))
    };
    let read = read();
    with(|r| {
        if r.refused_in_segment("imux::task") {
            return;
        }
        r.acted += 1;
        let started = read.and_then(|(command, name, cwd, pane, done)| {
            if pane {
                // In the folder it would run in beside the session.
                let dir = cwd.map_or_else(|| r.script.dir.clone(), |cwd| r.script.dir.join(cwd));
                let chain = r.chain;
                if !dir.is_dir() {
                    let why = format!("no such folder: {}", dir.display());
                    let said = format!("task {name} not started: {why}");
                    r.queue(Action::Notice("error".to_owned(), said, chain));
                    return Err(why);
                }
                r.queue(Action::Open(command, Some(dir), true, chain));
                return Ok(());
            }
            let done = done.map(|f| Callback::of(r, f));
            let started =
                may_start(r).and_then(|()| start_program(r, &command, cwd.as_deref(), &[]));
            let mut running = match started {
                Ok(running) => running,
                Err(why) => {
                    // Its end told as any task's: a notice, and `done`.
                    let (chain, said) = (r.chain, format!("task {name} not started: {why}"));
                    r.queue(Action::Notice("error".to_owned(), said, chain));
                    if let Some(done) = done {
                        let told = format!("imux::task: {why}");
                        r.unstarted.push((done, told, r.role, r.chain));
                    }
                    if let Some(waker) = WAKER.with(|waker| waker.borrow().clone()) {
                        waker.wake();
                    }
                    return Err(why);
                }
            };
            running.process.close();
            running.name.clone_from(&name);
            running.task = true;
            running.collect = Some((String::new(), false, done));
            let id = next_id(r);
            r.programs.insert(id, running);
            let script = r.script.name.clone();
            set_task(r, &script, &name, None, "running".to_owned(), Some(id));
            Ok(())
        });
        if let Err(why) = started {
            r.errors.push(format!("imux::task: {why}"));
        }
    });
}

/// Task `name` ended with `code`: a notice says so, its last line with
/// it when it failed.
fn task_ended(name: &str, code: i64, output: &str) {
    let (level, text) = if code == 0 {
        ("info", format!("task {name} done"))
    } else {
        let last = output.lines().rev().find(|line| !line.trim().is_empty());
        let said = last.map_or_else(String::new, |line| {
            format!(": {}", first_line(line, MOST_TASK_TEXT))
        });
        ("error", format!("task {name} failed (exit {code}){said}"))
    };
    with(|r| {
        let chain = r.chain;
        r.queue(Action::Notice(level.to_owned(), text, chain));
    });
}

/// Writes `bytes` to program `id`'s stdin, never waiting: what does not
/// fit is dropped, counted, and said once.
fn write_to(id: u64, bytes: Vec<u8>) {
    with(|r| {
        if r.refused_in_segment("a program's write") {
            return;
        }
        r.acted += 1;
        let Some(running) = r.programs.get_mut(&id) else {
            return;
        };
        if !running.process.write(bytes) && !running.said_dropped {
            running.said_dropped = true;
            let why = format!(
                "program {}: what was written to it dropped: it does not read its stdin, or closed it (counted in :services)",
                running.name
            );
            r.errors.push(why);
        }
    });
}

// Rune lends its methods their object: taken by value, it would be
// moved out of the script's variable.
#[allow(clippy::trivially_copy_pass_by_ref)]
impl Program {
    fn write(&self, text: &str) {
        if self.told("a write") {
            write_to(self.id, text.as_bytes().to_vec());
        }
    }

    /// The program is told something by the function running now: it
    /// acts as that function's role at most from then on, and what it
    /// triggers is as deep ([`heard_by_program`]). Whether it may be:
    /// never by a segment, its chain left as it was
    /// ([`Registry::refused_in_segment`]).
    fn told(&self, what: &str) -> bool {
        let refused = with(|r| r.refused_in_segment(&format!("{what} to a program")));
        if !refused {
            let (role, chain) = with(|r| (r.role, r.chain));
            heard_by_program(self.id, role, chain, what);
        }
        !refused
    }

    #[allow(clippy::needless_pass_by_value)]
    fn send(&self, action: &str, params: Value) {
        match json_for(&format!("p.send({action:?})"), &params) {
            Ok(params) => {
                if !self.told(&format!("action {action}")) {
                    return;
                }
                let line = serde_json::json!({ "action": action, "params": params });
                write_to(self.id, format!("{line}\n").into_bytes());
            }
            Err(why) => fail(why),
        }
    }

    fn close(&self) {
        with(|r| {
            if r.refused_in_segment("a program's close") || !r.may_stop("a program's close") {
                return;
            }
            if let Some(running) = r.programs.get_mut(&self.id) {
                running.process.close();
            }
        });
    }

    fn kill(&self) {
        if !with(|r| r.refused_in_segment("a program's kill") || !r.may_stop("a program's kill")) {
            stop_program(self.id);
        }
    }

    fn id(&self) -> i64 {
        i64::try_from(self.id).unwrap_or(0)
    }
}

/// Program `id` ended (asked, then stopped [`crate::script_program::GRACE`]
/// later, on a thread): heard until its output is read. Whether it ran.
pub(crate) fn stop_program(id: u64) -> bool {
    with(|r| {
        r.programs
            .get_mut(&id)
            .is_some_and(|running| running.process.end().is_some())
    })
}

/// Every program the scripts started, ended: the threads ending them, to
/// wait for when the session ends.
pub(crate) fn end_programs() -> Vec<std::thread::JoinHandle<()>> {
    let programs = with(|r| std::mem::take(&mut r.programs));
    let mut ending = Vec::new();
    for (_, mut running) in programs {
        ending.extend(running.process.end());
    }
    ending
}

/// The programs the scripts run, as `:services` lists them.
pub(crate) fn programs() -> Vec<ProgramRow> {
    with(|r| {
        r.programs
            .iter()
            .map(|(id, running)| ProgramRow {
                id: *id,
                name: running.name.clone(),
                script: running.script.name.clone(),
                command: running.process.command.clone(),
                pid: running.process.pid,
                lines_in: running.process.lines_in,
                lines_out: running.process.lines_out,
                dropped: running.process.dropped,
            })
            .collect()
    })
}

/// The programs' lines since, each heard: a request done (or queued,
/// held to the role the program was started with), any other handed to
/// its function; one ended told, and let go. Whether lines wait still.
pub(crate) fn programs_turn() -> bool {
    for (f, why, role, chain) in with(|r| std::mem::take(&mut r.unstarted)) {
        in_chain(chain, || {
            acting(role, || {
                let _: Option<Value> = call("imux::run", &f, (why, -1_i64));
            });
        });
    }
    let ids: Vec<u64> = with(|r| r.programs.keys().copied().collect());
    let mut more = false;
    for id in ids {
        let Some((lines, waiting)) = with(|r| {
            r.programs
                .get_mut(&id)
                .map(|running| running.process.take(LINES_A_TURN))
        }) else {
            continue;
        };
        more |= waiting;
        for line in lines {
            // As deep as it is now: what its line asks, and its function
            // does with it, carry its chain on.
            let chain = with(|r| r.programs.get(&id).map_or(Chain::NONE, Running::chain_now));
            in_chain(chain, || program_line(id, line));
        }
        let ended = with(|r| {
            r.programs
                .get_mut(&id)
                .and_then(|running| running.process.ended())
        });
        if let Some(crate::script_program::Ended(code)) = ended {
            program_ended(id, code);
        }
    }
    more
}

/// What program `id` wrote, heard.
fn program_line(id: u64, line: crate::script_program::Out) {
    use crate::script_program::Out;
    let Some((name, script, parse, role, on_line, on_error, collecting)) = with(|r| {
        r.programs.get(&id).map(|running| {
            (
                running.name.clone(),
                Rc::clone(&running.script),
                running.parse,
                running.role,
                running.on_line.clone(),
                running.on_error.clone(),
                running.collect.is_some(),
            )
        })
    }) else {
        return;
    };
    let what = format!("program {name}");
    if collecting {
        let text = match line {
            Out::Line(text) | Out::Error(text) => text,
            Out::Ended => return,
        };
        with(|r| {
            if let Some((output, cut, _)) = r
                .programs
                .get_mut(&id)
                .and_then(|running| running.collect.as_mut())
            {
                // Once cut, nothing more: no line after one left out.
                if !*cut && output.len() + text.len() < crate::script_program::MOST_OUTPUT {
                    output.push_str(&text);
                    output.push('\n');
                } else {
                    *cut = true;
                }
            }
        });
        return;
    }
    match line {
        Out::Ended => {}
        Out::Error(text) => match on_error {
            Some(f) => acting(role, || {
                let _: Option<Value> = call(&format!("{what} on_error"), &f, (text,));
            }),
            None => with(|r| {
                if let Some(running) = r.programs.get_mut(&id) {
                    running.logged += 1;
                    if running.logged <= MOST_LOGGED {
                        imux_kernel::complain!("imux: {what}: {text}");
                    } else if running.logged == MOST_LOGGED + 1 {
                        imux_kernel::complain!(
                            "imux: {what}: more on its stderr, not written here"
                        );
                    }
                }
            }),
        },
        Out::Line(text) => match crate::script_program::said(parse, &text) {
            Err(why) => fail(format!("{what}: {why}: {text}")),
            Ok(said) => program_said(id, &what, &name, &script, role, on_line, said),
        },
    }
}

/// What a line of program `id` (`what`, named `name`, `script`'s,
/// started as `role`) said, done: a request queued as `role`, any other
/// handed to its `on_line`.
fn program_said(
    id: u64,
    what: &str,
    name: &str,
    script: &Script,
    role: Option<Role>,
    on_line: Option<Callback>,
    said: crate::script_program::Said,
) {
    use crate::script_program::Said;
    match said {
        Said::Progress {
            name: task,
            value,
            text,
            done,
        } => with(|r| {
            let task = task.unwrap_or_else(|| name.to_owned());
            if done {
                // As set: cut as it was.
                let task = first_line(&task, MOST_TASK_NAME);
                r.tasks
                    .retain(|known| !(known.script == script.name && known.name == task));
            } else {
                set_task(
                    r,
                    &script.name,
                    &task,
                    value,
                    text.unwrap_or_default(),
                    Some(id),
                );
            }
        }),
        Said::Trigger { name, params } => with(|r| {
            // As deep as the program is now ([`programs_turn`]): one
            // answering each ping with a ping stops where a listener would.
            if r.chain.depth >= MOST_DEPTH {
                r.errors.push(format!(
                    "{what}: trigger {name:?} refused {MOST_DEPTH} triggers deep (answering what it hears?)"
                ));
            } else {
                let action = Action::Trigger(name, params, r.chain);
                if r.hand(what, action.bytes()) {
                    r.actions.push((action, role));
                }
            }
        }),
        Said::Publish { topic, data } => with(|r| {
            if let Err(why) = imux_kernel::topic_allowed(&topic) {
                r.errors.push(format!("{what}: {why}"));
            } else {
                let action = Action::Publish(topic, data, r.chain);
                if r.hand(what, action.bytes()) {
                    r.actions.push((action, role));
                }
            }
        }),
        Said::Call {
            method,
            params,
            id: asked,
        } => with(|r| {
            let before = std::mem::replace(&mut r.role, role);
            if let Some(asked) = asked {
                let answer = Answer::Program {
                    program: id,
                    id: asked,
                };
                queue_call(r, &method, params, answer);
            } else {
                // No number to answer by: called, its answer dropped.
                let n = next_id(r);
                r.queue(Action::Call {
                    method,
                    params,
                    id: n,
                    chain: r.chain,
                });
            }
            r.role = before;
        }),
        Said::Value(value) => {
            if let Some(f) = on_line {
                acting(role, || {
                    let _: Option<Value> = call(
                        &format!("{what} on_line"),
                        &f,
                        (crate::script_service::rune_of(value),),
                    );
                });
            }
        }
        Said::Text(text) => {
            if let Some(f) = on_line {
                acting(role, || {
                    let _: Option<Value> = call(&format!("{what} on_line"), &f, (text,));
                });
            }
        }
    }
}

/// Program `id` ended with `code` (none: by a signal, or ended by imux,
/// told as -1):
/// its tasks and listeners go, its `on_exit` (or `imux::run`'s function) told.
fn program_ended(id: u64, code: Option<i32>) {
    let Some(running) = with(|r| {
        let running = r.programs.remove(&id)?;
        r.tasks.retain(|task| task.program != Some(id));
        // One started in its place listens for itself.
        r.listeners
            .retain(|listener| !matches!(listener.to, Target::Program(to) if to == id));
        Some(running)
    }) else {
        return;
    };
    // -1: ended by a signal (imux's own, ending it, too).
    let code = code.map_or(-1, i64::from);
    let what = format!("program {}", running.name);
    // Its function hears it as deep as the program is: one spawning it
    // again stops as a listener would.
    in_chain(running.chain_now(), || told_ended(running, &what, code));
}

/// [`program_ended`]'s telling: `running`'s `imux::run` function, else
/// its `on_exit`, told its `code`.
fn told_ended(running: Running, what: &str, code: i64) {
    if let Some((mut output, cut, f)) = running.collect {
        if cut {
            let _ = writeln!(
                output,
                "(cut at {} MiB)",
                crate::script_program::MOST_OUTPUT >> 20
            );
        }
        if running.task {
            task_ended(&running.name, code, &output);
        }
        let by = if running.task {
            "imux::task"
        } else {
            "imux::run"
        };
        if let Some(f) = f {
            acting(running.role, || {
                let _: Option<Value> = call(&format!("{by} {what}"), &f, (output, code));
            });
        }
    } else if let Some(f) = running.on_exit {
        acting(running.role, || {
            let _: Option<Value> = call(&format!("{what} on_exit"), &f, (code,));
        });
    }
}

/// The `imux` module.
fn module() -> Result<Module, rune::ContextError> {
    let mut m = Module::with_crate("imux")?;
    m.function("command", command).build()?;
    m.function("open", open).build()?;
    m.function("send", send).build()?;
    m.function("notify", notify).build()?;
    m.function("notice", notice).build()?;
    m.function("session", session).build()?;
    m.function("restored", restored).build()?;
    m.function("config", config).build()?;
    m.function("bind", bind).build()?;
    m.function("define", define).build()?;
    m.function("segment", segment).build()?;
    m.function("on", on).build()?;
    m.function("on_output", on_output).build()?;
    m.function("pane", pane).build()?;
    m.function("service", service).build()?;
    m.function("publish", publish).build()?;
    m.function("progress", progress).build()?;
    m.function("done", done).build()?;
    m.function("call", call_method).build()?;
    m.function("action", action).build()?;
    m.function("listen", listen).build()?;
    m.function("trigger", trigger).build()?;
    m.function("after", after).build()?;
    m.function("every", every).build()?;
    m.function("cancel", cancel).build()?;
    m.function("spawn", spawn).build()?;
    m.function("run", run).build()?;
    m.function("task", task).build()?;
    m.ty::<Program>()?;
    m.associated_function("write", Program::write)?;
    m.associated_function("send", Program::send)?;
    m.associated_function("close", Program::close)?;
    m.associated_function("kill", Program::kill)?;
    m.associated_function("id", Program::id)?;
    Ok(m)
}

/// The scripts of a config folder: `init.rn`, then `plugins/*.rn` by
/// name.
pub(crate) fn scripts(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let init = dir.join("init.rn");
    if init.is_file() {
        found.push(init);
    }
    let mut plugins: Vec<PathBuf> = std::fs::read_dir(dir.join("plugins"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rn"))
        .collect();
    plugins.sort();
    found.extend(plugins);
    found
}

/// Runs the scripts `files` for session `session` as it starts (from a
/// saved layout when `restored`): each one's `main`. The config lines
/// they gave come back; what went wrong is kept to say ([`take_errors`]).
pub(crate) fn start(session: &str, files: &[PathBuf], restored: bool) -> Vec<String> {
    // What the scripts registered before (`:reload`) is let go first,
    // their programs ended, and the allowance made whole again.
    drop(end_programs());
    with(|r| {
        *r = Registry {
            // Numbers never given twice: an answer to a call made before
            // is no new call's.
            last_id: r.last_id,
            // Counted on: the tasks the monitor was given are none of
            // these.
            tasks_set: r.tasks_set + 1,
            started: r.started + 1,
            starting: true,
            restored,
            session: session.to_owned(),
            ..Registry::default()
        };
    });
    renew_allowance();
    match prepare() {
        Ok((context, runtime)) => {
            for file in files {
                if let Err(why) = run_file(&context, &runtime, file) {
                    with(|r| r.errors.push(why));
                }
            }
        }
        Err(why) => with(|r| r.errors.push(format!("rune: {why}"))),
    }
    with(|r| {
        r.starting = false;
        let config = std::mem::take(&mut r.config);
        r.taken(config.iter().map(String::len).sum());
        config
    })
}

type Runtime = Arc<rune::runtime::RuntimeContext>;

fn prepare() -> Result<(Context, Runtime), String> {
    let mut context = Context::with_default_modules().map_err(|err| err.to_string())?;
    context
        .install(module().map_err(|err| err.to_string())?)
        .map_err(|err| err.to_string())?;
    // `ui::rows([..])` and the rest: what a pane's `render` may give.
    context
        .install(i3tui_script::module().map_err(|err| err.to_string())?)
        .map_err(|err| err.to_string())?;
    let runtime = Arc::new(context.runtime().map_err(|err| err.to_string())?);
    Ok((context, runtime))
}

/// Compiles `file` and runs its `main`, if it has one.
fn run_file(context: &Context, runtime: &Runtime, file: &Path) -> Result<(), String> {
    let shown = file.display();
    let text = std::fs::read_to_string(file).map_err(|err| format!("{shown}: {err}"))?;
    // Its compiler recurses as deep as the script nests: refused before.
    if nesting(&text) > MOST_NESTING {
        return Err(format!(
            "{shown}: nested more than {MOST_NESTING} deep: refused"
        ));
    }
    let source = Source::new(shown.to_string(), text).map_err(|err| format!("{shown}: {err}"))?;
    let mut sources = Sources::new();
    sources
        .insert(source)
        .map_err(|err| format!("{shown}: {err}"))?;
    let mut diagnostics = Diagnostics::new();
    let unit = rune::prepare(&mut sources)
        .with_context(context)
        .with_diagnostics(&mut diagnostics)
        .build();
    if diagnostics.has_error() || unit.is_err() {
        let mut said = Diagnosed::no_color();
        let _ = diagnostics.emit(&mut said, &sources);
        let said = String::from_utf8_lossy(said.as_slice()).trim().to_owned();
        return Err(if said.is_empty() {
            format!("{shown}: it does not compile")
        } else {
            said
        });
    }
    let unit = unit.map_err(|err| format!("{shown}: {err}"))?;
    let mut vm = Vm::new(Arc::clone(runtime), Arc::new(unit));
    if vm.lookup_function(["main"]).is_err() {
        return Ok(());
    }
    let script = Rc::new(Script {
        name: file.file_stem().map_or_else(
            || "script".to_owned(),
            |stem| stem.to_string_lossy().into_owned(),
        ),
        dir: file
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf),
    });
    as_script(&script, || bounded(MAIN_BUDGET, || vm.call(["main"], ())))
        .map(drop)
        .map_err(|err| format!("{shown}: main: {}", spent(&err.to_string())))
}

/// The most instructions a script's `main` runs: it runs on the server's
/// thread, every client waiting on it, so one that never returns (`loop
/// {}`) is stopped, not left to freeze the session.
const MAIN_BUDGET: usize = 100_000_000;

/// The most instructions a script's callback runs (a segment drawn each
/// frame, a hook, a bound key's), for the same reason.
const CALL_BUDGET: usize = 10_000_000;

/// The longest a script's `main` runs, and a callback, besides their
/// budgets: an instruction counts the same however long it takes, so a
/// native call doing much (a big string searched) many times within the
/// budget would hold the thread for minutes. Far past what the budget's
/// instructions take (ten million in about half a second).
const MAIN_TIME: std::time::Duration = std::time::Duration::from_secs(20);
const CALL_TIME: std::time::Duration = std::time::Duration::from_secs(2);

/// The most memory the scripts may hold, all of them, all the time: what
/// a run allocates and what it keeps (a closure's list grown at every
/// call) alike. One that would take more fails, not the machine.
const MEMORY: usize = 256 << 20;

thread_local! {
    /// Whether this thread runs within the scripts' one allowance
    /// ([`within_allowance`]): its calls are then not given one each.
    static ALLOWANCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f`, the session's whole life on its thread, within one allowance
/// of [`MEMORY`] bytes for its scripts. Rune counts every allocation it
/// makes on the thread against the allowance and every one freed back,
/// whenever either happens: what a script keeps between calls (a list a
/// closure holds, grown at each) stays counted until it is let go, which
/// one allowance a call, given afresh, never saw.
pub(crate) fn within_allowance<T>(f: impl FnOnce() -> T) -> T {
    ALLOWANCE.with(|on| on.set(true));
    let out = rune::alloc::limit::with(MEMORY, f).call();
    ALLOWANCE.with(|on| on.set(false));
    out
}

/// The scripts' allowance whole again, [`MEMORY`] bytes, once what they
/// held is let go ([`start`] run again, `:reload`): what is still counted
/// then was never given back (a list holding itself is never freed), and
/// would leave the scripts short for the session's life. Rune's limit
/// has no setter; what it counts back is what is freed within it, so
/// what is short is taken outside any limit and freed within this one.
fn renew_allowance() {
    if !ALLOWANCE.with(std::cell::Cell::get) {
        return;
    }
    let short = MEMORY.saturating_sub(rune::alloc::limit::get());
    if short == 0 {
        return;
    }
    // Taken, never written: no page of it is touched.
    let credit = rune::alloc::limit::with(usize::MAX, || {
        rune::alloc::Vec::<u8>::try_with_capacity(short)
    })
    .call();
    drop(credit);
}

/// `f` run within `budget` instructions: every instruction run, in the
/// call and in what a native function calls back (a closure given to
/// `sort_by` or `map`), takes from the one budget (rune's patch,
/// `vendor/README.md`). Its memory is the thread's allowance
/// ([`within_allowance`]); on a thread without one (a test's), [`MEMORY`]
/// bytes for this run alone.
fn bounded<T>(budget: usize, f: impl FnOnce() -> T) -> T {
    // Its time too: `main`'s budget its own, a callback's its own.
    let time = if budget >= MAIN_BUDGET {
        MAIN_TIME
    } else {
        CALL_TIME
    };
    let deadline = std::time::Instant::now() + time;
    let run = || rune::runtime::budget::with_deadline(deadline, f);
    if ALLOWANCE.with(std::cell::Cell::get) {
        rune::runtime::budget::with(budget, run).call()
    } else {
        rune::alloc::limit::with(MEMORY, || rune::runtime::budget::with(budget, run).call()).call()
    }
}

/// A spent budget, as a person reads it.
const SPENT: &str = "stopped: it ran too long (an endless loop?)";

/// Rune's word for a spent budget, as a person reads it.
fn spent(err: &str) -> String {
    if err.contains("reason `limited`") || err.contains("Limited") {
        SPENT.to_owned()
    } else if err.contains("Failed to allocate") {
        format!(
            "{err} (the scripts hold {} MiB at most, all of them, what they keep included)",
            MEMORY >> 20
        )
    } else {
        err.to_owned()
    }
}

/// The role in effect while `f` runs: `role`, or the one in effect
/// already if that is less (a script called by a viewer that runs another
/// still acts as a viewer). None is the session's own. What the scripts
/// ask for meanwhile is queued held to it.
pub(crate) fn acting<T>(role: Option<Role>, f: impl FnOnce() -> T) -> T {
    /// The role before, put back however `f` ends.
    struct Back(Option<Role>);
    impl Drop for Back {
        fn drop(&mut self) {
            let before = self.0;
            with(|r| r.role = before);
        }
    }
    let before = with(|r| {
        let before = r.role;
        r.role = match (before, role) {
            (Some(before), Some(role)) => Some(before.min(role)),
            (before, None) => before,
            (None, role) => role,
        };
        before
    });
    let _back = Back(before);
    f()
}

/// Runs `f` as `script`'s: what it registers, shows or starts is that
/// script's; the one before put back however `f` ends.
fn as_script<T>(script: &Rc<Script>, f: impl FnOnce() -> T) -> T {
    struct Back(Rc<Script>);
    impl Drop for Back {
        fn drop(&mut self) {
            let before = Rc::clone(&self.0);
            with(|r| r.script = before);
        }
    }
    let before = with(|r| std::mem::replace(&mut r.script, Rc::clone(script)));
    let _back = Back(before);
    f()
}

/// Calls `f` with `args`: what it returned, or why it failed.
pub(crate) fn try_call(
    what: &str,
    f: &Callback,
    args: impl rune::runtime::GuardedArgs,
) -> Result<Value, String> {
    charged(f, || {
        acting(f.role, || {
            as_script(&f.script, || {
                bounded(CALL_BUDGET, || f.f.call::<Value>(args).into_result())
            })
        })
    })
    .map_err(|err| format!("{what}: {}", spent(&err.to_string())))
}

/// Calls `f` with `args`, a failure kept to say.
fn call<T: rune::FromValue>(
    what: &str,
    f: &Callback,
    args: impl rune::runtime::GuardedArgs,
) -> Option<T> {
    match charged(f, || {
        acting(f.role, || {
            as_script(&f.script, || {
                bounded(CALL_BUDGET, || f.f.call::<T>(args).into_result())
            })
        })
    }) {
        Ok(value) => Some(value),
        Err(err) => {
            let said = format!("{what}: {}", spent(&err.to_string()));
            with(|r| r.errors.push(said));
            None
        }
    }
}

/// The patterns the scripts watch output for.
#[cfg(test)]
pub(crate) fn patterns() -> Vec<String> {
    patterns_from(0)
}

/// The patterns the scripts watch output for, from the `from`th on:
/// watches are only added, so a caller that has seen `from` of them
/// asks only for the new ones (none, nearly always).
pub(crate) fn patterns_from(from: usize) -> Vec<String> {
    with(|r| {
        r.watches
            .iter()
            .skip(from)
            .map(|(pattern, _)| pattern.clone())
            .collect()
    })
}

/// The commands the scripts defined, by name.
pub(crate) fn commands() -> Vec<String> {
    with(|r| r.commands.iter().map(|(name, _)| name.clone()).collect())
}

/// The panes the scripts defined: name and title.
pub(crate) fn panes() -> Vec<(String, String)> {
    with(|r| {
        r.panes
            .iter()
            .map(|def| (def.name.clone(), def.title.clone()))
            .collect()
    })
}

/// Runs the host line `line` if it is the scripts': a bound key or a
/// defined command, acting as `role` (the line's caller's; none, the
/// session's own). None when it is not theirs; one that failed, or a
/// bound key that is no longer there (a reload took it), is an error,
/// never done in silence.
pub(crate) fn host(line: &str, role: Option<Role>) -> Option<Result<(), String>> {
    acting(role, || host_as(line))
}

fn host_as(line: &str) -> Option<Result<(), String>> {
    let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
    if word == BIND {
        let f = rest
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|n| with(|r| r.binds.get(n).cloned()));
        return Some(match f {
            Some(f) => try_call("a bound key", &f, ()).map(drop),
            None => Err(format!("{BIND} {}: no key a script bound", rest.trim())),
        });
    }
    let f = with(|r| {
        r.commands
            .iter()
            .find(|(name, _)| name == word)
            .map(|(_, f)| f.clone())
    })?;
    // Its failure is the line's, said each time (and `imux run`'s exit
    // status), never kept to say once a minute as a segment's is.
    Some(try_call(&format!(":{word}"), &f, (rest.trim().to_owned(),)).map(drop))
}

/// The text of the status-line segment `name` a script registered, for
/// `pane`: none when no script registered it, or it gave none (`()`, an
/// empty text).
pub(crate) fn segment_text(name: &str, pane: &i3tui_tiles::SegmentPane<'_>) -> Option<String> {
    /// The segment running before, put back however it ends.
    struct Back(Option<String>);
    impl Drop for Back {
        fn drop(&mut self) {
            let before = self.0.take();
            with(|r| r.segment = before);
        }
    }
    let f = with(|r| {
        r.segments
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, f)| f.clone())
    })?;
    let mut asked = std::collections::HashMap::<String, Value>::new();
    let mut put = |key: &str, value: Result<Value, rune::runtime::RuntimeError>| {
        if let Ok(value) = value {
            asked.insert(key.to_owned(), value);
        }
    };
    put("pane", rune::to_value(i64::from(pane.id.get())));
    put("title", rune::to_value(pane.title.to_owned()));
    put("component", rune::to_value(pane.component.to_owned()));
    put(
        "cwd",
        rune::to_value(
            pane.cwd
                .map(|cwd| cwd.display().to_string())
                .unwrap_or_default(),
        ),
    );
    put("focused", rune::to_value(pane.focused));
    // A pure text function: what it asks for meanwhile is refused
    // ([`Registry::refused_in_segment`]).
    let _back = Back(with(|r| r.segment.replace(name.to_owned())));
    let value: Value = call(&format!("segment {name:?}"), &f, (asked,))?;
    rune::from_value::<Option<String>>(value.clone())
        .ok()
        .flatten()
        .or_else(|| rune::from_value::<String>(value).ok())
        .filter(|text| !text.is_empty())
}

/// The session is named `to` now: `imux::session()` says so, and the
/// `rename` hooks are told.
pub(crate) fn rename(to: &str) {
    with(|r| to.clone_into(&mut r.session));
    emit("rename", to);
}

/// Tells the hooks of `event` that it happened, with `arg`.
pub(crate) fn emit(event: &str, arg: &str) {
    let hooks: Vec<Callback> = with(|r| {
        r.hooks
            .iter()
            .filter(|(hooked, _)| hooked == event)
            .map(|(_, f)| f.clone())
            .collect()
    });
    if hooks.is_empty() {
        return;
    }
    // Caused by what a script asked (its command, a pane it opened): run
    // one deeper in its chain, as a listener would, so a hook answering
    // what it hears stops.
    let deeper = with(|r| r.caused).map(Chain::deeper);
    if let Some(chain) = deeper
        && chain.depth >= MOST_DEPTH
    {
        with(|r| {
            r.errors.push(format!(
                "on {event}: {MOST_DEPTH} triggers deep, its hooks not run (answering what they hear?)"
            ));
        });
        return;
    }
    let what = format!("on {event}");
    in_chain(deeper.unwrap_or_else(chain), || {
        for f in hooks {
            if may_run(&f, &what) {
                let _: Option<Value> = call(&what, &f, (arg.to_owned(),));
            }
        }
    });
}

/// Tells the watchers of `pattern` of `line`, written by `program`: in
/// the chain of what caused it, if a script did, as a hook is; each
/// held to [`WATCHER_RUNS`].
pub(crate) fn output(pattern: &str, line: &str, program: &str) {
    let watchers: Vec<Callback> = with(|r| {
        r.watches
            .iter()
            .filter(|(watched, _)| watched == pattern)
            .map(|(_, f)| f.clone())
            .collect()
    });
    if watchers.is_empty() {
        return;
    }
    // Output of a terminal a script opened or typed into: one deeper in
    // that one's chain ([`causing`]), as a hook is.
    let deeper = with(|r| r.caused).map(Chain::deeper);
    if let Some(chain) = deeper
        && chain.depth >= MOST_DEPTH
    {
        with(|r| {
            r.errors.push(format!(
                "on_output {pattern:?}: {MOST_DEPTH} triggers deep, its watchers not run (answering what they see?)"
            ));
        });
        return;
    }
    let what = format!("on_output {pattern:?}");
    in_chain(deeper.unwrap_or_else(chain), || {
        for f in watchers {
            if within_budget(Ran::of(&f), WATCHER_RUNS, &what, false) {
                let _: Option<Value> = call(&what, &f, (line.to_owned(), program.to_owned()));
            }
        }
    });
}

/// Takes what the scripts asked for, each with the role to hold it to.
#[cfg(test)]
pub(crate) fn take_queued() -> Vec<(Action, Option<Role>)> {
    with(|r| std::mem::take(&mut r.actions))
}

/// Takes the first `most` of what the scripts asked for, each with the
/// role to hold it to; the rest waits, in order. Past [`MOST_QUEUED`]
/// waiting (asked where none was counted, a program's lines), the last
/// are dropped and counted.
pub(crate) fn take_some(most: usize) -> Vec<(Action, Option<Role>)> {
    let (taken, dropped) = with(|r| {
        if r.actions.len() > MOST_QUEUED {
            r.dropped += u64::try_from(r.actions.len() - MOST_QUEUED).unwrap_or(u64::MAX);
            let dropped: Vec<_> = r.actions.drain(MOST_QUEUED..).collect();
            for (action, _) in dropped {
                r.taken(action.bytes());
                if let Action::Call { id, .. } = action {
                    r.dropped_calls.push(id);
                }
            }
        }
        let most = most.min(r.actions.len());
        let taken: Vec<_> = r.actions.drain(..most).collect();
        let bytes = taken.iter().map(|(action, _)| action.bytes()).sum();
        r.taken(bytes);
        (taken, std::mem::take(&mut r.dropped_calls))
    });
    // A call dropped is answered all the same: its function hears why,
    // and its place among the waiting is freed.
    for id in dropped {
        answer(
            id,
            Err(format!("dropped: more than {MOST_QUEUED} asks waited")),
        );
    }
    taken
}

/// The chain the scripts are in now: 0 deep outside a listener.
pub(crate) fn chain() -> Chain {
    with(|r| r.chain)
}

/// The cause in effect now, if a script's: the chain of what the session
/// does for a script ([`causing`]), else the chain a script runs in, if
/// one does; none for a person's doing or the session's own. What reaches
/// a terminal is kept with this ([`crate::term::Causes`]), so what the
/// terminal does next is heard in it however it was typed.
pub(crate) fn cause_now() -> Option<Chain> {
    REGISTRY.with(|registry| {
        let r = registry.try_borrow().ok()?;
        r.caused.or((r.chain.depth > 0).then_some(r.chain))
    })
}

/// Runs `f` in `chain`, the chain before put back however it ends.
pub(crate) fn in_chain<T>(chain: Chain, f: impl FnOnce() -> T) -> T {
    struct Back(Chain);
    impl Drop for Back {
        fn drop(&mut self) {
            let before = self.0;
            with(|r| r.chain = before);
        }
    }
    let _back = Back(with(|r| std::mem::replace(&mut r.chain, chain)));
    f()
}

/// Runs `f`, the session doing what a script asked in `chain` (its
/// command, its call, its publish): the events published meanwhile, its
/// publish and the session's own it causes (`pane.focused` after a
/// `focus right`), are heard one deeper in `chain` ([`heard`],
/// [`service_hears`]), so a listener answering them stops at
/// [`MOST_DEPTH`]. What was caused before put back however it ends.
pub(crate) fn causing<T>(chain: Chain, f: impl FnOnce() -> T) -> T {
    struct Back(Option<Chain>);
    impl Drop for Back {
        fn drop(&mut self) {
            let before = self.0;
            with(|r| r.caused = before);
        }
    }
    let _back = Back(with(|r| r.caused.replace(chain)));
    f()
}

/// Takes what the scripts asked for, without the roles.
#[cfg(test)]
pub(crate) fn take_actions() -> Vec<Action> {
    take_queued()
        .into_iter()
        .map(|(action, _)| action)
        .collect()
}

/// `n` lines holding `pattern` were not told its watchers: more came at
/// once than are watched. Counted, and said ([`take_errors`]) at most
/// every few seconds with the count since.
pub(crate) fn skipped(pattern: &str, n: u64) {
    with(|r| *r.skipped.entry(pattern.to_owned()).or_default() += n);
}

/// Takes what went wrong.
pub(crate) fn take_errors() -> Vec<String> {
    with(|r| {
        let now = Instant::now();
        r.told.retain(|_, at| now.duration_since(*at) < TOLD_AGAIN);
        let Errors { said: errors, over } = std::mem::take(&mut r.errors);
        let mut said = Vec::new();
        if over > 0 {
            said.push(format!(
                "scripts: {over} errors more than {MOST_ERRORS} at once, not said"
            ));
        }
        for error in errors {
            if !r.told.contains_key(&error) {
                r.told.insert(error.clone(), now);
                said.push(error);
            }
        }
        if r.dropped > 0
            && r.dropped_told
                .is_none_or(|at| now.duration_since(at) >= SKIPPED_AGAIN)
        {
            r.dropped_told = Some(now);
            said.push(format!(
                "scripts: {} asks dropped: more than {MOST_QUEUED} waited to be done (a listener triggering what it hears?)",
                std::mem::take(&mut r.dropped)
            ));
        }
        if !r.skipped.is_empty()
            && r.skipped_told
                .is_none_or(|at| now.duration_since(at) >= SKIPPED_AGAIN)
        {
            r.skipped_told = Some(now);
            for (pattern, n) in std::mem::take(&mut r.skipped) {
                said.push(format!(
                    "on_output {pattern:?}: {n} lines skipped (more than {} at once)",
                    crate::shell::WATCHED_MOST
                ));
            }
        }
        said
    })
}

/// A pane drawn by a script's `render(width, height)`, its keys handed to
/// its `key(key)`. It holds the pane's name, not the script's functions:
/// they are looked up at each use, so the scripts run again (`:reload`)
/// draw it with what they define now, and what they held before is let
/// go; one no script defines any more says so.
pub(crate) struct ScriptPane {
    name: String,
    title: String,
    /// The rows it last drew.
    lines: Vec<String>,
    /// What `render` gave as widgets, in place of text.
    widgets: Option<widgets::Widgets>,
    theme: i3tui_tiles::Theme,
    /// When it last asked its script what to draw, and how large.
    drawn: Option<(Instant, u16, u16)>,
    /// Which run of the scripts drew it.
    run: u64,
    /// The last run it said it was stale for: once each, as one out of
    /// sight is not drawn and would have the session draw on and on.
    said: std::cell::Cell<u64>,
    /// A key came since: draw again.
    changed: bool,
    /// What it was saved with, when no script defined it.
    state: serde_json::Value,
}

impl ScriptPane {
    /// The pane `name` a script defined.
    pub(crate) fn new(name: &str) -> Option<Self> {
        let def = def_of(name)?;
        Some(Self {
            title: def.title,
            ..Self::waiting(name)
        })
    }

    /// The pane `name` as a saved session has it, no script defining it
    /// yet: `state` is saved again as it was, for the one that knows it.
    pub(crate) fn saved(name: &str, state: &serde_json::Value) -> Self {
        Self {
            state: state.clone(),
            ..Self::waiting(name)
        }
    }

    /// The pane `name`, nothing drawn in it yet.
    fn waiting(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            title: name.to_owned(),
            lines: Vec::new(),
            widgets: None,
            theme: i3tui_tiles::Theme::default(),
            drawn: None,
            run: 0,
            said: std::cell::Cell::new(0),
            changed: true,
            state: serde_json::Value::Null,
        }
    }

    /// The scripts' run now, when they ran again (`:reload`) since it was
    /// drawn.
    fn outrun(&self) -> Option<u64> {
        Some(with(|r| r.started)).filter(|run| *run != self.run)
    }

    /// Shows `node`, in the tree there is when there is one.
    fn show(&mut self, node: i3tui_script::Node) {
        if let Some(widgets) = &self.widgets {
            widgets.set(node);
            return;
        }
        let mut widgets = widgets::Widgets::new(node);
        Component::<i3tui_tiles::NoApp>::set_theme(&mut widgets.pane, &self.theme);
        self.widgets = Some(widgets);
    }

    /// Its `click(id, value)` told what was clicked: a button's label or
    /// a list line's number.
    fn tell_hits(&mut self) -> Outcome {
        let hits = self
            .widgets
            .as_ref()
            .map(widgets::Widgets::take_hits)
            .unwrap_or_default();
        let Some(click) = self.def().and_then(|def| def.click) else {
            return Outcome::Ignored;
        };
        if hits.is_empty() {
            return Outcome::Ignored;
        }
        let what = format!("pane {} click", self.name);
        for hit in hits {
            let value = match hit.picked {
                i3tui_script::Picked::Label(label) => rune::to_value(label),
                i3tui_script::Picked::Line(line) => {
                    rune::to_value(i64::try_from(line).unwrap_or(i64::MAX))
                }
            };
            if let Ok(value) = value {
                let _: Option<Value> = call(&what, &click, (hit.id, value));
            }
        }
        self.changed = true;
        Outcome::Handled
    }

    /// What the scripts define it as now.
    fn def(&self) -> Option<PaneDef> {
        def_of(&self.name)
    }
}

/// The pane `name` as the scripts define it now.
fn def_of(name: &str) -> Option<PaneDef> {
    with(|r| r.panes.iter().find(|def| def.name == name).cloned())
}

/// Row `y` of `area` as drawn in `buf`, its trailing blanks dropped: a
/// wide character's second cell is part of it, not a blank of its own.
fn row_text(buf: &Buffer, area: Rect, y: u16) -> String {
    let mut text = String::new();
    let mut x = area.x;
    while x < area.right() {
        let symbol = buf[(x, y)].symbol();
        text.push_str(symbol);
        x = x.saturating_add(i3tui_text::cells::width(symbol).get().max(1));
    }
    text.truncate(text.trim_end().len());
    text
}

impl Component for ScriptPane {
    fn menu(&self) -> Vec<(String, Vec<i3tui_tiles::MenuEntry>)> {
        crate::shell::view_menu()
    }

    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.title)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        let def = self.def();
        let every = def.as_ref().and_then(|def| def.every);
        let due = match self.drawn {
            None => true,
            Some((at, width, height)) => {
                self.changed
                    || self.outrun().is_some()
                    || (width, height) != (area.width, area.height)
                    || every.is_some_and(|every| at.elapsed() >= every)
            }
        };
        if due {
            self.changed = false;
            let now = Instant::now();
            self.drawn = Some((now, area.width, area.height));
            self.run = with(|r| {
                if let Some(every) = every {
                    r.panes_due.insert(self.name.clone(), now + every);
                }
                r.started
            });
            if let Some(def) = &def
                && self.title != def.title
            {
                self.title.clone_from(&def.title);
            }
            let given: Result<Value, String> = match &def {
                Some(def) => {
                    let what = format!("pane {}", def.name);
                    call(
                        &what,
                        &def.render,
                        (i64::from(area.width), i64::from(area.height)),
                    )
                    .ok_or_else(|| "(its render failed: see the command line)".to_owned())
                }
                None => Err(format!("(no script defines pane {:?} now)", self.name)),
            };
            // Text drawn as it is; anything else is widgets: a node of
            // `ui`, or an object read as one.
            let given = given.and_then(|value| {
                if let Ok(text) = value.borrow_string_ref() {
                    return Ok(Err((*text).to_owned()));
                }
                if let Ok(node) = value.borrow_ref::<i3tui_script::Node>() {
                    return Ok(Ok((*node).clone()));
                }
                json_of(&value)
                    .map(|given| Ok(widgets::node(&given)))
                    .map_err(|why| format!("(its render gave no text nor widgets: {why})"))
            });
            self.lines.clear();
            match given {
                Ok(Ok(node)) => self.show(node),
                Ok(Err(text)) | Err(text) => {
                    self.widgets = None;
                    self.lines = text.lines().map(str::to_owned).collect();
                }
            }
        }
        if let Some(widgets) = &mut self.widgets {
            i3tui_tiles::text::clear(buf, area);
            Component::<i3tui_tiles::NoApp>::render(&mut widgets.pane, area, buf, view);
            self.lines = (area.y..area.bottom())
                .map(|y| row_text(buf, area, y))
                .collect();
            return;
        }
        for (y, line) in (area.y..area.bottom()).zip(&self.lines) {
            buf.set_stringn(area.x, y, line, usize::from(area.width), Style::default());
        }
    }

    fn raw_keys(&self) -> bool {
        self.def().is_some_and(|def| def.key.is_some())
    }

    fn key(&mut self, chord: Chord, _: &mut PaneCtx<'_>) -> Outcome {
        let Some(key) = self.def().and_then(|def| def.key) else {
            return Outcome::Ignored;
        };
        let what = format!("pane {} key", self.name);
        let _: Option<Value> = call(&what, &key, (chord.to_string(),));
        self.changed = true;
        Outcome::Handled
    }

    /// A click on one of its widgets' clickable parts ([`Self::tell_hits`]).
    fn click(&mut self, at: Position, double: bool, pane: &mut PaneCtx<'_>) -> Outcome {
        let Some(widgets) = &mut self.widgets else {
            return Outcome::Ignored;
        };
        let _: Outcome = widgets.pane.click(at, double, pane);
        self.tell_hits()
    }

    fn scroll_at(
        &mut self,
        at: Position,
        down: bool,
        lines: usize,
        pane: &mut PaneCtx<'_>,
    ) -> Outcome {
        match &mut self.widgets {
            Some(widgets) => widgets.pane.scroll_at(at, down, lines, pane),
            None => Outcome::Ignored,
        }
    }

    fn set_theme(&mut self, theme: &i3tui_tiles::Theme) {
        self.theme = *theme;
        if let Some(widgets) = &mut self.widgets {
            Component::<i3tui_tiles::NoApp>::set_theme(&mut widgets.pane, theme);
        }
    }

    fn stale(&self) -> bool {
        // A busy bar shown moves by itself, its script not asked again.
        let moved = self
            .widgets
            .as_ref()
            .is_some_and(|widgets| Component::<i3tui_tiles::NoApp>::stale(&widgets.pane));
        moved
            || self.changed
            || self
                .outrun()
                .is_some_and(|run| self.said.replace(run) != run)
            || match (self.drawn, self.def().and_then(|def| def.every)) {
                (Some((at, ..)), Some(every)) => at.elapsed() >= every,
                (None, _) => true,
                (Some(_), None) => false,
            }
    }

    /// As its script last drew it.
    fn text(&self, _: usize) -> Option<String> {
        self.drawn.map(|_| self.lines.join("\n"))
    }

    fn due(&self) -> Option<Duration> {
        let widgets = self.widgets.as_ref()?;
        Component::<i3tui_tiles::NoApp>::due(&widgets.pane)
    }

    fn save(&self) -> serde_json::Value {
        self.state.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> Vec<String> {
        let dir = tempdir();
        let file = dir.join("init.rn");
        assert!(std::fs::write(&file, text).is_ok());
        let said = start("test", &[file], false);
        let _ = std::fs::remove_dir_all(dir);
        said
    }

    /// A folder of its own for a test's files.
    fn tempdir() -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "imux-script-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn main_queues_actions_and_config() {
        let config = run(r#"
            pub fn main() {
                imux::config("set $mod Ctrl+a");
                imux::command("split v");
                imux::open(["htop"]);
                imux::send("ls\n");
                imux::notify(`hello ${imux::session()}`);
                imux::notice("warn", "disk\n90%");
                imux::bind("$mod+t", || imux::command("layout tabbed"));
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(
            config,
            ["set $mod Ctrl+a", "bindsym $mod+t host rune-bind 0"]
        );
        assert_eq!(
            take_actions(),
            [
                Action::Command("split v".to_owned(), Chain::NONE),
                Action::Open(vec!["htop".to_owned()], None, false, Chain::default()),
                Action::Send("ls\n".to_owned(), Chain::default()),
                Action::Say("hello test".to_owned()),
                Action::Notice("warn".to_owned(), "disk\n90%".to_owned(), Chain::NONE),
            ]
        );
        assert_eq!(host_as("rune-bind 0"), Some(Ok(())));
        assert_eq!(
            take_actions(),
            [Action::Command("layout tabbed".to_owned(), Chain::NONE)]
        );
    }

    #[test]
    fn a_script_that_never_returns_is_stopped_not_left_to_freeze_the_session() {
        run(r#"
            pub fn main() {
                imux::define("spin", |args| { loop {} });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert!(
            matches!(host_as("spin"), Some(Err(why)) if why.contains("ran too long")),
            "the command fails"
        );
        run("pub fn main() { loop {} }");
        let errors = take_errors();
        assert!(
            errors.len() == 1 && errors[0].contains("ran too long"),
            "{errors:?}"
        );
    }

    #[test]
    fn a_name_the_host_reads_or_the_line_cannot_is_refused() {
        run(r#"
            pub fn main() {
                imux::define("rune-bind", |args| ());
                imux::pane(#{ name: "x;y", render: |w, h| "x" });
            }
        "#);
        let errors = take_errors();
        assert!(
            errors.iter().any(|e| e.contains("rune-bind is imux's own")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("no pane name")),
            "{errors:?}"
        );
        assert_eq!(commands(), Vec::<String>::new());
        // A bound key no longer there fails, never done in silence.
        assert!(matches!(host_as("rune-bind 99"), Some(Err(_))));
    }

    #[test]
    fn commands_hooks_and_watches_run_later() {
        run(r#"
            pub fn main() {
                imux::define("greet", |args| imux::notify(`hi ${args}`));
                imux::on("focus", |title| imux::notify(`focus ${title}`));
                imux::on_output("error", |line, program| imux::notify(`${program}: ${line}`));
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(commands(), ["greet"]);
        assert_eq!(patterns(), ["error"]);
        assert_eq!(host_as("greet you all"), Some(Ok(())));
        assert_eq!(host_as("nothing"), None);
        emit("focus", "vim");
        output("error", "error: disk full", "make");
        assert_eq!(
            take_actions(),
            [
                Action::Say("hi you all".to_owned()),
                Action::Say("focus vim".to_owned()),
                Action::Say("make: error: disk full".to_owned()),
            ]
        );
        // After it started, config is refused, and said.
        config("set $mod Ctrl+b");
        assert_eq!(take_errors().len(), 1);
    }

    #[test]
    fn a_segment_gives_its_text_for_a_pane() {
        run(r#"
            pub fn main() {
                imux::segment("where", |pane| if pane.focused { `${pane.component} ${pane.pane}` } else { () });
                imux::segment("mode", |pane| "i3tui's own");
            }
        "#);
        assert_eq!(take_errors().len(), 1, "mode is i3tui's");
        let Ok(id) = serde_json::from_value::<i3tui_tiles::PaneId>(serde_json::json!(7)) else {
            panic!("a pane's number reads");
        };
        let mut pane = i3tui_tiles::SegmentPane {
            id,
            title: "zsh",
            component: "terminal",
            cwd: None,
            focused: true,
        };
        assert_eq!(segment_text("where", &pane).as_deref(), Some("terminal 7"));
        pane.focused = false;
        assert_eq!(segment_text("where", &pane), None, "() is none");
        assert_eq!(segment_text("nothing", &pane), None);
    }

    #[test]
    fn a_segment_only_gives_its_text_what_it_asks_for_refused_and_said_once() {
        run(r#"
            pub fn main() {
                imux::segment("busy", |pane| {
                    imux::send("again\n");
                    imux::command("pane send x");
                    imux::call("pane.type", #{ text: "x" }, |a, e| {});
                    imux::after(0, || imux::send("later\n"));
                    imux::run(["true"], |out, code| imux::send("ran\n"));
                    "text"
                });
            }
        "#);
        let _ = take_errors();
        let Ok(id) = serde_json::from_value::<i3tui_tiles::PaneId>(serde_json::json!(1)) else {
            panic!("a pane's number reads");
        };
        let pane = i3tui_tiles::SegmentPane {
            id,
            title: "zsh",
            component: "terminal",
            cwd: None,
            focused: true,
        };
        // At every draw: its text, and nothing done.
        for _ in 0..3 {
            assert_eq!(segment_text("busy", &pane).as_deref(), Some("text"));
        }
        run_timers();
        assert_eq!(take_actions(), []);
        assert!(with(|r| r.waiting.is_empty()
            && r.timers.is_empty()
            && r.programs.is_empty()));
        let errors = take_errors();
        assert_eq!(
            errors
                .iter()
                .filter(|said| said.contains("imux::send refused: a segment only gives its text"))
                .count(),
            1,
            "{errors:?}"
        );
        // Outside a segment the same asks are done.
        with(|r| assert!(r.segment.is_none()));
        run(r#"pub fn main() { imux::send("ok\n"); }"#);
        assert!(matches!(take_actions().as_slice(), [Action::Send(text, _)] if text == "ok\n"));
    }

    #[test]
    fn a_segment_sets_no_task_and_tells_no_program_nothing_it_does_draws_again() {
        run(r#"
            pub fn main() {
                let p = imux::spawn(#{ command: ["cat"] });
                imux::segment("busy", |pane| {
                    imux::progress("t", #{ value: 5 });
                    imux::done("t");
                    p.write("x\n");
                    p.send("a", #{});
                    p.close();
                    p.kill();
                    imux::on("focus", |t| {});
                    imux::listen("x.y", |e| {});
                    "text"
                });
            }
        "#);
        let _ = take_errors();
        let Ok(id) = serde_json::from_value::<i3tui_tiles::PaneId>(serde_json::json!(1)) else {
            panic!("a pane's number reads");
        };
        let pane = i3tui_tiles::SegmentPane {
            id,
            title: "zsh",
            component: "terminal",
            cwd: None,
            focused: true,
        };
        let before = with(|r| (r.tasks_set, r.hooks.len(), r.listeners.len()));
        for _ in 0..3 {
            assert_eq!(segment_text("busy", &pane).as_deref(), Some("text"));
        }
        // Nothing set (so the frame is not dirtied and the segment drawn
        // again), the program neither told (its chain kept) nor ended.
        assert_eq!(
            with(|r| (r.tasks_set, r.hooks.len(), r.listeners.len())),
            before
        );
        assert!(with(|r| r.tasks.is_empty()));
        assert!(with(|r| r.programs.len() == 1
            && r.programs.values().all(|running| running.told_at.is_none())));
        let errors = take_errors();
        for what in [
            "imux::progress",
            "imux::done",
            "a write to a program",
            "action a to a program",
            "a program's close",
            "a program's kill",
            "imux::on",
            "imux::listen",
        ] {
            assert!(
                errors
                    .iter()
                    .any(|said| said.contains(&format!("{what} refused"))),
                "{what}: {errors:?}"
            );
        }
        drop(end_programs());
    }

    /// Every function the `imux` module gives a script either only reads
    /// or is refused in a segment: its body asks
    /// [`Registry::refused_in_segment`], or goes through what does (the
    /// queue, a timer, a program told). A new one can not skip it.
    #[test]
    fn every_function_a_script_may_call_is_refused_in_a_segment_or_only_reads() {
        const READS: [&str; 3] = ["session", "restored", "Program::id"];
        const GATES: [&str; 5] = [
            "refused_in_segment(",
            ".queue(",
            "queue_call(",
            "timer(",
            "self.told(",
        ];
        let source = include_str!("script.rs");
        let module = &source[source.find("fn module()").unwrap_or(0)..];
        let module = &module[..module.find("\n}\n").unwrap_or(module.len())];
        let mut checked = 0;
        for line in module.lines() {
            let Some((_, rest)) = line.split_once("function(\"") else {
                continue;
            };
            let Some(f) = rest
                .split_once(", ")
                .and_then(|(_, rest)| rest.split_once(')'))
                .map(|(f, _)| f)
            else {
                continue;
            };
            checked += 1;
            if READS.contains(&f) {
                continue;
            }
            // A method's body ends at its impl's indent, a function's at none.
            let (within, start, end) = match f.strip_prefix("Program::") {
                Some(method) => (
                    &source[source.find("impl Program {").unwrap_or(0)..],
                    format!("    fn {method}("),
                    "\n    }\n",
                ),
                None => (source, format!("\nfn {f}("), "\n}\n"),
            };
            let at = within.find(&start);
            assert!(at.is_some(), "{f} found");
            let body = &within[at.unwrap_or(0)..];
            let body = &body[..body.find(end).unwrap_or(body.len())];
            assert!(
                GATES.iter().any(|gate| body.contains(gate)),
                "{f} acts in a segment unrefused"
            );
        }
        assert!(checked > 30, "the module's functions read: {checked}");
        // What the gates go through asks it.
        for helper in ["\n    fn queue(", "\nfn timer(", "\n    fn told("] {
            let at = source.find(helper);
            assert!(at.is_some(), "{helper} found");
            let body = &source[at.unwrap_or(0)..];
            let body = &body[..body.find("\n    }\n").unwrap_or(body.len())];
            assert!(body.contains("refused_in_segment("), "{helper}");
        }
    }

    #[test]
    fn a_listener_that_only_counts_hears_a_whole_flood_one_that_acts_is_held() {
        run(r#"
            pub fn main() {
                let n = #{ c: 0 };
                imux::listen("build.log", |e| { n.c += 1; if n.c == 3000 { imux::notify("all 3000"); } });
                imux::listen("build.log", |e| imux::notify("acted"));
            }
        "#);
        let began = Instant::now();
        for _ in 0..3000 {
            heard("build.log", &serde_json::json!({}));
        }
        // What the budget gave back while the flood was heard: a loaded
        // machine hears it slower, and the budget refills meanwhile.
        #[expect(clippy::cast_precision_loss, reason = "a small rate")]
        let refilled = began.elapsed().as_secs_f64() * RUNS.rate as f64;
        let said = take_actions();
        assert!(
            said.contains(&Action::Say("all 3000".to_owned())),
            "every one heard"
        );
        let acted = said
            .iter()
            .filter(|action| matches!(action, Action::Say(text) if text == "acted"))
            .count();
        let most = usize::try_from(RUNS.burst).unwrap_or(usize::MAX);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a few runs"
        )]
        let refilled = refilled.ceil() as usize;
        assert!(
            (most..most + 50 + refilled).contains(&acted),
            "{acted} (refilled {refilled})"
        );
    }

    #[test]
    fn a_script_pane_draws_and_takes_keys() {
        run(r#"
            pub fn main() {
                let state = #{ count: 0 };
                imux::pane(#{
                    name: "counter",
                    title: "Counter",
                    render: |w, h| `count ${state.count} in ${w}x${h}`,
                    key: |key| { if key == "j" { state.count += 1; } },
                });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(panes(), [("counter".to_owned(), "Counter".to_owned())]);
        let Some(mut pane) = ScriptPane::new("counter") else {
            panic!("the pane is defined");
        };
        let area = Rect::new(0, 0, 30, 3);
        let mut buf = Buffer::empty(area);
        let model = i3tui_tiles::Table::default();
        let book = i3tui_tiles::metrics::Book::default();
        let view = PaneView {
            id: i3tui_tiles::Tree::new().new_pane(),
            name: "counter",
            focused: true,
            model: &model,
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        pane.render(area, &mut buf, &view);
        assert_eq!(pane.lines, ["count 0 in 30x3"]);
        assert!(pane.raw_keys());
        // A key without a pane's context: called as i3tui would.
        let f = pane.def().and_then(|def| def.key);
        if let Some(f) = f {
            let _: Option<Value> = call("key", &f, ("j".to_owned(),));
        }
        pane.changed = true;
        pane.render(area, &mut buf, &view);
        assert_eq!(pane.lines, ["count 1 in 30x3"]);
    }

    /// A click at `x`, `y` of the pane's inside, as the mouse gives it.
    fn click_at(pane: &mut ScriptPane, x: u16, y: u16) {
        use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let Some(widgets) = &mut pane.widgets else {
            panic!("the pane shows widgets");
        };
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Up(MouseButton::Left),
        ] {
            let event = MouseEvent {
                kind,
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            };
            Component::<i3tui_tiles::NoApp>::mouse(&mut widgets.pane, event);
        }
        assert!(matches!(pane.tell_hits(), Outcome::Handled), "a hit");
    }

    /// Where `text` is drawn in `buf`.
    fn place_of(buf: &Buffer, text: &str) -> (u16, u16) {
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let row: String = (x..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                if row.starts_with(text) {
                    return (x, y);
                }
            }
        }
        panic!("no {text:?} drawn: {buf:?}");
    }

    #[test]
    fn a_pane_s_render_may_build_its_widgets_with_the_ui_module() {
        run(r#"
            pub fn main() {
                imux::pane(#{
                    name: "built",
                    render: |w, h| ui::rows([ui::text("built"), ui::gauge(40).label("disk")]),
                });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let Some(mut pane) = ScriptPane::new("built") else {
            panic!("the pane is defined");
        };
        let area = Rect::new(0, 0, 30, 4);
        let mut buf = Buffer::empty(area);
        let model = i3tui_tiles::Table::default();
        let book = i3tui_tiles::metrics::Book::default();
        let view = PaneView {
            id: i3tui_tiles::Tree::new().new_pane(),
            name: "built",
            focused: true,
            model: &model,
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        pane.render(area, &mut buf, &view);
        assert_eq!(place_of(&buf, "built"), (0, 0));
        assert_eq!(place_of(&buf, "disk").1, 1);
    }

    #[test]
    fn a_pane_s_render_may_give_widgets_and_hear_clicks_on_them() {
        run(r#"
            pub fn main() {
                let state = #{ runs: 0 };
                imux::pane(#{
                    name: "deploy",
                    render: |w, h| #{ rows: [
                        #{ text: `runs ${state.runs}`, tone: "bold" },
                        #{ gauge: 40, label: "disk" },
                        #{ buttons: ["Run", "Stop"], id: "go" },
                    ] },
                    click: |id, value| { if id == "go" && value == "Run" { state.runs += 1; } },
                });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let Some(mut pane) = ScriptPane::new("deploy") else {
            panic!("the pane is defined");
        };
        let area = Rect::new(2, 1, 30, 4);
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 6));
        let model = i3tui_tiles::Table::default();
        let book = i3tui_tiles::metrics::Book::default();
        let view = PaneView {
            id: i3tui_tiles::Tree::new().new_pane(),
            name: "deploy",
            focused: true,
            model: &model,
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        pane.render(area, &mut buf, &view);
        let row: String = (2..8).map(|x| buf[(x, 1)].symbol()).collect();
        assert_eq!(row, "runs 0");
        // From the pane's own top-left: the buttons on its third line.
        click_at(&mut pane, 2, 2);
        pane.render(area, &mut buf, &view);
        let row: String = (2..8).map(|x| buf[(x, 1)].symbol()).collect();
        assert_eq!(row, "runs 1");
    }

    #[cfg(unix)]
    #[test]
    fn a_task_runs_with_a_progress_row_and_says_how_it_ended() {
        run(r#"
            pub fn main() {
                imux::task(#{ name: "build", cwd: "/", command: "echo compiling; echo broke; exit 3",
                    done: |output, code| imux::notify(`${code}`) });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert!(
            tasks().iter().any(|task| task.1 == "build"),
            "a progress row while it runs"
        );
        hear_programs_until("its end", || programs().is_empty());
        assert!(tasks().iter().all(|task| task.1 != "build"), "gone");
        assert_eq!(
            take_actions(),
            [
                Action::Notice(
                    "error".to_owned(),
                    "task build failed (exit 3): broke".to_owned(),
                    Chain::NONE
                ),
                Action::Say("3".to_owned()),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_task_takes_a_name_and_command_the_script_still_holds() {
        run(r#"
            pub fn main() {
                let state = #{ tasks: [#{ name: "held", command: "exit 0" },
                                       #{ name: "listed", command: ["sh", "-c", "exit 0"] }] };
                for t in state.tasks {
                    imux::task(#{ name: t.name, command: t.command });
                }
                imux::notify(state.tasks[0].name);
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let names: Vec<String> = tasks().into_iter().map(|task| task.1).collect();
        assert!(names.contains(&"held".to_owned()), "{names:?}");
        assert!(names.contains(&"listed".to_owned()), "{names:?}");
        hear_programs_until("their end", || programs().is_empty());
        assert!(
            take_actions().contains(&Action::Say("held".to_owned())),
            "the script's own copy is left as it was"
        );
    }

    /// A task's row stays while its program runs, however long; two runs
    /// of one name have a row each.
    #[cfg(unix)]
    #[test]
    fn a_running_task_keeps_its_row_and_each_run_its_own() {
        run(r#"
            pub fn main() {
                imux::task(#{ name: "long", command: "sleep 1" });
                imux::task(#{ name: "long", command: "sleep 1" });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(tasks().len(), 2, "a row each run");
        // Told of last long ago: still there, its program running.
        with(|r| {
            for task in &mut r.tasks {
                task.at = Instant::now()
                    .checked_sub(TASK_STALE * 2)
                    .unwrap_or(task.at);
            }
        });
        assert_eq!(tasks().len(), 2, "kept while running");
        hear_programs_until("their end", || programs().is_empty());
        assert!(tasks().is_empty(), "gone with their programs");
    }

    #[test]
    fn a_task_told_of_by_name_goes_with_its_program_still() {
        run(r#"
            pub fn main() {
                imux::task(#{ name: "long", command: "sleep 1" });
                imux::progress("long", #{ value: 40 });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(tasks().len(), 1);
        hear_programs_until("its end", || programs().is_empty());
        assert!(tasks().is_empty(), "gone with its program");
    }

    #[test]
    fn the_examples_run() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/rune");
        let files = scripts(&dir);
        assert_eq!(files.len(), 7, "{files:?}");
        let config = start("example", &files, false);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(config.len(), 2, "{config:?}");
        assert_eq!(commands(), ["run", "htop", "task"]);
        assert_eq!(
            panes(),
            [
                ("clock".to_owned(), "Clock".to_owned()),
                ("tasks".to_owned(), "Tasks".to_owned())
            ]
        );
        assert_eq!(patterns(), ["FAILED"]);
        let actions: Vec<serde_json::Value> = actions()
            .iter()
            .map(|action| action["name"].clone())
            .collect();
        assert_eq!(actions, ["greet", "deploy", "deployed"]);
        assert_eq!(topics().len(), 4, "pane.failed, and the actions' names");
        // greet: heard, its progress shown, the session called.
        let Ok(params) = checked("greet", serde_json::json!({ "name": "Ada" })) else {
            panic!("greet takes a name");
        };
        assert_eq!(fire("greet", &params, None, Chain::NONE), 1);
        assert_eq!(tasks().len(), 1);
        let Some((Action::Call { id, .. }, _)) = take_queued().pop() else {
            panic!("greet calls pane.list");
        };
        answer(id, Ok(serde_json::json!([{ "pane": 1 }])));
        assert_eq!(
            take_actions(),
            [Action::Say("hello Ada: 1 panes here".to_owned())]
        );
        assert_eq!(tasks()[0].2, Some(100.0));
        assert_eq!(host_as("rune-bind 0"), Some(Ok(())));
        let actions = take_actions();
        assert_eq!(
            actions.last(),
            Some(&Action::Command("layout tabbed".to_owned(), Chain::NONE))
        );
        let Some(clock) = ScriptPane::new("clock") else {
            panic!("the clock is defined");
        };
        let Some(def) = clock.def() else {
            panic!("the clock is defined");
        };
        let text: Option<String> = call("clock", &def.render, (40_i64, 4_i64));
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(
            text.as_deref(),
            Some("drawn 1 times in a 40x4 pane\ncount: 0  (j/k)")
        );
        the_tasks_example_draws_and_hears_clicks();
        the_panelog_example_serves();
    }

    /// The tasks example: widgets, its list and buttons clicked.
    fn the_tasks_example_draws_and_hears_clicks() {
        let Some(mut pane) = ScriptPane::new("tasks") else {
            panic!("the tasks pane is defined");
        };
        let area = Rect::new(0, 0, 60, 12);
        let mut buf = Buffer::empty(area);
        let model = i3tui_tiles::Table::default();
        let book = i3tui_tiles::metrics::Book::default();
        let view = PaneView {
            id: i3tui_tiles::Tree::new().new_pane(),
            name: "tasks",
            focused: true,
            model: &model,
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        pane.render(area, &mut buf, &view);
        assert_eq!(take_errors(), Vec::<String>::new());
        let first: String = (0..30).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(first.starts_with("Tasks: 0 running, 0 run"), "{first}");
        // The third task chosen, then run in a pane: a terminal opened.
        let (x, y) = place_of(&buf, "disk");
        click_at(&mut pane, x, y);
        let (x, y) = place_of(&buf, "In a pane");
        click_at(&mut pane, x, y);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert!(
            take_actions().iter().any(|action| matches!(action,
                Action::Open(command, Some(_), true, _) if command.last().map(String::as_str) == Some("df -h ."))),
            "df run in a pane"
        );
    }

    /// The panelog example: a service, heard, called, publishing as itself.
    fn the_panelog_example_serves() {
        let defs = services();
        let Some(def) = defs.into_iter().find(|def| def.name == "panelog") else {
            panic!("panelog is declared");
        };
        let mut service = crate::script_service::ScriptService::new(def);
        let started = imux_kernel::Service::start(&mut service);
        assert!(
            started.iter().any(|told| matches!(told, imux_kernel::ToKernel::Provide { methods, .. } if methods.len() == 2)),
            "{started:?}"
        );
        let told = imux_kernel::Service::receive(
            &mut service,
            imux_kernel::FromKernel::Event {
                topic: "pane.opened".to_owned(),
                data: serde_json::json!({ "pane": 3 }),
            },
        );
        assert_eq!(
            told,
            [imux_kernel::ToKernel::Publish {
                topic: "panelog.changed".to_owned(),
                data: serde_json::json!({ "event": "pane.opened", "opened": 1, "closed": 0 }),
            }]
        );
        let call = |method: &str, params| imux_kernel::FromKernel::Call {
            id: 7,
            method: method.to_owned(),
            params,
            role: imux_kernel::Role::Viewer,
        };
        let told = imux_kernel::Service::receive(
            &mut service,
            call("panelog.count", serde_json::Value::Null),
        );
        assert_eq!(
            told,
            [imux_kernel::ToKernel::Reply {
                id: 7,
                result: Ok(serde_json::json!({ "opened": 1, "closed": 0 })),
            }]
        );
        let told = imux_kernel::Service::receive(
            &mut service,
            call("panelog.recent", serde_json::json!({ "n": 1 })),
        );
        assert_eq!(
            told,
            [imux_kernel::ToKernel::Reply {
                id: 7,
                result: Ok(serde_json::json!([{ "event": "pane.opened", "pane": 3 }])),
            }]
        );
        assert_eq!(take_errors(), Vec::<String>::new());
    }

    #[test]
    fn scripts_know_a_restored_session() {
        let dir = tempdir();
        let file = dir.join("init.rn");
        let text = "pub fn main() { if !imux::restored() { imux::open([]); } }";
        assert!(std::fs::write(&file, text).is_ok());
        start("fresh", std::slice::from_ref(&file), false);
        assert_eq!(
            take_actions(),
            [Action::Open(Vec::new(), None, false, Chain::default())]
        );
        start("back", &[file], true);
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(take_actions(), Vec::new());
    }

    #[test]
    fn errors_are_said_not_fatal() {
        run("pub fn main() { imux::on(\"nope\", || 1); this does not parse");
        let errors = take_errors();
        assert_ne!(errors.len(), 0);
        run("pub fn main() { imux::on(\"nope\", || 1); }");
        let errors = take_errors();
        assert!(
            errors.iter().any(|e| e.contains("no such event")),
            "{errors:?}"
        );
    }

    #[test]
    fn a_script_takes_no_name_imux_has_and_follows_a_rename() {
        let _ = run(r#"
            pub fn main() {
                imux::define("reload", |args| imux::notify("mine"));
                imux::define("kill", |args| imux::notify("mine"));
                imux::define("a;b", |args| imux::notify("mine"));
                imux::pane(#{ name: "chat", render: |w, h| "x" });
                imux::on("rename", |to| imux::notify(`now ${to} ${imux::session()}`));
            }
        "#);
        let errors = take_errors();
        assert!(
            errors
                .iter()
                .any(|e| e.contains("reload is imux's own command")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("\"chat\" is imux's own")),
            "{errors:?}"
        );
        assert!(
            errors
                .iter()
                .any(|e| e.contains("kill is imux's own command")),
            "i3tui's too: {errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("is no command name")),
            "named as command.register names one: {errors:?}"
        );
        assert_eq!(errors.len(), 4, "rename is an event: {errors:?}");
        let _ = take_actions();
        rename("next");
        assert_eq!(take_actions(), [Action::Say("now next next".to_owned())]);
    }

    /// The service `name` the scripts declared, joined as the kernel
    /// would join it: welcomed as an operator.
    fn joined(name: &str) -> crate::script_service::ScriptService {
        let Some(def) = services().into_iter().find(|def| def.name == name) else {
            panic!("{name} is declared");
        };
        let mut service = crate::script_service::ScriptService::new(def);
        assert_eq!(imux_kernel::Service::role(&service), Role::Operator);
        let _ = imux_kernel::Service::start(&mut service);
        let _ = imux_kernel::Service::receive(
            &mut service,
            imux_kernel::FromKernel::Welcome {
                service: 2,
                session: "test".to_owned(),
                protocol: imux_kernel::PROTOCOL,
                role: Role::Operator,
            },
        );
        service
    }

    /// What `method` of `service` answers, called by `role`.
    fn ask(
        service: &mut crate::script_service::ScriptService,
        method: &str,
        params: serde_json::Value,
        role: Role,
    ) -> Result<serde_json::Value, String> {
        let told = imux_kernel::Service::receive(
            service,
            imux_kernel::FromKernel::Call {
                id: 1,
                method: method.to_owned(),
                params,
                role,
            },
        );
        match told.into_iter().next() {
            Some(imux_kernel::ToKernel::Reply { result, .. }) => result,
            other => panic!("a reply, not {other:?}"),
        }
    }

    #[test]
    fn a_closure_called_back_by_rune_takes_from_the_same_budget() {
        run(r#"
            pub fn main() {
                imux::define("sorts", |args| { let v = [2, 1]; v.sort_by(|a, b| { loop {} }); });
                imux::define("maps", |args| { [1].iter().map(|x| { loop {} }).collect::<Vec>(); });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        for name in ["sorts", "maps"] {
            let said = host_as(name);
            assert!(
                matches!(&said, Some(Err(why)) if why.contains("ran too long")),
                "{name}: {said:?}"
            );
        }
    }

    #[test]
    fn a_list_holding_itself_fails_to_compare_or_print_never_the_stack() {
        run(r#"
            pub fn main() {
                imux::define("eq", |args| { let v = []; v.push(v); v == v });
                imux::define("cmp", |args| { let v = []; v.push(v); v < v });
                imux::define("fmt", |args| { let v = []; v.push(v); format!("{:?}", v) });
                imux::service(#{ name: "selfish", provide: #{
                    "selfish.me": |p| { let v = []; v.push(v); v },
                } });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        for name in ["eq", "cmp", "fmt"] {
            let said = host_as(name);
            assert!(
                matches!(&said, Some(Err(why)) if why.contains("nested more than 256 deep")),
                "{name}: {said:?}"
            );
        }
        let mut service = joined("selfish");
        let answer = ask(
            &mut service,
            "selfish.me",
            serde_json::Value::Null,
            Role::Admin,
        );
        assert!(
            answer
                .as_ref()
                .is_err_and(|why| why.contains("holds itself")),
            "{answer:?}"
        );
    }

    #[test]
    fn json_of_counts_what_it_writes_not_only_how_deep() {
        run(r#"
            pub fn main() {
                imux::service(#{ name: "shapes", provide: #{
                    "shapes.dag": |p| {
                        let v = ["x"];
                        for i in 0..p.n { let n = []; n.push(v); n.push(v); v = n; }
                        v
                    },
                    "shapes.big": |p| {
                        let s = "x";
                        while s.len() < 32 * 1048576 { s = s + s; }
                        s
                    },
                    "shapes.local": |p| { let v = [1, 2]; v },
                    "shapes.mixed": |p| #{ a: (1, 'c', 2.5, true, None, Some("x"), ()) },
                } });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let mut service = joined("shapes");
        let started = Instant::now();
        let answer = ask(
            &mut service,
            "shapes.dag",
            serde_json::json!({ "n": 24 }),
            Role::Admin,
        );
        assert!(
            answer
                .as_ref()
                .is_err_and(|why| why.contains("more than 100000 values")),
            "{answer:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(10), "stopped early");
        let answer = ask(
            &mut service,
            "shapes.dag",
            serde_json::json!({ "n": 3 }),
            Role::Admin,
        );
        assert_eq!(
            answer.map(|tree| tree.to_string().matches('x').count()),
            Ok(8)
        );
        let answer = ask(
            &mut service,
            "shapes.big",
            serde_json::Value::Null,
            Role::Admin,
        );
        assert!(
            answer
                .as_ref()
                .is_err_and(|why| why.contains("as JSON: refused")),
            "{:?}",
            answer.map(|_| ())
        );
        // A closure's block ending in a local: its value, not an empty
        // one (rune's patch).
        assert_eq!(
            ask(
                &mut service,
                "shapes.local",
                serde_json::Value::Null,
                Role::Admin
            ),
            Ok(serde_json::json!([1, 2]))
        );
        assert_eq!(
            ask(
                &mut service,
                "shapes.mixed",
                serde_json::Value::Null,
                Role::Admin
            ),
            Ok(serde_json::json!({ "a": [1, "c", 2.5, true, null, "x", null] }))
        );
    }

    #[test]
    fn what_a_script_asks_for_is_held_to_its_callers_role() {
        run(r#"
            pub fn main() {
                imux::define("again", |args| imux::command("host again"));
                imux::service(#{ name: "asker", provide: #{
                    "asker.kill": |p| { imux::command("host kill-session"); () },
                }, subscribe: ["build.*"], event: |topic, data| imux::command("split v") });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        // A command line's caller: queued as it, however late.
        assert_eq!(host("again", Some(Role::Viewer)), Some(Ok(())));
        assert_eq!(
            take_queued(),
            [(
                Action::Command("host again".to_owned(), Chain::NONE),
                Some(Role::Viewer)
            )]
        );
        // The session's own: none.
        assert_eq!(host("again", None), Some(Ok(())));
        assert_eq!(take_queued()[0].1, None);
        // A service's call: the caller's role, never more than the
        // service's own; its events, the service's.
        let mut service = joined("asker");
        let _ = ask(
            &mut service,
            "asker.kill",
            serde_json::Value::Null,
            Role::Admin,
        );
        assert_eq!(
            take_queued(),
            [(
                Action::Command("host kill-session".to_owned(), Chain::NONE),
                Some(Role::Operator)
            )]
        );
        let _ = ask(
            &mut service,
            "asker.kill",
            serde_json::Value::Null,
            Role::Viewer,
        );
        assert_eq!(take_queued()[0].1, Some(Role::Viewer));
        let _ = imux_kernel::Service::receive(
            &mut service,
            imux_kernel::FromKernel::Event {
                topic: "build.done".to_owned(),
                data: serde_json::Value::Null,
            },
        );
        assert_eq!(
            take_queued(),
            [(
                Action::Command("split v".to_owned(), Chain::NONE),
                Some(Role::Operator)
            )]
        );
        // Narrowed, never widened, and put back after.
        acting(Some(Role::Viewer), || {
            acting(Some(Role::Admin), || command("x"));
            acting(None, || command("y"));
        });
        command("z");
        let roles: Vec<Option<Role>> = take_queued().into_iter().map(|(_, role)| role).collect();
        assert_eq!(roles, [Some(Role::Viewer), Some(Role::Viewer), None]);
    }

    #[test]
    fn what_scripts_keep_between_calls_is_counted_against_one_allowance() {
        within_allowance(|| {
            run(r#"
                pub fn main() {
                    let kept = [];
                    imux::define("keep", |args| {
                        let s = "x";
                        while s.len() < 16 * 1048576 { s = s + s; }
                        kept.push(s);
                    });
                }
            "#);
            assert_eq!(take_errors(), Vec::<String>::new());
            let mut failed = None;
            for call in 0..32 {
                if let Some(Err(error)) = host_as("keep") {
                    failed = Some((call, error));
                    break;
                }
            }
            // 16 MiB kept a call (and as much again while it is made):
            // stopped well before 32 calls' 512 MiB.
            let Some((call, error)) = failed else {
                panic!("never stopped");
            };
            assert!((8..17).contains(&call), "{call}: {error}");
            assert!(error.contains("256 MiB at most"), "{error}");
            // Let go (the scripts loaded again), it is given back.
            run(
                "pub fn main() { imux::define(\"small\", |args| { let s = \"x\"; while s.len() < 16 * 1048576 { s = s + s; } }); }",
            );
            assert_eq!(host_as("small"), Some(Ok(())));
            assert_eq!(take_errors(), Vec::<String>::new());
        });
    }

    #[test]
    fn native_loops_and_shared_values_take_from_the_budget() {
        run(r#"
            pub fn main() {
                imux::define("rcount", |a| (0..9223372036854775807).iter().count());
                imux::define("count", |a| (0..).iter().count());
                imux::define("nth", |a| (0..).iter().nth(9223372036854775807));
                imux::define("dageq", |a| { let v = [1]; for i in 0..60 { let n = []; n.push(v); n.push(v); v = n; } v == v });
                imux::define("daglt", |a| { let v = [1]; for i in 0..60 { let n = []; n.push(v); n.push(v); v = n; } v < v });
                imux::define("daghash", |a| { let v = [1]; for i in 0..60 { let n = []; n.push(v); n.push(v); v = n; } let s = std::collections::HashSet::new(); s.insert(v); });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        for name in ["rcount", "count", "nth", "dageq", "daglt", "daghash"] {
            let at = Instant::now();
            let Some(Err(why)) = host_as(name) else {
                panic!("{name}: not stopped");
            };
            assert!(why.contains("ran too long"), "{name}: {why}");
            assert!(
                at.elapsed() < Duration::from_secs(20),
                "{name}: {:?}",
                at.elapsed()
            );
        }
    }

    #[test]
    fn a_callback_doing_much_in_few_instructions_is_stopped_in_time() {
        // One instruction each, a big string searched: within the budget,
        // past the time.
        run(r#"
            pub fn main() {
                imux::define("big", |a| {
                    let s = "xxxxxxxx";
                    for i in 0..20 { s = s + s; }
                    for i in 0..200000 { s.contains("y"); }
                });
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let at = Instant::now();
        let Some(Err(why)) = host_as("big") else {
            panic!("not stopped");
        };
        assert!(why.contains("ran too long"), "{why}");
        assert!(at.elapsed() < Duration::from_secs(15), "{:?}", at.elapsed());
    }

    #[test]
    fn what_a_script_hands_imux_is_held_to_its_most() {
        // 8 MiB handed 64 times: 512 MiB copied outside the scripts'
        // allowance, but for the most handed not yet taken.
        let config = run(r#"
            pub fn main() {
                let s = "xxxxxxxx";
                for i in 0..20 { s = s + s; }
                for i in 0..64 { imux::config(s); }
            }
        "#);
        let held: usize = config.iter().map(String::len).sum();
        assert!(held <= MOST_HANDED, "{} MiB held", held >> 20);
        assert!(
            take_errors().iter().any(|why| why.contains("refused")),
            "said"
        );
        // Taken, given back: the next start hands as much again.
        let again = run(r#"pub fn main() { imux::config("set x 1"); }"#);
        assert_eq!(again, ["set x 1"]);
    }

    #[test]
    fn a_failing_command_fails_each_time_it_runs() {
        run(r#"pub fn main() { imux::define("bad", |a| { let x = 1 + "no"; }); }"#);
        assert_eq!(take_errors(), Vec::<String>::new());
        for _ in 0..2 {
            assert!(
                matches!(host_as("bad"), Some(Err(why)) if why.starts_with(":bad")),
                "said each time"
            );
        }
        // Not kept to say again later: the line said it.
        assert_eq!(take_errors(), Vec::<String>::new());
    }

    #[test]
    fn skipped_lines_are_said_with_their_count_not_each() {
        run("pub fn main() {}");
        skipped("FLOODX", 100);
        skipped("FLOODX", 23);
        let said = take_errors();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("\"FLOODX\": 123 lines skipped"),
            "{said:?}"
        );
        // More soon after: counted, said a few seconds later.
        skipped("FLOODX", 5);
        assert_eq!(take_errors(), Vec::<String>::new());
    }

    #[test]
    fn the_scripts_run_again_let_go_of_what_they_held_and_their_allowance_is_whole() {
        within_allowance(|| {
            // A list holding itself is never freed: 32 MiB held by it.
            run(r#"
                pub fn main() {
                    let v = [];
                    v.push(v);
                    let s = "x";
                    while s.len() < 32 * 1048576 { s = s + s; }
                    v.push(s);
                    imux::define("old", |a| 1);
                    imux::pane(#{ name: "p", title: "P", render: |w, h| "old" });
                }
            "#);
            assert_eq!(take_errors(), Vec::<String>::new());
            assert!(rune::alloc::limit::get() < MEMORY - (32 << 20));
            let Some(mut pane) = ScriptPane::new("p") else {
                panic!("the pane is defined");
            };
            run("pub fn main() { imux::define(\"fresh\", |a| 1); }");
            assert_eq!(take_errors(), Vec::<String>::new());
            // The 32 MiB the list kept are back: only the new scripts'
            // own (their compiled code) are counted.
            assert!(rune::alloc::limit::get() > MEMORY - (8 << 20));
            assert_eq!(commands(), ["fresh"]);
            assert_eq!(host_as("old"), None);
            // The pane open, no longer defined: says so.
            let area = Rect::new(0, 0, 80, 1);
            let mut buf = Buffer::empty(area);
            let model = i3tui_tiles::Table::default();
            let book = i3tui_tiles::metrics::Book::default();
            let view = PaneView {
                id: i3tui_tiles::Tree::new().new_pane(),
                name: "p",
                focused: true,
                model: &model,
                stats: &[],
                metrics: &book,
                sizes: true,
                numbers: false,
            };
            pane.render(area, &mut buf, &view);
            assert!(
                pane.lines[0].contains("no script defines pane"),
                "{:?}",
                pane.lines
            );
            // Defined again: drawn by the new one.
            run(
                r#"pub fn main() { imux::pane(#{ name: "p", title: "P", render: |w, h| "new" }); }"#,
            );
            assert!(Component::<i3tui_tiles::NoApp>::stale(&pane));
            assert!(
                !Component::<i3tui_tiles::NoApp>::stale(&pane),
                "said once: out of sight, it is not drawn"
            );
            pane.render(area, &mut buf, &view);
            assert_eq!(pane.lines, ["new"]);
            assert_eq!(pane.title, "P");
            assert!(!Component::<i3tui_tiles::NoApp>::stale(&pane));
            // One every so often wakes the loop when it is due, once: it
            // is due again when it is drawn.
            assert_eq!(next_due(), None);
            run(
                r#"pub fn main() { imux::pane(#{ name: "p", title: "Q", every: 1, render: |w, h| "x" }); }"#,
            );
            pane.render(area, &mut buf, &view);
            assert_eq!(pane.title, "Q");
            std::thread::sleep(SHORTEST_EVERY);
            assert!(next_due().is_some_and(|due| due <= Instant::now()));
            assert_eq!(next_due(), None);
        });
    }

    #[test]
    fn an_action_s_parameters_are_checked_when_it_is_triggered() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "deploy", description: "ship it",
                    params: #{ env: "string", force: "bool?", n: "number?", extra: "any?" } });
                imux::action(#{ name: "reload", params: #{} });
                imux::action(#{ name: "Deploy Now" });
                imux::action(#{ name: "x", params: #{ a: "text" } });
                imux::listen("deploy", |params| imux::notify(`deploying to ${params.env}`));
            }
        "#);
        let errors = take_errors();
        assert!(
            errors
                .iter()
                .any(|e| e.contains("reload is imux's own command")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("is no action name")),
            "{errors:?}"
        );
        assert!(
            errors
                .iter()
                .any(|e| e.contains("\"text\": string, number, bool or any")),
            "{errors:?}"
        );
        assert_eq!(errors.len(), 3, "{errors:?}");
        let listed = actions();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(
            listed[0],
            serde_json::json!({
                "name": "deploy",
                "description": "ship it",
                "params": { "env": "string", "extra": "any?", "force": "bool?", "n": "number?" },
                "script": "init",
            })
        );
        // A required one missing, one of the wrong type, one it does not
        // take, an action that is not there: each refused, said clearly.
        let refused = |params| checked("deploy", params).err().unwrap_or_default();
        assert_eq!(
            refused(serde_json::json!({})),
            "deploy needs env (a string)"
        );
        assert_eq!(
            refused(serde_json::json!({ "env": 3 })),
            "deploy: env: a string, not 3"
        );
        assert_eq!(
            refused(serde_json::json!({ "env": "prod", "region": "eu" })),
            "deploy takes no region; it takes env, extra, force, n"
        );
        assert_eq!(
            refused(serde_json::json!({ "env": "prod", "force": "yes" })),
            "deploy: force: \"yes\": true or false"
        );
        assert_eq!(
            checked("nope", serde_json::json!({})).err().as_deref(),
            Some("no action nope")
        );
        // A command line's words, each read as its type.
        assert_eq!(
            words_of("deploy", r#"env="eu west" force=true n=3 extra=[1]"#)
                .map(serde_json::Value::Object),
            Ok(serde_json::json!({ "env": "eu west", "force": true, "n": 3, "extra": [1] }))
        );
        assert!(words_of("deploy", "env").is_err(), "key=value");
        // Triggering takes an operator; a viewer's caller is refused.
        assert!(
            may_trigger(
                "deploy",
                serde_json::json!({ "env": "prod" }),
                Some(Role::Viewer)
            )
            .is_err_and(|why| why.contains("needs the operator role"))
        );
        let Ok(params) = may_trigger(
            "deploy",
            serde_json::json!({ "env": "prod" }),
            Some(Role::Operator),
        ) else {
            panic!("an operator may");
        };
        assert_eq!(
            fire("deploy", &params, Some(Role::Operator), Chain::NONE),
            1
        );
        assert_eq!(
            take_queued(),
            [(
                Action::Say("deploying to prod".to_owned()),
                Some(Role::Operator)
            )]
        );
    }

    #[test]
    fn the_command_line_completes_an_action_and_its_parameters() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "deploy", description: "ship it",
                    params: #{ env: "string", force: "bool?", n: "number?", extra: "any?" } });
            }
        "#);
        // The command line completes its names, then its parameters.
        assert_eq!(
            complete("trigger", "de"),
            [("trigger deploy ".to_owned(), "ship it".to_owned())]
        );
        let lines: Vec<String> = complete("trigger", "deploy env=prod ")
            .into_iter()
            .map(|(line, _)| line)
            .collect();
        assert_eq!(
            lines,
            [
                "trigger deploy env=prod extra=",
                "trigger deploy env=prod force=",
                "trigger deploy env=prod n="
            ]
        );
        // A name half typed: completed in its place.
        let lines: Vec<String> = complete("trigger", "deploy env=prod fo")
            .into_iter()
            .map(|(line, _)| line)
            .collect();
        assert_eq!(lines, ["trigger deploy env=prod force="]);
        let lines: Vec<String> = complete("trigger", "deploy e")
            .into_iter()
            .map(|(line, _)| line)
            .collect();
        assert_eq!(lines, ["trigger deploy env=", "trigger deploy extra="]);
        // A value being typed: nothing to offer.
        assert_eq!(complete("trigger", "deploy env=pr"), []);
    }

    #[test]
    fn one_script_takes_no_action_another_registered() {
        let dir = tempdir();
        let (one, two) = (dir.join("one.rn"), dir.join("two.rn"));
        assert!(
            std::fs::write(&one, r#"pub fn main() { imux::action(#{ name: "go" }); }"#).is_ok()
        );
        assert!(
            std::fs::write(
                &two,
                r#"pub fn main() { imux::action(#{ name: "go", description: "mine" }); }"#
            )
            .is_ok()
        );
        start("test", &[one, two], false);
        let _ = std::fs::remove_dir_all(dir);
        let errors = take_errors();
        assert_eq!(errors, ["imux::action(\"go\"): script one registered it"]);
        assert_eq!(actions()[0]["script"], "one");
    }

    #[test]
    fn progress_is_shown_by_its_script_until_done() {
        run(r#"
            pub fn main() {
                imux::progress("build", #{ value: 40, text: "linking" });
                imux::progress("fetch", #{ text: "waiting" });
                imux::progress("bad", #{ value: "half" });
                imux::define("finish", |a| imux::done("build"));
            }
        "#);
        let errors = take_errors();
        assert!(
            errors.iter().any(|e| e.contains("imux::progress(\"bad\")")),
            "{errors:?}"
        );
        let shown: Vec<(String, String, Option<f64>, String)> = tasks()
            .into_iter()
            .map(|(script, name, value, text, _)| (script, name, value, text))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "init".to_owned(),
                    "build".to_owned(),
                    Some(40.0),
                    "linking".to_owned()
                ),
                (
                    "init".to_owned(),
                    "fetch".to_owned(),
                    None,
                    "waiting".to_owned()
                ),
            ]
        );
        // A command of the same script ends it.
        assert_eq!(host_as("finish"), Some(Ok(())));
        assert_eq!(tasks().len(), 1);
    }

    #[test]
    fn a_call_s_answer_comes_back_to_its_function_as_its_role() {
        run(r#"
            pub fn main() {
                imux::define("count", |a| imux::call("pane.list", #{}, |answer, error| {
                    if let Some(why) = error { imux::notify(`no: ${why}`) } else { imux::notify(`${answer.len()} panes`) }
                }));
            }
        "#);
        assert_eq!(host("count", Some(Role::Viewer)), Some(Ok(())));
        let queued = take_queued();
        let [
            (
                Action::Call {
                    method, params, id, ..
                },
                Some(Role::Viewer),
            ),
        ] = queued.as_slice()
        else {
            panic!("a call, as the caller: {queued:?}");
        };
        assert_eq!(
            (method.as_str(), params),
            ("pane.list", &serde_json::json!({}))
        );
        answer(*id, Ok(serde_json::json!([1, 2, 3])));
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(
            take_queued(),
            [(Action::Say("3 panes".to_owned()), Some(Role::Viewer))]
        );
        // Answered once: a second answer is no one's.
        answer(*id, Ok(serde_json::json!([])));
        assert_eq!(take_queued(), []);
        assert_eq!(host("count", None), Some(Ok(())));
        let Some((Action::Call { id, .. }, None)) = take_queued().pop() else {
            panic!("a call");
        };
        answer(id, Err("refused".to_owned()));
        assert_eq!(take_actions(), [Action::Say("no: refused".to_owned())]);
        assert_eq!(take_errors(), Vec::<String>::new());
        // Run again (:reload): a call made now is no number given before,
        // so an answer to one made before reaches none.
        assert_eq!(host("count", None), Some(Ok(())));
        let Some((Action::Call { id: before, .. }, _)) = take_queued().pop() else {
            panic!("a call");
        };
        run(
            r#"pub fn main() { imux::define("count", |a| imux::call("pane.list", #{}, |answer, error| imux::notify("new"))); }"#,
        );
        assert_eq!(host("count", None), Some(Ok(())));
        let Some((Action::Call { id: after, .. }, _)) = take_queued().pop() else {
            panic!("a call");
        };
        assert!(after > before, "{after} after {before}");
        answer(before, Ok(serde_json::json!([])));
        assert_eq!(take_actions(), []);
    }

    #[test]
    fn timers_run_when_due_and_a_kernel_topic_is_heard() {
        run(r#"
            pub fn main() {
                imux::after(0, || imux::notify("now"));
                let n = imux::every(0, || imux::notify("again"));
                imux::define("stop", |a| imux::cancel(n));
                imux::action(#{ name: "build.done" });
                imux::listen("build.done", |p| imux::notify("the action"));
                imux::listen("pane.*", |event| imux::notify(`${event.topic} ${event.data.pane}`));
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert!(next_due().is_some());
        run_timers();
        assert_eq!(
            take_actions(),
            [
                Action::Say("now".to_owned()),
                Action::Say("again".to_owned())
            ]
        );
        // Every so often: due again, not at once.
        run_timers();
        assert_eq!(take_actions(), []);
        assert_eq!(host_as("stop"), Some(Ok(())));
        assert_eq!(next_due(), None);
        // An action's name is subscribed to, its topic's events said, not
        // heard: its listeners hear the action's triggers.
        assert_eq!(
            topics().into_iter().collect::<Vec<_>>(),
            ["build.done", "pane.*"]
        );
        heard("pane.exited", &serde_json::json!({ "pane": 4 }));
        assert_eq!(take_actions(), [Action::Say("pane.exited 4".to_owned())]);
        heard("build.done", &serde_json::json!({}));
        assert_eq!(take_actions(), []);
        let said = take_errors();
        assert!(
            said.len() == 1 && said[0].contains("is script init's action"),
            "{said:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_viewer_starts_no_program() {
        run(r#"
            pub fn main() {
                imux::define("start", |a| imux::spawn(#{ command: ["true"] }).id());
                imux::define("once", |a| imux::run(["true"], |output, code| ()));
            }
        "#);
        for command in ["start", "once"] {
            assert_eq!(host(command, Some(Role::Viewer)), Some(Ok(())));
            let errors = take_errors();
            assert!(
                errors.len() == 1 && errors[0].contains("needs the operator role"),
                "{command}: {errors:?}"
            );
        }
        assert_eq!(programs(), []);
    }

    #[cfg(unix)]
    #[test]
    fn a_viewer_stops_no_program_nor_timer() {
        run(r#"
            pub fn main() {
                let p = imux::spawn(#{ command: ["sleep", "30"] });
                let t = imux::every(60000, || ());
                imux::define("pkill", |a| p.kill());
                imux::define("pclose", |a| p.close());
                imux::define("pstop", |a| imux::cancel(t));
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let timers = || with(|r| r.timers.len());
        let before = timers();
        for command in ["pkill", "pclose", "pstop"] {
            assert_eq!(host(command, Some(Role::Viewer)), Some(Ok(())));
            let errors = take_errors();
            assert!(
                errors.len() == 1 && errors[0].contains("needs the operator role"),
                "{command}: {errors:?}"
            );
        }
        assert_eq!(timers(), before, "still set");
        // The session's own: stopped.
        assert_eq!(host("pstop", None), Some(Ok(())));
        assert_eq!(timers(), before - 1);
        // Never ended by the viewer: ending it now is the first end.
        let ids: Vec<u64> = programs().iter().map(|row| row.id).collect();
        assert_eq!(ids.len(), 1);
        assert!(stop_program(ids[0]), "still running");
    }

    #[cfg(unix)]
    #[test]
    fn a_program_listening_is_held_to_the_role_it_was_registered_with() {
        // Registered by a viewer's call: what it hears it hears as one,
        // as a function listening does.
        run(r#"
            pub fn main() {
                let p = imux::spawn(#{ command: ["cat"] });
                imux::define("hear", |a| imux::listen("go", p));
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(host("hear", Some(Role::Viewer)), Some(Ok(())));
        assert_eq!(fire("go", &serde_json::Map::new(), None, Chain::NONE), 1);
        let roles: Vec<_> = with(|r| r.programs.values().map(|p| p.role).collect());
        assert_eq!(roles, [Some(Role::Viewer)]);
        for id in with(|r| r.programs.keys().copied().collect::<Vec<_>>()) {
            let _ = stop_program(id);
        }
    }

    #[test]
    fn what_is_dropped_past_the_most_queued_gives_its_bytes_back() {
        run(r#"
            pub fn main() {
                imux::define("flood", |a| {
                    let s = "xxxxxxxx";
                    for i in 0..10 { s = s + s; }
                    for i in 0..5000 { imux::notify(s); }
                });
            }
        "#);
        for _ in 0..3 {
            assert_eq!(host("flood", None), Some(Ok(())));
            while !take_some(MOST_QUEUED).is_empty() {}
            assert_eq!(with(|r| r.handed), 0, "nothing waits, nothing held");
        }
        let _ = take_errors();
    }

    /// Hears the scripts' programs until `done`, ten seconds at most.
    #[cfg(unix)]
    fn hear_programs_until(what: &str, mut done: impl FnMut() -> bool) {
        let since = Instant::now();
        while !done() {
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "waited too long for {what}"
            );
            programs_turn();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_program_s_requests_are_done_and_actions_stream_into_it() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "deploy", params: #{ env: "string" } });
                imux::action(#{ name: "deployed", params: #{ env: "string" } });
                let p = imux::spawn(#{
                    name: "deployer",
                    cwd: "/",
                    command: ["sh", "-c", "echo '{\"progress\": 40, \"text\": \"copying\"}'; read line; echo \"$line\"; echo '{\"trigger\": \"deployed\", \"params\": {\"env\": \"prod\"}}'; echo '{\"call\": \"pane.list\", \"id\": 9}'; read answer; echo \"$answer\" >&2; echo oops >&2; exit 4"],
                    on_line: |line| imux::notify(`line ${line}`),
                    on_error: |line| imux::notify(`err ${line}`),
                    on_exit: |code| imux::notify(`exit ${code}`),
                });
                imux::listen("deploy", p);
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let started = programs();
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].name, "deployer");
        hear_programs_until("its progress", || !tasks().is_empty());
        assert_eq!(tasks()[0].1, "deployer", "named as the program");
        assert_eq!(tasks()[0].2, Some(40.0));
        let Ok(params) = may_trigger("deploy", serde_json::json!({ "env": "prod" }), None) else {
            panic!("the session's own may");
        };
        assert_eq!(fire("deploy", &params, None, Chain::NONE), 1);
        let told = with(|r| r.programs.values().map(|running| running.told).next());
        let Some(told) = told else {
            panic!("it runs");
        };
        assert_eq!(told.depth, 1);
        let mut actions = Vec::new();
        hear_programs_until("its call", || {
            actions.extend(take_queued());
            actions
                .iter()
                .any(|(action, _)| matches!(action, Action::Call { .. }))
        });
        assert_eq!(
            actions[0],
            (
                Action::Say(r#"line {"action":"deploy","params":{"env":"prod"}}"#.to_owned()),
                None
            )
        );
        assert_eq!(
            actions[1],
            (
                // Told at depth 0, so one deeper: a program answering
                // what it hears stops as a listener would.
                Action::Trigger(
                    "deployed".to_owned(),
                    serde_json::json!({ "env": "prod" }),
                    told
                ),
                None
            )
        );
        let (Action::Call { method, id, .. }, _) = &actions[2] else {
            panic!("{actions:?}");
        };
        assert_eq!(method, "pane.list");
        answer(*id, Ok(serde_json::json!([])));
        hear_programs_until("its end", || programs().is_empty());
        assert_eq!(
            take_actions(),
            [
                Action::Say(r#"err {"id":9,"result":[]}"#.to_owned()),
                Action::Say("err oops".to_owned()),
                Action::Say("exit 4".to_owned()),
            ]
        );
        assert_eq!(tasks(), [], "its progress went with it");
        assert_eq!(take_errors(), Vec::<String>::new());
    }

    #[cfg(unix)]
    #[test]
    fn imux_run_hands_back_the_whole_output_and_its_code() {
        // Its folder kept while it runs: the script's, where it starts.
        let dir = tempdir();
        let file = dir.join("init.rn");
        let text = r#"pub fn main() { imux::run(["sh", "-c", "echo one; echo two; exit 2"], |output, code| imux::notify(`${code}: ${output}`)); }"#;
        assert!(std::fs::write(&file, text).is_ok());
        start("test", &[file], false);
        hear_programs_until("its end", || programs().is_empty());
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(take_actions(), [Action::Say("2: one\ntwo\n".to_owned())]);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_ends_with_its_group_when_the_scripts_run_again() {
        run(r#"pub fn main() { imux::spawn(#{ command: ["sh", "-c", "sleep 30 & wait"] }); }"#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let Some(pid) = programs().first().map(|program| program.pid) else {
            panic!("it runs");
        };
        assert!(Path::new(&format!("/proc/{pid}")).exists() || !cfg!(target_os = "linux"));
        // :reload: the scripts run again, what they started ended.
        run("pub fn main() {}");
        assert_eq!(programs(), []);
        if cfg!(target_os = "linux") {
            let since = Instant::now();
            while Path::new(&format!("/proc/{pid}")).exists() {
                assert!(since.elapsed() < Duration::from_secs(5), "{pid} ended");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn imux_run_closes_its_stdin_a_reader_of_it_ends() {
        let dir = tempdir();
        let file = dir.join("init.rn");
        let text = r#"pub fn main() { imux::run(["sh", "-c", "cat; echo done"], |output, code| imux::notify(`${code}: ${output}`)); }"#;
        assert!(std::fs::write(&file, text).is_ok());
        start("test", &[file], false);
        assert_eq!(take_errors(), Vec::<String>::new());
        hear_programs_until("its end", || programs().is_empty());
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(take_actions(), [Action::Say("0: done\n".to_owned())]);
    }

    #[cfg(unix)]
    #[test]
    fn imux_run_that_never_starts_tells_its_function_why() {
        run(r#"pub fn main() {
            imux::run(["/nowhere/imux-none"], |output, code| imux::notify(`${code}: ${output}`));
            imux::run([], |output, code| imux::notify(`${code}: ${output}`));
        }"#);
        assert_eq!(take_errors().len(), 2, "said");
        assert_eq!(take_actions(), [], "its function told at the next turn");
        assert!(!programs_turn());
        let said = take_actions();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(
            matches!(&said[0], Action::Say(text) if text.starts_with("-1: imux::run: /nowhere/imux-none: ")),
            "{said:?}"
        );
        assert!(
            matches!(&said[1], Action::Say(text) if text.starts_with("-1: imux::run: ") && text.contains("empty")),
            "{said:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn imux_run_once_cut_keeps_no_line_after() {
        let dir = tempdir();
        let file = dir.join("init.rn");
        let text = r#"pub fn main() { imux::run(["sh", "-c", "head -c 900000 /dev/zero | tr '\\0' a; echo; head -c 900000 /dev/zero | tr '\\0' b; echo; echo after"], |output, code| imux::notify(`${code} ${output.len()} ${output.ends_with("a\n(cut at 1 MiB)\n")}`)); }"#;
        assert!(std::fs::write(&file, text).is_ok());
        start("test", &[file], false);
        hear_programs_until("its end", || programs().is_empty());
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(take_errors(), Vec::<String>::new());
        let length = 900_001 + "(cut at 1 MiB)\n".len();
        assert_eq!(
            take_actions(),
            [Action::Say(format!("0 {length} true"))],
            "the line after the cut one left out too"
        );
    }

    #[cfg(unix)]
    #[test]
    fn imux_spawn_says_what_it_refuses_once_and_plainly() {
        run(r#"pub fn main() {
            imux::spawn(#{ command: ["true"], env: #{ "A=B": "c" } });
            imux::spawn(#{ command: ["true"], env: #{ "": "c" } });
            imux::spawn(#{ command: ["true"], cwd: "/nowhere/imux-none" });
        }"#);
        assert_eq!(
            take_errors(),
            [
                "imux::spawn: env \"A=B\": a variable's name, never empty, without '='",
                "imux::spawn: env \"\": a variable's name, never empty, without '='",
                "imux::spawn: no such folder: /nowhere/imux-none",
            ]
        );
        assert_eq!(programs(), []);
        run(r#"pub fn main() {
            for i in 0..33 { imux::spawn(#{ command: ["sleep", "30"], cwd: "/" }); }
        }"#);
        assert_eq!(
            take_errors(),
            [format!("imux::spawn: {MOST_PROGRAMS} programs run already")]
        );
        assert_eq!(programs().len(), MOST_PROGRAMS);
        run("pub fn main() {}");
        assert_eq!(programs(), []);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_stopped_twice_is_stopped_once() {
        run(r#"pub fn main() { imux::spawn(#{ command: ["sleep", "30"], cwd: "/" }); }"#);
        let Some(id) = programs().first().map(|program| program.id) else {
            panic!("it runs");
        };
        assert!(stop_program(id), "stopped");
        assert!(!stop_program(id), "ending already: not stopped again");
        hear_programs_until("its end", || programs().is_empty());
        assert!(!stop_program(id), "gone");
    }

    /// Does what the scripts queued as the session would, triggers fired
    /// (as the session's own): how many were fired.
    fn fire_queued() -> usize {
        let mut fired = 0;
        loop {
            let queued = take_some(MOST_A_TURN);
            if queued.is_empty() {
                return fired;
            }
            for (action, role) in queued {
                if let Action::Trigger(name, params, depth) = action {
                    let Ok(params) = may_trigger(&name, params, role) else {
                        panic!("{name} triggered");
                    };
                    fire(&name, &params, role, depth);
                    fired += 1;
                }
            }
        }
    }

    #[test]
    fn a_listener_triggering_what_it_hears_stops_some_triggers_deep() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "fan" });
                imux::listen("fan", |p| { imux::trigger("fan", #{}); imux::trigger("fan", #{}); });
                imux::trigger("fan", #{});
            }
        "#);
        // 1, then 2, 4, … each a trigger deeper, till refused.
        assert_eq!(fire_queued(), (1 << MOST_DEPTH) - 1);
        let said = take_errors();
        assert!(
            said.len() == 1 && said[0].contains("triggers deep"),
            "{said:?}"
        );
    }

    #[test]
    fn a_listener_triggering_by_a_timer_stops_as_deep_as_one_triggering_at_once() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "ping" });
                imux::listen("ping", |p| { imux::after(0, || imux::trigger("ping", #{})); });
                imux::trigger("ping", #{});
            }
        "#);
        let mut fired = 0;
        for _ in 0..MOST_DEPTH * 4 {
            fired += fire_queued();
            // Each turn's timer, made in a listener, waits as an every.
            with(|r| {
                r.timers
                    .iter_mut()
                    .for_each(|timer| timer.due = Instant::now());
            });
            run_timers();
        }
        assert_eq!(fired, MOST_DEPTH, "one a trigger deeper, till refused");
        assert!(
            take_errors()
                .iter()
                .any(|said| said.contains("triggers deep"))
        );
        assert!(with(|r| r.timers.is_empty()));
    }

    #[test]
    fn a_command_asked_in_a_listener_is_as_deep_and_so_is_an_every_s_ticks() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "deep" });
                imux::listen("deep", |p| {
                    imux::command("trigger deep");
                    imux::every(0, || imux::trigger("deep", #{}));
                });
            }
        "#);
        fire(
            "deep",
            &serde_json::Map::new(),
            None,
            Chain::deep(MOST_DEPTH - 1),
        );
        let actions = take_actions();
        assert!(
            matches!(actions.as_slice(), [Action::Command(line, chain)] if line == "trigger deep" && chain.depth == MOST_DEPTH),
            "{actions:?}"
        );
        // Its every, made 8 deep, ticks 8 deep: refused, and cancelled.
        due_now();
        run_timers();
        let said = take_errors();
        assert!(
            said.len() == 2 && said[1].contains("timer") && said[1].contains("cancelled"),
            "{said:?}"
        );
        assert_eq!(take_actions(), []);
        assert!(with(|r| r.timers.is_empty()));
    }

    /// Every timer due now.
    fn due_now() {
        with(|r| {
            r.timers
                .iter_mut()
                .for_each(|timer| timer.due = Instant::now());
        });
    }

    /// Turns of the session's loop, `n`, each timer due: how many
    /// triggers were fired.
    fn turns(n: usize) -> usize {
        let mut fired = 0;
        for _ in 0..n {
            fired += fire_queued();
            due_now();
            run_timers();
        }
        fired
    }

    #[test]
    fn a_listener_making_an_every_that_triggers_what_it_hears_stops() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "ping" });
                imux::listen("ping", |p| { imux::every(0, || imux::trigger("ping", #{})); });
                imux::trigger("ping", #{});
            }
        "#);
        // Its first every ticks 1 deep; the listener, 2 deep, would make
        // another each tick: refused, and the first cancelled.
        assert_eq!(turns(MOST_DEPTH * 4), 2);
        assert!(with(|r| r.timers.is_empty()), "no timer left");
        let said = take_errors();
        assert!(
            said.len() == 1 && said[0].contains("imux::every: refused 2 triggers deep"),
            "{said:?}"
        );
        assert_eq!(turns(4), 0, "stopped");
    }

    #[test]
    fn a_chain_of_afters_making_chains_of_afters_stops() {
        run(r#"
            fn again() { imux::trigger("ping", #{}); imux::after(0, again); }
            pub fn main() {
                imux::action(#{ name: "ping" });
                imux::listen("ping", |p| { imux::after(0, again); });
                imux::trigger("ping", #{});
            }
        "#);
        // Each turn the chains made deeper are cut, till 8 deep.
        let fired = turns(MOST_DEPTH * 4);
        assert!(fired <= 2 * MOST_DEPTH, "{fired}");
        assert!(with(|r| r.timers.is_empty()), "no timer left");
        assert!(
            take_errors()
                .iter()
                .any(|said| said.contains("imux::after: refused")),
        );
        assert_eq!(turns(4), 0, "stopped");
    }

    #[test]
    fn periodic_work_made_at_load_time_or_by_a_person_goes_on() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "tick" });
                imux::action(#{ name: "start" });
                imux::action(#{ name: "poll" });
                imux::listen("tick", |p| { imux::after(0, || imux::notify("ticked")); });
                imux::listen("poll", |p| imux::notify("polled"));
                imux::every(1000, || imux::trigger("tick", #{}));
                imux::listen("start", |p| { imux::every(1000, || imux::trigger("poll", #{})); });
            }
        "#);
        // A person's trigger: its listener 1 deep, its every as deep.
        fire("start", &serde_json::Map::new(), None, Chain::NONE);
        let n = MOST_DEPTH * 4;
        assert_eq!(turns(n), 2 * (n - 1), "a tick and a poll each turn");
        let everies = with(|r| {
            r.timers
                .iter()
                .filter(|timer| timer.every.is_some())
                .count()
        });
        assert_eq!(everies, 2);
        assert_eq!(take_errors(), Vec::<String>::new());
    }

    /// What the scripts queued published heard back by their listeners,
    /// as the kernel would hand it to them, until none is: how many. What
    /// else they asked is left queued.
    fn hear_published() -> usize {
        let mut heard_back = 0;
        let mut rest = Vec::new();
        loop {
            let mut published = Vec::new();
            for (action, role) in with(|r| std::mem::take(&mut r.actions)) {
                match action {
                    Action::Publish(topic, _, chain) => published.push((topic, chain)),
                    action => rest.push((action, role)),
                }
            }
            if published.is_empty() {
                with(|r| r.actions = rest);
                return heard_back;
            }
            for (topic, chain) in published {
                heard_back += 1;
                causing(chain, || heard(&topic, &serde_json::json!({})));
            }
        }
    }

    #[test]
    fn two_plugins_periodic_work_from_a_person_s_triggers_both_go_on() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "dash" });
                imux::listen("dash", |p| { imux::every(500, || imux::publish("dash.tick", #{})); });
                imux::listen("dash.tick", |e| imux::notify("tick"));
                imux::action(#{ name: "build" });
                imux::listen("build", |p| imux::publish("builds.started", #{}));
                imux::listen("builds.started", |e| { imux::every(500, || imux::notify("poll")); });
            }
        "#);
        // A person's `trigger dash`, then `trigger build`: two chains.
        fire("dash", &serde_json::Map::new(), None, Chain::NONE);
        fire("build", &serde_json::Map::new(), None, Chain::NONE);
        assert_eq!(hear_published(), 1, "builds.started heard");
        assert_eq!(take_errors(), Vec::<String>::new());
        let everies = || with(|r| r.timers.iter().filter(|timer| timer.repeats).count());
        assert_eq!(everies(), 2, "the dashboard's and the poller's");
        for _ in 0..4 {
            due_now();
            run_timers();
            assert_eq!(hear_published(), 1, "a tick each turn");
        }
        assert_eq!(everies(), 2);
        assert_eq!(take_errors(), Vec::<String>::new());
        let said = take_actions();
        assert_eq!(
            said.iter()
                .filter(|action| matches!(action, Action::Say(text) if text == "poll"))
                .count(),
            4
        );
    }

    #[test]
    fn a_listener_and_a_service_answering_each_other_stop() {
        run(r#"
            pub fn main() {
                imux::service(#{
                    name: "pp",
                    subscribe: ["pp.ping"],
                    event: |topic, data| imux::publish("pp.pong", #{}),
                });
                imux::listen("pp.pong", |e| imux::publish("pp.ping", #{}));
            }
        "#);
        let mut service = joined("pp");
        let ping = |service: &mut crate::script_service::ScriptService| {
            imux_kernel::Service::receive(
                service,
                imux_kernel::FromKernel::Event {
                    topic: "pp.ping".to_owned(),
                    data: serde_json::json!({}),
                },
            )
        };
        // From outside first; then as the kernel would: the service's
        // pong to the scripts' listening, their ping to the service.
        let mut told = ping(&mut service);
        let mut rounds = 0;
        while !told.is_empty() {
            assert!(rounds < 100, "never stops");
            rounds += 1;
            for message in told {
                let imux_kernel::ToKernel::Publish { topic, data } = message else {
                    panic!("a publish: {message:?}");
                };
                heard(&topic, &data);
            }
            told = Vec::new();
            for (action, _) in with(|r| std::mem::take(&mut r.actions)) {
                if let Action::Publish(topic, _, chain) = action {
                    assert_eq!(topic, "pp.ping");
                    told.extend(causing(chain, || ping(&mut service)));
                }
            }
        }
        // The service at 0, 2, 4, 6 deep; the listener at 1, 3, 5, 7;
        // the service refused 8 deep.
        assert_eq!(rounds, MOST_DEPTH / 2);
        let said = take_errors();
        assert!(
            said.iter()
                .any(|said| said.contains("service pp: topic pp.ping") && said.contains("not run")),
            "{said:?}"
        );
        // One from outside later is still heard.
        assert_eq!(ping(&mut service).len(), 1);
    }

    #[test]
    fn a_program_s_own_lines_later_begin_a_chain_of_their_own() {
        run(r#"pub fn main() { imux::spawn(#{ command: ["sh", "-c", "sleep 30"] }); }"#);
        let depth = || {
            with(|r| {
                r.programs
                    .values()
                    .map(|running| running.chain_now().depth)
                    .collect::<Vec<_>>()
            })
        };
        let Some(id) = with(|r| r.programs.keys().next().copied()) else {
            panic!("it runs");
        };
        heard_by_program(id, None, Chain::deep(MOST_DEPTH), "a deep action");
        assert_eq!(depth(), [MOST_DEPTH], "an answer soon after is as deep");
        with(|r| {
            r.programs.values_mut().for_each(|running| {
                running.told_at = Instant::now().checked_sub(TOLD_FOR * 2);
            });
        });
        assert_eq!(depth(), [0], "later, its own");
        run("pub fn main() {}");
    }

    #[cfg(unix)]
    #[test]
    fn a_listener_spawning_a_program_that_triggers_what_it_hears_stops() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "ps" });
                imux::listen("ps", |p| {
                    imux::spawn(#{
                        command: ["sh", "-c", "echo '{\"trigger\": \"ps\"}'"],
                        cwd: "/",
                    });
                });
                imux::trigger("ps", #{});
            }
        "#);
        let mut fired = 0;
        let since = Instant::now();
        loop {
            fired += fire_queued();
            if programs().is_empty() && with(|r| r.actions.is_empty()) {
                break;
            }
            assert!(since.elapsed() < Duration::from_secs(10), "{fired} fired");
            programs_turn();
            std::thread::sleep(Duration::from_millis(10));
        }
        // 0 deep (main), then each program as deep as its spawner: the
        // eighth's line refused.
        assert_eq!(fired, MOST_DEPTH);
        assert!(
            take_errors()
                .iter()
                .any(|said| said.contains("triggers deep"))
        );
    }

    #[test]
    fn a_listener_publishing_what_it_hears_stops() {
        run(r#"
            pub fn main() {
                imux::listen("echo.ping", |e| imux::publish("echo.ping", #{}));
            }
        "#);
        // The session hears it first from outside: 0 deep.
        heard("echo.ping", &serde_json::json!({}));
        let mut heard_back = 0;
        loop {
            let published: Vec<(String, Chain)> = with(|r| std::mem::take(&mut r.actions))
                .into_iter()
                .filter_map(|(action, _)| match action {
                    Action::Publish(topic, _, chain) => Some((topic, chain)),
                    _ => None,
                })
                .collect();
            if published.is_empty() {
                break;
            }
            assert!(heard_back < 100, "never stops");
            // The session publishes each in its chain, the kernel hands it
            // to the scripts' listening service.
            for (topic, chain) in published {
                heard_back += 1;
                causing(chain, || heard(&topic, &serde_json::json!({})));
            }
        }
        // Run at 0 to 7 deep, the eighth hearing refused, as triggers are.
        assert_eq!(heard_back, MOST_DEPTH, "heard back until {MOST_DEPTH} deep");
        assert!(
            take_errors()
                .iter()
                .any(|said| said.contains("publishes and triggers deep"))
        );
        // One from outside later still runs its listener.
        heard("echo.ping", &serde_json::json!({}));
        assert_eq!(with(|r| r.actions.len()), 1);
    }

    #[test]
    fn a_publish_never_sent_leaves_no_mark_on_the_next_real_event() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "deep" });
                imux::listen("deep", |p| imux::publish("pane.focused", #{}));
                imux::listen("pane.focused", |e| imux::notify("heard"));
            }
        "#);
        // 7 deep, a publish the session refuses (its own topic) or drops:
        // never sent.
        fire("deep", &serde_json::Map::new(), None, Chain::deep(6));
        assert!(matches!(
            take_actions().as_slice(),
            [Action::Publish(topic, _, chain)] if topic == "pane.focused" && chain.depth == 7
        ));
        // The next real one is heard, its listener run.
        heard("pane.focused", &serde_json::json!({}));
        assert!(
            matches!(take_actions().as_slice(), [Action::Say(text)] if text == "heard"),
            "{:?}",
            take_errors()
        );
    }

    #[test]
    fn the_session_s_events_a_command_causes_are_heard_deeper_till_refused() {
        run(r#"
            pub fn main() {
                imux::listen("pane.focused", |e| imux::command("focus right"));
            }
        "#);
        // A person's focus: heard at 0 deep. Then each command's focus,
        // as the session publishes what it caused: one deeper.
        heard("pane.focused", &serde_json::json!({}));
        let mut ran = 1;
        loop {
            let commands: Vec<Chain> = take_actions()
                .into_iter()
                .filter_map(|action| match action {
                    Action::Command(_, chain) => Some(chain),
                    _ => None,
                })
                .collect();
            let Some(chain) = commands.first().copied() else {
                break;
            };
            assert!(ran < 100, "never stops");
            causing(chain, || heard("pane.focused", &serde_json::json!({})));
            ran += with(|r| r.actions.len());
        }
        assert_eq!(ran, MOST_DEPTH, "run at 0 to 7 deep");
        assert!(
            take_errors()
                .iter()
                .any(|said| said.contains("topic pane.focused: heard 8"))
        );
        // A person's focus after: heard again.
        heard("pane.focused", &serde_json::json!({}));
        assert_eq!(take_actions().len(), 1);
    }

    #[test]
    fn a_run_s_function_triggering_what_ran_it_stops() {
        // Its folder gone ([`run`]'s test helper): each run never starts,
        // its function told at the next turn, as deep as what ran it.
        run(r#"
            pub fn main() {
                imux::action(#{ name: "again" });
                imux::listen("again", |p| imux::run(["true"], |out, code| imux::trigger("again", #{})));
                imux::trigger("again", #{});
            }
        "#);
        let mut fired = 0;
        for _ in 0..MOST_DEPTH * 4 {
            fired += fire_queued();
            programs_turn();
        }
        assert_eq!(fired, MOST_DEPTH);
        assert!(with(|r| r.unstarted.is_empty() && r.actions.is_empty()));
    }

    #[test]
    fn a_program_started_in_a_listener_is_never_shallower_than_it() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "start" });
                imux::listen("start", |p| { imux::spawn(#{ command: ["sh", "-c", "sleep 30"], cwd: "/" }); });
            }
        "#);
        fire("start", &serde_json::Map::new(), None, Chain::deep(2));
        let depth = || {
            with(|r| {
                r.programs
                    .values()
                    .map(|running| running.chain_now().depth)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(depth(), [3]);
        let Some(id) = with(|r| r.programs.keys().next().copied()) else {
            panic!("it runs");
        };
        heard_by_program(id, None, Chain::deep(5), "a deeper action");
        assert_eq!(depth(), [5], "an answer soon after is as deep");
        with(|r| {
            r.programs.values_mut().for_each(|running| {
                running.told_at = Instant::now().checked_sub(TOLD_FOR * 2);
            });
        });
        assert_eq!(depth(), [3], "later, as deep as what started it");
        run("pub fn main() {}");
    }

    #[test]
    fn an_after_made_in_a_listener_waits_as_an_every_would() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "ping" });
                imux::listen("ping", |p| { imux::after(0, || imux::notify("later")); });
            }
        "#);
        fire("ping", &serde_json::Map::new(), None, Chain::NONE);
        let Some(due) = next_due() else {
            panic!("the timer waits");
        };
        assert!(due >= Instant::now() + SHORTEST_EVERY / 2);
    }

    #[test]
    fn a_call_dropped_unqueued_is_answered_and_its_waiting_freed() {
        run(r#"
            pub fn main() {
                for n in 0..4096 { imux::notify("x"); }
                imux::call("pane.list", #{}, |answer, error| {
                    if let Some(why) = error { imux::notify(`heard ${why}`); }
                });
            }
        "#);
        assert!(with(|r| r.waiting.len()) == 1, "it waits, unqueued");
        let _ = take_some(usize::MAX);
        assert!(with(|r| r.waiting.is_empty()), "freed");
        let heard: Vec<Action> = take_actions()
            .into_iter()
            .filter(|action| matches!(action, Action::Say(text) if text.starts_with("heard")))
            .collect();
        assert!(
            matches!(heard.as_slice(), [Action::Say(text)] if text.contains("dropped")),
            "{heard:?}"
        );
    }

    #[test]
    fn a_program_written_to_by_a_listener_acts_as_its_caller_and_as_deep() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "boom" });
                let p = imux::spawn(#{ command: ["sh", "-c", "sleep 30"] });
                imux::listen("boom", |params| p.send("boom", params));
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(
            fire(
                "boom",
                &serde_json::Map::new(),
                Some(Role::Operator),
                Chain::deep(3)
            ),
            1
        );
        let told = with(|r| {
            r.programs
                .values()
                .map(|running| (running.role, running.told.depth))
                .collect::<Vec<_>>()
        });
        assert_eq!(told, [(Some(Role::Operator), 4)]);
        run("pub fn main() {}");
    }

    #[test]
    fn what_the_scripts_ask_past_the_most_is_dropped_and_said() {
        run(r#"pub fn main() { for n in 0..5000 { imux::notify("x"); } }"#);
        let first = take_some(10);
        assert_eq!(first.len(), 10);
        assert!(next_due().is_some(), "the rest waits, the loop woken");
        assert_eq!(take_queued().len(), MOST_QUEUED - 10);
        assert_eq!(next_due(), None);
        let said = take_errors();
        assert!(
            said.iter()
                .any(|said| said.starts_with("scripts: 904 asks dropped")),
            "{said:?}"
        );
    }

    #[test]
    fn a_watch_or_hook_given_while_an_operator_called_runs_as_one_later() {
        run(r#"
            pub fn main() {
                imux::define("on-fail", |cmd| {
                    imux::on_output("FAILED", |line, p| imux::command(cmd));
                    imux::on("focus", |t| imux::command(cmd));
                });
            }
        "#);
        assert_eq!(
            host("on-fail host kill-session", Some(Role::Operator)),
            Some(Ok(()))
        );
        output("FAILED", "test FAILED", "make");
        emit("focus", "vim");
        let roles: Vec<Option<Role>> = take_queued().into_iter().map(|(_, role)| role).collect();
        assert_eq!(roles, [Some(Role::Operator), Some(Role::Operator)]);
        assert_eq!(take_errors(), Vec::<String>::new());
    }

    #[test]
    fn hooks_that_add_hooks_are_held_and_said() {
        run(r#"
            fn grow(t) { imux::on("focus", grow); }
            pub fn main() {
                imux::on("focus", grow);
                for n in 0..2000 { imux::on_output(`w${n}`, |l, p| ()); }
                for n in 0..2000 { imux::define(`c${n}`, |a| ()); }
                for n in 0..100000 { imux::on("nope", |t| ()); }
            }
        "#);
        for _ in 0..20 {
            emit("focus", "vim");
        }
        with(|r| {
            assert_eq!(r.hooks.len(), MOST_HOOKS);
            assert_eq!(r.watches.len(), MOST_HOOKS);
            assert_eq!(r.commands.len(), MOST_HOOKS);
        });
        let said = take_errors();
        assert!(said.len() <= MOST_ERRORS + 1, "{}", said.len());
        assert!(
            said.iter().any(|said| said.contains("errors more than")),
            "{said:?}"
        );
        run("pub fn main() {}");
    }

    #[test]
    fn a_topic_listener_runs_as_an_operator_at_most_unless_the_session_published_it() {
        run(r#"
            pub fn main() {
                imux::listen("foo.kill", |e| imux::command("host kill-session"));
                imux::listen("action.go", |e| imux::command("host kill-session"));
                imux::listen("pane.*", |e| imux::command("split v"));
            }
        "#);
        heard("foo.kill", &serde_json::json!({}));
        heard("action.go", &serde_json::json!({}));
        heard("pane.exited", &serde_json::json!({}));
        let roles: Vec<Option<Role>> = take_queued().into_iter().map(|(_, role)| role).collect();
        assert_eq!(roles, [Some(Role::Operator), Some(Role::Operator), None]);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_told_an_action_acts_as_its_trigger_s_caller_from_then_on() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "boom" });
                let p = imux::spawn(#{ command: ["sh", "-c", "sleep 30"] });
                imux::listen("boom", p);
            }
        "#);
        assert_eq!(take_errors(), Vec::<String>::new());
        let role = || {
            with(|r| {
                r.programs
                    .values()
                    .map(|running| running.role)
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(role(), [None]);
        let params = serde_json::Map::new();
        assert_eq!(fire("boom", &params, None, Chain::NONE), 1);
        assert_eq!(role(), [None], "the session's own leaves it be");
        assert_eq!(fire("boom", &params, Some(Role::Operator), Chain::NONE), 1);
        assert_eq!(role(), [Some(Role::Operator)]);
        let said = take_errors();
        assert!(
            said.len() == 1 && said[0].contains("acts as operator from now"),
            "{said:?}"
        );
        assert_eq!(fire("boom", &params, Some(Role::Admin), Chain::NONE), 1);
        assert_eq!(role(), [Some(Role::Operator)], "never raised again");
        run("pub fn main() {}");
    }

    #[test]
    fn no_service_takes_the_name_of_the_scripts_listener_nor_an_action_a_session_topic() {
        run(r#"
            pub fn main() {
                imux::service(#{ name: "scripts" });
                imux::action(#{ name: "pane.exited" });
            }
        "#);
        assert_eq!(services().len(), 0);
        assert_eq!(actions().len(), 0);
        let said = take_errors();
        assert!(said.len() == 2, "{said:?}");
        assert!(said[0].contains("hears the topics"), "{said:?}");
        assert!(said[1].contains("the session's topics"), "{said:?}");
    }

    #[test]
    fn a_number_past_rune_s_integers_is_a_float_not_wrapped() {
        let value = crate::script_service::rune_of(serde_json::json!({ "n": [u64::MAX] }));
        let Ok(json) = json_of(&value) else {
            panic!("it converts back");
        };
        #[allow(clippy::cast_precision_loss)]
        let expected = u64::MAX as f64;
        assert_eq!(json["n"][0].as_f64(), Some(expected));
        assert!(json["n"][0].is_f64());
    }

    #[test]
    fn nothing_is_completed_inside_a_quote() {
        run(
            r#"pub fn main() { imux::action(#{ name: "x", params: #{ msg: "string", other: "string?" } }); }"#,
        );
        assert_eq!(complete("trigger", "x msg=\"a b"), []);
        assert_eq!(complete("trigger", "x msg=\"a b\" ").len(), 1);
    }

    #[test]
    fn a_task_s_name_and_text_are_cut_its_refusal_said_once_and_unchanged_tasks_not_copied() {
        run(r#"
            pub fn main() {
                let long = "x";
                while long.len() < 1000 { long = long + long; }
                imux::progress(long, #{ text: `${long}\nsecond` });
                for n in 0..70 { imux::progress(`t${n}`, #{}); }
            }
        "#);
        let said = take_errors();
        assert!(
            said.len() == 1 && said[0].contains("64 tasks in progress already"),
            "{said:?}"
        );
        let tasks = tasks();
        assert_eq!(tasks.len(), MOST_TASKS);
        assert_eq!(tasks[0].1.chars().count(), MOST_TASK_NAME);
        assert_eq!(tasks[0].3.chars().count(), MOST_TASK_TEXT);
        let mut seen = (0, 0);
        assert!(tasks_changed(&mut seen).is_some());
        assert!(tasks_changed(&mut seen).is_none());
        // Told again, even the same: given again.
        run_main_of(r#"pub fn main() { imux::progress("t1", #{}); }"#);
        assert!(tasks_changed(&mut seen).is_some());
        run_main_of(r#"pub fn main() { imux::done("t1"); }"#);
        assert!(tasks_changed(&mut seen).is_some());
    }

    /// Runs `text`'s main as the scripts loaded already would, what they
    /// registered kept.
    fn run_main_of(text: &str) {
        let Ok((context, runtime)) = prepare() else {
            panic!("rune");
        };
        let dir = tempdir();
        let file = dir.join("init.rn");
        assert!(std::fs::write(&file, text).is_ok());
        assert_eq!(run_file(&context, &runtime, &file), Ok(()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_after_made_by_a_timer_waits_as_an_every_would() {
        run(r#"pub fn main() { imux::after(0, || imux::after(0, || imux::notify("chained"))); }"#);
        run_timers();
        assert_eq!(take_actions(), []);
        let Some(due) = next_due() else {
            panic!("the second is waiting");
        };
        assert!(due >= Instant::now() + SHORTEST_EVERY / 2);
    }

    #[test]
    fn a_timer_cancelled_by_one_due_with_it_does_not_run() {
        run(r#"pub fn main() {
            let b = [0];
            imux::after(0, || imux::cancel(b[0]));
            b[0] = imux::after(0, || imux::notify("ran"));
        }"#);
        run_timers();
        assert_eq!(take_actions(), []);
        assert_eq!(take_errors(), Vec::<String>::new());
    }

    #[test]
    fn an_every_that_runs_out_of_its_budget_is_cancelled() {
        run("pub fn main() { imux::every(0, || { loop {} }); }");
        run_timers();
        assert_eq!(next_due(), None);
        let said = take_errors();
        assert!(
            said.len() == 1 && said[0].ends_with("imux::every cancelled"),
            "{said:?}"
        );
    }

    #[test]
    fn a_program_told_something_shallower_soon_after_keeps_the_deeper() {
        run(r#"pub fn main() { imux::spawn(#{ command: ["sh", "-c", "sleep 30"] }); }"#);
        let Some(id) = with(|r| r.programs.keys().next().copied()) else {
            panic!("it runs");
        };
        let depth = || with(|r| r.programs.get(&id).map(|running| running.chain_now().depth));
        heard_by_program(id, None, Chain::deep(5), "a ping");
        // A noise topic of no chain between two pings: the ping's kept.
        heard_by_program(id, None, Chain::deep(1), "noise");
        assert_eq!(depth(), Some(5));
        // Once the ping is older than an answer to it, the noise's own.
        with(|r| {
            r.programs.values_mut().for_each(|running| {
                running.told_at = Instant::now().checked_sub(TOLD_FOR * 2);
            });
        });
        heard_by_program(id, None, Chain::deep(1), "noise");
        assert_eq!(depth(), Some(1));
        run("pub fn main() {}");
    }

    #[test]
    fn a_service_publish_refused_or_never_heard_leaves_no_mark_on_the_next_real_event() {
        run(r#"
            pub fn main() {
                imux::service(#{
                    name: "kept",
                    subscribe: ["go"],
                    event: |topic, data| imux::publish("dag.done", #{}),
                });
                imux::listen("dag.done", |e| imux::notify("heard"));
            }
        "#);
        let mut service = joined("kept");
        let go = |service: &mut crate::script_service::ScriptService| {
            causing(Chain::deep(6), || {
                imux_kernel::Service::receive(
                    service,
                    imux_kernel::FromKernel::Event {
                        topic: "go".to_owned(),
                        data: serde_json::json!({}),
                    },
                )
            })
        };
        let heard_now = || {
            heard("dag.done", &serde_json::json!({}));
            take_actions()
                .iter()
                .any(|action| matches!(action, Action::Say(text) if text == "heard"))
        };
        // 7 deep, a publish of a topic kept for another extension: the
        // kernel refuses it, and the next real one is heard.
        assert_eq!(go(&mut service).len(), 1);
        let _ = imux_kernel::Service::receive(
            &mut service,
            imux_kernel::FromKernel::Refused {
                message: "publishing dag.done: kept for the dag extension".to_owned(),
                topic: Some("dag.done".to_owned()),
            },
        );
        assert_eq!(
            take_errors(),
            ["kept: imux::publish: publishing dag.done: kept for the dag extension"]
        );
        assert!(heard_now(), "{:?}", take_errors());
        // One dropped, never heard: forgotten as the turn ends.
        assert_eq!(go(&mut service).len(), 1);
        turn_over();
        assert!(heard_now(), "{:?}", take_errors());
        // Heard back in the same turn, it is 8 deep: refused.
        assert_eq!(go(&mut service).len(), 1);
        assert!(!heard_now());
        assert!(
            take_errors()
                .iter()
                .any(|said| said.contains("publishes and triggers deep"))
        );
    }

    #[test]
    fn a_listener_run_past_its_budget_is_skipped_and_said_once() {
        run(r#"
            pub fn main() {
                imux::listen("noise", |e| imux::notify("heard"));
                imux::on("focus", |title| imux::notify("focus"));
            }
        "#);
        let most = usize::try_from(RUNS.burst).unwrap_or(usize::MAX);
        for _ in 0..most * 2 {
            heard("noise", &serde_json::json!({}));
            emit("focus", "a pane");
        }
        let said = take_actions();
        let count = |text: &str| {
            said.iter()
                .filter(|action| matches!(action, Action::Say(said) if said == text))
                .count()
        };
        // The burst, and those that came back as it ran: more of them the
        // busier the machine, never all.
        for text in ["heard", "focus"] {
            let ran = count(text);
            assert!((most..most * 2).contains(&ran), "{text}: {ran}");
        }
        let errors = take_errors();
        assert_eq!(
            errors
                .iter()
                .filter(|said| said.contains(&format!("ran {most} times at once")))
                .count(),
            2,
            "{errors:?}"
        );
        // A second later, `rate` more.
        with(|r| {
            r.runs.values_mut().for_each(|kept| {
                kept.at = Instant::now()
                    .checked_sub(Duration::from_secs(1))
                    .unwrap_or(kept.at);
            });
        });
        let began = Instant::now();
        for _ in 0..most {
            heard("noise", &serde_json::json!({}));
        }
        let rate = usize::try_from(RUNS.rate).unwrap_or(usize::MAX);
        let ran = take_actions().len();
        // The budget refills as they are heard: a loaded machine hears
        // them slowly, more coming back meanwhile.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "a few runs of a small rate"
        )]
        let refilled = (began.elapsed().as_secs_f64() * RUNS.rate as f64).ceil() as usize;
        assert!(
            (rate..rate + 5 + refilled).contains(&ran),
            "{ran} (refilled {refilled})"
        );
    }

    #[test]
    fn a_watcher_of_output_a_script_caused_runs_in_its_chain_and_stops() {
        run(r#"
            pub fn main() {
                imux::action(#{ name: "again" });
                imux::on_output("ZQZ", |line, program| imux::trigger("again", #{}));
            }
        "#);
        // Output of no script's doing: a chain of its own.
        output("ZQZ", "ZQZ", "sh");
        assert!(matches!(
            take_actions().as_slice(),
            [Action::Trigger(name, _, chain)] if name == "again" && chain.depth == 0
        ));
        // Output of a terminal typed into 3 deep: heard 4 deep.
        causing(Chain::deep(3), || output("ZQZ", "ZQZ", "sh"));
        assert!(matches!(
            take_actions().as_slice(),
            [Action::Trigger(_, _, chain)] if chain.depth == 4
        ));
        causing(Chain::deep(MOST_DEPTH - 1), || output("ZQZ", "ZQZ", "sh"));
        assert_eq!(take_actions(), []);
        assert!(
            take_errors()
                .iter()
                .any(|said| said.contains("on_output \"ZQZ\": 8 triggers deep"))
        );
    }
}
