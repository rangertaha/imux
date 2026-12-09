//! What runs from a shell: `imux-mesh run`, a command on another node as
//! ssh runs one, `imux-mesh stream` and `imux-mesh channel`. Each reaches
//! the mesh through its session's node, at its door ([`crate::door`]),
//! over the connections that node holds; only when no session's node of
//! this machine's key answers there, as a node of its own for the while
//! (listening on nothing, leaving as it ends).

use imux_kernel::Role;
use std::path::PathBuf;
use std::time::Duration;

use futures::{AsyncReadExt as _, AsyncWriteExt as _};
use imux_mesh::node::OLDER;
use imux_mesh::wire;
use imux_mesh::{Ask, Audit, Config, Here, LEAVE_WAIT, Node};
use libp2p::identity::Keypair;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, oneshot};

/// Bytes both ways: a stream between nodes, or one through a door.
pub(crate) trait Duplex: futures::AsyncRead + futures::AsyncWrite + Send + Unpin {}
impl<T: futures::AsyncRead + futures::AsyncWrite + Send + Unpin> Duplex for T {}

/// A stream opened on another node, however it was reached.
pub(crate) type Pipe = Box<dyn Duplex>;

/// How a shell command reaches the mesh.
pub(crate) struct Reach {
    /// This machine's key.
    pub(crate) key: Keypair,
    /// The mesh's configuration.
    pub(crate) path: PathBuf,
    /// Whether a session's node may be used: not when another key or
    /// configuration is named than the one the sessions' nodes use.
    pub(crate) door: bool,
    /// The session whose node to use (none: any of this key's).
    pub(crate) session: Option<String>,
    /// The imux program: the store asked through it (the configuration,
    /// the doors).
    pub(crate) imux: PathBuf,
}

/// The way to the mesh a shell command took.
pub(crate) enum Link {
    /// A session's node, at its door.
    #[cfg(unix)]
    Door(crate::door::Knock),
    /// A node of its own.
    Own(mpsc::Sender<Ask>),
}

impl Link {
    /// Calls `method` on `node`.
    pub(crate) async fn call(
        &self,
        node: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        self.call_as(node, method, params, None).await
    }

    /// Calls `method` on `node` as a viewer: a look, which changes
    /// nothing there and is counted among its reads, not its acts.
    pub(crate) async fn look(
        &self,
        node: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        self.call_as(node, method, params, Some(Role::Viewer)).await
    }

    async fn call_as(
        &self,
        node: &str,
        method: &str,
        params: Value,
        role: Option<Role>,
    ) -> Result<Value, String> {
        match self {
            #[cfg(unix)]
            Self::Door(knock) => {
                let mut call = json!({ "node": node, "method": method, "params": params });
                if let Some(role) = role {
                    call["role"] = role.name().into();
                }
                knock
                    .ask(&json!({ "call": call }))
                    .await
                    .map(|(answer, _)| answer)
            }
            Self::Own(asks) => ask_call(asks, node, method, params, role).await,
        }
    }

    /// Opens a stream of `kind` on `node` ([`Ask::Open`]).
    pub(crate) async fn open(&self, node: &str, kind: &str, params: Value) -> Result<Pipe, String> {
        match self {
            #[cfg(unix)]
            Self::Door(knock) => {
                let (_, conn) = knock
                    .ask(&json!({ "open": { "node": node, "kind": kind, "params": params } }))
                    .await?;
                Ok(Box::new(
                    tokio_util::compat::TokioAsyncReadCompatExt::compat(conn),
                ))
            }
            Self::Own(asks) => Ok(Box::new(ask_open(asks, node, kind, params).await?)),
        }
    }
}

