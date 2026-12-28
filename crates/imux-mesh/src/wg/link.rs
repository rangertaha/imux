//! Connections between nodes: QUIC inside the tunnels, over one UDP
//! socket. Each peer has one connection, and each call, pane, file and
//! forward a stream of its own in it, so a packet lost holds up only its
//! own.
//!
//! The tunnel is what keeps others out and says whose run key is at the
//! far end. QUIC's own TLS is there because QUIC has no other way to
//! start: any certificate will do, and nothing is concluded from it.

use std::collections::{HashMap, VecDeque};
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller, VarInt};
use quinn_udp::{UdpSockRef, UdpSocketState};
use tokio::io::Interest;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot};
use tokio_util::compat::TokioAsyncReadCompatExt as _;

use super::held;
use super::tcp::{Tcp, made_up};
use super::tunnels::{DATAGRAM, Datagram, Event, Out, Path, TunnelId, Tunnels};
use crate::identity::PeerId;
use crate::stream::Stream;

/// How long a call to a node may take, its handshakes included.
const CALL_WAIT: Duration = Duration::from_secs(15);
/// How often what is due is looked at.
const TICK: Duration = Duration::from_millis(250);
/// A connection says something this often, so a peer gone is noticed...
const KEEP: Duration = Duration::from_secs(5);
/// ...in this long.
const IDLE: Duration = Duration::from_secs(20);
/// The streams a peer may have open at once, once it is let in.
pub const STREAMS: u32 = 256;
/// What the socket holds for us each way, bytes.
const BUFFER: usize = 2 << 20;
/// Packets read at a time.
const BATCH: usize = 8;

/// Callers connecting at once, at most, through one tunnel: both ends may
/// call at the same moment, no more.
const CONNECTING: usize = 2;

/// Who waits for a tunnel, to where.
type Waiting = (Path, oneshot::Sender<Result<TunnelId, String>>);

/// A node's connections.
#[derive(Debug, Clone)]
pub struct Links {
    endpoint: quinn::Endpoint,
    socket: Arc<Socket>,
    client: quinn::ClientConfig,
    /// Callers connected, for [`Links::accept`].
    callers: Arc<tokio::sync::Mutex<mpsc::Receiver<Link>>>,
    /// End with the last of the clones.
    _tasks: Arc<Tasks>,
}

#[derive(Debug)]
struct Tasks([tokio::task::JoinHandle<()>; 2]);

impl Drop for Tasks {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// A connection to a peer, through a tunnel to its run key.
#[derive(Debug, Clone)]
pub struct Link {
    connection: quinn::Connection,
    /// The run key at the far end.
    pub run: [u8; 32],
    /// The way to it, as it connected.
    pub at: Path,
    /// Its tunnel.
    pub tunnel: TunnelId,
}

impl Links {
    /// Listens at `at`, for `tunnels`.
    ///
    /// # Errors
    ///
    /// When the address cannot be had.
    pub async fn listen(at: SocketAddr, tunnels: Tunnels) -> Result<Self, String> {
        let said = |err: io::Error| format!("listen {at}: {err}");
        let socket = UdpSocket::bind(at).await.map_err(said)?;
        let state = UdpSocketState::new(UdpSockRef::from(&socket)).map_err(said)?;
        may_be_cut(&socket);
        // As much as the system gives: it may be less.
        let _ = state.set_send_buffer_size(UdpSockRef::from(&socket), BUFFER);
        let _ = state.set_recv_buffer_size(UdpSockRef::from(&socket), BUFFER);
        let socket = Arc::new(Socket {
            six: at.is_ipv6(),
            udp: socket,
            tcp: Tcp::default(),
            state,
            tunnels: Mutex::new(tunnels),
            incoming: Mutex::new(Incoming::new()),
            waiting: Mutex::default(),
        });
        let (server, client) = configs()?;
        let endpoint = quinn::Endpoint::new_with_abstract_socket(
            quinn::EndpointConfig::default(),
            Some(server),
            Arc::clone(&socket) as Arc<dyn AsyncUdpSocket>,
            Arc::new(quinn::TokioRuntime),
        )
        .map_err(said)?;
        let ticked = Arc::downgrade(&socket);
        let ticking = tokio::spawn(async move {
            let mut every = tokio::time::interval(TICK);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                let Some(socket) = ticked.upgrade() else {
                    return;
                };
                let now = Instant::now();
                socket.with(|tunnels, out| tunnels.tick(now, out));
                let used = held(&socket.tunnels).ways_used();
                socket.tcp.used(&used, now);
            }
        });
        let (connected, callers) = mpsc::channel(64);
        let accepting = tokio::spawn(accept_all(endpoint.clone(), Arc::clone(&socket), connected));
        Ok(Self {
            endpoint,
            socket,
            client,
            callers: Arc::new(tokio::sync::Mutex::new(callers)),
            _tasks: Arc::new(Tasks([ticking, accepting])),
        })
    }

