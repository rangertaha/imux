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
//!   publish events (`imux::publish(topic, data)`).
//!
//! Every script runs on the server's thread. A script's calls are queued
//! and done after it returns, so a script never runs inside ctm; each is
//! queued with the role in effect as the script ran ([`acting`]: the
//! caller's, when a call or a command line ran it), and done held to it.

use std::borrow::Cow;
use std::cell::RefCell;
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
        }
    }
}

/// A pane a script defined: drawn by its `render`, its keys to `key`.
#[derive(Clone)]
struct PaneDef {
    name: String,
    title: String,
    render: Rc<Function>,
    key: Option<Rc<Function>>,
    every: Option<Duration>,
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
    binds: Vec<Rc<Function>>,
    commands: Vec<(String, Rc<Function>)>,
    /// Status-line segments, by name: each gives its text for a pane.
    segments: Vec<(String, Rc<Function>)>,
    hooks: Vec<(String, Rc<Function>)>,
    watches: Vec<(String, Rc<Function>)>,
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
}

impl Registry {
    /// Says that `name`, registered by `what` while the scripts load, was
    /// registered before: the later one is kept (two plugins naming the
    /// same, or one loaded twice). Changed later by a callback, it is the
    /// script's own doing, not said.
    /// Queues `action`, held to the role in effect.
    fn queue(&mut self, action: Action) {
        self.actions.push((action, self.role));
    }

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
        r.binds.push(Rc::new(f));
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
        r.commands.push((name, Rc::new(f)));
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
        r.segments.push((name, Rc::new(f)));
    });
}

fn on(event: &str, f: Function) {
    with(|r| {
        if EVENTS.contains(&event) {
            r.hooks.push((event.to_owned(), Rc::new(f)));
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
            r.watches.push((pattern.to_owned(), Rc::new(f)));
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
    let read = || -> Result<PaneDef, String> {
        let name: String = field(def, "name")?.ok_or("a pane needs a name")?;
        let render: Function = field(def, "render")?.ok_or("a pane needs a render function")?;
        let title: Option<String> = field(def, "title")?;
        let key: Option<Function> = field(def, "key")?;
        let every: Option<i64> = field(def, "every")?;
        Ok(PaneDef {
            title: title.unwrap_or_else(|| name.clone()),
            name,
            render: Rc::new(render),
            key: key.map(Rc::new),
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
    let read = || -> Result<crate::script_service::ServiceDef, String> {
        let name: String = field(def, "name")?.ok_or("a service needs a name")?;
        if !crate::paths::valid_name(&name) {
            return Err(format!("{name:?}: a name is letters, digits, - and _"));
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
            methods.push((method, Rc::new(f)));
        }
        let event: Option<Function> = field(def, "event")?;
        Ok(crate::script_service::ServiceDef {
            name,
            subscribe,
            methods,
            event: event.map(Rc::new),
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
    // and the allowance made whole again.
    with(|r| {
        *r = Registry {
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
    bounded(MAIN_BUDGET, || vm.call(["main"], ()))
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

/// Rune's word for a spent budget, as a person reads it.
fn spent(err: &str) -> String {
    if err.contains("reason `limited`") || err.contains("Limited") {
        "stopped: it ran too long (an endless loop?)".to_owned()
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

/// Calls `f` with `args`: what it returned, or why it failed.
pub(crate) fn try_call(
    what: &str,
    f: &Function,
    args: impl rune::runtime::GuardedArgs,
) -> Result<Value, String> {
    bounded(CALL_BUDGET, || f.call::<Value>(args).into_result())
        .map_err(|err| format!("{what}: {}", spent(&err.to_string())))
}

/// Calls `f` with `args`, a failure kept to say.
fn call<T: rune::FromValue>(
    what: &str,
    f: &Function,
    args: impl rune::runtime::GuardedArgs,
) -> Option<T> {
    match bounded(CALL_BUDGET, || f.call::<T>(args).into_result()) {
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
            .map(|(_, f)| Rc::clone(f))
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
            .map(|(_, f)| Rc::clone(f))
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
    let hooks: Vec<Rc<Function>> = with(|r| {
        r.hooks
            .iter()
            .filter(|(hooked, _)| hooked == event)
            .map(|(_, f)| Rc::clone(f))
            .collect()
    });
    for f in hooks {
        let _: Option<Value> = call(&format!("on {event}"), &f, (arg.to_owned(),));
    }
}

/// Tells the watchers of `pattern` of `line`, written by `program`.
pub(crate) fn output(pattern: &str, line: &str, program: &str) {
    let watchers: Vec<Rc<Function>> = with(|r| {
        r.watches
            .iter()
            .filter(|(watched, _)| watched == pattern)
            .map(|(_, f)| Rc::clone(f))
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
pub(crate) fn take_queued() -> Vec<(Action, Option<Role>)> {
    with(|r| std::mem::take(&mut r.actions))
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
        assert_eq!(files.len(), 4, "{files:?}");
        let config = start("example", &files, false);
        assert_eq!(take_errors(), Vec::<String>::new());
        assert_eq!(config.len(), 2, "{config:?}");
        assert_eq!(commands(), ["run", "htop"]);
        assert_eq!(panes(), [("clock".to_owned(), "Clock".to_owned())]);
        assert_eq!(patterns(), ["FAILED"]);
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
}
