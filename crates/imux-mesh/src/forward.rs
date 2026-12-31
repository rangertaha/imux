//! Port forwarding (`imux forward`, `imux mesh forward`): a port here
//! that reaches a service on another node, as `ssh -L` does. Each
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
//!
//! Either end, on either side, is a TCP port or a Unix socket
//! (`unix:PATH`, Unix only); or both are UDP ports (`udp:PORT`), each
//! client's datagrams carried as a connection is ([`udp`]).

pub mod socks;
pub mod udp;

use std::time::Duration;

use imux_kernel::Role;
use serde_json::{Value, json};

/// How long a node waits for the service to take its connection.
pub const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// The most connections a peer has forwarded through a node at once.
pub const MOST: usize = 64;

/// The most UDP associations a peer has forwarded through a node at once,
/// apart from its connections: each client of a port is one, a minute
/// long (a resolver has one a lookup).
pub const MOST_UDP: usize = 128;

/// The most connections a node's listener for a peer keeps waiting to be
/// taken: one past them is closed.
pub const WAITING: usize = 16;

/// How long a connection waits to be taken before it is closed.
pub const TAKE_WAIT: Duration = Duration::from_secs(10);

/// The most ports a peer has a node listen on for it at once.
pub const LISTENERS: usize = 16;

/// A connection forwarded, over TCP or a Unix socket alike.
pub trait Duplex: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}

impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Duplex for T {}

/// A connection forwarded.
pub type Conn = Box<dyn Duplex>;

/// Where a connection goes, or is listened for: a TCP or UDP port of a
/// host, or a Unix socket by its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Service {
    /// `HOST:PORT`.
    Tcp {
        /// The host, as asked (`localhost`, `10.0.0.5`, `::1`, `db.internal`).
        host: String,
        /// The port.
        port: u16,
    },
    /// `unix:PATH`: an absolute path.
    Unix(String),
    /// `udp:HOST:PORT`.
    Udp {
        /// The host, as asked.
        host: String,
        /// The port.
        port: u16,
    },
}

impl Service {
    /// `unix:PATH` (absolute), `HOST:PORT`, `[V6]:PORT`, or a port
    /// alone (on `localhost`); `udp:` before any of the last three.
    pub fn parse(text: &str) -> Result<Self, String> {
        if let Some(path) = text.strip_prefix("unix:") {
            return unix_path(path).map(Self::Unix);
        }
        if let Some(rest) = text.strip_prefix("udp:") {
            return match Self::parse(rest)? {
                Self::Tcp { host, port } => Ok(Self::Udp { host, port }),
                _ => Err(format!("{text}: udp:HOST:PORT or udp:PORT")),
            };
        }
        if !text.contains(':') {
            return Ok(Self::Tcp {
                host: "localhost".to_owned(),
                port: port_of(text)?,
            });
        }
        let (host, port) = host_port(text)?;
        Ok(Self::Tcp {
            host: host.to_owned(),
            port: port_of(port)?,
        })
    }

    /// In the command line's words.
    #[must_use]
    pub fn said(&self) -> String {
        match self {
            Self::Tcp { host, port } if host.contains(':') => format!("[{host}]:{port}"),
            Self::Tcp { host, port } => format!("{host}:{port}"),
            Self::Unix(path) => format!("unix:{path}"),
            Self::Udp { host, port } => format!(
                "udp:{}",
                Self::Tcp {
                    host: host.clone(),
                    port: *port
                }
                .said()
            ),
        }
    }

    /// Whether it is UDP's: both ends are, or neither.
    #[must_use]
    pub const fn is_udp(&self) -> bool {
        matches!(self, Self::Udp { .. })
    }

    /// As a request's parameters say it.
    #[must_use]
    pub fn params(&self) -> Value {
        match self {
            Self::Tcp { host, port } => json!({ "host": host, "port": port }),
            Self::Unix(path) => json!({ "unix": path }),
            Self::Udp { host, port } => json!({ "host": host, "port": port, "udp": true }),
        }
    }