/// `work` with a way to the mesh: a session's node of this key when one
/// answers at its door, else a node of its own, which leaves as `work`
/// ends (its connections closed, so its peers count them gone at once).
fn linked<T, Work>(reach: Reach, work: impl FnOnce(Link) -> Work) -> Result<T, String>
where
    Work: Future<Output = Result<T, String>>,
{
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let id = reach.key.public().to_peer_id().to_string();
    // The store's word, asked before the runtime (a call through imux).
    let known = if reach.door {
        imux_mesh::stored::doors(&reach.imux, reach.session.as_deref(), &id)
    } else {
        Vec::new()
    };
    let config = if reach.door {
        imux_mesh::stored::command_config(&reach.imux, reach.session.as_deref(), &reach.path)
    } else {
        Config::load(&reach.path)
    };
    let done = runtime.block_on(async {
        #[cfg(unix)]
        if reach.door
            && let Some(knock) = crate::door::find(reach.session.as_deref(), &id, known).await
        {
            return work(Link::Door(knock)).await;
        }
        let config = config?.ok_or_else(|| {
            format!(
                "the mesh is off: none in the store, no {}",
                reach.path.display()
            )
        })?;
        let asks = own(reach.key, config).await?;
        let done = work(Link::Own(asks.clone())).await;
        let (reply, left) = oneshot::channel();
        if asks.send(Ask::Leave { reply }).await.is_ok() {
            let _ = tokio::time::timeout(2 * LEAVE_WAIT, left).await;
        }
        done
    });
    // A read of stdin (a blocking thread) may still wait: not waited for.
    runtime.shutdown_background();
    done
}

/// A node of its own, with `key`, for the peers in the configuration at
/// `path`, listening on nothing.
async fn own(key: Keypair, mut config: Config) -> Result<mpsc::Sender<Ask>, String> {
    config.listen.clear();
    config.relay = false;
    let (local, _unused) = mpsc::channel(1);
    Ok(
        Node::start(config, key, Here::default(), local, Audit::open(None)?)
            .await?
            .asks,
    )
}

/// Calls `method` on `node`, through the node `asks` reaches.
pub(crate) async fn ask_call(
    asks: &mpsc::Sender<Ask>,
    node: &str,
    method: &str,
    params: Value,
    role: Option<Role>,
) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    let ask = Ask::Call {
        node: node.to_owned(),
        method: method.to_owned(),
        params,
        role,
        reply,
    };
    asks.send(ask)
        .await
        .map_err(|_| "the node stopped".to_owned())?;
    answer.await.map_err(|_| "the node stopped".to_owned())?
}

/// Opens a stream of `kind` on `node` ([`Ask::Open`]), through the node
/// `asks` reaches.
pub(crate) async fn ask_open(
    asks: &mpsc::Sender<Ask>,
    node: &str,
    kind: &str,
    params: Value,
) -> Result<libp2p::Stream, String> {
    let (reply, opened) = oneshot::channel();
    let ask = Ask::Open {
        node: node.to_owned(),
        kind: kind.to_owned(),
        params,
        reply,
    };
    asks.send(ask)
        .await
        .map_err(|_| "the node stopped".to_owned())?;
    opened.await.map_err(|_| "the node stopped".to_owned())?
}

/// `imux-mesh channel`: stdin and stdout to a channel of `topics` on
/// `node`, as JSON lines (`{"topic", "data"}`), until either ends.
pub(crate) fn channel(reach: Reach, node: &str, topics: &[String]) -> Result<(), String> {
    linked(reach, |link| async move {
        let stream = link
            .open(node, "channel", json!({ "topics": topics }))
            .await?;
        let (mut reader, mut writer) = futures::AsyncReadExt::split(stream);
        let inbound = async {
            copy_in(&mut writer).await?;
            let _ = writer.close().await;
            Ok::<(), String>(())
        };
        let outbound = copy_out(&mut reader);
        // Stdin ended: what is still coming is read to its end.
        tokio::pin!(outbound);
        tokio::select! {
            ended = inbound => { ended?; outbound.await }
            ended = &mut outbound => ended,
        }
    })
}