    /// Where it listens.
    ///
    /// # Errors
    ///
    /// When the system does not say.
    pub fn at(&self) -> io::Result<SocketAddr> {
        self.socket.udp.local_addr()
    }

    /// Takes TCP connections on `listener` too, for as long as the task it
    /// gives runs.
    pub fn listen_tcp(&self, listener: tokio::net::TcpListener) -> tokio::task::AbortHandle {
        tokio::spawn(self.socket.tcp.clone().listen(listener)).abort_handle()
    }

    /// [`Links::call`], over TCP to `at`.
    ///
    /// # Errors
    ///
    /// As [`Links::call`]'s.
    pub async fn call_tcp(&self, peer: PeerId, at: SocketAddr) -> Result<Link, String> {
        let way = self
            .socket
            .tcp
            .connect(at)
            .await
            .map_err(|err| format!("{at}: {err}"))?;
        self.call(peer, way).await
    }

    /// The way `tunnel` goes now.
    #[must_use]
    pub fn way(&self, tunnel: TunnelId) -> Option<Path> {
        self.tunnels(|all| all.at(tunnel))
    }

    /// Tries `tunnel` straight to `at`.
    pub fn punch(&self, tunnel: TunnelId, at: SocketAddr) {
        self.socket
            .with(|tunnels, out| tunnels.punch(tunnel, at, out));
    }

    /// The tunnels, for as long as `with` takes.
    pub fn tunnels<T>(&self, with: impl FnOnce(&mut Tunnels) -> T) -> T {
        with(&mut held(&self.socket.tunnels))
    }

    /// A connection to node `peer` at `at`. Its run key is the node's: it
    /// was asked by its ID, and answered as itself.
    ///
    /// # Errors
    ///
    /// When it cannot be reached there, or is not that node.
    pub async fn call(&self, peer: PeerId, at: impl Into<Path>) -> Result<Link, String> {
        let at = at.into();
        let called = async {
            let (told, up) = oneshot::channel();
            {
                let mut waiting = held(&self.socket.waiting);
                let waiting = waiting.entry(peer).or_default();
                waiting.retain(|(_, told)| !told.is_closed());
                waiting.push((at, told));
            }
            self.socket
                .with(|tunnels, out| tunnels.call(peer, at, Instant::now(), out));
            let tunnel = up.await.map_err(|_| "the node stopped".to_owned())??;
            let connection = self
                .endpoint
                .connect_with(self.client.clone(), inner(tunnel), "imux")
                .map_err(|err| err.to_string())?
                .await
                .map_err(|err| err.to_string())?;
            // It answered as the node called: it may open streams here.
            connection.set_max_concurrent_bi_streams(VarInt::from_u32(STREAMS));
            self.socket.link(tunnel, connection)
        };
        tokio::time::timeout(CALL_WAIT, called)
            .await
            .unwrap_or_else(|_| Err(format!("no answer in {} s", CALL_WAIT.as_secs())))
            .map_err(|err| format!("{at}: {err}"))
    }

    /// The next connection a caller makes: all that is known of it is its
    /// run key, and it may open one stream, to say who it is, until
    /// [`Link::let_in`]. None once this end is closed.
    pub async fn accept(&self) -> Option<Link> {
        self.callers.lock().await.recv().await
    }

