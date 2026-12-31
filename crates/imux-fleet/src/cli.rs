//! `imux fleet`: a fleet of servers in imux panes, over SSH, as an
//! extension of a session's kernel. It provides the `fleet.*` methods: a
//! node's shell in a pane, a command across tagged nodes (a held pane a
//! node, as cards, their exit codes summed up), and a node's own imux
//! session attached in a pane.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use crate::{Fleet, quote};
use clap::Parser;

use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, ToKernel};
use serde_json::{Value, json};

/// A fleet of servers in imux panes, over SSH: an extension serving the
/// fleet.* methods.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The session [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target", global = true)]
    session: Option<String>,
    /// The inventory [default: the store's, once changed there, else `$XDG_CONFIG_HOME/imux/fleet.toml`]
    #[arg(long)]
    inventory: Option<PathBuf>,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
    /// A change to the inventory the store keeps, made as you (an
    /// admin): from then the store's inventory is every session's
    #[command(subcommand)]
    change: Option<Change>,
}

/// A change to the store's inventory.
#[derive(Debug, clap::Subcommand)]
enum Change {
    /// Adds a node: one of --ssh, --docker, --mesh, --pod
    Add {
        node: String,
        /// What ssh takes: user@host, an alias
        #[arg(long)]
        ssh: Option<String>,
        /// A container's name
        #[arg(long)]
        docker: Option<String>,
        /// A mesh peer
        #[arg(long)]
        mesh: Option<String>,
        /// A Kubernetes pod (with --context, --namespace, --container)
        #[arg(long)]
        pod: Option<String>,
        #[arg(long, requires = "pod")]
        context: Option<String>,
        #[arg(long, requires = "pod")]
        namespace: Option<String>,
        #[arg(long, requires = "pod")]
        container: Option<String>,
        /// A tag (again for more)
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// An option of the program reaching it (again for more): `-p`, `2222`
        #[arg(long = "option", allow_hyphen_values = true)]
        options: Vec<String>,
    },
    /// Adds tags to a node
    Tag {
        node: String,
        #[arg(required = true)]
        tags: Vec<String>,
    },
    /// Takes tags from a node
    Untag {
        node: String,
        #[arg(required = true)]
        tags: Vec<String>,
    },
    /// Removes a node
    Remove { node: String },
    /// Forgets the store's inventory: fleet.toml again
    Reset,
}

impl Change {
    /// The store's method making it, and its params.
    fn call(&self) -> (&'static str, Value) {
        match self {
            Self::Add {
                node,
                ssh,
                docker,
                mesh,
                pod,
                context,
                namespace,
                container,
                tags,
                options,
            } => {
                let kube = pod.as_ref().map(|pod| {
                    let mut kube = json!({ "pod": pod });
                    for (key, value) in [
                        ("context", context),
                        ("namespace", namespace),
                        ("container", container),
                    ] {
                        if let Some(value) = value {
                            kube[key] = Value::from(value.as_str());
                        }
                    }
                    kube
                });
                (
                    "store.fleet.edit",
                    json!({
                        "op": "add", "node": node, "ssh": ssh, "docker": docker,
                        "mesh": mesh, "kube": kube, "tags": tags, "options": options,
                    }),
                )
            }
            Self::Tag { node, tags } => (
                "store.fleet.edit",
                json!({ "op": "tag", "node": node, "tags": tags }),
            ),
            Self::Untag { node, tags } => (
                "store.fleet.edit",
                json!({ "op": "untag", "node": node, "tags": tags }),
            ),
            Self::Remove { node } => ("store.fleet.edit", json!({ "op": "remove", "node": node })),
            Self::Reset => ("store.fleet.reset", json!({})),
        }
    }
}

/// Makes `change` in session `target`'s store, as `imux call` does: the
/// caller's role, never the extension's.
fn change(imux: &std::path::Path, target: Option<&str>, change: &Change) -> Result<(), String> {
    let (method, params) = change.call();
    let mut call = std::process::Command::new(imux);
    call.arg("call");
    if let Some(target) = target {
        call.arg(format!("--target={target}"));
    }
    let out = call
        .args([method, &params.to_string()])
        .output()
        .map_err(|err| format!("{}: {err}", imux.display()))?;
    if out.status.success() {
        print!("{}", String::from_utf8_lossy(&out.stdout));
        Ok(())
    } else {
        let said = String::from_utf8_lossy(&out.stderr);
        if said.contains("no method store.fleet") {
            return Err("no store runs (imux store start): edit fleet.toml".to_owned());
        }
        Err(said.trim().to_owned())
    }
}