/// `imux-mesh stream`: stdin and stdout to stream `kind` of `pane` on
/// `node`.
pub(crate) fn stream(
    reach: Reach,
    node: &str,
    kind: &str,
    pane: Option<u64>,
) -> Result<(), String> {
    linked(reach, |link| async move {
        let mut stream = link.open(node, kind, json!({ "pane": pane })).await?;
        if matches!(kind, "input" | "gate") {
            copy_in(&mut stream).await?;
            stream.close().await.map_err(|err| err.to_string())?;
            // Gone only once the node has closed its side, the pane given
            // all of it: going at once could drop what the connection
            // still held, and the node reads at the peer's typing pace,
            // so no clock bounds the wait. It ends with the stream or its
            // connection however they end (an older node drops it).
            let _ = stream.read(&mut [0; 1]).await;
            Ok(())
        } else {
            copy_out(&mut stream).await
        }
    })
}

/// Stdin to `to`, until stdin ends.
async fn copy_in(to: &mut (impl futures::AsyncWrite + Unpin)) -> Result<(), String> {
    let (mut stdin, mut buffer) = (tokio::io::stdin(), vec![0; 16 * 1024]);
    loop {
        let read = stdin
            .read(&mut buffer)
            .await
            .map_err(|err| err.to_string())?;
        if read == 0 {
            return Ok(());
        }
        to.write_all(&buffer[..read])
            .await
            .map_err(|err| err.to_string())?;
        to.flush().await.map_err(|err| err.to_string())?;
    }
}

