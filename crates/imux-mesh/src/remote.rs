//! What runs from a shell, as a node of its own for the while (this
//! machine's key, listening on nothing): `imux-mesh stream` and
//! `imux-mesh run`, a command on another node as ssh runs one.

use std::path::Path;
use std::time::Duration;

use futures::{AsyncReadExt as _, AsyncWriteExt as _};
use imux_mesh::{Ask, Audit, Config, Here, Node};
use libp2p::identity::Keypair;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, oneshot};

/// A node of its own, with `key`, for the peers in the configuration at
/// `path`: its runtime, and where to ask it.
pub(crate) fn transient(
    key: Keypair,
    path: &Path,
) -> Result<(tokio::runtime::Runtime, mpsc::Sender<Ask>), String> {
    let mut config =
        Config::load(path)?.ok_or_else(|| format!("the mesh is off: no {}", path.display()))?;
    config.listen.clear();
    config.relay = false;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let started = runtime.block_on(async {
        let (local, _unused) = mpsc::channel(1);
        Node::start(config, key, Here::default(), local, Audit::open(None)?).await
    })?;
    Ok((runtime, started.asks))
}

/// Calls `method` on `node`.
async fn call(
    asks: &mpsc::Sender<Ask>,
    node: &str,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    let ask = Ask::Call {
        node: node.to_owned(),
        method: method.to_owned(),
        params,
        role: None,
        reply,
    };
    asks.send(ask)
        .await
        .map_err(|_| "the node stopped".to_owned())?;
    answer.await.map_err(|_| "the node stopped".to_owned())?
}

/// Opens stream `kind` of pane `pane` on `node`.
pub(crate) async fn open(
    asks: &mpsc::Sender<Ask>,
    node: &str,
    kind: &str,
    pane: Option<u64>,
) -> Result<libp2p::Stream, String> {
    let (reply, opened) = oneshot::channel();
    let ask = Ask::Open {
        node: node.to_owned(),
        kind: kind.to_owned(),
        pane,
        reply,
    };
    asks.send(ask)
        .await
        .map_err(|_| "the node stopped".to_owned())?;
    opened.await.map_err(|_| "the node stopped".to_owned())?
}

/// Opens a channel of `topics` on `node`: a stream of its own.
pub(crate) async fn open_channel(
    asks: &mpsc::Sender<Ask>,
    node: &str,
    topics: &[String],
) -> Result<libp2p::Stream, String> {
    let (reply, opened) = oneshot::channel();
    let ask = Ask::Channel {
        node: node.to_owned(),
        topics: topics.to_vec(),
        reply,
    };
    asks.send(ask)
        .await
        .map_err(|_| "the node stopped".to_owned())?;
    opened.await.map_err(|_| "the node stopped".to_owned())?
}

/// `imux-mesh channel`: stdin and stdout to a channel of `topics` on
/// `node`, as JSON lines (`{"topic", "data"}`), until either ends.
pub(crate) fn channel(
    key: Keypair,
    path: &Path,
    node: &str,
    topics: &[String],
) -> Result<(), String> {
    let (runtime, asks) = transient(key, path)?;
    let done = runtime.block_on(async {
        let stream = open_channel(&asks, node, topics).await?;
        let (mut reader, mut writer) = futures::AsyncReadExt::split(stream);
        let inbound = async {
            let (mut stdin, mut buffer) = (tokio::io::stdin(), vec![0; 16 * 1024]);
            loop {
                let read = stdin
                    .read(&mut buffer)
                    .await
                    .map_err(|err| err.to_string())?;
                if read == 0 {
                    let _ = writer.close().await;
                    return Ok::<(), String>(());
                }
                writer
                    .write_all(&buffer[..read])
                    .await
                    .map_err(|err| err.to_string())?;
                writer.flush().await.map_err(|err| err.to_string())?;
            }
        };
        let outbound = async {
            let (mut stdout, mut buffer) = (tokio::io::stdout(), vec![0; 16 * 1024]);
            loop {
                let read = reader
                    .read(&mut buffer)
                    .await
                    .map_err(|err| err.to_string())?;
                if read == 0 {
                    return Ok::<(), String>(());
                }
                stdout
                    .write_all(&buffer[..read])
                    .await
                    .map_err(|err| err.to_string())?;
                stdout.flush().await.map_err(|err| err.to_string())?;
            }
        };
        // Stdin ended: what is still coming is read to its end.
        tokio::pin!(outbound);
        tokio::select! {
            ended = inbound => { ended?; outbound.await }
            ended = &mut outbound => ended,
        }
    });
    // A read of stdin (a blocking thread) may still wait: not waited for.
    runtime.shutdown_background();
    done
}