    /// Read from a request's parameters.
    ///
    /// # Errors
    /// Neither a host and port nor a socket's absolute path.
    pub fn from_params(params: &Value) -> Result<Self, String> {
        if let Some(path) = params["unix"].as_str() {
            return unix_path(path).map(Self::Unix);
        }
        let host = params["host"].as_str().unwrap_or_default();
        let port = params["port"]
            .as_u64()
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port > 0)
            .ok_or("a port, 1 to 65535")?;
        if host.is_empty() {
            return Err("no host".to_owned());
        }
        let host = host.to_owned();
        Ok(if params["udp"] == true {
            Self::Udp { host, port }
        } else {
            Self::Tcp { host, port }
        })
    }

    /// Connected to, within [`CONNECT_WAIT`].
    ///
    /// # Errors
    /// Refused, no answer, or a socket where this system has none.
    pub async fn connect(&self) -> Result<Conn, String> {
        let connecting = async {
            match self {
                Self::Tcp { host, port } => {
                    let tcp = tokio::net::TcpStream::connect((host.as_str(), *port)).await?;
                    let _ = tcp.set_nodelay(true);
                    Ok::<Conn, std::io::Error>(Box::new(tcp))
                }
                #[cfg(unix)]
                Self::Unix(path) => {
                    Ok(Box::new(tokio::net::UnixStream::connect(path).await?) as Conn)
                }
                #[cfg(not(unix))]
                Self::Unix(_) => Err(std::io::Error::other("no Unix sockets on this system")),
                Self::Udp { host, port } => udp::connect(host, *port).await,
            }
        };
        match tokio::time::timeout(CONNECT_WAIT, connecting).await {
            Ok(Ok(conn)) => Ok(conn),
            Ok(Err(err)) => Err(format!("{}: {err}", self.said())),
            Err(_) => Err(format!(
                "{}: no answer in {}s",
                self.said(),
                CONNECT_WAIT.as_secs()
            )),
        }
    }

    /// Listened on. A socket's path must be free: a file there already
    /// is never replaced, save a socket no one answers on (one left by a
    /// forward that ended without removing it: killed, its pane closed).
    ///
    /// # Errors
    /// Taken, not allowed, or a socket where this system has none.
    pub async fn listen(&self) -> Result<Listener, String> {
        let said = |err: std::io::Error| format!("{}: {err}", self.said());
        match self {
            Self::Tcp { host, port } if host.eq_ignore_ascii_case("localhost") => {
                on_loopback(*port).await.map(Listener::Tcp).map_err(said)
            }
            Self::Tcp { host, port } => tokio::net::TcpListener::bind((host.as_str(), *port))
                .await
                .map(|listener| Listener::Tcp(vec![listener]))
                .map_err(said),
            #[cfg(unix)]
            Self::Unix(path) => {
                if let Ok(there) = std::fs::symlink_metadata(path) {
                    if !left_socket(&there, path) {
                        return Err(format!("{}: there is a file there already", self.said()));
                    }
                    std::fs::remove_file(path).map_err(said)?;
                }
                tokio::net::UnixListener::bind(path)
                    .map(|listener| Listener::Unix(listener, path.into()))
                    .map_err(said)
            }
            #[cfg(not(unix))]
            Self::Unix(_) => Err(format!("{}: no Unix sockets on this system", self.said())),
            Self::Udp { host, port } => udp::Listen::bind(host, *port)
                .await
                .map(Listener::Udp)
                .map_err(said),
        }
    }
}

/// Whether the file at `path` is a socket left behind: a socket, and no
/// one listening on it (a connection refused, not one that waits).
#[cfg(unix)]
fn left_socket(there: &std::fs::Metadata, path: &str) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    there.file_type().is_socket()
        && std::os::unix::net::UnixStream::connect(path)
            .is_err_and(|err| err.kind() == std::io::ErrorKind::ConnectionRefused)
}