/// How a node's part of a run is going.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// Its command runs.
    Running,
    /// Its command ended: its exit code, when known, and the signal that
    /// killed it, when one did.
    Ended(Option<u32>, Option<String>),
}

/// A command run across nodes.
struct Run {
    command: String,
    /// Each node's pane, and its exit code once it ended.
    nodes: BTreeMap<String, (u32, Part)>,
    started: Instant,
    /// When its last node ended: how long it took stays that long.
    ended: Option<Instant>,
    told: bool,
}

impl Run {
    /// How long it has run: begun to its last node's end, or to now
    /// while one runs.
    fn seconds(&self) -> u64 {
        self.ended
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started)
            .as_secs()
    }

    /// What became of it, as a notice: its level, and its text naming the
    /// nodes that failed (the first [`MOST_NAMED`]).
    fn outcome(&self) -> (&'static str, String) {
        let failed: Vec<String> = self
            .nodes
            .iter()
            .filter_map(|(node, (_, part))| match part {
                Part::Running | Part::Ended(Some(0), None) => None,
                Part::Ended(_, Some(signal)) => Some(format!("{node} (killed: {signal})")),
                Part::Ended(Some(code), None) => Some(format!("{node} (exit {code})")),
                Part::Ended(None, None) => Some(format!("{node} (closed)")),
            })
            .collect();
        let total = self.nodes.len();
        let ok = total - failed.len();
        let mut command: String = self.command.chars().take(MOST_COMMAND).collect();
        if command.len() < self.command.len() {
            command.push('…');
        }
        let text = format!("fleet run {command}: {ok}/{total} ok");
        if failed.is_empty() {
            return ("info", text);
        }
        let more = match failed.len().saturating_sub(MOST_NAMED) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        let named = failed[..failed.len().min(MOST_NAMED)].join(", ");
        ("warn", format!("{text}, failed: {named}{more}"))
    }
}

/// The most failed nodes a run's notice names.
const MOST_NAMED: usize = 5;

/// The most of its command a run's notice says, in characters: how it
/// went comes after.
const MOST_COMMAND: usize = 60;

/// The most runs kept for `fleet.result`, but for those still running.
const MOST_RUNS: usize = 100;

/// The name of the run that began at `millis` (since 1970): unique
/// across the extension's restarts, as a count from one would not be.
fn run_name(millis: u64) -> String {
    format!("run-{millis}")
}

/// When the run named `name` began.
fn run_number(name: &str) -> Option<u64> {
    name.strip_prefix("run-")?.parse().ok()
}

/// A number for a run beginning now, after `last`: the time in
/// milliseconds, one more than the last when two begin within one.
fn next_run(last: Option<u64>) -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        });
    last.map_or(now, |last| now.max(last.saturating_add(1)))
}

/// The session renamed: `{"name"}`, its new name.
const RENAMED: &str = "session.renamed";

/// How many gates are opened at once (each a short `imux stream`).
const GATES_AT_ONCE: usize = 16;

/// The extension.
struct Extension {
    session: Session,
    fleet: Fleet,
    inventory: Option<PathBuf>,
    /// The store's copy of the inventory, as last read
    /// ([`crate::read_store_copy`]).
    copy_seen: Option<String>,
    /// The runs by when they began (`run-1765432100000`), so the last is
    /// the newest. At most [`MOST_RUNS`], the oldest let go.
    runs: BTreeMap<u64, Run>,
    /// The imux program and the session: what gates are opened with.
    streams: imux_kernel::stream::Streams,
    /// The imux program.
    imux: PathBuf,
    /// When the inventory was last read, and how long after it one some
    /// source did not answer is read again.
    looked: Instant,
    wait: Duration,
    /// The inventory being read again, its sources asked, on a thread of
    /// its own: a source that hangs holds up no call.
    asking: Option<std::sync::mpsc::Receiver<Loaded>>,
    /// The inventory changed since they were asked: asked again then.
    stale: bool,
}

/// An inventory read, its sources asked, and what they said.
type Loaded = Result<(Fleet, Vec<String>), String>;

/// How long after a source did not answer it is first asked again.
const SOURCES_AGAIN: Duration = Duration::from_secs(30);

