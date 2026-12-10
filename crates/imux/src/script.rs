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
//! and done after it returns, so a script never runs inside ctm.

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ctm::{Chord, Component, Outcome, PaneCtx, PaneView};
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
    actions: Vec<Action>,
    /// What went wrong, to say.
    errors: Vec<String>,
    /// When each error was last said: the same one (a segment failing at
    /// every draw) is said again only a minute later.
    told: std::collections::HashMap<String, Instant>,
}

impl Registry {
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
    with(|r| r.actions.push(Action::Command(line.to_owned())));
}

fn open(command: Vec<String>) {
    with(|r| r.actions.push(Action::Open(command)));
}

fn send(text: &str) {
    with(|r| r.actions.push(Action::Send(text.to_owned())));
}

fn notify(text: &str) {
    with(|r| r.actions.push(Action::Say(text.to_owned())));
}

fn notice(level: &str, text: &str) {
    with(|r| {
        r.actions
            .push(Action::Notice(level.to_owned(), text.to_owned()));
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
/// followed until the stack is gone.
const MOST_NESTING: usize = 256;

/// `value` as JSON: refused when it nests deeper than [`MOST_NESTING`]
/// (a list holding itself nests for ever).
pub(crate) fn json_of(value: &Value) -> Result<serde_json::Value, String> {
    if !shallow(value, 0) {
        return Err(format!(
            "nested more than {MOST_NESTING} deep, or holds itself"
        ));
    }
    serde_json::to_value(value).map_err(|err| err.to_string())
}

/// Whether `value`, at `depth`, nests no deeper than [`MOST_NESTING`].
fn shallow(value: &Value, depth: usize) -> bool {
    use rune::TypeHash as _;
    if depth > MOST_NESTING {
        return false;
    }
    let hash = value.type_hash();
    if hash == rune::runtime::Vec::HASH {
        value
            .borrow_ref::<rune::runtime::Vec>()
            .is_ok_and(|items| items.iter().all(|item| shallow(item, depth + 1)))
    } else if hash == rune::runtime::OwnedTuple::HASH {
        value
            .borrow_ref::<rune::runtime::OwnedTuple>()
            .is_ok_and(|items| items.iter().all(|item| shallow(item, depth + 1)))
    } else if hash == rune::runtime::Object::HASH {
        value
            .borrow_ref::<rune::runtime::Object>()
            .is_ok_and(|object| object.values().all(|item| shallow(item, depth + 1)))
    } else if hash == Option::<Value>::HASH {
        value
            .borrow_ref::<Option<Value>>()
            .is_ok_and(|inner| inner.iter().all(|item| shallow(item, depth + 1)))
    } else {
        true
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
            r.actions.push(Action::Publish(topic.to_owned(), data));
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
    with(|r| {
        *r = Registry {
            starting: true,
            restored,
            session: session.to_owned(),
            ..Registry::default()
        };
    });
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

/// The most memory a script's run may hold at once (`main`, or one
/// callback): one that would take more fails, not the machine.
const MEMORY: usize = 256 << 20;

/// `f` run within `budget` instructions and [`MEMORY`] bytes.
fn bounded<T>(budget: usize, f: impl FnOnce() -> T) -> T {
    rune::alloc::limit::with(MEMORY, || rune::runtime::budget::with(budget, f).call()).call()
}

/// Rune's word for a spent budget, as a person reads it.
fn spent(err: &str) -> String {
    if err.contains("reason `limited`") || err.contains("Limited") {
        "stopped: it ran too long (an endless loop?)".to_owned()
    } else {
        err.to_owned()
    }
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
/// defined command. None when it is not theirs; a bound key that is no
/// longer there (a reload took it) fails, never done in silence.
pub(crate) fn host(line: &str) -> Option<Result<(), String>> {
    let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
    if word == BIND {
        let f = rest
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|n| with(|r| r.binds.get(n).cloned()));
        return Some(match f {
            Some(f) => {
                let _: Option<Value> = call("a bound key", &f, ());
                Ok(())
            }
            None => Err(format!("{BIND} {}: no key a script bound", rest.trim())),
        });
    }
    let f = with(|r| {
        r.commands
            .iter()
            .find(|(name, _)| name == word)
            .map(|(_, f)| Rc::clone(f))
    })?;
    let _: Option<Value> = call(&format!(":{word}"), &f, (rest.trim().to_owned(),));
    Some(Ok(()))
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

/// Takes what the scripts asked for.
pub(crate) fn take_actions() -> Vec<Action> {
    with(|r| std::mem::take(&mut r.actions))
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
        said
    })
}

/// A pane drawn by a script's `render(width, height)`, its keys handed to
/// its `key(key)`.
pub(crate) struct ScriptPane {
    def: PaneDef,
    lines: Vec<String>,
    /// When it last drew, and how large.
    drawn: Option<(Instant, u16, u16)>,
    /// A key came since: draw again.
    changed: bool,
}

impl ScriptPane {
    /// The pane `name` a script defined.
    pub(crate) fn new(name: &str) -> Option<Self> {
        let def = with(|r| r.panes.iter().find(|def| def.name == name).cloned())?;
        Some(Self {
            def,
            lines: Vec::new(),
            drawn: None,
            changed: true,
        })
    }
}

impl Component for ScriptPane {
    fn menu(&self) -> Vec<(String, Vec<ctm::MenuEntry>)> {
        crate::shell::view_menu()
    }

    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.def.title)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _: &PaneView<'_>) {
        let due = match self.drawn {
            None => true,
            Some((at, width, height)) => {
                self.changed
                    || (width, height) != (area.width, area.height)
                    || self.def.every.is_some_and(|every| at.elapsed() >= every)
            }
        };
        if due {
            self.changed = false;
            self.drawn = Some((Instant::now(), area.width, area.height));
            let what = format!("pane {}", self.def.name);
            let text: Option<String> = call(
                &what,
                &self.def.render,
                (i64::from(area.width), i64::from(area.height)),
            );
            self.lines = text
                .unwrap_or_else(|| "(its render failed: see the command line)".to_owned())
                .lines()
                .map(str::to_owned)
                .collect();
        }
        for (y, line) in (area.y..area.bottom()).zip(&self.lines) {
            buf.set_stringn(area.x, y, line, usize::from(area.width), Style::default());
        }
    }

    fn raw_keys(&self) -> bool {
        self.def.key.is_some()
    }

    fn key(&mut self, chord: Chord, _: &mut PaneCtx<'_>) -> Outcome {
        let Some(key) = &self.def.key else {
            return Outcome::Ignored;
        };
        let what = format!("pane {} key", self.def.name);
        let _: Option<Value> = call(&what, key, (chord.to_string(),));
        self.changed = true;
        Outcome::Handled
    }

    fn stale(&self) -> bool {
        self.changed
            || match (self.drawn, self.def.every) {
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
        assert_eq!(host("rune-bind 0"), Some(Ok(())));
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
        assert_eq!(host("spin"), Some(Ok(())));
        let errors = take_errors();
        assert!(
            errors.len() == 1 && errors[0].contains("ran too long"),
            "{errors:?}"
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
        assert!(matches!(host("rune-bind 99"), Some(Err(_))));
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
        assert_eq!(host("greet you all"), Some(Ok(())));
        assert_eq!(host("nothing"), None);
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
        let f = pane.def.key.clone();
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
        assert_eq!(host("rune-bind 0"), Some(Ok(())));
        let actions = take_actions();
        assert_eq!(
            actions.last(),
            Some(&Action::Command("layout tabbed".to_owned()))
        );
        let Some(clock) = ScriptPane::new("clock") else {
            panic!("the clock is defined");
        };
        let text: Option<String> = call("clock", &clock.def.render, (40_i64, 4_i64));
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
}
