//! `imux-mesh`: a node of the mesh, as an extension of its session
//! (manifest `role = "admin"`: it calls the session's methods for its
//! peers, each call made with the peer's role, so the session refuses
//! what the peer may not do).
//!
//! It provides `mesh.peers` (this node's ID, where it listens, its
//! peers) and `mesh.call {node, method, params}` (a method of another
//! node, with at most the caller's role). `imux-mesh id` prints this
//! machine's peer ID, the key made when there is none.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};

mod pki;
mod remote;
mod tree;
use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, Role, ToKernel};
use imux_mesh::{Ask, Audit, Config, Here, Local, Node, config};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// A node of the imux mesh: sessions on many machines, over libp2p
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// The session [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target")]
    session: Option<String>,
    /// The mesh's configuration [default: ~/.config/imux/mesh.toml]
    #[arg(long)]
    config: Option<PathBuf>,
    /// The node's key [default: `$XDG_STATE_HOME/imux/mesh/key`]
    #[arg(long)]
    key: Option<PathBuf>,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print this node's peer ID (its key made when there is none), to
    /// put in other nodes' allow lists
    Id,
    /// The fleet's CA: made, and signing certificates (docs/pki.md)
    Ca {
        #[command(subcommand)]
        what: pki::Ca,
        /// The CA's folder [default: `$XDG_STATE_HOME/imux/mesh/ca`]
        #[arg(long, global = true)]
        dir: Option<PathBuf>,
        #[command(flatten)]
        token: pki::TokenArgs,
    },
    /// A person's keys: made, shown
    Key {
        #[command(subcommand)]
        what: pki::Keys,
        #[command(flatten)]
        token: pki::TokenArgs,
    },
    /// A session certificate for this machine's key, signed by a
    /// person's: their rights here for some hours (docs/pki.md)
    Login {
        #[command(flatten)]
        how: pki::LoginHow,
        #[command(flatten)]
        token: pki::TokenArgs,
    },
    /// Certificates: shown
    Cert {
        #[command(subcommand)]
        what: pki::Certs,
    },
    /// Print a new private network key (swarm.key): every node of the
    /// network names the same one (`pnet = "PATH"`); keep it secret
    PnetKey,
    /// Connect stdin and stdout to a pane's stream on another node:
    /// `output` (what its program writes), `events`, or `input` (an
    /// operator's: stdin typed into it)
    Stream {
        /// The node: a peer's name in mesh.toml
        node: String,
        /// The stream
        #[arg(default_value = "output", value_parser = ["output", "events", "input", "gate"])]
        kind: String,
        /// The pane, by number [default: the focused one]
        #[arg(short = 'p', long)]
        pane: Option<u64>,
    },
    /// Connect stdin and stdout to a channel on another node: a stream of
    /// its own, JSON lines both ways (`{"topic": …, "data": …}`): what is
    /// published there under the topics comes out; each line in is
    /// published there, as far as that node lets this one publish
    Channel {
        /// The node: a peer's name in mesh.toml
        node: String,
        /// The topics (`crew.*`)
        #[arg(required = true)]
        topics: Vec<String>,
    },
    /// Run a command on another node, as ssh runs one: in a pane of its
    /// own there, its output here, its exit code this one's
    Run {
        /// The node: a peer's name in mesh.toml
        node: String,
        /// Stdin to it too, the terminal raw meanwhile
        #[arg(short, long)]
        tty: bool,
        /// The folder to run it in, there
        #[arg(long)]
        cwd: Option<String>,
        /// The command
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

fn key_path(cli: &Cli) -> Result<PathBuf, String> {
    cli.key
        .clone()
        .or_else(|| config::state_dir().map(|dir| dir.join("key")))
        .ok_or_else(|| "neither XDG_STATE_HOME nor HOME is set".to_owned())
}

/// A `mesh.call` answered: its number, the answer.
type Answered = (u64, Result<Value, String>);

/// The session's side: its calls served, the node's calls made.
struct Extension {
    session: Session,
    /// The node, when the mesh is configured.
    node: Option<mpsc::Sender<Ask>>,
    /// Why it is off, when it is.
    off: String,
    id: String,
    runtime: tokio::runtime::Runtime,
    answers: (std_mpsc::Sender<Answered>, std_mpsc::Receiver<Answered>),
    /// When the bar last said a peer typed: cleared a while after.
    typed: Option<Instant>,
    /// When the bar last showed a message from the mesh.
    said: Option<Instant>,
    /// The configuration's place, read again by `mesh.reload`.
    path: PathBuf,
    /// This session's events sent to the mesh.
    share: Vec<String>,
    /// The imux program, for the tree's pane.
    imux: PathBuf,
    /// The tree (`:mesh`), when it is open.
    tree: Option<tree::Tree>,
    /// Nodes' panes, as they answer, for the tree.
    fetched: (std_mpsc::Sender<Fetched>, std_mpsc::Receiver<Fetched>),
    /// Peers' calls sent to the session and not yet answered, by id: the
    /// method, where its answer goes, when it was sent. Answered as their
    /// replies come, so one slow method holds up no other call.
    asked: HashMap<u64, (String, oneshot::Sender<imux_mesh::Answer>, Instant)>,
    /// The channels kept open to peers, by peer: one each, started for
    /// every peer the configuration names channels of, at the start and
    /// at each reload; each ends when its peer has none.
    kept: HashMap<String, tokio::task::JoinHandle<()>>,
}

/// A node's panes, as it answered: for the tree.
type Fetched = (String, Result<Value, String>);

/// How long the bar says a peer typed.
const TYPED_SHOWN: Duration = Duration::from_secs(10);
/// How long the bar shows a message from the mesh.
const SAID_SHOWN: Duration = Duration::from_secs(30);

/// The methods it provides, and the role each needs of its caller.
const METHODS: [(&str, Role); 8] = [
    ("mesh.revocations", Role::Admin),
    ("command.mesh", Role::Viewer),
    ("mesh.peers", Role::Viewer),
    ("mesh.call", Role::Viewer),
    ("mesh.publish", Role::Operator),
    ("mesh.say", Role::Operator),
    ("mesh.revoke", Role::Admin),
    ("mesh.reload", Role::Admin),
];

impl Extension {
    /// Asks the node, and waits for its answer.
    fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> Ask) -> Result<T, String> {
        let Some(node) = &self.node else {
            return Err(format!("the mesh is off: {}", self.off));
        };
        let (reply, answer) = oneshot::channel();
        node.try_send(make(reply))
            .map_err(|_| "the node is busy or stopped".to_owned())?;
        self.runtime
            .block_on(answer)
            .map_err(|_| "the node stopped".to_owned())
    }

    /// `:mesh`: the tree, opened (or focused) and drawn.
    fn show_tree(&mut self) -> Result<(), String> {
        if let Some(tree) = &self.tree {
            let pane = tree.pane;
            return self
                .session
                .call("pane.focus", json!({ "pane": pane }))
                .map(|_| ());
        }
        let opened = self
            .session
            .call("pane.open", json!({ "kind": "feed", "name": "mesh" }))?;
        let pane = opened["pane"]
            .as_u64()
            .ok_or("pane.open answered no pane")?;
        self.tree = Some(tree::Tree::new(&self.imux, &self.session.name, pane)?);
        self.draw_tree()
    }

    /// The tree drawn again, at its pane's size.
    fn draw_tree(&mut self) -> Result<(), String> {
        let Some(pane) = self.tree.as_ref().map(|tree| tree.pane) else {
            return Ok(());
        };
        let peers = self
            .ask(|reply| Ask::Peers { reply })
            .unwrap_or_else(|_| json!({ "id": null, "peers": [] }));
        let listed = self.session.call("pane.list", json!({}))?;
        let status = listed
            .as_array()
            .and_then(|panes| panes.iter().find(|listed| listed["pane"] == pane))
            .map(|listed| listed["status"].clone())
            .unwrap_or_default();
        let size =
            |key: &str, or: u64| usize::try_from(status[key].as_u64().unwrap_or(or)).unwrap_or(80);
        let (rows, cols) = (size("rows", 24), size("cols", 80));
        match &mut self.tree {
            Some(tree) => tree.draw(&peers, rows, cols),
            None => Ok(()),
        }
    }

    /// Asks `node` for its panes, for the tree.
    fn fetch(&self, node: String) {
        let Some(asks) = self.node.clone() else {
            return;
        };
        let fetched = self.fetched.0.clone();
        self.runtime.spawn(async move {
            let (reply, answer) = oneshot::channel();
            let ask = Ask::Call {
                node: node.clone(),
                method: "pane.list".to_owned(),
                params: json!({}),
                role: None,
                reply,
            };
            let result = match asks.send(ask).await {
                Ok(()) => answer
                    .await
                    .unwrap_or_else(|_| Err("the node stopped".to_owned())),
                Err(_) => Err("the node stopped".to_owned()),
            };
            let _ = fetched.send((node, result));
        });
    }

    /// A key pressed in the tree's pane.
    fn tree_key(&mut self, key: &str) -> Result<(), String> {
        let Some(action) = self.tree.as_mut().and_then(|tree| tree.key(key)) else {
            return Ok(());
        };
        match action {
            tree::Action::Draw => {}
            tree::Action::Fetch(node) => self.fetch(node),
            tree::Action::Again => {
                for node in self
                    .tree
                    .as_ref()
                    .map(tree::Tree::open_nodes)
                    .unwrap_or_default()
                {
                    self.fetch(node);
                }
            }
            tree::Action::Watch(node, pane) => {
                // Handed to the session to run: a path, not this
                // process's /proc/self/exe.
                let me = imux_kernel::process::program_path()?;
                self.session.call(
                    "pane.open",
                    json!({
                        "command": [me, "stream", node, "-p", pane.to_string()],
                        "name": format!("{node}:{pane}"),
                    }),
                )?;
            }
            tree::Action::Close => {
                if let Some(tree) = self.tree.take() {
                    let _ = self
                        .session
                        .call("pane.close", json!({ "pane": tree.pane }));
                }
                return Ok(());
            }
        }
        self.draw_tree()
    }

    /// `mesh.reload`: mesh.toml read again; the topics shared follow it.
    fn reload(&mut self) -> Result<Value, String> {
        let config = Config::load(&self.path)?.ok_or_else(|| {
            format!(
                "no {}: to stop the mesh, stop imux-mesh",
                self.path.display()
            )
        })?;
        let (before, after) = (std::mem::take(&mut self.share), config.share.clone());
        let gone: Vec<String> = before
            .iter()
            .filter(|topic| !after.contains(topic))
            .cloned()
            .collect();
        if !gone.is_empty() {
            self.session.send(&ToKernel::Unsubscribe { topics: gone })?;
        }
        self.session.send(&ToKernel::Subscribe {
            topics: after.clone(),
        })?;
        self.share = after;
        let changed = self.ask(|reply| Ask::Reload {
            config: Box::new(config),
            reply,
        })?;
        // The reload is made: a busy node here is said, not a failed reload
        // (the next reload starts the channels left).
        if let Err(err) = self.keep_channels() {
            eprintln!("imux-mesh: the channels kept: {err}");
        }
        Ok(changed)
    }

    /// A channel kept open to every peer the node names channels of now
    /// and none is kept to yet: those kept already take their peer's new
    /// grant at their next link (a changed peer is disconnected), and end
    /// when it has none.
    fn keep_channels(&mut self) -> Result<(), String> {
        if self.node.is_none() {
            return Ok(());
        }
        let bridged = self.ask(|reply| Ask::Channels { reply })?;
        self.kept.retain(|_, kept| !kept.is_finished());
        for peer in bridged.into_keys() {
            if self.kept.contains_key(&peer) {
                continue;
            }
            let Some(asks) = self.node.clone() else {
                break;
            };
            let task = keep_channel(
                asks,
                self.imux.clone(),
                self.session.name.clone(),
                peer.clone(),
            );
            self.kept.insert(peer, self.runtime.spawn(task));
        }
        Ok(())
    }

    fn call(&mut self, id: u64, method: &str, params: &Value, role: Role) -> Result<(), String> {
        if let Some((_, needs)) = METHODS.iter().find(|(name, _)| *name == method)
            && role < *needs
        {
            let refused = Err(format!("{method} needs the {} role", needs.name()));
            return self.session.send(&ToKernel::Reply {
                id,
                result: refused,
            });
        }
        // Text at `key`, which the method needs: `usage` when not given.
        let need = |key: &str, usage: &str| {
            imux_kernel::params::text(params, key)?.ok_or_else(|| usage.to_owned())
        };
        let answer = match method {
            "mesh.publish" => need("topic", "mesh.publish takes {topic, data}")
                .and_then(|topic| {
                    self.ask(|reply| Ask::Publish {
                        topic,
                        data: params.get("data").cloned().unwrap_or(Value::Null),
                        reply,
                    })
                })
                .and_then(|published| published.map(|()| json!({}))),
            "mesh.say" => need("text", "mesh.say takes {text}")
                .and_then(|said| {
                    self.ask(|reply| Ask::Publish {
                        topic: "message".to_owned(),
                        data: json!({ "text": said }),
                        reply,
                    })
                })
                .and_then(|published| published.map(|()| json!({}))),
            "mesh.revoke" => need("peer", "mesh.revoke takes {peer, why?}")
                .and_then(|peer| {
                    let why = imux_kernel::params::text(params, "why")?.unwrap_or_default();
                    self.ask(|reply| Ask::Revoke { peer, why, reply })
                })
                .and_then(|revoked| revoked),
            "mesh.reload" => self.reload(),
            "mesh.revocations" => need(
                "text",
                "mesh.revocations takes {text}: imux-mesh ca revoke's list",
            )
            .and_then(|text| self.ask(|reply| Ask::Revocations { text, reply }))
            .and_then(|taken| taken),
            "command.mesh" => self.show_tree().map(|()| json!({})),
            "mesh.peers" => match &self.node {
                Some(node) => {
                    let (reply, answer) = oneshot::channel();
                    match node.try_send(Ask::Peers { reply }) {
                        Ok(()) => self
                            .runtime
                            .block_on(answer)
                            .map_err(|_| "the node stopped".to_owned()),
                        Err(_) => Err("the node is busy or stopped".to_owned()),
                    }
                }
                None => Ok(json!({"id": self.id, "off": self.off, "listening": [], "peers": []})),
            },
            "mesh.call" => return self.remote(id, params, role),
            _ => Err(format!("{method}: not a mesh method")),
        };
        self.session.send(&ToKernel::Reply { id, result: answer })
    }

    /// `mesh.call`: answered when the other node answers.
    fn remote(&mut self, id: u64, params: &Value, role: Role) -> Result<(), String> {
        let Some(node) = &self.node else {
            let off = Err(format!("the mesh is off: {}", self.off));
            return self.session.send(&ToKernel::Reply { id, result: off });
        };
        let text = |key: &str| imux_kernel::params::text(params, key);
        let asked = (|| {
            let (Some(to), Some(method)) = (text("node")?, text("method")?) else {
                return Err("mesh.call takes {node, method, params?, role?}".to_owned());
            };
            let asked = match text("role")? {
                Some(asked) => asked.parse::<Role>()?.min(role),
                None => role,
            };
            Ok((to, method, asked))
        })();
        let (to, method, asked) = match asked {
            Ok(asked) => asked,
            Err(err) => {
                return self.session.send(&ToKernel::Reply {
                    id,
                    result: Err(err),
                });
            }
        };
        let (reply, answer) = oneshot::channel();
        let ask = Ask::Call {
            node: to,
            method,
            params: params.get("params").cloned().unwrap_or_else(|| json!({})),
            role: Some(asked),
            reply,
        };
        let node = node.clone();
        let answers = self.answers.0.clone();
        self.runtime.spawn(async move {
            let result = match node.send(ask).await {
                Ok(()) => answer
                    .await
                    .unwrap_or_else(|_| Err("the node stopped".to_owned())),
                Err(_) => Err("the node stopped".to_owned()),
            };
            let _ = answers.send((id, result));
        });
        Ok(())
    }

    /// What the node asks of the session: peers' calls made with their
    /// roles, audit entries and events published, the bar told.
    fn local(&mut self, asked: Local) -> Result<(), String> {
        match asked {
            Local::Call {
                method,
                params,
                role,
                reply,
            } => match self.session.call_later(&method, params, Some(role)) {
                Ok(id) => {
                    self.asked.insert(id, (method, reply, Instant::now()));
                }
                Err(err) => {
                    let _ = reply.send(Err(err));
                }
            },
            Local::Audited(entry) => self.session.publish("mesh.audit", entry)?,
            Local::Typed { peer, pane } => {
                // A person watching sees who types, and where.
                let text = format!("⌨ {peer} → pane {pane}");
                let _ = self
                    .session
                    .call("bar.set", json!({"segment": "mesh", "text": text}));
                self.typed = Some(Instant::now());
            }
            Local::Event { topic, data } => {
                if topic == "message" {
                    // A message to every node (U6): in the bar.
                    let said: String = data["data"]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect();
                    let from = data["from"].as_str().unwrap_or("?");
                    let text = format!("✉ {from}: {said}");
                    let _ = self
                        .session
                        .call("bar.set", json!({"segment": "mesh-message", "text": text}));
                    self.said = Some(Instant::now());
                }
                self.session.publish(&format!("mesh.event.{topic}"), data)?;
            }
        }
        Ok(())
    }

    fn serve(&mut self, mut local: mpsc::Receiver<Local>) -> Result<(), String> {
        self.session.send(&ToKernel::Provide {
            methods: METHODS.iter().map(|(name, _)| (*name).to_owned()).collect(),
            roles: METHODS
                .iter()
                .map(|(name, role)| ((*name).to_owned(), *role))
                .collect(),
        })?;
        self.session.call(
            "command.register",
            json!({ "name": "mesh", "help": "the mesh as a tree: its nodes, their panes" }),
        )?;
        if let Err(err) = self.keep_channels() {
            eprintln!("imux-mesh: the channels kept: {err}");
        }
        loop {
            // Peers' calls, made of the session with their roles.
            while let Ok(asked) = local.try_recv() {
                self.local(asked)?;
            }
            if self.said.is_some_and(|at| at.elapsed() >= SAID_SHOWN) {
                let _ = self
                    .session
                    .call("bar.set", json!({"segment": "mesh-message", "text": ""}));
                self.said = None;
            }
            if self.typed.is_some_and(|at| at.elapsed() >= TYPED_SHOWN) {
                let _ = self
                    .session
                    .call("bar.set", json!({"segment": "mesh", "text": ""}));
                self.typed = None;
            }
            // A peer's call the session never answered.
            let late: Vec<u64> = self
                .asked
                .iter()
                .filter(|(_, (_, _, at))| at.elapsed() >= imux_kernel::client::CALL)
                .map(|(id, _)| *id)
                .collect();
            for id in late {
                if let Some((method, reply, _)) = self.asked.remove(&id) {
                    let _ = reply.send(Err(format!("{method}: the session did not answer")));
                }
            }
            while let Ok((id, result)) = self.answers.1.try_recv() {
                self.session.send(&ToKernel::Reply { id, result })?;
            }
            let mut redraw = false;
            while let Ok((node, panes)) = self.fetched.1.try_recv() {
                if let Some(tree) = &mut self.tree {
                    tree.panes.insert(node, panes);
                    redraw = true;
                }
            }
            if redraw {
                self.draw_tree()?;
            }
            match self.session.next(Duration::from_millis(20)) {
                Some(FromKernel::Call {
                    id,
                    method,
                    params,
                    role,
                }) => self.call(id, &method, &params, role)?,
                Some(FromKernel::Reply { id, result }) => {
                    if let Some((method, reply, _)) = self.asked.remove(&id) {
                        let _ = reply.send(result.map_err(|err| format!("{method}: {err}")));
                    }
                }
                Some(FromKernel::Event { topic, data }) if topic == "pane.closed" => {
                    if let (Some(node), Some(pane)) = (&self.node, data["pane"].as_u64()) {
                        let _ = node.try_send(Ask::Closed { pane });
                    }
                    if self
                        .tree
                        .as_ref()
                        .is_some_and(|tree| data["pane"] == tree.pane)
                    {
                        self.tree = None;
                    }
                }
                Some(FromKernel::Event { topic, data })
                    if topic == "pane.key"
                        && self
                            .tree
                            .as_ref()
                            .is_some_and(|tree| data["pane"] == tree.pane) =>
                {
                    self.tree_key(data["key"].as_str().unwrap_or_default())?;
                }
                Some(FromKernel::Event { topic, data }) if self.share.contains(&topic) => {
                    // This session's event, to the mesh.
                    if let Some(node) = &self.node {
                        let (reply, _) = oneshot::channel();
                        let _ = node.try_send(Ask::Publish { topic, data, reply });
                    }
                }
                None if self.session.gone() => return Err("the session ended".to_owned()),
                _ => {}
            }
        }
    }
}