/// How long a call waits for the sources of an inventory just read.
const FIRST_WAIT: Duration = Duration::from_secs(3);

/// `attach`, a line attaching to session `session`, as a pane of a
/// session there runs it (a mesh node's command does): told to nest, but
/// never in the session it runs in, which would draw itself.
fn in_a_session(attach: &str, session: &str) -> String {
    format!(
        "if [ \"$IMUX_SESSION\" = {} ]; then echo 'the mesh reaches this node through that very session: name another, or attach over ssh'; read -r _; exit 1; fi; exec env -u IMUX {attach}",
        quote(session)
    )
}

impl Extension {
    /// Opens a pane running `command`, named `name`, held when `hold`,
    /// its program waiting at a gate when `gate`, beside pane `beside`
    /// when given. With no room, the session makes room as tabs
    /// (`"room": "tabs"`): never refused for want of room alone.
    fn pane(
        &mut self,
        command: &[String],
        name: &str,
        hold: bool,
        gate: bool,
        beside: Option<u32>,
    ) -> Result<u32, String> {
        let opened = self.session.call(
            "pane.open",
            json!({
                "command": command, "name": name, "hold": hold, "gate": gate,
                "beside": beside, "room": "tabs",
            }),
        )?;
        opened["pane"]
            .as_u64()
            .and_then(|pane| u32::try_from(pane).ok())
            .ok_or_else(|| "pane.open gave no pane".to_owned())
    }

    /// Opens a node's pane of a run, its program at its gate: the first
    /// (`last` none) in a deck of cards of its own, each next after the
    /// last opened;
    /// one the deck has no room for turns the deck into tabs, which hold
    /// any number (the session's to do: [`Self::pane`]).
    fn run_pane(&mut self, ssh: &[String], name: &str, last: Option<u32>) -> Result<u32, String> {
        let opened = self.pane(ssh, name, true, true, last)?;
        if last.is_none() {
            // The run's panes in a deck of their own: the pane named,
            // never whatever has the focus (the person's, behind a pane
            // shown fullscreen).
            let _ = self
                .session
                .call("pane.layout", json!({ "pane": opened, "layout": "cards" }));
        }
        Ok(opened)
    }

    /// `fleet.run`: `command` on every node `nodes` selects, a held pane
    /// each, as cards (as tabs, when more than fit). Every pane opens at
    /// its gate first: one that cannot open closes the rest, and the
    /// command runs nowhere; once all are open the run is recorded, and
    /// only then are the gates opened.
    fn run(&mut self, nodes: &str, command: &str) -> Result<Value, String> {
        if command.trim().is_empty() {
            return Err("fleet.run: what command?".to_owned());
        }
        let names = self.fleet.select(nodes)?;
        // Every node's command found before any pane opens: a node that
        // cannot be reached leaves nothing running untracked.
        let commands = names
            .iter()
            .map(|name| Ok((name, self.fleet.reach(name, Some(command), true)?)))
            .collect::<Result<Vec<_>, String>>()?;
        let number = next_run(self.runs.keys().next_back().copied());
        let run = run_name(number);
        let mut panes = BTreeMap::new();
        // Those opened and there yet, the newest last.
        let mut open: Vec<u32> = Vec::new();
        for (at, (name, ssh)) in commands.into_iter().enumerate() {
            let title = format!("{name}: {command}");
            let opened = loop {
                match self.run_pane(&ssh, &title, open.last().copied()) {
                    // Closed by hand meanwhile: its node alone is out, the
                    // next beside the one before it.
                    Err(err) if err.contains("beside: no pane") && open.pop().is_some() => {}
                    opened => break opened,
                }
            };
            match opened {
                Ok(pane) => {
                    open.push(pane);
                    panes.insert(name.clone(), (pane, Part::Running));
                }
                Err(err) => {
                    // Nothing ran: every pane waits at its gate still.
                    for (pane, _) in panes.values() {
                        let _ = self.session.call("pane.close", json!({ "pane": pane }));
                    }
                    return Err(format!(
                        "{err} (node {name}, {at} of {} open): the command ran on no node",
                        names.len()
                    ));
                }
            }
        }
        let shown: BTreeMap<&String, u32> = panes
            .iter()
            .map(|(name, (pane, _))| (name, *pane))
            .collect();
        let mut answer = json!({ "run": run, "panes": shown });
        // Not every node there is, maybe: said, never taken for all.
        let picked = nodes.trim();
        if !self.fleet.failed.is_empty() && (picked == "all" || picked.starts_with("tag:")) {
            let failed = self.fleet.failed.join(", ");
            let text = format!(
                "fleet: {failed} did not answer: {run} is on the {} nodes known, others may be missing",
                shown.len()
            );
            answer["unanswered"] = json!(self.fleet.failed);
            let about = json!({ "text": text, "level": "warn" });
            let _ = self.session.call("notice.send", about);
        }
        let gates: Vec<u32> = panes.values().map(|(pane, _)| *pane).collect();
        self.make_room();
        self.runs.insert(
            number,
            Run {
                command: command.to_owned(),
                nodes: panes,
                started: Instant::now(),
                ended: None,
                told: false,
            },
        );
        // Renamed as the panes opened, and not heard of yet: the gates are
        // this session's, by its name now.
        if let Some(name) = self.session.name_now() {
            self.streams = imux_kernel::stream::Streams::new(&self.imux, Some(&name));
        }
        // Recorded first: whatever the gates come to, the run is kept.
        // A gate that cannot be opened closes its pane, and the node
        // ends as one closed does.
        let streams = &self.streams;
        let shut: Vec<u32> = std::thread::scope(|scope| {
            gates
                .chunks(gates.len().div_ceil(GATES_AT_ONCE).max(1))
                .map(|chunk| {
                    imux_kernel::process::scoped(scope, move || {
                        chunk
                            .iter()
                            .copied()
                            .filter(|&pane| streams.open_gate(pane).is_err())
                            .collect::<Vec<u32>>()
                    })
                })
                .collect::<Vec<_>>()
                .into_iter()
                .flat_map(|shut| match shut {
                    Ok(handle) => handle.join().unwrap_or_default(),
                    Err(shut) => shut,
                })
                .collect()
        });
        for pane in shut {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
        }
        Ok(answer)
    }