/// A socket's path: absolute, and nothing a path cannot hold.
fn unix_path(path: &str) -> Result<String, String> {
    if !path.starts_with('/') || path.contains('\0') {
        return Err(format!("unix:{path}: a socket's absolute path"));
    }
    Ok(path.to_owned())
}

/// `localhost:port` listened on, at both of its addresses: a program that
/// calls either is taken, whichever the name is looked up to first. One
/// this machine does not have (no IPv6) is left out; one taken by another
/// program is an error, never half of a `localhost`.
async fn on_loopback(port: u16) -> std::io::Result<Vec<tokio::net::TcpListener>> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let first = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await;
    // A port the system chose is the same at both.
    let port = match &first {
        Ok(listener) => listener.local_addr()?.port(),
        Err(_) => port,
    };
    let second = tokio::net::TcpListener::bind((Ipv6Addr::LOCALHOST, port)).await;
    match (first, second) {
        (Ok(first), Ok(second)) => Ok(vec![first, second]),
        (Err(err), _) | (_, Err(err)) if err.kind() == std::io::ErrorKind::AddrInUse => Err(err),
        (Ok(one), Err(_)) | (Err(_), Ok(one)) => Ok(vec![one]),
        (Err(err), Err(_)) => Err(err),
    }
}

/// A port or socket listened on. A socket's file is removed as it ends.
pub enum Listener {
    /// A TCP port, at each address it is listened on.
    Tcp(Vec<tokio::net::TcpListener>),
    /// A UDP port: each client an association.
    Udp(udp::Listen),
    /// A Unix socket, and its path.
    #[cfg(unix)]
    Unix(tokio::net::UnixListener, std::path::PathBuf),
}

impl Listener {
    /// The next connection made to it.
    ///
    /// # Errors
    /// As the system's accept fails.
    pub async fn accept(&self) -> std::io::Result<Conn> {
        match self {
            Self::Tcp(listeners) => {
                let (tcp, _) = std::future::poll_fn(|cx| {
                    listeners
                        .iter()
                        .map(|listener| listener.poll_accept(cx))
                        .find(std::task::Poll::is_ready)
                        .unwrap_or(std::task::Poll::Pending)
                })
                .await?;
                let _ = tcp.set_nodelay(true);
                Ok(Box::new(tcp))
            }
            #[cfg(unix)]
            Self::Unix(listener, _) => Ok(Box::new(listener.accept().await?.0)),
            Self::Udp(listen) => listen.accept().await,
        }
    }

    /// Where it listens, as said: the port the system chose too.
    #[must_use]
    pub fn at(&self) -> String {
        match self {
            Self::Tcp(listeners) => listeners.first().map_or_else(String::new, |listener| {
                listener
                    .local_addr()
                    .map_or_else(|err| err.to_string(), |at| at.to_string())
            }),
            #[cfg(unix)]
            Self::Unix(_, path) => format!("unix:{}", path.display()),
            Self::Udp(listen) => listen.at(),
        }
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        if let Self::Unix(_, path) = self {
            let _ = std::fs::remove_file(path);
        }
    }
}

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

impl Forwards {
    /// Whether `now` lets a peer do less than this.
    #[must_use]
    pub fn narrowed_to(&self, now: &Self) -> bool {
        let lost = |was: &[Target], now: &[Target]| was.iter().any(|target| !now.contains(target));
        lost(&self.allow, &now.allow) || lost(&self.listen, &now.listen) || self.role < now.role
    }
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

/// A service a node may forward to or listen on: a host as named and a
/// port or any, or a socket by its exact path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// `HOST:PORT`, `HOST:*`.
    Tcp {
        /// The host, as asked, in lower case.
        host: String,
        /// The port; none: any.
        port: Option<u16>,
    },
    /// `unix:PATH`: that path alone.
    Unix(String),
    /// `udp:HOST:PORT`, `udp:HOST:*`.
    Udp {
        /// The host, as asked, in lower case.
        host: String,
        /// The port; none: any.
        port: Option<u16>,
    },
}