/// `imux-mesh stream`: stdin and stdout to stream `kind` of `pane` on
/// `node`.
pub(crate) fn stream(
    key: Keypair,
    path: &Path,
    node: &str,
    kind: &str,
    pane: Option<u64>,
) -> Result<(), String> {
    let (runtime, asks) = transient(key, path)?;
    let done = runtime.block_on(async {
        let mut stream = open(&asks, node, kind, pane).await?;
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
    });
    // A read of stdin (a blocking thread) may still wait: not waited for.
    runtime.shutdown_background();
    done
}

/// Stdin to `stream`, until stdin ends.
async fn copy_in(stream: &mut libp2p::Stream) -> Result<(), String> {
    let (mut stdin, mut buffer) = (tokio::io::stdin(), vec![0; 16 * 1024]);
    loop {
        let read = stdin
            .read(&mut buffer)
            .await
            .map_err(|err| err.to_string())?;
        if read == 0 {
            return Ok(());
        }
        stream
            .write_all(&buffer[..read])
            .await
            .map_err(|err| err.to_string())?;
    }
}

/// `stream` to stdout, until it ends.
async fn copy_out(stream: &mut libp2p::Stream) -> Result<(), String> {
    let (mut stdout, mut buffer) = (tokio::io::stdout(), vec![0; 16 * 1024]);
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

/// `imux-mesh run`: `command` in a pane of its own on `node` (in `cwd`),
/// its output here, stdin to it when `tty` (the terminal raw meanwhile):
/// its exit code.
pub(crate) fn run(
    key: Keypair,
    path: &Path,
    node: &str,
    cwd: Option<&str>,
    tty: bool,
    command: &[String],
) -> Result<i32, String> {
    let (runtime, asks) = transient(key, path)?;
    let done = runtime.block_on(async {
        // Gated: it starts once its output is being read, so none is lost;
        // held: its exit is read before the pane goes.
        let mut params = json!({ "command": command, "gate": true, "hold": true });
        if let Some(cwd) = cwd {
            params["cwd"] = cwd.into();
        }
        // This terminal's size, for a node no client shows (its layout's,
        // when one does).
        if tty && let Ok((cols, rows)) = crossterm::terminal::size() {
            params["size"] = json!([rows, cols]);
        }
        let opened = call(&asks, node, "pane.open", params).await?;
        let pane = opened["pane"]
            .as_u64()
            .ok_or("pane.open answered no pane")?;
        let raw = tty && crossterm::terminal::enable_raw_mode().is_ok();
        let code = drive(&asks, node, pane, tty).await;
        if raw {
            let _ = crossterm::terminal::disable_raw_mode();
        }
        let _ = call(&asks, node, "pane.close", json!({ "pane": pane })).await;
        code
    });
    // A read of stdin (a blocking thread) may still wait: not waited for.
    runtime.shutdown_background();
    done
}

/// Reads pane `pane`'s output to its exit, after opening its gate.
async fn drive(asks: &mpsc::Sender<Ask>, node: &str, pane: u64, tty: bool) -> Result<i32, String> {
    let mut output = open(asks, node, "output", Some(pane)).await?;
    let events = open(asks, node, "events", Some(pane)).await?;
    // Both read there before the program starts: if they never are, an
    // error, not the gate opened on output nobody reads.
    let mut attached = false;
    for _ in 0..100 {
        let streams = call(asks, node, "pane.streams", json!({ "pane": pane })).await?;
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
        let _ = call(asks, node, "pane.close", json!({ "pane": pane })).await;
        return Err(format!(
            "{node}: pane {pane}'s output was not read in time: not started"
        ));
    }
    let mut gate = open(asks, node, "gate", Some(pane)).await?;
    gate.write_all(b"go").await.map_err(|err| err.to_string())?;
    let _ = gate.close().await;
    if tty {
        let mut input = open(asks, node, "input", Some(pane)).await?;
        tokio::spawn(async move {
            let _ = copy_in(&mut input).await;
        });
    }
    // Its exit, from its events; then the pane closed, which ends its
    // output once all of it is here.
    let (exited, code) = oneshot::channel();
    let (asks, node) = (asks.clone(), node.to_owned());
    tokio::spawn(async move {
        let mut events = futures::io::BufReader::new(events);
        let mut line = Vec::new();
        while let Ok(Some(())) = imux_mesh::wire::line(&mut events, &mut line).await {
            let event: Value = serde_json::from_slice(&line).unwrap_or(Value::Null);
            if event["event"] == "exit" {
                let _ = exited.send(event["code"].as_i64().unwrap_or(1));
                tokio::time::sleep(Duration::from_millis(200)).await;
                let _ = call(&asks, &node, "pane.close", json!({ "pane": pane })).await;
                return;
            }
        }
    });
    copy_out(&mut output).await?;
    let code = code
        .await
        .map_err(|_| "the pane closed before its program ended")?;
    Ok(i32::try_from(code).unwrap_or(1))
}