    /// Room for a run more: the oldest that ended let go, never one whose
    /// end is still to be told.
    fn make_room(&mut self) {
        while self.runs.len() >= MOST_RUNS {
            let Some(oldest) = self.runs.iter().find(|(_, run)| run.told) else {
                return;
            };
            let number = *oldest.0;
            self.runs.remove(&number);
        }
    }

    /// A run as `fleet.result` gives it.
    fn result(name: &str, run: &Run) -> Value {
        let nodes: BTreeMap<&String, Value> = run
            .nodes
            .iter()
            .map(|(node, (pane, part))| {
                let (state, code, signal) = match part {
                    Part::Running => ("running", None, None),
                    // Killed: its exit code is no code of its own.
                    Part::Ended(_, Some(signal)) => ("killed", None, Some(signal)),
                    Part::Ended(Some(0), None) => ("ok", Some(0), None),
                    Part::Ended(code, None) => ("failed", *code, None),
                };
                let mut about = json!({ "pane": pane, "state": state, "exit_code": code });
                if let Some(signal) = signal {
                    about["signal"] = Value::from(signal.as_str());
                }
                (node, about)
            })
            .collect();
        json!({
            "run": name,
            "command": run.command,
            "seconds": run.seconds(),
            "nodes": nodes,
        })
    }

    /// Reads the inventory again: the one named (`--inventory`), else
    /// the session's ([`crate::load_in`]: the store's, else the file).
    fn reload(&mut self) -> Result<Vec<String>, String> {
        let read = self.written()?.load()?;
        Ok(self.take(read))
    }

    /// The inventory, new or changed, taken as it is written, and its
    /// sources being asked: one that hangs keeps none of the other nodes
    /// from being used.
    fn renew(&mut self) -> Result<(), String> {
        let (fleet, said, unasked) = self.written()?.at_once()?;
        let asking = self.asking.take();
        self.take((fleet, if unasked { Vec::new() } else { said }));
        // None of them has failed yet.
        self.wait = SOURCES_AGAIN / 2;
        if unasked {
            self.stale = asking.is_some();
            self.asking = asking;
            if !self.stale {
                self.ask();
            }
        }
        Ok(())
    }

    /// Sources that answer soon are waited for: what is asked next finds
    /// their nodes.
    fn wait_a_little(&mut self) {
        if !self.stale
            && let Some(asking) = &self.asking
            && let Ok(read) = asking.recv_timeout(FIRST_WAIT)
        {
            self.answered(read);
        }
    }

