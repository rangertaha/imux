//! Port forwarding (`imux forward`, `imux mesh forward`): a TCP port
//! here that reaches a service on another node, as `ssh -L` does. Each
//! connection made here is a stream of its own to the node
//! ([`crate::wire::FORWARD`]), which connects to the service and copies
//! bytes both ways. A node forwards only where its `[forward]` lets it
//! (none until listed), for the role it names (an admin's unless said),
//! every connection audited.
//!
//! The other way (`imux forward -R`, as `ssh -R`): a port on the node
//! that reaches a service here. Every stream is still opened from here,
//! so it works wherever `imux forward` reaches the node: one stream asks
//! the node to listen (`forward.listen`, where `[forward] listen` lets
//! it) and lasts as long as the listener; the node says on it, a byte
//! each, that a connection came; each is taken by a stream of its own
//! (`forward.take`), which the node joins to the connection.

use std::time::Duration;

use imux_kernel::Role;

/// How long a node waits for the service to take its connection.
pub const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// The most connections a peer has forwarded through a node at once.
pub const MOST: usize = 64;

/// The most connections a node's listener for a peer keeps waiting to be
/// taken: one past them is closed.
pub const WAITING: usize = 16;

/// How long a connection waits to be taken before it is closed.
pub const TAKE_WAIT: Duration = Duration::from_secs(10);

/// The most ports a peer has a node listen on for it at once.
pub const LISTENERS: usize = 16;

/// Where a node forwards to (`[forward]` in mesh.toml).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forwards {
    /// The services it reaches: none, none.
    pub allow: Vec<Target>,
    /// Where it listens for a peer (`-R`): none, none.
    pub listen: Vec<Target>,
    /// The least role that may.
    pub role: Role,
}

impl Default for Forwards {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            listen: Vec::new(),
            role: Role::Admin,
        }
    }
}

/// A service a node may forward to: a host as named, and a port or any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The host, as asked (`localhost`, `10.0.0.5`, `::1`, `db.internal`).
    pub host: String,
    /// The port; none: any.
    pub port: Option<u16>,
}