    /// Closes every connection, saying so to their peers.
    pub async fn close(&self) {
        self.endpoint.close(VarInt::from_u32(0), b"stopped");
        let _ = tokio::time::timeout(Duration::from_secs(1), self.endpoint.wait_idle()).await;
        self.socket.tcp.close();
    }
}

/// Takes callers' connections, each finished aside, so one that stalls
/// holds up no other.
async fn accept_all(endpoint: quinn::Endpoint, socket: Arc<Socket>, connected: mpsc::Sender<Link>) {
    let connecting: Arc<Mutex<HashMap<TunnelId, usize>>> = Arc::default();
    while let Some(incoming) = endpoint.accept().await {
        let Some(tunnel) = tunnel_at(incoming.remote_address()) else {
            incoming.ignore();
            continue;
        };
        let room = {
            let mut connecting = held(&connecting);
            let count = connecting.entry(tunnel).or_default();
            let room = *count < CONNECTING;
            *count += usize::from(room);
            room
        };
        if !room {
            incoming.refuse();
            continue;
        }
        let (socket, connected) = (Arc::clone(&socket), connected.clone());
        let connecting = Arc::clone(&connecting);
        tokio::spawn(async move {
            let link = match tokio::time::timeout(CALL_WAIT, incoming).await {
                Ok(Ok(connection)) => socket.link(tunnel, connection).ok(),
                _ => None,
            };
            {
                let mut connecting = held(&connecting);
                if let Some(count) = connecting.get_mut(&tunnel) {
                    *count -= 1;
                    if *count == 0 {
                        connecting.remove(&tunnel);
                    }
                }
            }
            if let Some(link) = link {
                let _ = connected.send(link).await;
            }
        });
    }
}

impl Link {
    /// Lets the caller at the far end open `streams` at once: it said who
    /// it is.
    pub fn let_open(&self, streams: u32) {
        self.connection
            .set_max_concurrent_bi_streams(VarInt::from_u32(streams));
    }

    /// A stream to the peer. It learns of it with the first bytes.
    ///
    /// # Errors
    ///
    /// When the connection is gone.
    pub async fn open(&self) -> Result<Stream, String> {
        let (send, receive) = self
            .connection
            .open_bi()
            .await
            .map_err(|err| err.to_string())?;
        Ok(joined(send, receive))
    }

    /// The next stream the peer opens.
    ///
    /// # Errors
    ///
    /// When the connection is gone.
    pub async fn accept(&self) -> Result<Stream, String> {
        let (send, receive) = self
            .connection
            .accept_bi()
            .await
            .map_err(|err| err.to_string())?;
        Ok(joined(send, receive))
    }

    /// Whether `other` is this connection.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        self.connection.stable_id() == other.connection.stable_id()
    }

    /// Ends the connection, saying `why`.
    pub fn close(&self, why: &str) {
        self.connection.close(VarInt::from_u32(1), why.as_bytes());
    }

    /// Once it has ended: why.
    pub async fn closed(&self) -> String {
        self.connection.closed().await.to_string()
    }
}

fn joined(send: quinn::SendStream, receive: quinn::RecvStream) -> Stream {
    Stream::new(tokio::io::join(receive, send).compat())
}

/// Has `socket`'s packets cut to fit a way that carries less (a VPN's 1280
/// bytes), undoing what quinn-udp asked for: QUIC's first packets are of
/// 1200 bytes at least, more once sealed, and would never get there.
#[cfg(target_os = "linux")]
fn may_be_cut(socket: &UdpSocket) {
    use rustix::net::sockopt::{self, Ipv4PathMtuDiscovery, Ipv6PathMtuDiscovery};
    // An IPv6 socket carries IPv4 too, with that one's own setting.
    let _ = sockopt::set_ip_mtu_discover(socket, Ipv4PathMtuDiscovery::DONT);
    let _ = sockopt::set_ipv6_mtu_discover(socket, Ipv6PathMtuDiscovery::DONT);
    let _ = nix::sys::socket::setsockopt(socket, nix::sys::socket::sockopt::Ipv6DontFrag, &false);
}