fn run(cli: &Cli) -> Result<(), String> {
    match &cli.command {
        Some(Command::PnetKey) => {
            print!("{}", config::new_pnet_key());
            return Ok(());
        }
        Some(Command::Ca { what, dir, token }) => {
            println!("{}", pki::ca(what, &pki::ca_dir(dir.as_deref())?, token)?);
            return Ok(());
        }
        Some(Command::Cert { what }) => {
            println!("{}", pki::certs(what)?);
            return Ok(());
        }
        Some(Command::Key { what, token }) => {
            println!("{}", pki::keys(what, token)?);
            return Ok(());
        }
        Some(Command::Login { how, token }) => {
            println!(
                "{}",
                pki::login(how, token, &config::key(&key_path(cli)?)?)?
            );
            return Ok(());
        }
        _ => {}
    }
    let key = config::key(&key_path(cli)?)?;
    let id = key.public().to_peer_id().to_string();
    if matches!(cli.command, Some(Command::Id)) {
        println!("{id}");
        return Ok(());
    }
    let path = config_path(cli.config.clone())?;
    match &cli.command {
        Some(Command::Stream { node, kind, pane }) => {
            return remote::stream(key, &path, node, kind, *pane);
        }
        Some(Command::Channel { node, topics }) => {
            return remote::channel(key, &path, node, topics);
        }
        _ => {}
    }
    extension(cli, key, id, path)
}

