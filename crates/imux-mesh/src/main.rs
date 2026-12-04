//! `imux-mesh`: a node of the mesh, as an extension of its session
//! (manifest `role = "admin"`: it calls the session's methods for its
//! peers, each call made with the peer's role, so the session refuses
//! what the peer may not do).
//!
//! It provides `mesh.peers` (this node's ID, where it listens, its
//! peers) and `mesh.call {node, method, params}` (a method of another
//! node, with at most the caller's role). `imux-mesh id` prints this
//! machine's peer ID, the key made when there is none.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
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
        #[arg(default_value = "output", value_parser = ["output", "events", "input"])]
        kind: String,
        /// The pane, by number [default: the focused one]
        #[arg(short = 'p', long)]
        pane: Option<u64>,
    },
}

/// `imux-mesh stream`: a node of its own for the while, with this
/// machine's key, listening on nothing.
fn stream(
    cli: &Cli,
    path: &Path,
    node: String,
    kind: String,
    pane: Option<u64>,
) -> Result<(), String> {
    use futures::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let key = config::key(&key_path(cli)?)?;
    let mut config =
        Config::load(path)?.ok_or_else(|| format!("the mesh is off: no {}", path.display()))?;
    config.listen.clear();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    runtime.block_on(async {
        let (local, _unused) = mpsc::channel(1);
        let started = Node::start(config, key, Here::default(), local, Audit::open(None)?).await?;
        let (reply, opened) = oneshot::channel();
        let input = kind == "input";
        started
            .asks
            .send(Ask::Open {
                node,
                kind,
                pane,
                reply,
            })
            .await
            .map_err(|_| "the node stopped".to_owned())?;
        let mut stream = opened.await.map_err(|_| "the node stopped".to_owned())??;
        let mut buffer = vec![0; 16 * 1024];
        if input {
            let mut stdin = tokio::io::stdin();
            loop {
                let read = stdin
                    .read(&mut buffer)
                    .await
                    .map_err(|err| err.to_string())?;
                if read == 0 {
                    break;
                }
                stream
                    .write_all(&buffer[..read])
                    .await
                    .map_err(|err| err.to_string())?;
            }
            stream.close().await.map_err(|err| err.to_string())
        } else {
            let mut stdout = tokio::io::stdout();
            loop {
                let read = stream
                    .read(&mut buffer)
                    .await
                    .map_err(|err| err.to_string())?;
                if read == 0 {
                    return Ok(());
                }
                stdout
                    .write_all(&buffer[..read])
                    .await
                    .map_err(|err| err.to_string())?;
                stdout.flush().await.map_err(|err| err.to_string())?;
            }
        }
    })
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
}

/// How long the bar says a peer typed.
const TYPED_SHOWN: Duration = Duration::from_secs(10);
/// How long the bar shows a message from the mesh.
const SAID_SHOWN: Duration = Duration::from_secs(30);

/// The methods it provides, and the role each needs of its caller.
const METHODS: [(&str, Role); 6] = [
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
        self.ask(|reply| Ask::Reload {
            config: Box::new(config),
            reply,
        })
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
        let text = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_owned);
        let answer = match method {
            "mesh.publish" => match text("topic") {
                Some(topic) => self
                    .ask(|reply| Ask::Publish {
                        topic,
                        data: params.get("data").cloned().unwrap_or(Value::Null),
                        reply,
                    })
                    .and_then(|published| published.map(|()| json!({}))),
                None => Err("mesh.publish takes {topic, data}".to_owned()),
            },
            "mesh.say" => match text("text") {
                Some(said) => self
                    .ask(|reply| Ask::Publish {
                        topic: "message".to_owned(),
                        data: json!({ "text": said }),
                        reply,
                    })
                    .and_then(|published| published.map(|()| json!({}))),
                None => Err("mesh.say takes {text}".to_owned()),
            },
            "mesh.revoke" => match text("peer") {
                Some(peer) => self
                    .ask(|reply| Ask::Revoke {
                        peer,
                        why: text("why").unwrap_or_default(),
                        reply,
                    })
                    .and_then(|revoked| revoked),
                None => Err("mesh.revoke takes {peer, why?}".to_owned()),
            },
            "mesh.reload" => self.reload(),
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
        let text = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_owned);
        let (Some(to), Some(method)) = (text("node"), text("method")) else {
            let bad = Err("mesh.call takes {node, method, params?, role?}".to_owned());
            return self.session.send(&ToKernel::Reply { id, result: bad });
        };
        let asked = match text("role").map(|role| role.parse::<Role>()) {
            Some(Err(err)) => {
                return self.session.send(&ToKernel::Reply {
                    id,
                    result: Err(err),
                });
            }
            Some(Ok(asked)) => asked.min(role),
            None => role,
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

    fn serve(&mut self, mut local: mpsc::Receiver<Local>) -> Result<(), String> {
        self.session.send(&ToKernel::Provide {
            methods: METHODS.iter().map(|(name, _)| (*name).to_owned()).collect(),
        })?;
        loop {
            // Peers' calls, made of the session with their roles.
            while let Ok(asked) = local.try_recv() {
                match asked {
                    Local::Call {
                        method,
                        params,
                        role,
                        reply,
                    } => {
                        let _ = reply.send(self.session.call_as(&method, params, Some(role)));
                    }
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
            while let Ok((id, result)) = self.answers.1.try_recv() {
                self.session.send(&ToKernel::Reply { id, result })?;
            }
            match self.session.next(Duration::from_millis(20)) {
                Some(FromKernel::Call {
                    id,
                    method,
                    params,
                    role,
                }) => self.call(id, &method, &params, role)?,
                Some(FromKernel::Event { topic, data }) if topic == "pane.closed" => {
                    if let (Some(node), Some(pane)) = (&self.node, data["pane"].as_u64()) {
                        let _ = node.try_send(Ask::Closed { pane });
                    }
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
    if matches!(cli.command, Some(Command::PnetKey)) {
        print!("{}", config::new_pnet_key());
        return Ok(());
    }
    let key = config::key(&key_path(cli)?)?;
    let id = key.public().to_peer_id().to_string();
    if matches!(cli.command, Some(Command::Id)) {
        println!("{id}");
        return Ok(());
    }
    let path = cli
        .config
        .clone()
        .or_else(config::default_path)
        .ok_or_else(|| "neither XDG_CONFIG_HOME nor HOME is set".to_owned())?;
    if let Some(Command::Stream { node, kind, pane }) = &cli.command {
        return stream(cli, &path, node.clone(), kind.clone(), *pane);
    }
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
    let topics: Vec<&str> = ["pane.closed"]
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
    }
    .serve(local)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("imux-mesh: {err}");
            ExitCode::FAILURE
        }
    }
}