/// Elsewhere quinn-udp's own.
#[cfg(not(target_os = "linux"))]
fn may_be_cut(_: &UdpSocket) {}

/// The address QUIC knows `tunnel` by: this node's own name for it, never
/// sent anywhere.
fn inner(tunnel: TunnelId) -> SocketAddr {
    let ip = (0xfd69_6d75_7800_0000_u128 << 64) | u128::from(tunnel.0);
    SocketAddr::from((Ipv6Addr::from(ip), 1))
}

fn tunnel_at(inner: SocketAddr) -> Option<TunnelId> {
    let IpAddr::V6(ip) = inner.ip() else {
        return None;
    };
    ip.octets()
        .last_chunk::<8>()
        .map(|id| TunnelId(u64::from_be_bytes(*id)))
}

/// What came in and QUIC has not taken yet, and what it is read into.
struct Incoming {
    got: VecDeque<(TunnelId, Datagram)>,
    buffers: Vec<Vec<u8>>,
}

impl Incoming {
    fn new() -> Self {
        Self {
            got: VecDeque::new(),
            buffers: vec![vec![0; usize::from(u16::MAX)]; BATCH],
        }
    }
}

/// The UDP socket, as QUIC sees it: what it sends is sealed, what it
/// receives was opened.
struct Socket {
    udp: UdpSocket,
    /// Whether it is an IPv6 socket, to which an IPv4 address is a mapped
    /// one (`::ffff:10.0.0.1`).
    six: bool,
    tcp: Tcp,
    state: UdpSocketState,
    tunnels: Mutex<Tunnels>,
    incoming: Mutex<Incoming>,
    waiting: Mutex<HashMap<PeerId, Vec<Waiting>>>,
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Socket")
    }
}

impl Socket {
    /// `what` done to the tunnels, and what comes of it: handshakes sent,
    /// callers told.
    fn with(&self, what: impl FnOnce(&mut Tunnels, &mut Out)) {
        let mut out = Out::default();
        what(&mut held(&self.tunnels), &mut out);
        // Datagrams come of packets read, and those are in `read`.
        let _ = self.done(out);
    }

    /// Sends and tells what `out` says; the datagrams, for QUIC.
    fn done(&self, out: Out) -> Vec<(TunnelId, Datagram)> {
        // No room now: as good as lost on the way, and sent again.
        let _ = self.flush(&out.send);
        let mut got = Vec::new();
        for event in out.events {
            match event {
                Event::Got { tunnel, datagram } => got.push((tunnel, datagram)),
                Event::Up {
                    tunnel,
                    peer: Some(peer),
                } => self.tell(peer, &Ok(tunnel), None),
                Event::Unreached { peer, at, why } => self.tell(peer, &Err(why), Some(at)),
                // A connection in it finds out by its silence.
                Event::Up { peer: None, .. } | Event::Down { .. } => {}
            }
        }
        got
    }

    /// Tells those who wait for `peer` that it is reached, wherever they
    /// called it; or that it is not, those who called it `at` there.
    fn tell(&self, peer: PeerId, what: &Result<TunnelId, String>, at: Option<Path>) {
        let mut all = held(&self.waiting);
        let waiting = all.remove(&peer).unwrap_or_default();
        let (told, others): (Vec<_>, Vec<_>) = waiting
            .into_iter()
            .partition(|(called, _)| at.is_none_or(|at| at == *called));
        if !others.is_empty() {
            all.insert(peer, others);
        }
        for (_, told) in told {
            let _ = told.send(what.clone());
        }
    }

    fn link(&self, tunnel: TunnelId, connection: quinn::Connection) -> Result<Link, String> {
        let (run, at) = {
            let tunnels = held(&self.tunnels);
            tunnels.run_of(tunnel).zip(tunnels.at(tunnel))
        }
        .ok_or("the tunnel went")?;
        Ok(Link {
            connection,
            run,
            at,
            tunnel,
        })
    }

