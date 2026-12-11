//! Scripting in Rune: `init.rn` and the plugins in `plugins/*.rn`, under
//! imux's config folder, configure a session and add to it.
//!
//! Each script's `pub fn main()` runs when the session starts. Through
//! the `imux` module it can
//!
//! - tell whether the session came back from a saved layout
//!   (`imux::restored()`), and leave its panes be;
//! - run ctm's commands (`imux::command("split v")`), open terminals
//!   (`imux::open(["htop"])`), type into the focused one (`imux::send`)
//!   say something on the command line (`imux::notify`) and post a
//!   notice, counted on the bar (`imux::notice("warn", "disk 90%")`);
//! - add config lines (`imux::config`) and bind keys to its functions
//!   (`imux::bind("$mod+t", || ...)`), while the session starts;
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
//! and done after it returns, so a script never runs inside ctm; each is
//! queued with the role in effect as the script ran ([`acting`]: the
//! caller's, when a call or a command line ran it), and done held to it.

use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ctm::{Chord, Component, Outcome, PaneCtx, PaneView};
use imux_kernel::Role;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use rune::runtime::{Function, Object, Value};
use rune::termcolor::Buffer as Diagnosed;
use rune::{Context, Diagnostics, Module, Source, Sources, Vm};

/// What a script asked the session to do, done after it returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    /// One of ctm's commands.
    Command(String),
    /// A terminal running this (the shell when empty).
    Open(Vec<String>),
    /// Text typed into the focused terminal.
    Send(String),
    /// Something to say on the command line.
    Say(String),
    /// A notice posted, as `notice.send` posts one: its level, its text;
    /// about no pane.
    Notice(String, String),
    /// An event published outside a service's functions (a hook's, a
    /// key's): from the session, under a topic none of its own.
    Publish(String, serde_json::Value),
    /// A kernel method called (`imux::call`, a program's `call`): its
    /// answer handed back by number ([`answer`]).
    Call {
        /// The method.
        method: String,
        /// Its parameters.
        params: serde_json::Value,
        /// The number its answer is waited for by.
        id: u64,
    },
    /// An action triggered: its name, its parameters (checked when done),
    /// and how many triggers deep it was asked (0: by no listener; one
    /// asked by a listener of a trigger `n` deep is `n + 1`, refused past
    /// [`MOST_DEPTH`]).
    Trigger(String, serde_json::Value, usize),
}

