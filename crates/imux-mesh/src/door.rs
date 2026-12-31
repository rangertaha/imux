//! A session's node's door: a socket beside the session's (`NAME.mesh`,
//! in the sockets' folder, which only its owner can open), where the
//! machine's shell commands (`imux mesh run`, `stream`, `channel`) reach
//! the mesh over the connections the node holds, not a node of their own
//! each: no handshake a command, and one connection a peer however many
//! run at once.
//!
//! A knock is one JSON line, `{"as": PEER-ID, …}` (the key the command
//! would use: a node of another key turns it away), one of
//!
//! * `"ping": null`: is this the node, and of which configuration's file
//!   (`{"config": PATH, "id": PEER-ID}`); with no `as`, is this the node
//!   that stands in for a key on a token;
//! * `"call": {"node", "method", "params", "role"?}`: a method of a
//!   peer, as `role` (a viewer's calls are reads there);
//! * `"open": {"node", "kind", "params"}`: a stream there ([`Ask::Open`]),
//!
//! answered by one line, `{"Ok": …}` or `{"Err": "why"}`; after an open's
//! `Ok`, the connection carries the stream's bytes, each way, until
//! either side ends.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::Ask;
use crate::stream::Stream;
use futures::AsyncWriteExt as _;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio_util::compat::TokioAsyncReadCompatExt as _;

/// The longest knock or answer.
const MOST_LINE: usize = 1 << 20;

/// How long a door has to answer a ping before the command does without.
const PING_WAIT: Duration = Duration::from_secs(2);

/// Session `session`'s door, in the sockets' folder `dir`.
fn path(dir: &Path, session: &str) -> PathBuf {
    dir.join(format!("{session}.mesh"))
}

/// A line read a byte at a time, so nothing after it (a stream's bytes)
/// is taken with it.
async fn line(conn: &mut UnixStream) -> Result<Value, String> {
    let mut line = Vec::new();
    loop {
        let byte = conn.read_u8().await.map_err(|err| err.to_string())?;
        if byte == b'\n' {
            break;
        }
        if line.len() >= MOST_LINE {
            return Err(format!("a line past {MOST_LINE} bytes"));
        }
        line.push(byte);
    }
    serde_json::from_slice(&line).map_err(|err| err.to_string())
}

/// Writes `value` as a line.
async fn send(conn: &mut UnixStream, value: &Value) -> Result<(), String> {
    let mut line = value.to_string().into_bytes();
    if line.len() > MOST_LINE {
        return Err(format!(
            "too long to ask: {} bytes, past the most ({MOST_LINE})",
            line.len()
        ));
    }
    line.push(b'\n');
    conn.write_all(&line).await.map_err(|err| err.to_string())
}

/// What a door says to a knock for another key's node.
const ANOTHER: &str = "this door is another key's node";

/// A door that answered as this key's node.
pub(crate) struct Knock {
    /// Where it is, and its node's key: none until a node standing in for
    /// a key on a token said its own.
    at: std::sync::Mutex<(PathBuf, Option<String>)>,
    /// The key and the configuration it was looked for by ([`find`]).
    id: Option<String>,
    config: Option<PathBuf>,
}

impl Knock {
    /// Asks `asked` at the door: the answer, and the connection, which
    /// carries an open stream's bytes from here. One no longer there (its
    /// session renamed, its node another since) is looked for again.
    pub(crate) async fn ask(&self, asked: &Value) -> Result<(Value, UnixStream), String> {
        let (path, id) = self.at().clone();
        let why = match ask_at(&path, id.as_deref(), asked).await {
            Err(Unasked::NotIt(why)) => why,
            Err(Unasked::Refused(why)) => return Err(why),
            Ok(answer) => return Ok(answer),
        };
        let doors = imux_kernel::dirs::socket_dir()
            .ok()
            .and_then(|dir| all(&dir))
            .unwrap_or_default();
        let Ok((path, id)) = first(doors, self.id.as_deref(), self.config.as_deref()).await else {
            return Err(why);
        };
        *self.at() = (path.clone(), id.clone());
        match ask_at(&path, id.as_deref(), asked).await {
            Err(Unasked::NotIt(why) | Unasked::Refused(why)) => Err(why),
            Ok(answer) => Ok(answer),
        }
    }

