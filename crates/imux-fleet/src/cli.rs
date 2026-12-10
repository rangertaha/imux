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
use std::time::{Duration, Instant};

use crate::{Fleet, quote};
use clap::Parser;

/// The inventory read, its sources' nodes found; what they could not do
/// told on stderr.
fn load(path: Option<&PathBuf>) -> Result<(Fleet, Vec<String>), String> {
    let (fleet, said) = crate::load(path.map(PathBuf::as_path))?;
    for line in &said {
        eprintln!("imux fleet: {line}");
    }
    Ok((fleet, said))
}
use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, ToKernel};
use serde_json::{Value, json};

/// A fleet of servers in imux panes, over SSH: an extension serving the
/// fleet.* methods.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The session [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target")]
    session: Option<String>,
    /// The inventory [default: `$XDG_CONFIG_HOME/imux/fleet.toml`]
    #[arg(long)]
    inventory: Option<PathBuf>,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

/// How a node's part of a run is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Its command runs.
    Running,
    /// Its command ended: its exit code, when known.
    Ended(Option<u32>),
}

/// A command run across nodes.
struct Run {
    command: String,
    /// Each node's pane, and its exit code once it ended.
    nodes: BTreeMap<String, (u32, Part)>,
    started: Instant,
    told: bool,
}

/// The most runs kept for `fleet.result`.
const MOST_RUNS: usize = 100;

/// Run `number`'s name.
fn run_name(number: u32) -> String {
    format!("run{number}")
}

/// The number of the run named `name`.
fn run_number(name: &str) -> Option<u32> {
    name.strip_prefix("run")?.parse().ok()
}

/// The extension.
struct Extension {
    session: Session,
    fleet: Fleet,
    inventory: Option<PathBuf>,
    /// The runs by number (`run7` is 7): in the order they began, so the
    /// last is the newest, as a name's order (`run10` before `run9`)
    /// would not keep them. At most [`MOST_RUNS`], the oldest let go.
    runs: BTreeMap<u32, Run>,
    next: u32,
}

impl Extension {
    /// Opens a pane running `command`, named `name`, held when `hold`.
    fn pane(&mut self, command: &[String], name: &str, hold: bool) -> Result<u32, String> {
        let opened = self.session.call(
            "pane.open",
            json!({ "command": command, "name": name, "hold": hold }),
        )?;
        opened["pane"]
            .as_u64()
            .and_then(|pane| u32::try_from(pane).ok())
            .ok_or_else(|| "pane.open gave no pane".to_owned())
    }