    /// Sends packets, those of one size to one address in one go where the
    /// system can.
    fn flush(&self, packets: &[(SocketAddr, gotatun_packet::Packet)]) -> io::Result<()> {
        let mut most = self.state.max_gso_segments();
        let mut rest = packets;
        let mut batch = Vec::new();
        while let Some((destination, first)) = rest.first() {
            if made_up(destination) {
                self.tcp.send(destination, first);
                rest = rest.get(1..).unwrap_or_default();
                continue;
            }
            let size = first.len();
            batch.clear();
            let mut count = 0;
            for (at, packet) in rest {
                if at != destination
                    || count == most
                    || packet.len() > size
                    || batch.len() + packet.len() > usize::from(u16::MAX) - 1024
                {
                    break;
                }
                batch.extend_from_slice(packet);
                count += 1;
                // Only the last may be shorter.
                if packet.len() < size {
                    break;
                }
            }
            let count = count.max(1);
            let sent = self.udp.try_io(Interest::WRITABLE, || {
                self.state.try_send(
                    UdpSockRef::from(&self.udp),
                    &Transmit {
                        destination: match destination.ip() {
                            IpAddr::V4(ip) if self.six => {
                                SocketAddr::from((ip.to_ipv6_mapped(), destination.port()))
                            }
                            _ => *destination,
                        },
                        ecn: None,
                        contents: &batch,
                        segment_size: (count > 1).then_some(size),
                        src_ip: None,
                    },
                )
            });
            if let Err(err) = sent {
                if err.kind() == io::ErrorKind::WouldBlock {
                    return Err(err);
                }
                // Larger than the way there carries: the system cuts one
                // packet to fit, never those of a batch.
                if count > 1 {
                    most = 1;
                    continue;
                }
            }
            // Any other is one address's: unreachable, say. Its peer's
            // silence tells.
            rest = rest.get(count..).unwrap_or_default();
        }
        Ok(())
    }

    /// Reads what came over TCP: whether anything did.
    fn read_tcp(&self, incoming: &mut Incoming, cx: &Context<'_>) -> bool {
        let came = self.tcp.taken(cx);
        if came.is_empty() {
            return false;
        }
        let (now, now_s) = (Instant::now(), crate::node::now_ms() / 1000);
        let mut out = Out::default();
        {
            let mut tunnels = held(&self.tunnels);
            for (from, packet) in &came {
                tunnels.heard(*from, packet, now, now_s, &mut out);
            }
        }
        incoming.got.extend(self.done(out));
        true
    }

    /// Reads what the socket has.
    fn read(&self, incoming: &mut Incoming) -> io::Result<()> {
        let mut metas = [RecvMeta::default(); BATCH];
        let read = {
            let mut slices: Vec<IoSliceMut<'_>> = incoming
                .buffers
                .iter_mut()
                .map(|buffer| IoSliceMut::new(buffer))
                .collect();
            self.udp.try_io(Interest::READABLE, || {
                self.state
                    .recv(UdpSockRef::from(&self.udp), &mut slices, &mut metas)
            })?
        };
        let (now, now_s) = (Instant::now(), crate::node::now_ms() / 1000);
        let mut out = Out::default();
        {
            let mut tunnels = held(&self.tunnels);
            for (buffer, meta) in incoming.buffers.iter().zip(&metas).take(read) {
                // No machine has such an address: it is made to look like
                // a TCP connection of this node's.
                if made_up(&meta.addr) {
                    continue;
                }
                // By the address it was called at, not as this socket says it.
                let from = match meta.addr.ip().to_canonical() {
                    ip @ IpAddr::V4(_) => SocketAddr::from((ip, meta.addr.port())),
                    IpAddr::V6(_) => meta.addr,
                };
                let came = buffer.get(..meta.len).unwrap_or_default();
                for packet in came.chunks(meta.stride.max(1)) {
                    tunnels.heard(from, packet, now, now_s, &mut out);
                }
            }
        }
        incoming.got.extend(self.done(out));
        Ok(())
    }
}

/// One connection's wait for room in the socket: a wait of its own, as the
/// socket's `poll_send_ready` wakes only who asked last.
struct Writable {
    socket: Arc<Socket>,
    waits: Option<Pin<Box<dyn Future<Output = io::Result<()>> + Send + Sync>>>,
}