    fn at(&self) -> std::sync::MutexGuard<'_, (PathBuf, Option<String>)> {
        self.at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Why a door did not do what was asked.
enum Unasked {
    /// No door there, or another node's: nothing was asked of it.
    NotIt(String),
    Refused(String),
}

/// Asks `asked` at the door at `path`, of the node of key `id`.
async fn ask_at(
    path: &Path,
    id: Option<&str>,
    asked: &Value,
) -> Result<(Value, UnixStream), Unasked> {
    let mut conn = UnixStream::connect(path)
        .await
        .map_err(|err| Unasked::NotIt(format!("{}: {err}", path.display())))?;
    let mut knock = asked.clone();
    knock["as"] = id.into();
    send(&mut conn, &knock).await.map_err(Unasked::Refused)?;
    let answer = line(&mut conn).await.map_err(Unasked::Refused)?;
    match (answer.get("Ok"), answer.get("Err").map(Value::as_str)) {
        (Some(ok), _) => Ok((ok.clone(), conn)),
        (None, Some(Some(ANOTHER))) => Err(Unasked::NotIt(ANOTHER.to_owned())),
        (None, Some(why)) => Err(Unasked::Refused(why.unwrap_or("refused").to_owned())),
        (None, None) => Err(Unasked::Refused(format!("the door answered {answer}"))),
    }
}

/// Every door in the sockets' folder `dir`.
fn all(dir: &Path) -> Option<Vec<PathBuf>> {
    let mut doors: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "mesh")
        })
        .collect();
    doors.sort();
    Some(doors)
}

/// The first of `doors` whose node is of key `id` and of the file
/// `config`, as [`find`] says, and its node's key; else one of that key
/// and another file, if there was one.
async fn first(
    doors: Vec<PathBuf>,
    id: Option<&str>,
    config: Option<&Path>,
) -> Result<(PathBuf, Option<String>), Option<PathBuf>> {
    let mut twin = None;
    for path in doors {
        let ping = json!({ "ping": null });
        let pinged = tokio::time::timeout(PING_WAIT, ask_at(&path, id, &ping)).await;
        let Ok(Ok((node, _))) = pinged else {
            continue;
        };
        let Some(id) = id.or_else(|| node["id"].as_str()) else {
            continue;
        };
        match config {
            Some(wanted) if node["config"].as_str().map(Path::new) != Some(wanted) => {
                twin = Some(path);
            }
            _ => return Ok((path, Some(id.to_owned()))),
        }
    }
    Err(twin)
}

/// The door of a session's node of key `id` (none: the one standing in for
/// a key on a token, whose own no command can know): those the store knows of
/// (`known`) first, then session `session`'s, else any session's in the
/// sockets' folder; the first to answer. None: the command does without.
///
/// With `config`, only a node of that file will do: one of the same key and
/// another file is said to be there, as a relay tells the two apart no more
/// than their peers do.
pub(crate) async fn find(
    session: Option<&str>,
    id: Option<&str>,
    known: Vec<PathBuf>,
    config: Option<&Path>,
) -> Option<Knock> {
    let config = config.map(whole);
    let dir = imux_kernel::dirs::socket_dir().ok()?;
    let found = match session {
        Some(session) => vec![path(&dir, session)],
        None => all(&dir)?,
    };
    let mut doors = known;
    for path in found {
        if !doors.contains(&path) {
            doors.push(path);
        }
    }
    match first(doors, id, config.as_deref()).await {
        Ok(at) => Some(Knock {
            at: std::sync::Mutex::new(at),
            id: id.map(str::to_owned),
            config,
        }),
        Err(twin) => {
            if let Some(at) = twin {
                imux_kernel::complain!(
                    "imux mesh: a session's node has this key too, and another configuration \
                     ({}): through a relay only one of the two is reached. --key another",
                    at.display()
                );
            }
            None
        }
    }
}