impl Target {
    /// `HOST:PORT`, `HOST:*`, `[V6]:PORT`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (host, port) = host_port(text)?;
        let port = match port {
            "*" => None,
            port => Some(port_of(port)?),
        };
        Ok(Self {
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// In the configuration's words.
    #[must_use]
    pub fn said(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        match self.port {
            Some(port) => format!("{host}:{port}"),
            None => format!("{host}:*"),
        }
    }
}

impl Forwards {
    /// Whether `host` (as asked) port `port` is one it forwards to.
    #[must_use]
    pub fn allows(&self, host: &str, port: u16) -> bool {
        listed(&self.allow, host, port)
    }

    /// Whether `host` (as asked) port `port` is one it listens on for a
    /// peer.
    #[must_use]
    pub fn listens(&self, host: &str, port: u16) -> bool {
        listed(&self.listen, host, port)
    }
}

fn listed(targets: &[Target], host: &str, port: u16) -> bool {
    let host = host.to_ascii_lowercase();
    targets
        .iter()
        .any(|target| target.host == host && target.port.is_none_or(|only| only == port))
}

/// A connection that came to a peer's port, taken: it, and where it came.
pub type Taken = (tokio::net::TcpStream, String);

/// The ports a node listens on for its peers (`-R`), by id, each with
/// the connections that came to it waiting to be taken: shared by the
/// node and its listeners' tasks.
#[derive(Clone, Default)]
pub struct Listeners(std::sync::Arc<std::sync::Mutex<Open>>);

#[derive(Default)]
struct Open {
    next: u64,
    by_id: std::collections::HashMap<u64, Listening>,
}

/// A port listened on for a peer.
struct Listening {
    /// The peer's id: only it takes what comes.
    peer: String,
    /// Where, as said in mesh.transfers.
    at: String,
    /// The connections that came, oldest first, each with when.
    waiting: std::collections::VecDeque<(std::time::Instant, tokio::net::TcpStream)>,
}

impl Listeners {
    fn open(&self) -> std::sync::MutexGuard<'_, Open> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The oldest connection waiting on `peer`'s listener `id` (one
    /// waiting past [`TAKE_WAIT`] closed), and where it came.
    ///
    /// # Errors
    /// No such listener of `peer`'s, or nothing waiting.
    pub fn take(&self, peer: &str, id: u64) -> Result<Taken, String> {
        let mut open = self.open();
        let listening = open
            .by_id
            .get_mut(&id)
            .filter(|listening| listening.peer == peer)
            .ok_or_else(|| format!("listener {id}: not one of yours here"))?;
        while let Some((came, tcp)) = listening.waiting.pop_front() {
            if came.elapsed() <= TAKE_WAIT {
                return Ok((tcp, listening.at.clone()));
            }
        }
        Err(format!("listener {id}: no connection waiting"))
    }

    /// Listens on `host` port `port` for `peer`, until `stream` (theirs,
    /// asked on) ends: told the listener's id (8 bytes) once listening,
    /// then a byte for each connection that came, which waits to be
    /// taken (at most [`WAITING`]; one past them closed).
    pub async fn serve(&self, peer: &str, host: &str, port: u16, mut stream: libp2p::Stream) {
        use futures::{AsyncReadExt as _, AsyncWriteExt as _};
        let tcp = match tokio::net::TcpListener::bind((host, port)).await {
            Ok(tcp) => tcp,
            Err(err) => {
                let why = crate::wire::Response {
                    ok: false,
                    result: format!("{host}:{port}: {err}"),
                };
                let _ = crate::wire::send(&mut stream, &why).await;
                let _ = stream.close().await;
                return;
            }
        };
        let at = tcp
            .local_addr()
            .map_or_else(|_| format!("{host}:{port}"), |at| at.to_string());
        let id = {
            let mut open = self.open();
            open.next += 1;
            let id = open.next;
            open.by_id.insert(
                id,
                Listening {
                    peer: peer.to_owned(),
                    at: at.clone(),
                    waiting: std::collections::VecDeque::new(),
                },
            );
            id
        };
        let answer = crate::wire::Response {
            ok: true,
            result: serde_json::json!({ "at": at }).to_string(),
        };
        let told = async {
            crate::wire::send(&mut stream, &answer).await?;
            stream.write_all(&id.to_be_bytes()).await?;
            stream.flush().await
        };
        if told.await.is_ok() {
            let mut ended = [0; 1];
            loop {
                tokio::select! {
                    came = tcp.accept() => {
                        let Ok((conn, _)) = came else { continue };
                        let _ = conn.set_nodelay(true);
                        let kept = {
                            let mut open = self.open();
                            open.by_id.get_mut(&id).is_some_and(|listening| {
                                listening
                                    .waiting
                                    .retain(|(came, _)| came.elapsed() <= TAKE_WAIT);
                                let room = listening.waiting.len() < WAITING;
                                if room {
                                    listening.waiting.push_back((std::time::Instant::now(), conn));
                                }
                                room
                            })
                        };
                        if kept && (stream.write_all(&[1]).await.is_err() || stream.flush().await.is_err()) {
                            break;
                        }
                    }
                    // The peer's side gone (or saying anything): it ends.
                    _ = stream.read(&mut ended) => break,
                }
            }
        }
        self.open().by_id.remove(&id);
    }
}

/// `HOST:PORT` (`[V6]:PORT`) split: the host without its brackets.
fn host_port(text: &str) -> Result<(&str, &str), String> {
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let (host, rest) = rest
            .split_once(']')
            .ok_or_else(|| format!("{text}: a ] after the address"))?;
        let port = rest
            .strip_prefix(':')
            .ok_or_else(|| format!("{text}: :PORT after the address"))?;
        (host, port)
    } else {
        text.rsplit_once(':')
            .ok_or_else(|| format!("{text}: HOST:PORT"))?
    };
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(format!("{text}: no host"));
    }
    Ok((host, port))
}

fn port_of(text: &str) -> Result<u16, String> {
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(format!("{text}: a port, 1 to 65535")),
    }
}

/// What `imux forward` is asked: `NODE:PORT` (the node's own
/// `localhost`), `NODE:HOST:PORT`, `NODE:[V6]:PORT`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The node.
    pub node: String,
    /// The service's host, as the node reaches it.
    pub host: String,
    /// Its port.
    pub port: u16,
}

impl Asked {
    /// Read from `text`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (node, rest) = text
            .split_once(':')
            .ok_or_else(|| format!("{text}: NODE:PORT or NODE:HOST:PORT"))?;
        if node.is_empty() {
            return Err(format!("{text}: no node"));
        }
        let (host, port) = if rest.contains(':') {
            let (host, port) = host_port(rest)?;
            (host.to_owned(), port_of(port)?)
        } else {
            ("localhost".to_owned(), port_of(rest)?)
        };
        Ok(Self {
            node: node.to_owned(),
            host,
            port,
        })
    }
}

/// Connects to `host` port `port` for a peer, within [`CONNECT_WAIT`].
pub async fn connect(host: &str, port: u16) -> Result<tokio::net::TcpStream, String> {
    match tokio::time::timeout(CONNECT_WAIT, tokio::net::TcpStream::connect((host, port))).await {
        Ok(Ok(stream)) => {
            let _ = stream.set_nodelay(true);
            Ok(stream)
        }
        Ok(Err(err)) => Err(format!("{host}:{port}: {err}")),
        Err(_) => Err(format!(
            "{host}:{port}: no answer in {}s",
            CONNECT_WAIT.as_secs()
        )),
    }
}