impl Target {
    /// `HOST:PORT`, `HOST:*`, `[V6]:PORT`, `unix:PATH`, and `udp:`
    /// before a host's.
    pub fn parse(text: &str) -> Result<Self, String> {
        if let Some(path) = text.strip_prefix("unix:") {
            return unix_path(path).map(Self::Unix);
        }
        if let Some(rest) = text.strip_prefix("udp:") {
            return match Self::parse(rest)? {
                Self::Tcp { host, port } => Ok(Self::Udp { host, port }),
                _ => Err(format!("{text}: udp:HOST:PORT")),
            };
        }
        let (host, port) = host_port(text)?;
        let port = match port {
            "*" => None,
            port => Some(port_of(port)?),
        };
        Ok(Self::Tcp {
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// In the configuration's words.
    #[must_use]
    pub fn said(&self) -> String {
        match self {
            Self::Udp { host, port } => format!(
                "udp:{}",
                Self::Tcp {
                    host: host.clone(),
                    port: *port
                }
                .said()
            ),
            Self::Tcp { host, port } => {
                let host = if host.contains(':') {
                    format!("[{host}]")
                } else {
                    host.clone()
                };
                match port {
                    Some(port) => format!("{host}:{port}"),
                    None => format!("{host}:*"),
                }
            }
            Self::Unix(path) => format!("unix:{path}"),
        }
    }

    /// Whether it lets `service`.
    #[must_use]
    pub fn lets(&self, service: &Service) -> bool {
        match (self, service) {
            (
                Self::Tcp { host, port },
                Service::Tcp {
                    host: asked,
                    port: at,
                },
            ) => *host == asked.to_ascii_lowercase() && port.is_none_or(|only| only == *at),
            (
                Self::Udp { host, port },
                Service::Udp {
                    host: asked,
                    port: at,
                },
            ) => *host == asked.to_ascii_lowercase() && port.is_none_or(|only| only == *at),
            (Self::Unix(path), Service::Unix(asked)) => path == asked,
            _ => false,
        }
    }
}

impl Forwards {
    /// Whether `service` is one it forwards to.
    #[must_use]
    pub fn allows(&self, service: &Service) -> bool {
        self.allow.iter().any(|target| target.lets(service))
    }

    /// Whether `service` is one it listens on for a peer.
    #[must_use]
    pub fn listens(&self, service: &Service) -> bool {
        self.listen.iter().any(|target| target.lets(service))
    }
}

/// A connection that came to a peer's port, taken: it, and where it came.
pub type Taken = (Conn, String);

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
    waiting: std::collections::VecDeque<(std::time::Instant, Conn)>,
}

impl Listeners {
    /// Whether listener `id` is a UDP port's.
    #[must_use]
    pub fn is_udp(&self, id: u64) -> bool {
        self.open()
            .by_id
            .get(&id)
            .is_some_and(|listening| listening.at.starts_with("udp:"))
    }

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
        while let Some((came, conn)) = listening.waiting.pop_front() {
            if came.elapsed() <= TAKE_WAIT {
                return Ok((conn, listening.at.clone()));
            }
        }
        Err(format!("listener {id}: no connection waiting"))
    }

    /// Listens on `service` for `peer`, until `stream` (theirs, asked
    /// on) ends: told the listener's id (8 bytes) once listening, then a
    /// byte for each connection that came, which waits to be taken (at
    /// most [`WAITING`]; one past them closed).
    pub async fn serve(&self, peer: &str, service: &Service, mut stream: crate::stream::Stream) {
        use futures::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = match service.listen().await {
            Ok(listener) => listener,
            Err(why) => {
                let why = crate::wire::Response {
                    ok: false,
                    result: why,
                };
                let _ = crate::wire::send(&mut stream, &why).await;
                let _ = stream.close().await;
                return;
            }
        };
        let at = listener.at();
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
            result: json!({ "at": at }).to_string(),
        };
        let told = async {
            crate::wire::send(&mut stream, &answer).await?;
            stream.write_all(&id.to_be_bytes()).await?;
            stream.flush().await
        };
        if told.await.is_ok() {
            let mut ended = [0; 1];
            // Connections none took in time closed, came another or not.
            let mut sweep = tokio::time::interval(TAKE_WAIT);
            sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = sweep.tick() => {
                        if let Some(listening) = self.open().by_id.get_mut(&id) {
                            listening
                                .waiting
                                .retain(|(came, _)| came.elapsed() <= TAKE_WAIT);
                        }
                    }
                    came = listener.accept() => {
                        // Out of files, say: a pause, never a spin.
                        let Ok(conn) = came else {
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            continue;
                        };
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
/// `localhost`), `NODE:HOST:PORT`, `NODE:[V6]:PORT`, `NODE:unix:PATH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The node.
    pub node: String,
    /// The service there (with -R: where the node listens).
    pub service: Service,
}

impl Asked {
    /// Read from `text`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (node, rest) = text
            .split_once(':')
            .ok_or_else(|| format!("{text}: NODE:PORT, NODE:HOST:PORT or NODE:unix:PATH"))?;
        if node.is_empty() {
            return Err(format!("{text}: no node"));
        }
        Ok(Self {
            node: node.to_owned(),
            service: Service::parse(rest)?,
        })
    }
}

/// The end here, as the command line says it: a port (on `host`), or a
/// socket's path (made absolute, from the folder it is said in); a UDP
/// port when the other end is (`udp`), and only then.
///
/// # Errors
/// Neither, a path whose folder is gone, or UDP on one end alone.
pub fn here(text: &str, host: &str, udp: bool) -> Result<Service, String> {
    if udp {
        let port = port_of(text.strip_prefix("udp:").unwrap_or(text))
            .map_err(|why| format!("{why}: UDP there, a UDP port here"))?;
        return Ok(Service::Udp {
            host: host.to_owned(),
            port,
        });
    }
    if text.starts_with("udp:") {
        return Err(format!("{text}: UDP here needs UDP there"));
    }
    if let Ok(port) = port_of(text) {
        return Ok(Service::Tcp {
            host: host.to_owned(),
            port,
        });
    }
    if text.chars().all(|char| char.is_ascii_digit()) {
        return Err(format!("{text}: a port, 1 to 65535"));
    }
    if cfg!(not(unix)) {
        return Err(format!("{text}: a port (no Unix sockets on this system)"));
    }
    // `localhost:8080`, as ssh takes one: never a socket's file so named.
    if let Some((_, port)) = text.rsplit_once(':')
        && !text.starts_with("unix:")
        && !text.contains('/')
        && port_of(port).is_ok()
    {
        return Err(format!(
            "{text}: a port alone here ({port}, on {host}), or a socket's path"
        ));
    }
    let path = text.strip_prefix("unix:").unwrap_or(text);
    let path = std::path::absolute(path).map_err(|err| format!("{text}: {err}"))?;
    let path = path
        .to_str()
        .ok_or_else(|| format!("{text}: not a path in UTF-8"))?;
    unix_path(path).map(Service::Unix)
}

/// Copies bytes both ways between `stream` (the mesh's) and `conn` until
/// both ways are done (each side's end passed on to the other), `counted`
/// told the bytes so far, both ways, as they go.
pub async fn pipe<S: futures::AsyncRead + futures::AsyncWrite + Unpin>(
    stream: S,
    conn: Conn,
    counted: impl Fn(u64),
) {
    use tokio_util::compat::FuturesAsyncReadCompatExt as _;
    let (from_mesh, to_mesh) = tokio::io::split(stream.compat());
    let (from_conn, to_conn) = tokio::io::split(conn);
    let both = std::sync::atomic::AtomicU64::new(0);
    let tell = |bytes: u64| {
        let so_far = both.fetch_add(bytes, std::sync::atomic::Ordering::Relaxed) + bytes;
        counted(so_far);
    };
    // One that failed takes the other with it: a service that neither
    // writes nor closes would hold its place for good.
    let _ = futures::future::try_join(
        copy_counted(from_mesh, to_conn, &tell),
        copy_counted(from_conn, to_mesh, &tell),
    )
    .await;
}

/// Copies `from` to `to` until `from` ends (then `to` shut down) or
/// `to` takes no more (what it says may still be read), `tell` told each
/// piece's bytes. An error when `from` failed: neither way goes on.
async fn copy_counted(
    mut from: impl tokio::io::AsyncRead + Unpin,
    mut to: impl tokio::io::AsyncWrite + Unpin,
    tell: &impl Fn(u64),
) -> std::io::Result<()> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = from.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        if to.write_all(&buffer[..read]).await.is_err() {
            return Ok(());
        }
        tell(read as u64);
    }
    let _ = to.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_taken_out_or_a_higher_role_narrows_and_one_added_does_not() {
        let target = |port| Target::Tcp {
            host: "localhost".to_owned(),
            port: Some(port),
        };
        let forwards = |allow: &[u16], listen: &[u16], role| Forwards {
            allow: allow.iter().copied().map(target).collect(),
            listen: listen.iter().copied().map(target).collect(),
            role,
        };
        let was = forwards(&[80, 81], &[90], Role::Operator);
        assert!(!was.narrowed_to(&was));
        assert!(!was.narrowed_to(&forwards(&[82, 81, 80], &[90, 91], Role::Operator)));
        assert!(was.narrowed_to(&forwards(&[80], &[90], Role::Operator)));
        assert!(was.narrowed_to(&forwards(&[80, 81], &[], Role::Operator)));
        assert!(was.narrowed_to(&forwards(&[80, 81], &[90], Role::Admin)));
    }