/// `path` as the two ends compare it: from the root, its links followed.
fn whole(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// A session's node's door, open while this is kept: its socket taken
/// away when it is dropped.
pub(crate) struct Door {
    path: PathBuf,
    /// What answers its knocks: ended with it, and the way to its node
    /// it holds with it.
    accepting: tokio::task::JoinHandle<()>,
}

impl Door {
    /// Where it is.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Opens session `session`'s door, on `runtime`, for the node `asks`
    /// reaches, of key `id` and the configuration in `config`; `stands_in`
    /// when `id` is one of this run's, for a key on a token.
    pub(crate) fn open(
        runtime: &tokio::runtime::Runtime,
        session: &str,
        asks: mpsc::Sender<Ask>,
        id: String,
        stands_in: bool,
        config: &Path,
    ) -> Result<Self, String> {
        let config = whole(config);
        let dir =
            imux_kernel::dirs::socket_dir().map_err(|err| format!("the sockets' folder: {err}"))?;
        let path = path(&dir, session);
        // One left by a node that ended without closing it: a session has
        // one node.
        let _ = std::fs::remove_file(&path);
        let listener = {
            let _entered = runtime.enter();
            tokio::net::UnixListener::bind(&path)
                .map_err(|err| format!("{}: {err}", path.display()))?
        };
        let accepting = runtime.spawn(async move {
            loop {
                // One that fails (too many files open) is not the last.
                let Ok((conn, _)) = listener.accept().await else {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    continue;
                };
                tokio::spawn(answer(
                    conn,
                    asks.clone(),
                    id.clone(),
                    stands_in,
                    config.clone(),
                ));
            }
        });
        Ok(Self { path, accepting })
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.accepting.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Answers one knock on `conn`, for the node `asks` reaches, of key `id`
/// (standing in for one on a token when `stands_in`) and the configuration
/// in `config`.
async fn answer(
    mut conn: UnixStream,
    asks: mpsc::Sender<Ask>,
    id: String,
    stands_in: bool,
    config: PathBuf,
) {
    let Ok(knock) = line(&mut conn).await else {
        return;
    };
    let told = |result: Result<Value, String>| match result {
        Ok(value) => json!({ "Ok": value }),
        Err(why) => json!({ "Err": why }),
    };
    let who = stands_in && knock["as"].is_null() && knock.get("ping").is_some();
    if !who && knock["as"].as_str() != Some(id.as_str()) {
        let _ = send(&mut conn, &told(Err(ANOTHER.to_owned()))).await;
        return;
    }
    let text = |value: &Value, name: &str| value[name].as_str().unwrap_or_default().to_owned();
    if knock.get("ping").is_some() {
        let node = json!({ "config": config, "id": id });
        let _ = send(&mut conn, &told(Ok(node))).await;
    } else if let Some(call) = knock.get("call") {
        let params = call.get("params").cloned().unwrap_or_else(|| json!({}));
        let role = match call.get("role").and_then(Value::as_str) {
            Some(role) => role.parse::<imux_kernel::Role>().map(Some),
            None => Ok(None),
        };
        let answer = match role {
            Ok(role) => {
                crate::remote::ask_call(
                    &asks,
                    &text(call, "node"),
                    &text(call, "method"),
                    params,
                    role,
                )
                .await
            }
            Err(why) => Err(why),
        };
        let _ = send(&mut conn, &told(answer)).await;
    } else if let Some(open) = knock.get("open") {
        let params = open.get("params").cloned().unwrap_or_else(|| json!({}));
        match crate::remote::ask_open(&asks, &text(open, "node"), &text(open, "kind"), params).await
        {
            Ok(stream) => {
                if send(&mut conn, &told(Ok(Value::Null))).await.is_ok() {
                    bridge(conn, stream).await;
                }
            }
            Err(why) => {
                let _ = send(&mut conn, &told(Err(why))).await;
            }
        }
    } else {
        let _ = send(&mut conn, &told(Err(format!("no such knock: {knock}")))).await;
    }
}

/// The door's connection and a peer's stream joined, each way, until both
/// ends have ended: each side's end closes the other's writing.
async fn bridge(conn: UnixStream, stream: Stream) {
    let (local_in, mut local_out) = futures::AsyncReadExt::split(conn.compat());
    let (peer_in, mut peer_out) = futures::AsyncReadExt::split(stream);
    let out = async {
        let _ = futures::io::copy(local_in, &mut peer_out).await;
        let _ = peer_out.close().await;
    };
    let back = async {
        let _ = futures::io::copy(peer_in, &mut local_out).await;
        let _ = local_out.close().await;
    };
    futures::join!(out, back);
}