    /// The inventory as it is written now, its sources not asked.
    fn written(&mut self) -> Result<crate::Unasked, String> {
        match &self.inventory {
            Some(path) => Ok(crate::Unasked::File(Some(path.clone()))),
            None => crate::written_in(&mut self.session),
        }
    }

    /// The sources that did not answer asked again, when it is time, and
    /// what they say taken once they have.
    fn ask_again(&mut self) {
        if let Some(asking) = &self.asking {
            let read = match asking.try_recv() {
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("the inventory was not read".to_owned()),
                Ok(read) => read,
            };
            self.answered(read);
        } else if !self.fleet.failed.is_empty() && self.looked.elapsed() >= self.wait {
            self.ask();
        }
    }

    /// The sources asked, on a thread of their own.
    fn ask(&mut self) {
        let (tell, asking) = std::sync::mpsc::channel();
        let reading = self.written().and_then(|written| {
            imux_kernel::process::thread(move || {
                let _ = tell.send(written.load());
            })
        });
        match reading {
            Ok(_) => self.asking = Some(asking),
            Err(err) => {
                imux_kernel::complain!("imux fleet: {err}");
                self.looked = Instant::now();
            }
        }
    }

    /// What asking them came to.
    fn answered(&mut self, read: Loaded) {
        self.asking = None;
        if std::mem::take(&mut self.stale) {
            return self.ask();
        }
        match read {
            Ok(read) => {
                self.take(read);
            }
            Err(err) => {
                imux_kernel::complain!("imux fleet: {err}");
                self.looked = Instant::now();
            }
        }
    }

    /// The inventory `read` taken: what its sources could not do.
    fn take(&mut self, (mut fleet, said): (Fleet, Vec<String>)) -> Vec<String> {
        // One being read is older than this one.
        self.asking = None;
        self.stale = false;
        for line in &said {
            imux_kernel::complain!("imux fleet: {line}");
        }
        fleet.imux = self.fleet.imux.take();
        fleet.keep_from(std::mem::take(&mut self.fleet));
        self.fleet = fleet;
        self.wait = if self.fleet.failed.is_empty() {
            SOURCES_AGAIN / 2
        } else {
            (self.wait * 2).min(SOURCES_AGAIN * 16)
        };
        self.looked = Instant::now();
        said
    }