    /// `fleet.run`: `command` on every node `nodes` selects, a held pane
    /// each, as cards.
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
        self.next += 1;
        let number = self.next;
        let run = run_name(number);
        let mut panes = BTreeMap::new();
        for (at, (name, ssh)) in commands.into_iter().enumerate() {
            let pane = match self.pane(&ssh, &format!("{name}: {command}"), true) {
                Ok(pane) => pane,
                Err(err) => {
                    // The run does not start: what it opened is closed.
                    for (pane, _) in panes.values() {
                        let _ = self.session.call("pane.close", json!({ "pane": pane }));
                    }
                    return Err(err);
                }
            };
            if at == 0 {
                // The run's panes in a deck of their own.
                let _ = self
                    .session
                    .call("command.run", json!({ "line": "split v" }));
                let _ = self
                    .session
                    .call("command.run", json!({ "line": "layout cards" }));
            }
            panes.insert(name.clone(), (pane, Part::Running));
        }
        let shown: BTreeMap<&String, u32> = panes
            .iter()
            .map(|(name, (pane, _))| (name, *pane))
            .collect();
        let answer = json!({ "run": run, "panes": shown });
        while self.runs.len() >= MOST_RUNS {
            self.runs.pop_first();
        }
        self.runs.insert(
            number,
            Run {
                command: command.to_owned(),
                nodes: panes,
                started: Instant::now(),
                told: false,
            },
        );
        self.bar();
        Ok(answer)
    }

    /// A run as `fleet.result` gives it.
    fn result(name: &str, run: &Run) -> Value {
        let nodes: BTreeMap<&String, Value> = run
            .nodes
            .iter()
            .map(|(node, (pane, part))| {
                let (state, code) = match part {
                    Part::Running => ("running", None),
                    Part::Ended(Some(0)) => ("ok", Some(0)),
                    Part::Ended(code) => ("failed", *code),
                };
                (
                    node,
                    json!({ "pane": pane, "state": state, "exit_code": code }),
                )
            })
            .collect();
        json!({
            "run": name,
            "command": run.command,
            "seconds": run.started.elapsed().as_secs(),
            "nodes": nodes,
        })
    }

    /// Answers call `method` with `params`.
    fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        use imux_kernel::params::text as given;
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
                let pane = self.pane(&ssh, &node, false)?;
                Ok(json!({ "node": node, "pane": pane }))
            }
            "fleet.attach" => {
                let node = text("node")?;
                let remote = match given(params, "session")? {
                    Some(session) => format!("imux attach -t {}", quote(&session)),
                    None => "imux".to_owned(),
                };
                let ssh = self.fleet.reach(&node, Some(&remote), true)?;
                let pane = self.pane(&ssh, &format!("{node} imux"), false)?;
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
                let (fleet, said) = load(self.inventory.as_ref())?;
                self.fleet = fleet;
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
        let (first, rest) = word(&after);
        let rest = rest.trim_end();
        match verb.as_str() {
            "run" => {
                let started = self.run(&first, rest)?;
                Ok(Value::from(format!(
                    "{}: {} on {} nodes",
                    started["run"].as_str().unwrap_or_default(),
                    rest,
                    started["panes"].as_object().map_or(0, serde_json::Map::len)
                )))
            }
            "open" => self
                .call("fleet.open", &json!({ "node": first }))
                .map(|_| Value::Null),
            "attach" => self
                .call(
                    "fleet.attach",
                    &json!({ "node": first, "session": rest.split_whitespace().next() }),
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

    /// A pane's program ended: its node's exit code kept; a run all of
    /// whose nodes ended is told of.
    fn exited(&mut self, pane: u32, code: Option<u32>) {
        let mut finished = Vec::new();
        for (number, run) in &mut self.runs {
            for (node_pane, part) in run.nodes.values_mut() {
                if *node_pane == pane && *part == Part::Running {
                    *part = Part::Ended(code);
                }
            }
            if !run.told && run.nodes.values().all(|(_, part)| *part != Part::Running) {
                run.told = true;
                finished.push(*number);
            }
        }
        for number in finished {
            if let Some(run) = self.runs.get(&number) {
                let result = Self::result(&run_name(number), run);
                let _ = self.session.publish("fleet.run.done", result);
            }
        }
        self.bar();
    }

    /// The bar's segment: the last run, how its nodes did.
    fn bar(&mut self) {
        let Some((&number, run)) = self.runs.iter().next_back() else {
            return;
        };
        let ok = run
            .nodes
            .values()
            .filter(|(_, part)| *part == Part::Ended(Some(0)))
            .count();
        let failed = run
            .nodes
            .values()
            .filter(|(_, part)| matches!(part, Part::Ended(code) if *code != Some(0)))
            .count();
        let total = run.nodes.len();
        let text = if ok + failed == total {
            format!(
                "fleet run{number}: {ok}/{total} ok{}",
                if failed > 0 {
                    format!(", {failed} FAILED")
                } else {
                    String::new()
                }
            )
        } else {
            format!("fleet run{number}: {}/{total} done", ok + failed)
        };
        let _ = self
            .session
            .call("bar.set", json!({ "segment": "fleet", "text": text }));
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
        loop {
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
                Some(FromKernel::Event { topic, data }) if topic == "pane.closed" => {
                    if let Some(pane) = data["pane"]
                        .as_u64()
                        .and_then(|pane| u32::try_from(pane).ok())
                    {
                        self.exited(pane, None);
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
                        self.exited(pane, code);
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
    }
}

/// `imux fleet ARGS` (`args` its words, the first the program's name).
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = Cli::parse_from(args);
    let run = || -> Result<(), String> {
        let inventory = cli.inventory.clone().or_else(crate::default_path);
        let (fleet, _) = load(inventory.as_ref())?;
        let target = cli
            .session
            .clone()
            .or_else(|| std::env::var("IMUX_SESSION").ok());
        let session = Session::join(
            &imux_program(cli.imux.clone()),
            target.as_deref(),
            "fleet",
            &["pane.exited", "pane.closed"],
        )?;
        let mut extension = Extension {
            session,
            fleet,
            inventory,
            runs: BTreeMap::new(),
            next: 0,
        };
        extension.serve()
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("imux fleet: {err}");
            ExitCode::FAILURE
        }
    }
}