/// `from` to stdout, until it ends.
async fn copy_out(from: &mut (impl futures::AsyncRead + Unpin)) -> Result<(), String> {
    let (mut stdout, mut buffer) = (tokio::io::stdout(), vec![0; 16 * 1024]);
    loop {
        let read = from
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

/// `imux-mesh run`: `command` in a pane of its own on `node` (in `cwd`),
/// its output here, stdin to it when `tty` (the terminal raw meanwhile):
/// its exit code. One stream ([`wire::RUN`]), the node doing every step;
/// a step at a time, call by call, on a node too old to take it.
pub(crate) fn run(
    reach: Reach,
    node: &str,
    cwd: Option<&str>,
    tty: bool,
    command: &[String],
) -> Result<i32, String> {
    linked(reach, |link| async move {
        let mut params = json!({ "command": command, "tty": tty });
        if let Some(cwd) = cwd {
            params["cwd"] = cwd.into();
        }
        // This terminal's size, for a node no client shows (its layout's,
        // when one does).
        if tty && let Ok((cols, rows)) = crossterm::terminal::size() {
            params["size"] = json!([rows, cols]);
        }
        let ran = match link.open(node, "run", params.clone()).await {
            Ok(pipe) => Ran::Stream(pipe),
            Err(why) if why.contains(OLDER) => {
                let mut open = params;
                if let Some(open) = open.as_object_mut() {
                    open.remove("tty");
                }
                open["gate"] = true.into();
                open["hold"] = true.into();
                let opened = link.call(node, "pane.open", open).await?;
                Ran::Steps(
                    opened["pane"]
                        .as_u64()
                        .ok_or("pane.open answered no pane")?,
                )
            }
            Err(why) => return Err(why),
        };
        let raw = tty && crossterm::terminal::enable_raw_mode().is_ok();
        let code = match ran {
            Ran::Stream(pipe) => ran_in(node, pipe, tty).await,
            Ran::Steps(pane) => {
                let code = by_steps(&link, node, pane, tty).await;
                let _ = link.call(node, "pane.close", json!({ "pane": pane })).await;
                code
            }
        };
        if raw {
            let _ = crossterm::terminal::disable_raw_mode();
        }
        code
    })
}

/// How a run went on: one stream, or a step at a time on pane `pane`.
enum Ran {
    Stream(Pipe),
    Steps(u64),
}

/// A run's frames from `pipe` to its exit: its output to stdout, stdin
/// to it when `tty`.
async fn ran_in(node: &str, pipe: Pipe, tty: bool) -> Result<i32, String> {
    let (mut from, mut to) = futures::AsyncReadExt::split(pipe);
    // This side stays open while it runs: its end is this one gone,
    // which closes the pane there.
    if tty {
        tokio::spawn(async move {
            let (mut stdin, mut buffer) = (tokio::io::stdin(), vec![0; 16 * 1024]);
            while let Ok(read) = stdin.read(&mut buffer).await {
                if read == 0
                    || wire::send_frame(&mut to, wire::INPUT, &buffer[..read])
                        .await
                        .is_err()
                {
                    break;
                }
            }
            // Stdin ended: this side held open all the same.
            std::future::pending::<()>().await;
        });
    }
    let mut stdout = tokio::io::stdout();
    loop {
        match wire::frame(&mut from)
            .await
            .map_err(|err| format!("{node}: {err}"))?
        {
            Some((wire::OUTPUT, bytes)) => {
                stdout
                    .write_all(&bytes)
                    .await
                    .map_err(|err| err.to_string())?;
                stdout.flush().await.map_err(|err| err.to_string())?;
            }
            Some((wire::EXIT, bytes)) => {
                let exit: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let code = exit["code"]
                    .as_i64()
                    .ok_or("the pane closed before its program ended")?;
                return Ok(i32::try_from(code).unwrap_or(1));
            }
            Some(_) => {}
            None => return Err(format!("{node}: the run ended before its program did")),
        }
    }
}

/// A run a step at a time, for a node that does not take one stream:
/// pane `pane`'s output read to its exit, after opening its gate.
async fn by_steps(link: &Link, node: &str, pane: u64, tty: bool) -> Result<i32, String> {
    let mut output = link.open(node, "output", json!({ "pane": pane })).await?;
    let events = link.open(node, "events", json!({ "pane": pane })).await?;
    // Both read there before the program starts: if they never are, an
    // error, not the gate opened on output nobody reads.
    let mut attached = false;
    for _ in 0..100 {
        let streams = link
            .look(node, "pane.streams", json!({ "pane": pane }))
            .await?;
        let reading = |name: &str| {
            streams["open"].as_array().is_some_and(|open| {
                open.iter().any(|stream| {
                    stream["stream"] == name && stream["readers"].as_u64().unwrap_or(0) > 0
                })
            })
        };
        if reading("output") && reading("events") {
            attached = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !attached {
        return Err(format!(
            "{node}: pane {pane}'s output was not read in time: not started"
        ));
    }
    let mut gate = link.open(node, "gate", json!({ "pane": pane })).await?;
    gate.write_all(b"go").await.map_err(|err| err.to_string())?;
    let _ = gate.close().await;
    if tty {
        let mut input = link.open(node, "input", json!({ "pane": pane })).await?;
        tokio::spawn(async move {
            let _ = copy_in(&mut input).await;
        });
    }
    // Its exit, from its events; the pane closed after it, which ends
    // its output once all of it is here.
    let (exited, code) = oneshot::channel();
    let mut events = futures::io::BufReader::new(events);
    let watched = async move {
        let mut text = Vec::new();
        while let Ok(Some(())) = wire::line(&mut events, &mut text).await {
            let said: Value = serde_json::from_slice(&text).unwrap_or(Value::Null);
            if said["event"] == "exit" {
                let _ = exited.send(said["code"].as_i64().unwrap_or(1));
                tokio::time::sleep(Duration::from_millis(200)).await;
                return;
            }
        }
    };
    let closed = async {
        watched.await;
        let _ = link.call(node, "pane.close", json!({ "pane": pane })).await;
    };
    let (read, ()) = futures::join!(copy_out(&mut output), closed);
    read?;
    let code = code
        .await
        .map_err(|_| "the pane closed before its program ended")?;
    Ok(i32::try_from(code).unwrap_or(1))
}