    /// Answers call `method` with `params`.
    fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        use imux_kernel::params::text as given;
        // Changed from another session (whose store holds the database):
        // no `fleet.changed` comes here, its copy does.
        if self.inventory.is_none()
            && let Ok(copy) = crate::read_store_copy()
            && copy != self.copy_seen
        {
            // Seen once it is read: a reading that failed is done again,
            // the inventory before in use until one reads.
            match self.renew() {
                Ok(()) => {
                    self.copy_seen = copy;
                    self.wait_a_little();
                }
                Err(err) => imux_kernel::complain!("imux fleet: the inventory: {err}"),
            }
        }
        let text = |key: &str| given(params, key).map(Option::unwrap_or_default);
        match method {
            "fleet.nodes" => Ok(Value::Array(
                self.fleet
                    .nodes
                    .iter()
                    .map(|(name, node)| {
                        let (via, at) = node.via();
                        json!({ "node": name, "via": via, "at": at, "tags": node.tags })
                    })
                    .collect(),
            )),
            "fleet.open" => {
                let node = text("node")?;
                let command = given(params, "command")?;
                let ssh = self.fleet.reach(&node, command.as_deref(), true)?;
                let pane = self.pane(&ssh, &node, false, false, None)?;
                Ok(json!({ "node": node, "pane": pane }))
            }
            "fleet.attach" => {
                let node = text("node")?;
                let remote = match given(params, "session")? {
                    Some(session) => format!("imux attach -t {}", quote(&session)),
                    None => "imux".to_owned(),
                };
                let mesh = self
                    .fleet
                    .nodes
                    .get(&node)
                    .is_some_and(|node| node.via().0 == "mesh");
                let remote = if mesh {
                    in_a_session(&remote, params["session"].as_str().unwrap_or("0"))
                } else {
                    remote
                };
                let ssh = self.fleet.reach(&node, Some(&remote), true)?;
                let pane = self.pane(&ssh, &format!("{node} imux"), false, false, None)?;
                Ok(json!({ "node": node, "pane": pane }))
            }
            "fleet.run" => {
                let nodes = given(params, "nodes")?.unwrap_or_else(|| "all".to_owned());
                self.run(&nodes, &text("command")?)
            }
            "fleet.result" => {
                let name = text("run")?;
                let run = run_number(&name)
                    .and_then(|number| self.runs.get(&number))
                    .ok_or_else(|| format!("no run {name}"))?;
                Ok(Self::result(&name, run))
            }
            "fleet.reload" => {
                let said = self.reload()?;
                Ok(json!({ "nodes": self.fleet.nodes.len(), "said": said }))
            }
            "command.fleet" => self.command(&text("args")?),
            _ => Err(format!("no method {method}")),
        }
    }

    /// `:fleet run SELECTOR COMMAND…`, `:fleet open NODE`, `:fleet attach
    /// NODE [SESSION]`, `:fleet nodes`.
    fn command(&mut self, line: &str) -> Result<Value, String> {
        // The verb and the selector are words; the rest is the command
        // as typed, its spacing its own (a one-off: it was split and
        // joined again, `printf 'a  b'` reaching the node as `'a b'`).
        let word = |text: &str| -> (String, String) {
            let text = text.trim_start();
            let end = text.find(char::is_whitespace).unwrap_or(text.len());
            (text[..end].to_owned(), text[end..].trim_start().to_owned())
        };
        let (verb, after) = word(line);
        // The selector (or node) as `split_selector` tells it: `web1,
        // db1` one selector, `"my host"` one name.
        let (first, rest) = crate::split_selector(&after);
        let rest = rest.trim_end();
        match verb.as_str() {
            "run" => {
                let started = self.run(first, rest)?;
                Ok(Value::from(format!(
                    "{}: {} on {} nodes",
                    started["run"].as_str().unwrap_or_default(),
                    rest,
                    started["panes"].as_object().map_or(0, serde_json::Map::len)
                )))
            }
            "open" => self
                .call("fleet.open", &json!({ "node": crate::unquoted(first) }))
                .map(|_| Value::Null),
            "attach" => self
                .call(
                    "fleet.attach",
                    &json!({ "node": crate::unquoted(first), "session": rest.split_whitespace().next() }),
                )
                .map(|_| Value::Null),
            "nodes" => Ok(Value::from(
                self.fleet
                    .nodes
                    .iter()
                    .map(|(name, node)| format!("{name} [{}]", node.tags.join(",")))
                    .collect::<Vec<_>>()
                    .join("  "),
            )),
            _ => Ok(Value::from(
                "fleet run SELECTOR COMMAND | open NODE | attach NODE [SESSION] | nodes",
            )),
        }
    }

    /// A pane's program ended: its node's exit code (or the signal that
    /// killed it) kept; a run all of whose nodes ended is told of.
    fn exited(&mut self, pane: u32, code: Option<u32>, signal: Option<&str>) {
        let mut finished = Vec::new();
        for (number, run) in &mut self.runs {
            for (node_pane, part) in run.nodes.values_mut() {
                if *node_pane == pane && *part == Part::Running {
                    *part = Part::Ended(code, signal.map(str::to_owned));
                }
            }
            if !run.told && run.nodes.values().all(|(_, part)| *part != Part::Running) {
                run.told = true;
                run.ended = Some(Instant::now());
                finished.push(*number);
            }
        }
        for number in finished {
            if let Some(run) = self.runs.get(&number) {
                let result = Self::result(&run_name(number), run);
                let (level, text) = run.outcome();
                let _ = self.session.publish("fleet.run.done", result);
                let _ = self
                    .session
                    .call("notice.send", json!({ "level": level, "text": text }));
            }
        }
    }

    /// Serves calls and hears panes end until the session ends.
    fn serve(&mut self) -> Result<(), String> {
        let methods = [
            "fleet.nodes",
            "fleet.open",
            "fleet.attach",
            "fleet.run",
            "fleet.result",
            "fleet.reload",
            "command.fleet",
        ];
        // Reading the fleet a viewer may; acting on it needs an operator.
        self.session.send(&ToKernel::Provide {
            methods: methods.iter().map(|&method| method.to_owned()).collect(),
            roles: ["fleet.nodes", "fleet.result"]
                .into_iter()
                .map(|method| (method.to_owned(), imux_kernel::Role::Viewer))
                .collect(),
        })?;
        self.session.call(
            "command.register",
            json!({ "name": "fleet", "help": "the fleet: run SELECTOR COMMAND | open NODE | attach NODE | nodes" }),
        )?;
        self.wait_a_little();
        while !crate::ENDING.load(Ordering::Relaxed) {
            self.ask_again();
            match self.session.next(Duration::from_secs(1)) {
                Some(FromKernel::Call {
                    id, method, params, ..
                }) => {
                    let result = self.call(&method, &params);
                    self.session.send(&ToKernel::Reply { id, result })?;
                }
                // A node's pane closed before its program ended (killed,
                // closed by hand): that node ended, its code unknown, so
                // the run still finishes.
                // The store's inventory changed: read again.
                Some(FromKernel::Event { topic, .. }) if topic == "fleet.changed" => {
                    match self.renew() {
                        Ok(()) => self.wait_a_little(),
                        Err(err) => imux_kernel::complain!("imux fleet: {err}"),
                    }
                }
                Some(FromKernel::Event { topic, data }) if topic == "pane.closed" => {
                    if let Some(pane) = data["pane"]
                        .as_u64()
                        .and_then(|pane| u32::try_from(pane).ok())
                    {
                        self.exited(pane, None, None);
                    }
                }
                // Renamed: gates are opened by the new name. Heard, this goes
                // on with its runs, never started again.
                Some(FromKernel::Event { topic, data }) if topic == RENAMED => {
                    if let Some(name) = data["name"].as_str().filter(|name| !name.is_empty()) {
                        self.streams = imux_kernel::stream::Streams::new(&self.imux, Some(name));
                    }
                }
                Some(FromKernel::Event { topic, data }) if topic == "pane.exited" => {
                    if let Some(pane) = data["pane"]
                        .as_u64()
                        .and_then(|pane| u32::try_from(pane).ok())
                    {
                        let code = data["code"]
                            .as_u64()
                            .and_then(|code| u32::try_from(code).ok());
                        // Killed by a signal, when the session says so.
                        let signal = data["signal"].as_str();
                        self.exited(pane, code, signal);
                    }
                }
                Some(_) => {}
                None => {
                    if self.session.gone() {
                        return Err("the session ended".to_owned());
                    }
                }
            }
        }
        Ok(())
    }
}