impl std::fmt::Debug for Writable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Writable")
    }
}

impl UdpPoller for Writable {
    fn poll_writable(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let socket = &this.socket;
        let waits = this.waits.get_or_insert_with(|| {
            let socket = Arc::clone(socket);
            Box::pin(async move { socket.udp.writable().await })
        });
        let done = ready!(waits.as_mut().poll(cx));
        this.waits = None;
        Poll::Ready(done)
    }
}

impl AsyncUdpSocket for Socket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Writable {
            socket: self,
            waits: None,
        })
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        let Some(tunnel) = tunnel_at(transmit.destination) else {
            return Ok(());
        };
        let mut out = Out::default();
        let size = transmit.segment_size.unwrap_or(transmit.contents.len());
        {
            let mut tunnels = held(&self.tunnels);
            for datagram in transmit.contents.chunks(size.max(1)) {
                tunnels.send(tunnel, datagram, &mut out);
            }
        }
        self.flush(&out.send)
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        buffers: &mut [IoSliceMut<'_>],
        metas: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let mut incoming = held(&self.incoming);
        while incoming.got.is_empty() {
            if self.read_tcp(&mut incoming, cx) {
                continue;
            }
            ready!(self.udp.poll_recv_ready(cx))?;
            // Nothing there after all, or an address's ICMP error: on to
            // the next, which waits.
            let _ = self.read(&mut incoming);
        }
        let mut count = 0;
        for (buffer, meta) in buffers.iter_mut().zip(metas) {
            let Some((tunnel, datagram)) = incoming.got.pop_front() else {
                break;
            };
            let bytes = datagram.bytes();
            let len = bytes.len();
            if let Some(room) = buffer.get_mut(..len) {
                room.copy_from_slice(bytes);
            }
            *meta = RecvMeta {
                addr: inner(tunnel),
                len: len.min(buffer.len()),
                stride: len,
                ecn: None,
                dst_ip: None,
            };
            count += 1;
        }
        Poll::Ready(Ok(count))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(inner(TunnelId(0)))
    }

    fn max_transmit_segments(&self) -> usize {
        // What a batch of sealed packets has room for.
        self.state.max_gso_segments().min(48)
    }

    fn may_fragment(&self) -> bool {
        false
    }
}

/// QUIC's settings, answering and calling.
fn configs() -> Result<(quinn::ServerConfig, quinn::ClientConfig), String> {
    let tls = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let made = rcgen::generate_simple_self_signed(vec!["imux".to_owned()])
        .map_err(|err| err.to_string())?;
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(made.key_pair.serialize_der());
    let server = rustls::ServerConfig::builder_with_provider(Arc::clone(&tls))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| err.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key.into())
        .map_err(|err| err.to_string())?;
    let server =
        quinn::crypto::rustls::QuicServerConfig::try_from(server).map_err(|err| err.to_string())?;
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(server));
    // One stream, to say who it is: more once it is let in.
    server
        .transport_config(Arc::new(transport(1)))
        .migration(false);

    let client = rustls::ClientConfig::builder_with_provider(Arc::clone(&tls))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|err| err.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(tls)))
        .with_no_client_auth();
    let client =
        quinn::crypto::rustls::QuicClientConfig::try_from(client).map_err(|err| err.to_string())?;
    let mut client = quinn::ClientConfig::new(Arc::new(client));
    client.transport_config(Arc::new(transport(0)));
    Ok((server, client))
}

/// A connection's settings, the peer let open `streams` at first.
fn transport(streams: u32) -> quinn::TransportConfig {
    let mut config = quinn::TransportConfig::default();
    let mtu = u16::try_from(DATAGRAM).unwrap_or(1200);
    config
        .max_concurrent_bidi_streams(VarInt::from_u32(streams))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .datagram_receive_buffer_size(None)
        // Enough for a fast, distant link.
        .stream_receive_window(VarInt::from_u32(10_000_000))
        .receive_window(VarInt::from_u32(15_000_000))
        .initial_mtu(mtu)
        .min_mtu(1200)
        .mtu_discovery_config(None)
        .keep_alive_interval(Some(KEEP))
        .max_idle_timeout(IDLE.try_into().ok());
    config
}