/// The mesh's configuration: the one `given`, which must be there, else
/// the usual one (its absence the mesh off).
fn config_path(given: Option<PathBuf>) -> Result<PathBuf, String> {
    match given {
        Some(path) if !path.exists() => Err(format!("{}: no such file", path.display())),
        Some(path) => Ok(path),
        None => config::default_path()
            .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_owned()),
    }
}

/// The node as its session's extension: started with the configuration
/// at `path` (off, saying so, when there is none), answering until the
/// session ends.
fn extension(
    cli: &Cli,
    key: libp2p::identity::Keypair,
    id: String,
    path: PathBuf,
) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let imux = imux_program(cli.imux.clone());
    let target = cli
        .session
        .clone()
        .or_else(|| std::env::var("IMUX_SESSION").ok());
    let config = Config::load(&path)?;
    let share = config
        .as_ref()
        .map(|config| config.share.clone())
        .unwrap_or_default();
    let topics: Vec<&str> = ["pane.closed", "pane.key"]
        .into_iter()
        .chain(share.iter().map(String::as_str))
        .collect();
    let session = Session::join(&imux, target.as_deref(), "mesh", &topics)?;
    let (to_session, local) = mpsc::channel(256);
    let (node, off) = match config {
        Some(config) => {
            let audit = Audit::open(imux_mesh::node::audit_path().as_deref())?;
            let here = Here {
                session: session.name.clone(),
                imux: Some(imux.clone()),
                state: config::state_dir(),
            };
            let started = runtime.block_on(Node::start(config, key, here, to_session, audit))?;
            for addr in &started.listening {
                eprintln!("imux-mesh: {id} listening on {addr}");
            }
            (Some(started.asks), String::new())
        }
        None => (None, format!("no {}", path.display())),
    };
    Extension {
        session,
        node,
        off,
        id,
        runtime,
        answers: std_mpsc::channel(),
        typed: None,
        said: None,
        path,
        share,
        imux,
        tree: None,
        fetched: std_mpsc::channel(),
        asked: HashMap::new(),
        kept: HashMap::new(),
    }
    .serve(local)
}