/// Copies bytes both ways between `stream` (the mesh's) and `tcp` until
/// both ways are done (each side's end passed on to the other), `counted`
/// told the bytes so far, both ways, as they go.
pub async fn pipe<S: futures::AsyncRead + futures::AsyncWrite + Unpin>(
    stream: S,
    tcp: tokio::net::TcpStream,
    counted: impl Fn(u64),
) {
    use tokio_util::compat::FuturesAsyncReadCompatExt as _;
    let (from_mesh, to_mesh) = tokio::io::split(stream.compat());
    let (from_tcp, to_tcp) = tcp.into_split();
    let both = std::sync::atomic::AtomicU64::new(0);
    let tell = |bytes: u64| {
        let so_far = both.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed) + bytes;
        counted(so_far);
    };
    futures::future::join(
        copy_counted(from_mesh, to_tcp, &tell),
        copy_counted(from_tcp, to_mesh, &tell),
    )
    .await;
}

/// Copies `from` to `to` until `from` ends (then `to` shut down) or
/// either fails, `tell` told each piece's bytes.
async fn copy_counted(
    mut from: impl tokio::io::AsyncRead + Unpin,
    mut to: impl tokio::io::AsyncWrite + Unpin,
    tell: &impl Fn(u64),
) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match from.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        if to.write_all(&buffer[..read]).await.is_err() {
            return;
        }
        tell(read as u64);
    }
    let _ = to.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_read_as_mesh_toml_writes_them() {
        let target = |text: &str| Target::parse(text);
        assert_eq!(
            target("localhost:5432"),
            Ok(Target {
                host: "localhost".to_owned(),
                port: Some(5432)
            })
        );
        assert_eq!(
            target("DB.internal:*"),
            Ok(Target {
                host: "db.internal".to_owned(),
                port: None
            })
        );
        assert_eq!(
            target("[::1]:8080"),
            Ok(Target {
                host: "::1".to_owned(),
                port: Some(8080)
            })
        );
        for bad in [
            "localhost",
            "localhost:0",
            "localhost:99999",
            ":80",
            "[::1]8080",
            "a b:1",
        ] {
            assert!(target(bad).is_err(), "{bad}");
        }
        for text in ["localhost:5432", "db.internal:*", "[::1]:8080"] {
            assert_eq!(
                target(text).map(|target| target.said()),
                Ok(text.to_owned())
            );
        }
    }

    #[test]
    fn a_node_forwards_only_where_it_is_let() {
        let forwards = Forwards {
            allow: vec![
                Target::parse("localhost:5432").unwrap_or_else(|err| panic!("{err}")),
                Target::parse("127.0.0.1:*").unwrap_or_else(|err| panic!("{err}")),
            ],
            listen: vec![Target::parse("localhost:8080").unwrap_or_else(|err| panic!("{err}"))],
            role: Role::Admin,
        };
        assert!(forwards.listens("localhost", 8080));
        assert!(
            !forwards.listens("0.0.0.0", 8080),
            "listened only where said"
        );
        assert!(!forwards.listens("localhost", 5432), "allow is not listen");
        assert!(forwards.allows("localhost", 5432));
        assert!(forwards.allows("LOCALHOST", 5432));
        assert!(!forwards.allows("localhost", 22));
        assert!(forwards.allows("127.0.0.1", 22));
        assert!(!forwards.allows("10.0.0.5", 5432));
        assert!(
            !Forwards::default().allows("localhost", 80),
            "none until listed"
        );
        assert!(
            !Forwards::default().listens("localhost", 80),
            "none until listed"
        );
    }

    #[test]
    fn what_is_asked_names_a_node_and_a_service_there() {
        let asked = |text: &str| Asked::parse(text);
        assert_eq!(
            asked("db1:5432"),
            Ok(Asked {
                node: "db1".to_owned(),
                host: "localhost".to_owned(),
                port: 5432
            })
        );
        assert_eq!(
            asked("db1:10.0.0.5:5432"),
            Ok(Asked {
                node: "db1".to_owned(),
                host: "10.0.0.5".to_owned(),
                port: 5432
            })
        );
        assert_eq!(
            asked("db1:[::1]:80"),
            Ok(Asked {
                node: "db1".to_owned(),
                host: "::1".to_owned(),
                port: 80
            })
        );
        for bad in ["db1", ":80", "db1:", "db1:x", "db1:host:"] {
            assert!(asked(bad).is_err(), "{bad}");
        }
    }
}