    /// A socket a forward left (its pane closed, it killed) is listened
    /// on again; a socket someone listens on, or any other file, never.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_socket_left_behind_is_replaced_and_any_other_file_kept() {
        let dir = std::env::temp_dir().join(format!("imux-left-socket-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        let at = |name: &str| Service::Unix(dir.join(name).display().to_string());
        // Left: listened on, then dropped without removing its file.
        let left = dir.join("left.sock");
        drop(std::os::unix::net::UnixListener::bind(&left).unwrap_or_else(|err| panic!("{err}")));
        assert!(left.exists());
        let again = at("left.sock").listen().await;
        assert!(again.is_ok(), "{:?}", again.err());
        // Listened on now: kept.
        let live = dir.join("live.sock");
        let _live =
            std::os::unix::net::UnixListener::bind(&live).unwrap_or_else(|err| panic!("{err}"));
        let refused = at("live.sock").listen().await.err().unwrap_or_default();
        assert!(
            refused.contains("there is a file there already"),
            "{refused}"
        );
        // A file: kept, never removed.
        std::fs::write(dir.join("notes"), "mine").unwrap_or_else(|err| panic!("{err}"));
        let refused = at("notes").listen().await.err().unwrap_or_default();
        assert!(
            refused.contains("there is a file there already"),
            "{refused}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("notes")).ok().as_deref(),
            Some("mine")
        );
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `localhost` is both of its addresses, whichever a program calls.
    #[tokio::test]
    async fn localhost_is_listened_on_at_each_of_its_addresses() {
        let listener = tcp("localhost", 0)
            .listen()
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let Listener::Tcp(sockets) = &listener else {
            panic!("a TCP port");
        };
        for socket in sockets {
            let at = socket.local_addr().unwrap_or_else(|err| panic!("{err}"));
            let (called, taken) =
                tokio::join!(tokio::net::TcpStream::connect(at), listener.accept());
            assert!(called.is_ok() && taken.is_ok(), "{at}");
        }
        let four = sockets[0]
            .local_addr()
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(four.is_ipv4(), "{four}");
        // Half of it another program's: refused, never the other half.
        let taken = tcp("localhost", four.port()).listen().await;
        assert!(taken.is_err());
    }

    fn tcp(host: &str, port: u16) -> Service {
        Service::Tcp {
            host: host.to_owned(),
            port,
        }
    }

    #[test]
    fn targets_read_as_mesh_toml_writes_them() {
        let target = |text: &str| Target::parse(text);
        assert_eq!(
            target("localhost:5432"),
            Ok(Target::Tcp {
                host: "localhost".to_owned(),
                port: Some(5432)
            })
        );
        assert_eq!(
            target("DB.internal:*"),
            Ok(Target::Tcp {
                host: "db.internal".to_owned(),
                port: None
            })
        );
        assert_eq!(
            target("[::1]:8080"),
            Ok(Target::Tcp {
                host: "::1".to_owned(),
                port: Some(8080)
            })
        );
        assert_eq!(
            target("unix:/run/docker.sock"),
            Ok(Target::Unix("/run/docker.sock".to_owned()))
        );
        for bad in [
            "localhost",
            "localhost:0",
            "localhost:99999",
            ":80",
            "[::1]8080",
            "a b:1",
            "unix:run/docker.sock",
            "unix:",
        ] {
            assert!(target(bad).is_err(), "{bad}");
        }
        for text in [
            "localhost:5432",
            "db.internal:*",
            "[::1]:8080",
            "unix:/run/docker.sock",
            "udp:localhost:53",
            "udp:10.0.0.5:*",
        ] {
            assert_eq!(
                target(text).map(|target| target.said()),
                Ok(text.to_owned())
            );
        }
    }

    #[test]
    fn a_node_forwards_and_listens_only_where_it_is_let() {
        let target = |text: &str| Target::parse(text).unwrap_or_else(|err| panic!("{err}"));
        let forwards = Forwards {
            allow: vec![
                target("localhost:5432"),
                target("127.0.0.1:*"),
                target("unix:/run/app.sock"),
            ],
            listen: vec![target("localhost:8080"), target("unix:/tmp/back.sock")],
            role: Role::Admin,
        };
        assert!(forwards.allows(&tcp("localhost", 5432)));
        assert!(forwards.allows(&tcp("LOCALHOST", 5432)));
        assert!(!forwards.allows(&tcp("localhost", 22)));
        assert!(forwards.allows(&tcp("127.0.0.1", 22)));
        assert!(!forwards.allows(&tcp("10.0.0.5", 5432)));
        assert!(forwards.allows(&Service::Unix("/run/app.sock".to_owned())));
        assert!(
            !forwards.allows(&Service::Unix("/run/../run/app.sock".to_owned())),
            "a socket by its exact path only"
        );
        assert!(!forwards.allows(&Service::Unix("/run/other.sock".to_owned())));
        let udp = |host: &str, port: u16| Service::Udp {
            host: host.to_owned(),
            port,
        };
        assert!(
            !forwards.allows(&udp("localhost", 5432)),
            "TCP's listing is not UDP's"
        );
        let with_udp = Forwards {
            allow: vec![target("udp:localhost:53")],
            ..Forwards::default()
        };
        assert!(with_udp.allows(&udp("localhost", 53)));
        assert!(!with_udp.allows(&tcp("localhost", 53)), "nor UDP's TCP's");
        assert!(forwards.listens(&tcp("localhost", 8080)));
        assert!(forwards.listens(&Service::Unix("/tmp/back.sock".to_owned())));
        assert!(
            !forwards.listens(&tcp("0.0.0.0", 8080)),
            "listened only where said"
        );
        assert!(
            !forwards.listens(&tcp("localhost", 5432)),
            "allow is not listen"
        );
        assert!(
            !Forwards::default().allows(&tcp("localhost", 80)),
            "none until listed"
        );
        assert!(
            !Forwards::default().listens(&tcp("localhost", 80)),
            "none until listed"
        );
    }

    #[test]
    fn what_is_asked_names_a_node_and_a_service_there() {
        let asked = |text: &str| Asked::parse(text);
        let at = |node: &str, service: Service| {
            Ok(Asked {
                node: node.to_owned(),
                service,
            })
        };
        assert_eq!(asked("db1:5432"), at("db1", tcp("localhost", 5432)));
        assert_eq!(asked("db1:10.0.0.5:5432"), at("db1", tcp("10.0.0.5", 5432)));
        assert_eq!(asked("db1:[::1]:80"), at("db1", tcp("::1", 80)));
        assert_eq!(
            asked("db1:unix:/run/docker.sock"),
            at("db1", Service::Unix("/run/docker.sock".to_owned()))
        );
        assert_eq!(
            asked("db1:udp:53"),
            at(
                "db1",
                Service::Udp {
                    host: "localhost".to_owned(),
                    port: 53
                }
            )
        );
        for bad in [
            "db1",
            ":80",
            "db1:",
            "db1:x",
            "db1:host:",
            "db1:unix:docker.sock",
        ] {
            assert!(asked(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_service_travels_as_its_parameters() {
        for service in [
            tcp("localhost", 5432),
            tcp("::1", 80),
            Service::Unix("/run/docker.sock".to_owned()),
            Service::Udp {
                host: "10.0.0.5".to_owned(),
                port: 53,
            },
        ] {
            assert_eq!(Service::from_params(&service.params()), Ok(service));
        }
        for bad in [
            json!({}),
            json!({ "host": "localhost" }),
            json!({ "host": "localhost", "port": 0 }),
            json!({ "unix": "relative.sock" }),
        ] {
            assert!(Service::from_params(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_end_here_is_a_port_or_a_socket() {
        assert_eq!(here("3000", "127.0.0.1", false), Ok(tcp("127.0.0.1", 3000)));
        assert!(here("0", "127.0.0.1", false).is_err());
        assert!(here("99999", "127.0.0.1", false).is_err());
        assert_eq!(
            here("5353", "127.0.0.1", true),
            Ok(Service::Udp {
                host: "127.0.0.1".to_owned(),
                port: 5353
            })
        );
        assert!(
            here("udp:5353", "127.0.0.1", false).is_err(),
            "UDP on one end alone"
        );
        assert!(
            here("pg.sock", "127.0.0.1", true).is_err(),
            "UDP there, a port here"
        );
        if cfg!(not(unix)) {
            assert!(
                here("pg.sock", "127.0.0.1", false).is_err(),
                "no sockets here"
            );
            return;
        }
        let Ok(Service::Unix(path)) = here("pg.sock", "127.0.0.1", false) else {
            panic!("a socket here");
        };
        assert!(
            path.starts_with('/') && path.ends_with("/pg.sock"),
            "{path}"
        );
        assert_eq!(
            here("unix:/tmp/a.sock", "127.0.0.1", false),
            Ok(Service::Unix("/tmp/a.sock".to_owned()))
        );
        // As ssh takes one: said, never a socket's file so named.
        assert!(here("localhost:5556", "127.0.0.1", false).is_err());
        assert!(here("unix:a:5556", "127.0.0.1", false).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_socket_listened_on_never_replaces_a_file_and_goes_as_it_ends() {
        let dir = std::env::temp_dir().join(format!("imux-forward-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        let path = dir.join("there");
        std::fs::write(&path, "kept").unwrap_or_else(|err| panic!("{err}"));
        let there = Service::Unix(path.to_str().unwrap_or_default().to_owned());
        assert!(
            there.listen().await.is_err(),
            "a file there is never replaced"
        );
        assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some("kept"));
        let free = dir.join("free.sock");
        let socket = Service::Unix(free.to_str().unwrap_or_default().to_owned());
        let listener = socket.listen().await.unwrap_or_else(|err| panic!("{err}"));
        assert!(free.exists());
        let accepted = tokio::spawn(async move {
            let conn = listener.accept().await;
            (conn.is_ok(), listener)
        });
        let _conn = socket.connect().await.unwrap_or_else(|err| panic!("{err}"));
        let (ok, listener) = accepted.await.unwrap_or_else(|err| panic!("{err}"));
        assert!(ok);
        drop(listener);
        assert!(!free.exists(), "its file goes with it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