impl Action {
    /// What asked for it, as a script wrote it.
    pub(crate) fn what(&self) -> String {
        match self {
            Self::Command(line) => format!("imux::command({line:?})"),
            Self::Open(_) => "imux::open".to_owned(),
            Self::Send(_) => "imux::send".to_owned(),
            Self::Say(_) => "imux::notify".to_owned(),
            Self::Notice(..) => "imux::notice".to_owned(),
            Self::Publish(topic, _) => format!("imux::publish({topic:?})"),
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
/// what it registers, shows or starts is that script's.
#[derive(Clone)]
pub(crate) struct Callback {
    f: Rc<Function>,
    script: Rc<Script>,
}

impl Callback {
    /// `f`, given by the script running now.
    fn of(r: &Registry, f: Function) -> Self {
        Self {
            f: Rc::new(f),
            script: Rc::clone(&r.script),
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
    /// `imux::run`'s: its output kept (at most
    /// [`crate::script_program::MOST_OUTPUT`], whether it was cut), and
    /// the function it is handed to with its exit code.
    collect: Option<(String, bool, Callback)>,
    /// The role in effect as it started: what it asks is held to it.
    role: Option<Role>,
    /// Its stderr lines written to the log with no `on_error` to hear
    /// them: a few, then counted.
    logged: u64,
    /// Whether its writes dropped were said.
    said_dropped: bool,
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
    /// Whether a service's function runs now: what it publishes is the
    /// service's.
    serving: bool,
    /// What a service's function published, for it to send.
    published: Vec<(String, serde_json::Value)>,
    /// What the scripts asked for, each with the role in effect as it was
    /// asked: done held to it, however late.
    actions: Vec<(Action, Option<Role>)>,
    /// The role the script running now acts with: none for the session's
    /// own (its `main`, a hook, a key), else its caller's ([`acting`]).
    role: Option<Role>,
    /// What went wrong, to say.
    errors: Vec<String>,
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
    /// method, and the role it was called as.
    waiting: std::collections::HashMap<u64, (Answer, String, Option<Role>)>,
    /// The last number given (a call, a timer, a program): each new.
    last_id: u64,
    timers: Vec<Timer>,
    /// How many triggers deep what runs now is: 0, or one more than the
    /// trigger whose listener runs ([`fire`]).
    depth: usize,
    /// What the scripts asked for and was dropped, more than
    /// [`MOST_QUEUED`] waiting: counted until said.
    dropped: u64,
    /// When dropped asks were last said.
    dropped_told: Option<Instant>,
    /// How many times a task was set: with how many there are, whether
    /// the tasks changed since the monitor was last given them.
    tasks_set: u64,
    /// The timer whose function runs now, if one does: an `imux::after`
    /// it makes waits [`SHORTEST_EVERY`] at least.
    in_timer: Option<u64>,
    /// The programs the scripts started, by number.
    programs: std::collections::BTreeMap<u64, Running>,
    /// `imux::run`'s that never started: each function, why, and the
    /// role it was asked as; told at the next turn (`(why, -1)`).
    unstarted: Vec<(Callback, String, Option<Role>)>,
}

impl Registry {
    /// Queues `action`, held to the role in effect; dropped, counted,
    /// with [`MOST_QUEUED`] waiting already.
    fn queue(&mut self, action: Action) {
        if self.actions.len() >= MOST_QUEUED {
            self.dropped += 1;
        } else {
            self.actions.push((action, self.role));
        }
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
    with(|r| r.queue(Action::Command(line.to_owned())));
}

fn open(command: Vec<String>) {
    with(|r| r.queue(Action::Open(command)));
}

fn send(text: &str) {
    with(|r| r.queue(Action::Send(text.to_owned())));
}

fn notify(text: &str) {
    with(|r| r.queue(Action::Say(text.to_owned())));
}

fn notice(level: &str, text: &str) {
    with(|r| r.queue(Action::Notice(level.to_owned(), text.to_owned())));
}

fn session() -> String {
    with(|r| r.session.clone())
}

fn restored() -> bool {
    with(|r| r.restored)
}

fn config(line: &str) {
    with(|r| {
        if r.starting {
            r.config.push(line.to_owned());
        } else {
            r.errors.push(format!(
                "imux::config({line:?}): only while the session starts"
            ));
        }
    });
}

fn bind(keys: &str, f: Function) {
    with(|r| {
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
        let name = name.trim().to_owned();
        // The rule an extension's command.register keeps too.
        if let Some(why) = crate::server::command_name_refused(&name) {
            r.errors.push(format!("imux::define({name:?}): {why}"));
            return;
        }
        if r.commands.iter().any(|(known, _)| *known == name) {
            r.duplicate("imux::define", &name);
        }
        r.commands.retain(|(known, _)| *known != name);
        let f = Callback::of(r, f);
        r.commands.push((name, f));
    });
}

fn segment(name: &str, f: Function) {
    with(|r| {
        let name = name.trim().to_owned();
        // The rule an extension's bar.set keeps too.
        if let Some(why) = crate::server::segment_name_refused(&name) {
            r.errors.push(format!("imux::segment: {why}"));
            return;
        }
        if r.segments.iter().any(|(known, _)| *known == name) {
            r.duplicate("imux::segment", &name);
        }
        r.segments.retain(|(known, _)| *known != name);
        let f = Callback::of(r, f);
        r.segments.push((name, f));
    });
}

fn on(event: &str, f: Function) {
    with(|r| {
        if EVENTS.contains(&event) {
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
        // Every line holds the empty text: it would tell of all output.
        if pattern.trim().is_empty() {
            r.errors
                .push("imux::on_output(\"\"): a pattern is some text to find".to_owned());
        } else {
            let f = Callback::of(r, f);
            r.watches.push((pattern.to_owned(), f));
        }
    });
}

/// The field `key` of `object`, as `T`.
fn field<T: rune::FromValue>(object: &Object, key: &str) -> Result<Option<T>, String> {
    object
        .get(key)
        .cloned()
        .map(|value| rune::from_value::<T>(value).map_err(|err| format!("{key}: {err}")))
        .transpose()
}

fn pane(def: &Object) {
    let script = with(|r| Rc::clone(&r.script));
    let callback = |f: Function| Callback {
        f: Rc::new(f),
        script: Rc::clone(&script),
    };
    let read = || -> Result<PaneDef, String> {
        let name: String = field(def, "name")?.ok_or("a pane needs a name")?;
        let render: Function = field(def, "render")?.ok_or("a pane needs a render function")?;
        let title: Option<String> = field(def, "title")?;
        let key: Option<Function> = field(def, "key")?;
        let every: Option<i64> = field(def, "every")?;
        Ok(PaneDef {
            title: title.unwrap_or_else(|| name.clone()),
            name,
            render: callback(render),
            key: key.map(callback),
            every: every
                .and_then(|ms| u64::try_from(ms).ok())
                .filter(|ms| *ms > 0)
                .map(Duration::from_millis),
        })
    };
    with(|r| match read() {
        Ok(def) if let Some(why) = crate::server::pane_name_refused(&def.name) => {
            r.errors.push(format!("imux::pane: {why}"));
        }
        Ok(def) => {
            if r.panes.iter().any(|known| known.name == def.name) {
                r.duplicate("imux::pane", &def.name);
            }
            r.panes.retain(|known| known.name != def.name);
            r.panes.push(def);
        }
        Err(why) => r.errors.push(format!("imux::pane: {why}")),
    });
}

fn service(def: &Object) {
    let script = with(|r| Rc::clone(&r.script));
    let callback = |f: Function| Callback {
        f: Rc::new(f),
        script: Rc::clone(&script),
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
        if let Err(why) = imux_kernel::topic_allowed(topic) {
            r.errors.push(format!("imux::publish: {why}"));
        } else if r.serving {
            r.published.push((topic.to_owned(), data));
        } else {
            r.queue(Action::Publish(topic.to_owned(), data));
        }
    });
}

/// The services the scripts declared.
pub(crate) fn services() -> Vec<crate::script_service::ServiceDef> {
    with(|r| r.services.clone())
}

/// A service's function runs now (`true`), or no longer.
pub(crate) fn serving(on: bool) {
    with(|r| r.serving = on);
}

/// What a service's function published.
pub(crate) fn take_published() -> Vec<(String, serde_json::Value)> {
    with(|r| std::mem::take(&mut r.published))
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

/// The most the session does of what the scripts asked for a turn: the
/// rest waits for the next, the loop woken for it.
pub(crate) const MOST_A_TURN: usize = 1024;

/// How many triggers deep a listener may trigger again: deeper is
/// refused, so a listener triggering what it hears stops.
const MOST_DEPTH: usize = 8;

/// The most calls waiting for their answers at once.
const MOST_WAITING: usize = 1024;

/// The most listeners, and the most timers, the scripts hold at once.
const MOST_LISTENERS: usize = 1024;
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
    if let Some(task) = r
        .tasks
        .iter_mut()
        .find(|task| task.script == script && task.name == name)
    {
        task.value = value;
        task.text = text;
        task.at = at;
        task.program = program;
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
        let script = r.script.name.clone();
        r.tasks
            .retain(|task| !(task.script == script && task.name == name));
    });
}

/// A task: its script (the monitor's chip), name, value (none: busy),
/// text, and how long since it was told.
pub(crate) type TaskRow = (String, String, Option<f64>, String, Duration);

/// The tasks in progress, the stale dropped first.
pub(crate) fn tasks() -> Vec<TaskRow> {
    with(|r| {
        r.tasks.retain(|task| task.at.elapsed() < TASK_STALE);
        task_rows(r)
    })
}

/// The tasks in progress, the stale dropped first, if they changed since
/// `seen` (how many there were, how many times one was set) was taken:
/// none when not, nothing copied.
pub(crate) fn tasks_changed(seen: &mut (usize, u64)) -> Option<Vec<TaskRow>> {
    with(|r| {
        r.tasks.retain(|task| task.at.elapsed() < TASK_STALE);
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
        return;
    }
    let id = next_id(r);
    r.waiting.insert(id, (answer, method.to_owned(), r.role));
    r.queue(Action::Call {
        method: method.to_owned(),
        params,
        id,
    });
}

/// The answer to call `id` (an [`Action::Call`]): handed to the function
/// waiting for it (`|answer, error|`: the answer and none, or `()` and
/// `Some(why)`; as the role it was called as) or
/// written to the program that asked.
pub(crate) fn answer(id: u64, result: Result<serde_json::Value, String>) {
    let Some((waiting, method, role)) = with(|r| r.waiting.remove(&id)) else {
        return;
    };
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
        Ok(_) if r.depth >= MOST_DEPTH => r.errors.push(format!(
            "imux::trigger: refused {MOST_DEPTH} triggers deep (a listener triggering what it hears?)"
        )),
        Ok(params) => r.queue(Action::Trigger(name.to_owned(), params, r.depth)),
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
    for word in split_quoted(words) {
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

/// `line` cut at spaces, a part in double quotes one word with its
/// spaces, its quotes taken off (`msg="a b"` is `msg=a b`).
fn split_quoted(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    words.push(std::mem::take(&mut word));
                    any = false;
                }
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        words.push(word);
    }
    words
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
    let words = split_quoted(done);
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

/// Action `name` triggered with `params` (checked), `depth` triggers
/// deep ([`Action::Trigger`]): its listeners run, each held to the role
/// it listened with and `role`, the trigger's; what they trigger is one
/// deeper. A program listening is written a line, and from then on acts
/// as `role` at most ([`heard_by_program`]). How many heard it.
pub(crate) fn fire(
    name: &str,
    params: &serde_json::Map<String, serde_json::Value>,
    role: Option<Role>,
    depth: usize,
) -> usize {
    /// The depth before, put back however the listeners end.
    struct Back(usize);
    impl Drop for Back {
        fn drop(&mut self) {
            let before = self.0;
            with(|r| r.depth = before);
        }
    }
    let (listeners, before): (Vec<Listener>, usize) = with(|r| {
        let listeners = r
            .listeners
            .iter()
            .filter(|listener| listener.name == name)
            .cloned()
            .collect();
        (listeners, std::mem::replace(&mut r.depth, depth + 1))
    });
    let _back = Back(before);
    let params = serde_json::Value::Object(params.clone());
    for listener in &listeners {
        match &listener.to {
            Target::Function(f) => acting(role, || {
                acting(listener.role, || {
                    let _: Option<Value> = call(
                        &format!("listen {name:?}"),
                        f,
                        (crate::script_service::rune_of(params.clone()),),
                    );
                });
            }),
            Target::Program(program) => {
                heard_by_program(*program, role, &format!("action {name}"));
                let line = serde_json::json!({ "action": name, "params": params });
                write_to(*program, format!("{line}\n").into_bytes());
            }
        }
    }
    listeners.len()
}

/// Program `program` is told `what`, from a caller of role `by` (none:
/// the session's own): what it asks from then on is held to `by` too.
/// What a program asks cannot be tied to what it was told, so the least
/// role that ever told it anything is the most it acts as; said when it
/// is lowered.
fn heard_by_program(program: u64, by: Option<Role>, what: &str) {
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
    for listener in listeners {
        match &listener.to {
            Target::Function(f) => acting(by, || {
                acting(listener.role, || {
                    let event = serde_json::json!({ "topic": topic, "data": data });
                    let _: Option<Value> = call(
                        &format!("listen {:?}", listener.name),
                        f,
                        (crate::script_service::rune_of(event),),
                    );
                });
            }),
            Target::Program(program) => {
                heard_by_program(*program, by, &format!("topic {topic}"));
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
        if r.in_timer.is_some() {
            wait = wait.max(SHORTEST_EVERY);
        }
        r.timers.push(Timer {
            id,
            due: Instant::now() + wait,
            every,
            f,
            role: r.role,
        });
        i64::try_from(id).unwrap_or(0)
    })
}

fn cancel(id: i64) {
    with(|r| r.timers.retain(|timer| i64::try_from(timer.id) != Ok(id)));
}

/// When the scripts want the session's loop next, if they do: now, with
/// what they asked left for the next turn ([`take_some`]), else when the
/// next timer is due.
pub(crate) fn next_due() -> Option<Instant> {
    with(|r| {
        if r.actions.is_empty() {
            r.timers.iter().map(|timer| timer.due).min()
        } else {
            Some(Instant::now())
        }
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
        let Some((f, role, every)) = with(|r| {
            let at = r.timers.iter().position(|timer| timer.id == id)?;
            let timer = &mut r.timers[at];
            let found = (timer.f.clone(), timer.role, timer.every);
            match timer.every {
                Some(every) => timer.due = now + every,
                None => drop(r.timers.remove(at)),
            }
            Some(found)
        }) else {
            continue;
        };
        let what = format!("timer {id}");
        let ran = acting(role, || {
            with(|r| r.in_timer = Some(id));
            let ran = try_call(&what, &f, ());
            with(|r| r.in_timer = None);
            ran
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
pub(crate) fn set_waker(waker: ctm_data::waker::Waker) {
    WAKER.with(|kept| *kept.borrow_mut() = Some(waker));
}

thread_local! {
    /// What wakes the session's loop as a program's lines come.
    static WAKER: RefCell<Option<ctm_data::waker::Waker>> = const { RefCell::new(None) };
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
        role: r.role,
        logged: 0,
        said_dropped: false,
    })
}

/// Runs `command` once, its stdin closed (it reads its end at once): its
/// output and exit code handed to `f`; one that never started handed
/// why, and -1, at the next turn.
#[allow(clippy::needless_pass_by_value)]
fn run(command: Vec<String>, f: Function) {
    with(|r| {
        let f = Callback::of(r, f);
        let started = may_start(r).and_then(|()| {
            let mut running = start_program(r, &command, None, &[])?;
            running.process.close();
            running.name = command.first().cloned().unwrap_or_default();
            running.collect = Some((String::new(), false, f.clone()));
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
                r.unstarted.push((f, why, r.role));
                if let Some(waker) = WAKER.with(|waker| waker.borrow().clone()) {
                    waker.wake();
                }
            }
        }
    });
}

/// Writes `bytes` to program `id`'s stdin, never waiting: what does not
/// fit is dropped, counted, and said once.
fn write_to(id: u64, bytes: Vec<u8>) {
    with(|r| {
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
        write_to(self.id, text.as_bytes().to_vec());
    }

    #[allow(clippy::needless_pass_by_value)]
    fn send(&self, action: &str, params: Value) {
        match json_for(&format!("p.send({action:?})"), &params) {
            Ok(params) => {
                let line = serde_json::json!({ "action": action, "params": params });
                write_to(self.id, format!("{line}\n").into_bytes());
            }
            Err(why) => fail(why),
        }
    }

    fn close(&self) {
        with(|r| {
            if let Some(running) = r.programs.get_mut(&self.id) {
                running.process.close();
            }
        });
    }

    fn kill(&self) {
        stop_program(self.id);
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
    for (f, why, role) in with(|r| std::mem::take(&mut r.unstarted)) {
        acting(role, || {
            let _: Option<Value> = call("imux::run", &f, (why, -1_i64));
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
            program_line(id, line);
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
                        eprintln!("imux: {what}: {text}");
                    } else if running.logged == MOST_LOGGED + 1 {
                        eprintln!("imux: {what}: more on its stderr, not written here");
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
        Said::Trigger { name, params } => {
            // A program's trigger begins a chain of its own: depth 0.
            with(|r| r.actions.push((Action::Trigger(name, params, 0), role)));
        }
        Said::Publish { topic, data } => with(|r| {
            if let Err(why) = imux_kernel::topic_allowed(&topic) {
                r.errors.push(format!("{what}: {why}"));
            } else {
                r.actions.push((Action::Publish(topic, data), role));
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
/// its tasks go, its `on_exit` (or `imux::run`'s function) told.
fn program_ended(id: u64, code: Option<i32>) {
    let Some(running) = with(|r| {
        let running = r.programs.remove(&id)?;
        r.tasks.retain(|task| task.program != Some(id));
        Some(running)
    }) else {
        return;
    };
    // -1: ended by a signal (imux's own, ending it, too).
    let code = code.map_or(-1, i64::from);
    let what = format!("program {}", running.name);
    if let Some((mut output, cut, f)) = running.collect {
        if cut {
            let _ = writeln!(
                output,
                "(cut at {} MiB)",
                crate::script_program::MOST_OUTPUT >> 20
            );
        }
        acting(running.role, || {
            let _: Option<Value> = call(&format!("imux::run {what}"), &f, (output, code));
        });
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
        std::mem::take(&mut r.config)
    })
}

type Runtime = Arc<rune::runtime::RuntimeContext>;

fn prepare() -> Result<(Context, Runtime), String> {
    let mut context = Context::with_default_modules().map_err(|err| err.to_string())?;
    context
        .install(module().map_err(|err| err.to_string())?)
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
    if ALLOWANCE.with(std::cell::Cell::get) {
        rune::runtime::budget::with(budget, f).call()
    } else {
        rune::alloc::limit::with(MEMORY, || rune::runtime::budget::with(budget, f).call()).call()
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
    as_script(&f.script, || {
        bounded(CALL_BUDGET, || f.f.call::<Value>(args).into_result())
    })
    .map_err(|err| format!("{what}: {}", spent(&err.to_string())))
}

/// Calls `f` with `args`, a failure kept to say.
fn call<T: rune::FromValue>(
    what: &str,
    f: &Callback,
    args: impl rune::runtime::GuardedArgs,
) -> Option<T> {
    match as_script(&f.script, || {
        bounded(CALL_BUDGET, || f.f.call::<T>(args).into_result())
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
pub(crate) fn segment_text(name: &str, pane: &ctm::SegmentPane<'_>) -> Option<String> {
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
    for f in hooks {
        let _: Option<Value> = call(&format!("on {event}"), &f, (arg.to_owned(),));
    }
}

/// Tells the watchers of `pattern` of `line`, written by `program`.
pub(crate) fn output(pattern: &str, line: &str, program: &str) {
    let watchers: Vec<Callback> = with(|r| {
        r.watches
            .iter()
            .filter(|(watched, _)| watched == pattern)
            .map(|(_, f)| f.clone())
            .collect()
    });
    for f in watchers {
        let _: Option<Value> = call(
            &format!("on_output {pattern:?}"),
            &f,
            (line.to_owned(), program.to_owned()),
        );
    }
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
    with(|r| {
        if r.actions.len() > MOST_QUEUED {
            r.dropped += u64::try_from(r.actions.len() - MOST_QUEUED).unwrap_or(u64::MAX);
            r.actions.truncate(MOST_QUEUED);
        }
        let most = most.min(r.actions.len());
        r.actions.drain(..most).collect()
    })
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
        let errors = std::mem::take(&mut r.errors);
        let mut said = Vec::new();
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
    lines: Vec<String>,
    /// When it last drew, and how large.
    drawn: Option<(Instant, u16, u16)>,
    /// A key came since: draw again.
    changed: bool,
}

impl ScriptPane {
    /// The pane `name` a script defined.
    pub(crate) fn new(name: &str) -> Option<Self> {
        let def = def_of(name)?;
        Some(Self {
            name: def.name,
            title: def.title,
            lines: Vec::new(),
            drawn: None,
            changed: true,
        })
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

impl Component for ScriptPane {
    fn menu(&self) -> Vec<(String, Vec<ctm::MenuEntry>)> {
        crate::shell::view_menu()
    }

    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.title)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _: &PaneView<'_>) {
        let def = self.def();
        let every = def.as_ref().and_then(|def| def.every);
        let due = match self.drawn {
            None => true,
            Some((at, width, height)) => {
                self.changed
                    || (width, height) != (area.width, area.height)
                    || every.is_some_and(|every| at.elapsed() >= every)
            }
        };
        if due {
            self.changed = false;
            self.drawn = Some((Instant::now(), area.width, area.height));
            let text: Option<String> = match &def {
                Some(def) => {
                    let what = format!("pane {}", def.name);
                    call(
                        &what,
                        &def.render,
                        (i64::from(area.width), i64::from(area.height)),
                    )
                    .or_else(|| Some("(its render failed: see the command line)".to_owned()))
                }
                None => Some(format!(
                    "(no script defines pane {:?} now: the scripts ran again without it)",
                    self.name
                )),
            };
            self.lines = text
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect();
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

    fn stale(&self) -> bool {
        self.changed
            || match (self.drawn, self.def().and_then(|def| def.every)) {
                (Some((at, ..)), Some(every)) => at.elapsed() >= every,
                (None, _) => true,
                (Some(_), None) => false,
            }
    }

    fn save(&self) -> serde_json::Value {
        serde_json::Value::Null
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
                Action::Command("split v".to_owned()),
                Action::Open(vec!["htop".to_owned()]),
                Action::Send("ls\n".to_owned()),
                Action::Say("hello test".to_owned()),
                Action::Notice("warn".to_owned(), "disk\n90%".to_owned()),
            ]
        );
        assert_eq!(host_as("rune-bind 0"), Some(Ok(())));
        assert_eq!(
            take_actions(),
            [Action::Command("layout tabbed".to_owned())]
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
                imux::segment("mode", |pane| "ctm's own");
            }
        "#);
        assert_eq!(take_errors().len(), 1, "mode is ctm's");
        let Ok(id) = serde_json::from_value::<ctm::PaneId>(serde_json::json!(7)) else {
            panic!("a pane's number reads");
        };
        let mut pane = ctm::SegmentPane {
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
        let model = ctm::Table::default();
        let book = ctm::metrics::Book::default();
        let view = PaneView {
            id: ctm::Tree::new().new_pane(),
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
        // A key without a pane's context: called as ctm would.
        let f = pane.def().and_then(|def| def.key);
        if let Some(f) = f {
            let _: Option<Value> = call("key", &f, ("j".to_owned(),));
        }
        pane.changed = true;
        pane.render(area, &mut buf, &view);
        assert_eq!(pane.lines, ["count 1 in 30x3"]);
    }

    #[test]
    fn the_examples_run() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/rune");
        let files = scripts(&dir);
        assert_eq!(files.len(), 6, "{files:?}");
        let config = start("example", &files, false);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(config.len(), 2, "{config:?}");
        assert_eq!(commands(), ["run", "htop"]);
        assert_eq!(panes(), [("clock".to_owned(), "Clock".to_owned())]);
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
        assert_eq!(fire("greet", &params, None, 0), 1);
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
            Some(&Action::Command("layout tabbed".to_owned()))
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
        // panelog: a service, heard, called, publishing as itself.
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
        assert_eq!(take_actions(), [Action::Open(Vec::new())]);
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
            "ctm's too: {errors:?}"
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
            [(Action::Command("host again".to_owned()), Some(Role::Viewer))]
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
                Action::Command("host kill-session".to_owned()),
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
            [(Action::Command("split v".to_owned()), Some(Role::Operator))]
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
            let model = ctm::Table::default();
            let book = ctm::metrics::Book::default();
            let view = PaneView {
                id: ctm::Tree::new().new_pane(),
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
            pane.changed = true;
            pane.render(area, &mut buf, &view);
            assert_eq!(pane.lines, ["new"]);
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
        assert_eq!(fire("deploy", &params, Some(Role::Operator), 0), 1);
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
        let [(Action::Call { method, params, id }, Some(Role::Viewer))] = queued.as_slice() else {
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
        assert_eq!(fire("deploy", &params, None, 0), 1);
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
                Action::Trigger(
                    "deployed".to_owned(),
                    serde_json::json!({ "env": "prod" }),
                    0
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
        assert_eq!(fire("boom", &params, None, 0), 1);
        assert_eq!(role(), [None], "the session's own leaves it be");
        assert_eq!(fire("boom", &params, Some(Role::Operator), 0), 1);
        assert_eq!(role(), [Some(Role::Operator)]);
        let said = take_errors();
        assert!(
            said.len() == 1 && said[0].contains("acts as operator from now"),
            "{said:?}"
        );
        assert_eq!(fire("boom", &params, Some(Role::Admin), 0), 1);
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
}