/// `imux fleet ARGS` (`args` its words, the first the program's name).
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = Cli::parse_from(args);
    let run = || -> Result<(), String> {
        let target = cli.session.clone();
        if let Some(asked) = &cli.change {
            if cli.inventory.is_some() {
                return Err("--inventory is read by the fleet itself: \
                     a change is made to the store's inventory"
                    .to_owned());
            }
            return change(&imux_program(cli.imux.clone()), target.as_deref(), asked);
        }
        let session = Session::join(
            &imux_program(cli.imux.clone()),
            target.as_deref(),
            "fleet",
            &["pane.exited", "pane.closed", "fleet.changed", RENAMED],
        )?;
        let streams =
            imux_kernel::stream::Streams::new(&imux_program(cli.imux.clone()), target.as_deref());
        let mut extension = Extension {
            session,
            fleet: Fleet {
                imux: Some(imux_program(cli.imux.clone()).display().to_string()),
                ..Fleet::default()
            },
            inventory: cli.inventory.clone(),
            copy_seen: crate::read_store_copy().ok().flatten(),
            runs: BTreeMap::new(),
            streams,
            imux: imux_program(cli.imux.clone()),
            looked: Instant::now(),
            wait: SOURCES_AGAIN / 2,
            asking: None,
            stale: false,
        };
        #[cfg(unix)]
        signal_hook::flag::register(signal_hook::consts::SIGTERM, crate::ENDING.clone())
            .map_err(|err| format!("SIGTERM: {err}"))?;
        extension.renew()?;
        let served = extension.serve();
        // A source being asked is stopped, or its program would outlive this.
        crate::ENDING.store(true, Ordering::Relaxed);
        if let Some(asking) = extension.asking.take() {
            let _ = asking.recv_timeout(crate::SOURCE_WAIT + Duration::from_secs(2));
        }
        served
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            imux_kernel::complain!("imux fleet: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runs_name_is_when_it_began_and_never_repeats() {
        let first = next_run(None);
        // Begun after a restart: named by the time, not counted from one.
        assert!(first > 1_700_000_000_000, "{first}");
        assert_eq!(run_number(&run_name(first)), Some(first));
        // Two within a millisecond: still two names.
        let second = next_run(Some(first));
        assert!(second > first);
        let ahead = next_run(Some(u64::MAX - 1));
        assert_eq!(ahead, u64::MAX);
        assert_eq!(run_number("run1"), None);
    }

    #[test]
    #[cfg(unix)]
    fn a_mesh_node_s_pane_attaches_to_any_session_but_its_own() {
        let ran = |own: &str| {
            let line = in_a_session("sh -c 'echo \"nested in ${IMUX:-none}\"'", "work");
            let out = std::process::Command::new("sh")
                .args(["-c", &line])
                .env("IMUX", "/run/imux/0.sock")
                .env("IMUX_SESSION", own)
                .stdin(std::process::Stdio::null())
                .output();
            out.map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
                .unwrap_or_default()
        };
        assert_eq!(ran("0"), "nested in none\n");
        assert!(ran("work").contains("that very session"), "{}", ran("work"));
    }

    #[test]
    fn a_node_killed_by_a_signal_is_said_killed_not_given_a_code() {
        let run = Run {
            command: "deploy".to_owned(),
            nodes: [
                (
                    "a".to_owned(),
                    (2, Part::Ended(Some(1), Some("Killed".to_owned()))),
                ),
                ("b".to_owned(), (3, Part::Ended(Some(1), None))),
                ("c".to_owned(), (4, Part::Ended(Some(0), None))),
            ]
            .into(),
            started: Instant::now(),
            ended: None,
            told: false,
        };
        let result = Extension::result("run-1", &run);
        assert_eq!(result["nodes"]["a"]["state"], "killed");
        assert_eq!(result["nodes"]["a"]["signal"], "Killed");
        assert_eq!(result["nodes"]["a"]["exit_code"], Value::Null);
        assert_eq!(result["nodes"]["b"]["state"], "failed");
        assert_eq!(result["nodes"]["b"]["exit_code"], 1);
        assert_eq!(result["nodes"]["c"]["state"], "ok");
    }

    #[test]
    fn a_runs_notice_names_the_nodes_that_failed_and_how() {
        let run = |command: &str, parts: Vec<(String, Part)>| Run {
            command: command.to_owned(),
            nodes: parts
                .into_iter()
                .map(|(node, part)| (node, (2, part)))
                .collect(),
            started: Instant::now(),
            ended: Some(Instant::now()),
            told: true,
        };
        let ended = |code, signal: Option<&str>| Part::Ended(code, signal.map(str::to_owned));
        let all_well = run("uptime", vec![("a".to_owned(), ended(Some(0), None))]);
        assert_eq!(
            all_well.outcome(),
            ("info", "fleet run uptime: 1/1 ok".to_owned())
        );
        let some = run(
            "uptime",
            vec![
                ("a".to_owned(), ended(Some(0), None)),
                ("b".to_owned(), ended(Some(3), None)),
                ("c".to_owned(), ended(Some(137), Some("Killed"))),
                ("d".to_owned(), ended(None, None)),
            ],
        );
        assert_eq!(
            some.outcome(),
            (
                "warn",
                "fleet run uptime: 1/4 ok, failed: b (exit 3), c (killed: Killed), d (closed)"
                    .to_owned()
            )
        );
        // Many failed, of a long command: the first few named, the
        // command cut.
        let many = run(
            &"é".repeat(200),
            (0..9)
                .map(|n| (format!("n{n}"), ended(Some(1), None)))
                .collect(),
        );
        let (_, text) = many.outcome();
        assert!(text.contains("é…: 0/9 ok"), "{text}");
        assert!(text.ends_with("n4 (exit 1) and 4 more"), "{text}");
    }

    #[test]
    fn a_finished_runs_seconds_stop_at_its_end() {
        let started = Instant::now()
            .checked_sub(Duration::from_secs(9))
            .unwrap_or_else(Instant::now);
        let mut run = Run {
            command: "uptime".to_owned(),
            nodes: [("a".to_owned(), (2, Part::Ended(Some(0), None)))].into(),
            started,
            ended: Some(started + Duration::from_secs(2)),
            told: true,
        };
        assert_eq!(Extension::result("run-1", &run)["seconds"], 2);
        // Still running: counted to now.
        run.ended = None;
        assert!(run.seconds() >= 9, "{}", run.seconds());
    }
}