/// Any certificate taken: who is there, the tunnel settled.
#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use futures::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::super::vouch::{RunKey, Vouch};
    use super::*;
    use crate::identity::Keypair;
    use crate::netkey::NetworkKey;

    async fn node(network: Option<&NetworkKey>) -> (PeerId, [u8; 32], Links) {
        node_at(SocketAddr::from(([127, 0, 0, 1], 0)), network).await
    }

    async fn node_at(at: SocketAddr, network: Option<&NetworkKey>) -> (PeerId, [u8; 32], Links) {
        let identity = Keypair::generate_ed25519();
        let id = identity.public().to_peer_id();
        let run = RunKey::generate();
        let public = run.public();
        let vouch = Vouch::sign(&run, &identity, crate::node::now_ms() / 1000).unwrap();
        let tunnels = Tunnels::new(id, run, vouch, network);
        (id, public, Links::listen(at, tunnels).await.unwrap())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn streams_go_both_ways_each_its_own() {
        let (_, run_a, a) = node(None).await;
        let (id, run_b, b) = node(None).await;
        let (called, accepted) = tokio::join!(a.call(id, b.at().unwrap()), b.accept());
        let (called, accepted) = (called.unwrap(), accepted.unwrap());
        assert_eq!((called.run, accepted.run), (run_b, run_a));
        accepted.let_open(STREAMS);
        // One left open and never read, and others go on.
        let mut held_up = called.open().await.unwrap();
        held_up.write_all(b"held").await.unwrap();
        held_up.flush().await.unwrap();
        let _left = accepted.accept().await.unwrap();
        for (one, two) in [(&called, &accepted), (&accepted, &called)] {
            let mut ours = one.open().await.unwrap();
            ours.write_all(b"ls\n").await.unwrap();
            ours.close().await.unwrap();
            let mut theirs = two.accept().await.unwrap();
            let mut said = Vec::new();
            theirs.read_to_end(&mut said).await.unwrap();
            assert_eq!(said, b"ls\n");
            theirs.write_all(b"files").await.unwrap();
            theirs.close().await.unwrap();
            let mut said = Vec::new();
            ours.read_to_end(&mut said).await.unwrap();
            assert_eq!(said, b"files");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_node_on_ipv6s_any_calls_and_is_called_over_ipv4() {
        let any: SocketAddr = "[::]:0".parse().unwrap();
        // No IPv6 here: nothing to see.
        if std::net::UdpSocket::bind(any).is_err() {
            return;
        }
        let ((a_id, _, a), (b_id, _, b)) = (node_at(any, None).await, node(None).await);
        let of = |links: &Links| links.socket.udp.local_addr().unwrap().port();
        let here = |port| SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        let link = a.call(b_id, here(of(&b))).await.unwrap();
        assert_eq!(link.at, Path::Direct(here(of(&b))));
        b.call(a_id, here(of(&a))).await.unwrap();
    }

    /// On a machine whose loopback carries packets of 1280 bytes at most
    /// (`unshare -rn`, `ip link set lo mtu 1280 up`) this shows they are
    /// cut to fit; elsewhere, that IPv6 works.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_node_is_called_over_ipv6() {
        let here: SocketAddr = "[::1]:0".parse().unwrap();
        if std::net::UdpSocket::bind(here).is_err() {
            return;
        }
        let ((_, _, a), (id, _, b)) = (node_at(here, None).await, node_at(here, None).await);
        let link = a
            .call(id, b.socket.udp.local_addr().unwrap())
            .await
            .unwrap();
        let mut stream = link.open().await.unwrap();
        stream.write_all(&vec![7; 100_000]).await.unwrap();
        stream.close().await.unwrap();
        let mut came = Vec::new();
        let far = b.accept().await.unwrap();
        far.accept()
            .await
            .unwrap()
            .read_to_end(&mut came)
            .await
            .unwrap();
        assert_eq!(came.len(), 100_000);
    }

    #[tokio::test]
    async fn every_connection_waiting_to_send_is_woken() {
        let (_, _, links) = node(None).await;
        let socket = &links.socket;
        socket.udp.writable().await.unwrap();
        // As a full socket says it: no room, until the system says there is.
        let full = socket.udp.try_io(Interest::WRITABLE, || {
            Err::<(), _>(io::ErrorKind::WouldBlock.into())
        });
        assert_eq!(full.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        let mut waiting = tokio::task::JoinSet::new();
        for _ in 0..3 {
            let mut wait = Arc::clone(socket).create_io_poller();
            waiting.spawn(async move {
                std::future::poll_fn(|cx| wait.as_mut().poll_writable(cx)).await
            });
        }
        // One thread: each has its turn, and waits.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert!(waiting.try_join_next().is_none());
        // A packet gone is room made.
        socket2::SockRef::from(&socket.udp)
            .send_to(b"x", &links.at().unwrap().into())
            .unwrap();
        for _ in 0..3 {
            let woken = tokio::time::timeout(Duration::from_secs(5), waiting.join_next()).await;
            assert!(woken.is_ok(), "one was left waiting");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn much_goes_through_whole() {
        let (_, _, a) = node(None).await;
        let (id, _, b) = node(None).await;
        let (called, accepted) = tokio::join!(a.call(id, b.at().unwrap()), b.accept());
        let (called, accepted) = (called.unwrap(), accepted.unwrap());
        let sent: Vec<u8> = (0..20_000_000_u32)
            .map(|n| n.wrapping_mul(2_654_435_761).to_be_bytes()[0])
            .collect();
        let hash = blake3::hash(&sent);
        let sending = tokio::spawn(async move {
            let mut stream = called.open().await.unwrap();
            stream.write_all(&sent).await.unwrap();
            stream.close().await.unwrap();
            called
        });
        let mut got = Vec::new();
        let mut stream = accepted.accept().await.unwrap();
        stream.read_to_end(&mut got).await.unwrap();
        assert_eq!((got.len(), blake3::hash(&got)), (20_000_000, hash));
        drop(sending.await.unwrap());
    }

    /// Until it is let in, a caller has the one stream it says who it is
    /// on.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_caller_not_let_in_has_one_stream() {
        let (_, _, a) = node(None).await;
        let (id, _, b) = node(None).await;
        let (called, accepted) = tokio::join!(a.call(id, b.at().unwrap()), b.accept());
        let (called, accepted) = (called.unwrap(), accepted.unwrap());
        let _first = called.open().await.unwrap();
        let wait = Duration::from_millis(300);
        assert!(tokio::time::timeout(wait, called.open()).await.is_err());
        accepted.let_open(STREAMS);
        assert!(tokio::time::timeout(wait * 10, called.open()).await.is_ok());
        accepted.close("not here");
        assert!(called.closed().await.contains("not here"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_node_not_there_or_not_itself_is_not_reached() {
        let (_, _, a) = node(None).await;
        let (_, _, b) = node(None).await;
        // Someone else's address: it is silent to an ID not its own.
        let other = Keypair::generate_ed25519().public().to_peer_id();

        let at = b.at().unwrap();
        let asked = Instant::now();
        assert!(a.call(other, at).await.unwrap_err().contains("no answer"));
        assert!(asked.elapsed() < CALL_WAIT);
        // Nor with another network key, though it knows the ID.
        let (id, _, private) = node(Some(&NetworkKey::generate())).await;
        let at = private.at().unwrap();
        assert!(a.call(id, at).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_node_calls_the_same_peer_again() {
        let (_, _, a) = node(None).await;
        let (id, _, b) = node(None).await;
        let at = b.at().unwrap();
        for _ in 0..3 {
            let (called, accepted) = tokio::join!(a.call(id, at), b.accept());
            let (called, accepted) = (called.unwrap(), accepted.unwrap());
            called.close("bye");
            assert!(accepted.closed().await.contains("bye"));
        }
    }
}