/// Keeps a channel open to `peer`, bridged to session `session`: opened
/// again, a little later each time, whenever it ends (the peer not up
/// yet, restarted, the link lost, its grant changed). Each link takes
/// the peer's channels and what it may publish here as the node has them
/// now (reloaded, revoked, narrowed); a peer left with no channels ends
/// it.
async fn keep_channel(
    asks: tokio::sync::mpsc::Sender<imux_mesh::Ask>,
    imux: PathBuf,
    session: String,
    peer: String,
) {
    let mut wait = Duration::from_secs(1);
    // The session's side, kept across links: what it publishes while
    // the link is down is sent when it is up again, not lost.
    let mut held: Option<(Vec<String>, imux_mesh::node::Held)> = None;
    loop {
        let (reply, answer) = oneshot::channel();
        if asks.send(Ask::Channels { reply }).await.is_err() {
            return;
        }
        let Ok(mut now) = answer.await else {
            return;
        };
        let Some((topics, publish)) = now.remove(&peer) else {
            eprintln!("imux-mesh: no channels to {peer} now: none kept");
            return;
        };
        let bridged = async {
            // Its topics changed: the session's side heard afresh.
            if held
                .as_ref()
                .is_none_or(|(heard, held)| *heard != topics || held.ended())
            {
                held = Some((
                    topics.clone(),
                    imux_mesh::node::Held::start(&imux, &session, &topics)?,
                ));
            }
            let stream = remote::open_channel(&asks, &peer, &topics).await?;
            eprintln!("imux-mesh: channel {} to {peer} open", topics.join(" "));
            match held.as_mut() {
                Some((_, held)) => imux_mesh::node::bridge(held, stream, &publish).await,
                None => Err("no session side".to_owned()),
            }
        };
        let began = Instant::now();
        if let Err(err) = bridged.await {
            eprintln!("imux-mesh: channel {} to {peer}: {err}", topics.join(" "));
        }
        if asks.is_closed() {
            return;
        }
        // Up a good while: it was the link, not the peer; at once again.
        wait = if began.elapsed() > Duration::from_secs(30) {
            Duration::from_secs(1)
        } else {
            (wait * 2).min(Duration::from_secs(30))
        };
        tokio::time::sleep(wait).await;
    }
}

/// `imux-mesh run`: its command's exit code.
fn run_there(cli: &Cli) -> Result<i32, String> {
    let Some(Command::Run {
        node,
        tty,
        cwd,
        command,
    }) = &cli.command
    else {
        return Ok(0);
    };
    let key = config::key(&key_path(cli)?)?;
    let path = cli
        .config
        .clone()
        .or_else(config::default_path)
        .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_owned())?;
    remote::run(key, &path, node, cwd.as_deref(), *tty, command)
}

fn main() -> ExitCode {
    // Found now, before a rebuild can replace the binary.
    let _ = imux_kernel::process::program_path();
    let cli = Cli::parse();
    if matches!(cli.command, Some(Command::Run { .. })) {
        return match run_there(&cli) {
            Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Err(err) => {
                eprintln!("imux-mesh: {err}");
                ExitCode::from(255)
            }
        };
    }
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("imux-mesh: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configuration_named_that_is_not_there_is_an_error() {
        let missing = PathBuf::from("/nonexistent/imux/mesh.toml");
        assert_eq!(
            config_path(Some(missing)),
            Err("/nonexistent/imux/mesh.toml: no such file".to_owned())
        );
    }
}
