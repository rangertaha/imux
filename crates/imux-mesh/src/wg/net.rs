//! The peers a node is connected to over WireGuard: who each is, calls to
//! and from it, and streams.
//!
//! A tunnel shows that its far end holds a run key. The first stream of a
//! connection says whose: the caller's [`Vouch`], which must name that
//! very key. A vouch is no secret (a node tells its own to whoever asks by
//! its ID), so one said through a tunnel of another key is refused.
//!
//! It says whom the caller means to call, too. A node may vouch for a key
//! that is not its own but another's it saw, and have the calls to it end
//! up there: the node there sees it is not who was meant, and refuses.
//!
//! What a peer may do is not decided here but by the node, on each
//! request.

mod events;
mod hub;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::future::Either;
use futures::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{Semaphore, mpsc};

use super::held;
use super::lan;
use super::link::{Link, Links};
use super::tunnels::{TunnelId, Tunnels};
use super::vouch::{RunKey, Vouch};
use crate::cert::Signer;
use crate::gate::Gate;
use crate::identity::PeerId;
use crate::netkey::NetworkKey;
use crate::stream::Stream;
use crate::wire::{self, Request, Response};

/// The first stream of a connection: the caller's [`Vouch`], then whether
/// it is let in.
const HELLO: &str = "/imux/mesh/hello/1";
/// An event, signed by its author.
const EVENT: &str = "/imux/mesh/event/1";
/// What nodes say to their hubs, and hubs to them.
const HUB: &str = "/imux/mesh/hub/1";
/// The addresses kept that a peer said it has on the local network.
const MOST_LAN: usize = 4;
/// How long after UDP a peer is called over TCP.
const TCP_WAIT: Duration = Duration::from_secs(1);
/// How long a caller has to say who it is, and a peer to say what a stream
/// is for.
const SAY_WAIT: Duration = Duration::from_secs(10);
/// How long a call waits for its answer.
const ANSWER_WAIT: Duration = Duration::from_secs(30);
/// Callers saying who they are at once, at most, through one tunnel: how
/// many tunnels strangers have is held to a few below.
const SAYING: usize = 2;
/// What one not let in yet may do: streams at once, and in all, and the
/// largest request. Enough to show a certificate.
const STRANGER_STREAMS: u32 = 8;
const STRANGER_ASKS: usize = 32;
const STRANGER_REQUEST: usize = 64 << 10;
/// A hello is smaller than this.
const MOST_HELLO: usize = 1024;
/// The name of what a stream is for is shorter than this.
const MOST_NAME: usize = 64;

/// What a caller says first.
#[derive(Clone, PartialEq, prost::Message)]
struct Hello {
    /// Who it is.
    #[prost(message, optional, tag = "1")]
    vouch: Option<Vouch>,
    /// Whom it calls: a peer ID.
    #[prost(bytes = "vec", tag = "2")]
    to: Vec<u8>,
}

/// Where a peer is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// Its machine, by address or name: a name is looked up at each call.
    pub host: String,
    /// The port.
    pub port: u16,
    /// Over TCP, for where UDP does not get through.
    pub tcp: bool,
}

impl From<SocketAddr> for Place {
    fn from(at: SocketAddr) -> Self {
        Self {
            host: at.ip().to_string(),
            port: at.port(),
            tcp: false,
        }
    }
}

/// The way to a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// Straight to its address.
    At(SocketAddr),
    /// Through this hub.
    Hub(PeerId),
}

/// How it goes with a hub of this node's: joined, and whether it relays,
/// or why it is not joined.
pub type HubState = Result<bool, String>;

/// Something a peer did, or a call's answer.
#[derive(Debug)]
pub enum Event {
    /// A connection to `peer` is up.
    Connected {
        /// The peer.
        peer: PeerId,
        /// The connection, by a number never used again.
        connection: u64,
        /// The way to it.
        at: Way,
    },
    /// The way to a peer connected changed, or is told for the first time.
    Moved {
        /// The peer.
        peer: PeerId,
        /// The connection.
        connection: u64,
        /// The way to it now.
        at: Way,
    },
    /// A hub of this node's was joined, or tried and not joined: once
    /// each time that changes.
    Hub {
        /// The hub.
        hub: PeerId,
        /// How it goes.
        how: HubState,
    },
    /// A connection is gone.
    Closed {
        /// The peer.
        peer: PeerId,
        /// The connection.
        connection: u64,
        /// The connections to the peer that are left.
        left: usize,
    },
    /// A peer calls a method.
    Asked {
        /// The peer.
        peer: PeerId,
        /// What it asks.
        request: Request,
        /// Where the answer goes.
        answer: Answering,
    },
    /// A call of this node's was answered, or could not be.
    Answered {
        /// The call, as [`Net::call`] numbered it.
        call: u64,
        /// The answer, or why there is none.
        answer: Result<Response, String>,
    },
    /// An event came, new here and its author's: whether it is taken, and
    /// passed on ([`Net::pass_on`]), is the node's to say.
    Heard {
        /// The peer it came from.
        from: PeerId,
        /// Who said it.
        author: PeerId,
        /// The event.
        event: Signed,
    },
    /// A peer opened a stream.
    Opened {
        /// The peer.
        peer: PeerId,
        /// The protocol it named, one of those served.
        protocol: &'static str,
        /// What it asks.
        request: Request,
        /// The stream, that read.
        stream: Stream,
    },
}

pub use events::Signed;

/// Where a call's answer goes.
#[derive(Debug)]
pub struct Answering(Stream);

impl Answering {
    /// Answers `response`, aside: a peer slow to read it holds up nothing.
    pub fn send(mut self, mut response: Response) {
        let length = prost::Message::encoded_len(&response);
        if length > wire::MOST_RESPONSE {
            response = Response {
                ok: false,
                result: format!(
                    "the answer is too long: {length} bytes, past the most ({})",
                    wire::MOST_RESPONSE
                ),
            };
        }
        tokio::spawn(async move {
            let _ = tokio::time::timeout(ANSWER_WAIT, wire::write(&mut self.0, &response)).await;
        });
    }
}

/// What a node is made of, here.
#[derive(Debug)]
pub struct Setup<'a> {
    /// Its identity key.
    pub identity: &'a dyn Signer,
    /// The private network's key, when there is one.
    pub network: Option<&'a NetworkKey>,
    /// The peers let connect: none, anyone may (with `[ca]`), to show a
    /// chain.
    pub allowed: Option<HashSet<PeerId>>,
    /// Who is let in, by the node's own rules: those it serves as a hub.
    pub(crate) gate: Arc<Gate>,
    /// Whether it passes packets on between its peers.
    pub hub: bool,
    /// Whether it joins with a code, whose key `identity` is.
    pub joins: bool,
    /// The stream protocols served.
    pub served: &'static [&'static str],
    /// Seconds since the Unix epoch.
    pub now: u64,
}

impl std::fmt::Debug for dyn Signer + '_ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Signer({})", self.public().to_peer_id())
    }
}

/// A node's peers.
#[derive(Debug)]
pub struct Net {
    inner: Arc<Inner>,
    events: mpsc::Receiver<Event>,
    accepting: tokio::task::JoinHandle<()>,
}

#[derive(Debug)]
struct Inner {
    me: PeerId,
    links: Links,
    vouch: Mutex<Vouch>,
    allowed: Mutex<Option<HashSet<PeerId>>>,
    peers: Mutex<HashMap<PeerId, Peer>>,
    /// Keys handed over to, each with the one it may still run: a peer
    /// takes its new one as it is started again.
    before: Mutex<HashMap<PeerId, PeerId>>,
    served: &'static [&'static str],
    gate: Arc<Gate>,
    hub: bool,
    hubs: Mutex<hub::Hubs>,
    said: Mutex<events::Events>,
    /// Where it listens over TCP.
    tcp: Mutex<Vec<SocketAddr>>,
    /// The node ended: the calls under way with it, and what they hold.
    ended: tokio_util::sync::CancellationToken,
    /// Ended with the node.
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    events: mpsc::Sender<Event>,
    next: AtomicU64,
}

/// A call no one answered.
#[derive(Debug)]
struct Failed {
    at: Instant,
    /// Where the peer was called.
    places: Vec<Place>,
    why: String,
}

#[derive(Debug, Default)]
struct Peer {
    /// Where to call it.
    addresses: Vec<Place>,
    /// Where it last said it is on this network.
    lan: Vec<SocketAddr>,
    /// When it last said so, by its own clock.
    lan_said: u64,
    /// Its connections, oldest first.
    links: Vec<(u64, Link)>,
    /// Held while it is called, so two calls to it make one connection:
    /// when the last one failed, and why.
    calling: Arc<tokio::sync::Mutex<Option<Failed>>>,
}

impl Peer {
    /// Whether nothing is known of it, and no one is calling it.
    fn is_nothing(&self) -> bool {
        self.links.is_empty()
            && self.addresses.is_empty()
            && self.lan.is_empty()
            && Arc::strong_count(&self.calling) == 1
    }
}

impl Net {
    /// Listens at `at`.
    ///
    /// # Errors
    ///
    /// When the address cannot be had, or the identity key does not sign.
    pub async fn listen(at: SocketAddr, setup: Setup<'_>) -> Result<Self, String> {
        let me = setup.identity.public().to_peer_id();
        let run = RunKey::generate();
        let vouch = Vouch::sign(&run, setup.identity, setup.now)?;
        let mut tunnels = Tunnels::new(me, run, vouch.clone(), setup.network);
        if setup.joins {
            tunnels.joins();
        }
        let links = Links::listen(at, tunnels).await?;
        let (told, events) = mpsc::channel(256);
        let inner = Arc::new(Inner {
            me,
            links,
            vouch: Mutex::new(vouch),
            allowed: Mutex::new(setup.allowed),
            before: Mutex::default(),
            peers: Mutex::default(),
            served: setup.served,
            gate: setup.gate,
            hub: setup.hub,
            hubs: Mutex::default(),
            said: Mutex::default(),
            tcp: Mutex::default(),
            ended: tokio_util::sync::CancellationToken::new(),
            tasks: Mutex::default(),
            events: told,
            next: AtomicU64::new(1),
        });
        let watching = tokio::spawn(Arc::clone(&inner).watch());
        held(&inner.tasks).push(watching.abort_handle());
        let accepting = tokio::spawn(Arc::clone(&inner).accept());
        Ok(Self {
            inner,
            events,
            accepting,
        })
    }

    /// This node.
    #[must_use]
    pub fn me(&self) -> PeerId {
        self.inner.me
    }

    /// Where it listens.
    ///
    /// # Errors
    ///
    /// When the system does not say.
    pub fn at(&self) -> std::io::Result<SocketAddr> {
        self.inner.links.at()
    }

    /// Where it listens over TCP too.
    #[must_use]
    pub fn at_tcp(&self) -> Vec<SocketAddr> {
        held(&self.inner.tcp).clone()
    }

    /// What happens next.
    pub async fn event(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// Lets `peer` connect.
    pub fn allow(&self, peer: PeerId) {
        // Known from now on, by what it says on the local network too.
        held(&self.inner.peers).entry(peer).or_default();
        if let Some(allowed) = held(&self.inner.allowed).as_mut() {
            allowed.insert(peer);
        }
    }

    /// `peer` is the key of a code given out: whoever holds it may come
    /// without the private network's key; or, not `expected`, no longer.
    pub fn expect(&self, peer: PeerId, expected: bool) {
        self.inner.links.tunnels(|all| all.expect(peer, expected));
    }

    /// No longer lets `peer` connect. Its connections stay:
    /// [`Net::disconnect`].
    pub fn disallow(&self, peer: &PeerId) {
        if let Some(allowed) = held(&self.inner.allowed).as_mut() {
            allowed.remove(peer);
        }
    }

    /// The keys handed over to, each with the one its peer may still run:
    /// a call to the new one goes to whichever answers.
    pub fn handed_over(&self, before: HashMap<PeerId, PeerId>) {
        *held(&self.inner.before) = before;
    }

    /// Calls `peer` at `at` from now on, too.
    pub fn add_address(&self, peer: PeerId, at: impl Into<Place>) {
        let at = at.into();
        let mut peers = held(&self.inner.peers);
        let addresses = &mut peers.entry(peer).or_default().addresses;
        if !addresses.contains(&at) {
            addresses.push(at);
        }
    }

    /// Takes calls over TCP at `at` too: where it does.
    ///
    /// # Errors
    ///
    /// When the address cannot be had.
    pub async fn listen_tcp(&self, at: SocketAddr) -> Result<SocketAddr, String> {
        let said = |err: std::io::Error| format!("listen {at}, TCP: {err}");
        let listener = tokio::net::TcpListener::bind(at).await.map_err(said)?;
        let at = listener.local_addr().map_err(said)?;
        held(&self.inner.tasks).push(self.inner.links.listen_tcp(listener));
        held(&self.inner.tcp).push(at);
        Ok(at)
    }

    /// `hub`, whose address is told by [`Net::add_address`], is a hub of
    /// this node's from now on.
    pub fn add_hub(&self, hub: PeerId) {
        self.inner.add_hub(hub);
    }

    /// This node's hubs, and how it goes with each: none, not tried yet.
    #[must_use]
    pub fn hubs(&self) -> Vec<(PeerId, Option<HubState>)> {
        self.inner.hubs()
    }

    /// Says on the local network that this node is there, and takes the
    /// addresses of the peers it knows that say so, in `group` on the
    /// network of address `on`: from when there is one, tried again as
    /// often as it is said (a laptop started before its Wi-Fi is up).
    ///
    /// # Errors
    ///
    /// When this node has no port to say.
    pub fn find_on_lan(
        &self,
        group: std::net::SocketAddrV4,
        on: std::net::Ipv4Addr,
    ) -> Result<(), String> {
        let said = |err: std::io::Error| format!("mdns: {err}");
        let port = self.at().map_err(said)?.port();
        let inner = Arc::clone(&self.inner);
        let finding = tokio::spawn(async move {
            let mut told = false;
            let socket = loop {
                match lan::listen(group, on) {
                    Ok(socket) => break socket,
                    Err(err) if !told => {
                        told = true;
                        imux_kernel::complain!(
                            "imux mesh: mdns: {err}: tried again until there is a network"
                        );
                    }
                    Err(_) => {}
                }
                tokio::time::sleep(lan::EVERY).await;
            };
            inner.on_lan(socket, group, port).await;
        });
        held(&self.inner.tasks).push(finding.abort_handle());
        Ok(())
    }

    /// Whether `peer` is connected.
    #[must_use]
    pub fn is_connected(&self, peer: &PeerId) -> bool {
        held(&self.inner.peers)
            .get(peer)
            .is_some_and(|peer| !peer.links.is_empty())
    }

    /// Whether `peer` is connected, by the key it had before too while it
    /// may still run that one.
    #[must_use]
    pub fn is_reached(&self, peer: &PeerId) -> bool {
        let before = held(&self.inner.before).get(peer).copied();
        self.is_connected(peer) || before.is_some_and(|before| self.is_connected(&before))
    }

    /// The peers connected.
    #[must_use]
    pub fn connected(&self) -> Vec<PeerId> {
        held(&self.inner.peers)
            .iter()
            .filter(|(_, peer)| !peer.links.is_empty())
            .map(|(id, _)| *id)
            .collect()
    }

    /// Closes `peer`'s connections: [`Event::Closed`] for each, later.
    pub fn disconnect(&self, peer: &PeerId) {
        if let Some(peer) = held(&self.inner.peers).get(peer) {
            for (_, link) in &peer.links {
                link.close("closed");
            }
        }
    }

    /// Asks `peer` `request`: [`Event::Answered`] later, by the number
    /// given here.
    #[must_use]
    pub fn call(&self, peer: PeerId, request: Request) -> u64 {
        let call = self.inner.number();
        let inner = Arc::clone(&self.inner);
        tokio::spawn(async move {
            let asked = async {
                wire::fits(&request)?;
                let link = inner.reach(peer).await?;
                let mut stream = opened(&link, wire::PROTOCOL).await?;
                wire::write(&mut stream, &request)
                    .await
                    .map_err(|err| err.to_string())?;
                wire::receive(&mut stream, wire::MOST_RESPONSE)
                    .await
                    .map_err(|err| err.to_string())
            };
            let answer = tokio::select! {
                answer = tokio::time::timeout(ANSWER_WAIT, asked) => {
                    answer.unwrap_or_else(|_| Err("no answer in time".to_owned()))
                }
                () = inner.ended.cancelled() => return,
            };
            let _ = inner.events.send(Event::Answered { call, answer }).await;
        });
        call
    }

    /// What opens streams, for a task of its own.
    #[must_use]
    pub fn opener(&self) -> Opener {
        Opener(Arc::clone(&self.inner))
    }

    /// Has `identity` vouch for the run key again, when it is time to.
    ///
    /// # Errors
    ///
    /// When it does not sign.
    pub fn renew(&self, identity: &dyn Signer, now: u64) -> Result<(), String> {
        if !held(&self.inner.vouch).due(now) {
            return Ok(());
        }
        let vouch = self.inner.links.tunnels(|tunnels| {
            let vouch = tunnels.vouched(identity, now)?;
            tunnels.renewed(vouch.clone());
            Ok::<_, String>(vouch)
        })?;
        *held(&self.inner.vouch) = vouch;
        Ok(())
    }

    /// Closes every connection, saying so to their peers.
    pub async fn close(&self) {
        self.stop();
        self.inner.links.close().await;
    }
}

impl Net {
    fn stop(&self) {
        self.accepting.abort();
        self.inner.ended.cancel();
        for task in held(&self.inner.tasks).drain(..) {
            task.abort();
        }
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Opens streams to peers.
#[derive(Debug, Clone)]
pub struct Opener(Arc<Inner>);

impl Opener {
    /// A stream to `peer` for `protocol`, connecting first when it is not.
    ///
    /// # Errors
    ///
    /// When the peer cannot be reached.
    pub async fn open(&self, peer: PeerId, protocol: &str) -> Result<Stream, String> {
        let link = tokio::select! {
            link = self.0.reach(peer) => link?,
            () = self.0.ended.cancelled() => return Err("the node ended".to_owned()),
        };
        opened(&link, protocol).await
    }
}

/// A stream through `link`, saying what it is for.
async fn opened(link: &Link, protocol: &str) -> Result<Stream, String> {
    let mut stream = link.open().await?;
    let name = format!("{protocol}\n");
    stream
        .write_all(name.as_bytes())
        .await
        .map_err(|err| err.to_string())?;
    Ok(stream)
}

/// Why a peer that answered, and went no further, was not reached.
const NOT_LET_IN: &str = "it does not let this node in";

/// The first of `calls` to be answered; none: the last one's why, a peer's
/// not letting this node in before any other.
async fn first_ok<T>(
    calls: impl IntoIterator<Item = impl Future<Output = Result<T, String>>>,
) -> Result<T, String> {
    use futures::StreamExt as _;
    let mut calls: futures::stream::FuturesUnordered<_> = calls.into_iter().collect();
    let mut why = None;
    while let Some(called) = calls.next().await {
        match called {
            Ok(link) => return Ok(link),
            Err(other) => {
                why = Some(why.map_or_else(|| other.clone(), |why| worse(other.clone(), why)));
            }
        }
    }
    Err(why.unwrap_or_else(|| "no address to reach it at".to_owned()))
}

/// Which of two is said: `why`, unless `other` is that this node is not
/// let in.
fn worse(why: String, other: String) -> String {
    if other == NOT_LET_IN { other } else { why }
}

/// What the peer says `stream` is for.
async fn named(stream: &mut Stream) -> Option<String> {
    let mut name = Vec::new();
    loop {
        let mut byte = [0];
        stream.read_exact(&mut byte).await.ok()?;
        match byte {
            [b'\n'] => return String::from_utf8(name).ok(),
            [byte] if name.len() < MOST_NAME => name.push(byte),
            _ => return None,
        }
    }
}

impl Inner {
    fn number(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    fn allows(&self, peer: &PeerId) -> bool {
        held(&self.allowed)
            .as_ref()
            .is_none_or(|allowed| allowed.contains(peer))
    }

    async fn on_lan(
        self: Arc<Self>,
        socket: tokio::net::UdpSocket,
        group: std::net::SocketAddrV4,
        port: u16,
    ) {
        let mut every = tokio::time::interval(lan::EVERY);
        let mut buffer = [0; 128];
        loop {
            tokio::select! {
                _ = every.tick() => {
                    // No network now: said again the next time.
                    let _ = socket.send_to(&lan::here(&self.me, port, crate::node::now_ms()), group).await;
                }
                came = socket.recv_from(&mut buffer) => {
                    let Ok((length, from)) = came else {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    };
                    let packet = buffer.get(..length).unwrap_or_default();
                    let known: Vec<PeerId> = held(&self.peers).keys().copied().collect();
                    let now = crate::node::now_ms();
                    if let Some((peer, port, said)) = lan::heard(packet, known, now) {
                        self.is_on_lan(peer, SocketAddr::new(from.ip(), port), said);
                    }
                }
            }
        }
    }

    /// `peer` said at `said`, by its clock, that it is `at` there: nothing
    /// unless it is newer than the last.
    fn is_on_lan(&self, peer: PeerId, at: SocketAddr, said: u64) {
        let mut peers = held(&self.peers);
        let peer = peers.entry(peer).or_default();
        if said <= peer.lan_said {
            return;
        }
        peer.lan_said = said;
        let lan = &mut peer.lan;
        lan.retain(|had| *had != at);
        lan.insert(0, at);
        lan.truncate(MOST_LAN);
    }

    /// The newest connection to `peer`.
    fn linked(&self, peer: &PeerId) -> Option<Link> {
        held(&self.peers)
            .get(peer)
            .and_then(|peer| peer.links.last())
            .map(|(_, link)| link.clone())
    }

    /// A connection to `peer`, by the key it had before too while it may
    /// still run that one.
    async fn reach(self: &Arc<Self>, peer: PeerId) -> Result<Link, String> {
        let before = held(&self.before).get(&peer).copied();
        let Some(before) = before else {
            return self.reach_key(peer).await;
        };
        if let Some(link) = self.linked(&peer).or_else(|| self.linked(&before)) {
            return Ok(link);
        }
        first_ok([peer, before].map(|key| Box::pin(self.reach_key(key)))).await
    }

    /// A connection to `peer`: the one there is, or one made now, at
    /// whichever of its addresses answers first.
    async fn reach_key(self: &Arc<Self>, peer: PeerId) -> Result<Link, String> {
        if let Some(link) = self.linked(&peer) {
            return Ok(link);
        }
        let calling = {
            let mut peers = held(&self.peers);
            Arc::clone(&peers.entry(peer).or_default().calling)
        };
        let asked = Instant::now();
        let mut failed = calling.lock().await;
        if let Some(link) = self.linked(&peer) {
            return Ok(link);
        }
        // Called while this waited, where it is still said to be, and no
        // answer: not called again for it.
        let places = self.addresses(&peer);
        if let Some(failed) = &*failed
            && failed.at >= asked
            && failed.places == places
        {
            return Err(failed.why.clone());
        }
        let called = self.reach_now(peer).await;
        *failed = called.as_ref().err().map(|why| Failed {
            at: Instant::now(),
            places,
            why: why.clone(),
        });
        called
    }

    /// [`Inner::reach`], `peer` called and by no one else meanwhile.
    async fn reach_now(self: &Arc<Self>, peer: PeerId) -> Result<Link, String> {
        if !self.allows(&peer) {
            return Err("not a peer allowed here".to_owned());
        }
        let straight = !self.addresses(&peer).is_empty();
        let link = if straight {
            let straight = Box::pin(self.call_straight(peer));
            let through = Box::pin(self.reach_through_later(peer, true));
            // Neither: why it was not reached where it is said to be, before
            // why no hub had it.
            match futures::future::select(straight, through).await {
                Either::Left((Ok(link), _)) | Either::Right((Ok(link), _)) => link,
                Either::Left((Err(why), through)) => {
                    through.await.map_err(|other| worse(why, other))?
                }
                Either::Right((Err(other), straight)) => {
                    straight.await.map_err(|why| worse(why, other))?
                }
            }
        } else {
            self.reach_through(peer).await?
        };
        // It may have been taken off the list while it was called.
        self.keep(peer, &link, true).await?;
        Ok(link)
    }

    fn addresses(&self, peer: &PeerId) -> Vec<Place> {
        held(&self.peers)
            .get(peer)
            .map(|peer| {
                let lan = peer.lan.iter().copied().map(Place::from);
                lan.chain(peer.addresses.iter().cloned()).collect()
            })
            .unwrap_or_default()
    }

    /// A connection to `peer` at one of its addresses, never through a
    /// hub: a hub itself.
    async fn reach_straight(self: &Arc<Self>, peer: PeerId) -> Result<Link, String> {
        let calling = {
            let mut peers = held(&self.peers);
            Arc::clone(&peers.entry(peer).or_default().calling)
        };
        let _calling = calling.lock().await;
        if let Some(link) = self.linked(&peer) {
            return Ok(link);
        }
        let link = self.call_straight(peer).await?;
        self.keep(peer, &link, false).await?;
        Ok(link)
    }

    /// `peer` called at each of its addresses: the first to answer.
    async fn call_straight(&self, peer: PeerId) -> Result<Link, String> {
        let addresses = self.addresses(&peer);
        if addresses.is_empty() {
            return Err("no address to reach it at".to_owned());
        }
        let calls = addresses.into_iter().map(|at| {
            Box::pin(async move {
                let link = self.call_at(peer, &at).await?;
                self.say_hello(&link, &peer).await?;
                Ok::<_, String>(link)
            })
        });
        first_ok(calls).await
    }

    /// `peer` called at `place`, at each address its name has.
    async fn call_at(&self, peer: PeerId, place: &Place) -> Result<Link, String> {
        let named = tokio::time::timeout(
            SAY_WAIT,
            tokio::net::lookup_host((place.host.as_str(), place.port)),
        );
        let found: Vec<SocketAddr> = named
            .await
            .map_err(|_| format!("{}: its name was not looked up in time", place.host))?
            .map_err(|err| format!("{}: {err}", place.host))?
            .collect();
        if found.is_empty() {
            return Err(format!("{}: no address", place.host));
        }
        if place.tcp {
            // UDP first: it does better where it gets through.
            tokio::time::sleep(TCP_WAIT).await;
        }
        let calls = found.into_iter().map(|at| {
            Box::pin(async move {
                if place.tcp {
                    self.links.call_tcp(peer, at).await
                } else {
                    self.links.call(peer, at).await
                }
            })
        });
        first_ok(calls).await
    }

    /// Says who this node is, first thing on `link`, and that it means to
    /// call `peer`. Not let in, its tunnel is not used again.
    async fn say_hello(&self, link: &Link, peer: &PeerId) -> Result<(), String> {
        let said = self.say_who(link, peer).await;
        if said.is_err() {
            link.close("");
            let now = Instant::now();
            self.links.tunnels(|all| all.turned_away(link.tunnel, now));
        }
        said
    }

    /// [`Inner::say_hello`], what it is answered.
    async fn say_who(&self, link: &Link, peer: &PeerId) -> Result<(), String> {
        let hello = Hello {
            vouch: Some(held(&self.vouch).clone()),
            to: peer.to_bytes(),
        };
        let said = async {
            let mut stream = opened(link, HELLO).await?;
            wire::write(&mut stream, &hello)
                .await
                .map_err(|err| err.to_string())?;
            wire::receive::<_, Response>(&mut stream, MOST_HELLO)
                .await
                .map_err(|err| err.to_string())
        };
        match tokio::time::timeout(SAY_WAIT, said).await {
            Ok(Ok(answer)) if answer.ok => {
                let shown = self.links.tunnels(|all| all.prove(link.tunnel, peer));
                shown
                    .then_some(())
                    .ok_or_else(|| "its key is another node's".to_owned())
            }
            Ok(Ok(answer)) => Err(answer.result),
            Ok(Err(_)) => Err(NOT_LET_IN.to_owned()),
            Err(_) => Err("no answer in time".to_owned()),
        }
    }

    /// Who the caller at the far end of `link` is, once it has said and
    /// shown it: its first stream answered.
    async fn hear_hello(&self, link: &Link) -> Result<PeerId, String> {
        let mut stream = link.accept().await?;
        if named(&mut stream).await.as_deref() != Some(HELLO) {
            return Err("it did not say who it is".to_owned());
        }
        let hello: Hello = wire::receive(&mut stream, MOST_HELLO)
            .await
            .map_err(|err| err.to_string())?;
        if hello.to != self.me.to_bytes() {
            return Err("a call for another node".to_owned());
        }
        let vouch = hello.vouch.ok_or("no vouch")?;
        let vouched = vouch.check(crate::node::now_ms() / 1000)?;
        // The tunnel is what shows it holds the key: a vouch for another
        // is someone else's, repeated.
        if vouched.run != link.run {
            return Err("a vouch for another's key".to_owned());
        }
        if vouched.peer == self.me || !self.allows(&vouched.peer) {
            return Err("not allowed".to_owned());
        }
        let may = |all: &mut Tunnels| all.prove(link.tunnel, &vouched.peer);
        if !self.links.tunnels(may) {
            return Err("without the network's key, or another node's tunnel".to_owned());
        }
        let welcome = Response {
            ok: true,
            result: String::new(),
        };
        // Before its answer, so it may open streams as soon as it has it.
        link.let_open(STRANGER_STREAMS);
        wire::write(&mut stream, &welcome)
            .await
            .map_err(|err| err.to_string())?;
        Ok(vouched.peer)
    }

    async fn accept(self: Arc<Self>) {
        let mut saying: HashMap<TunnelId, Arc<Semaphore>> = HashMap::new();
        while let Some(link) = self.links.accept().await {
            // Too many at once from one that has not said who it is: the
            // newest goes. No one else's place is taken by them.
            saying.retain(|_, turns| turns.available_permits() < SAYING);
            let turns = saying
                .entry(link.tunnel)
                .or_insert_with(|| Arc::new(Semaphore::new(SAYING)));
            let Ok(turn) = Arc::clone(turns).try_acquire_owned() else {
                link.close("busy");
                continue;
            };
            let inner = Arc::clone(&self);
            tokio::spawn(async move {
                let hello = tokio::time::timeout(SAY_WAIT, inner.hear_hello(&link)).await;
                drop(turn);
                if let Ok(Ok(peer)) = hello {
                    let _ = inner.keep(peer, &link, true).await;
                } else {
                    // No word of why: that is for who is known here.
                    link.close("");
                    let now = Instant::now();
                    inner.links.tunnels(|all| all.turn_away(link.tunnel, now));
                }
            });
        }
    }

    /// `link` is `peer`'s from now on: told, its streams served, until it
    /// closes. One `listed` was let in by the allow list: it may have been
    /// taken off it since.
    async fn keep(self: &Arc<Self>, peer: PeerId, link: &Link, listed: bool) -> Result<(), String> {
        let connection = self.number();
        {
            // Under this lock whoever takes a peer off the list closes its
            // connections: this one is there to be closed, or never is.
            let mut peers = held(&self.peers);
            if self.gate.bars(&peer) || (listed && !self.allows(&peer)) {
                link.close("");
                return Err("not allowed".to_owned());
            }
            let links = &mut peers.entry(peer).or_default().links;
            if links.len() >= usize::try_from(crate::node::MOST_PER_PEER).unwrap_or(usize::MAX) {
                link.close("too many connections");
                return Err("too many connections to it".to_owned());
            }
            if !self.links.tunnels(|all| all.hold(link.tunnel)) {
                link.close("");
                return Err("the tunnel went".to_owned());
            }
            links.push((connection, link.clone()));
        }
        if self.gate.lets_in(&peer) {
            self.admit(link);
        }
        let up = self.way(link.at).map(|at| Event::Connected {
            peer,
            connection,
            at,
        });
        let (inner, link) = (Arc::clone(self), link.clone());
        let (say, said) = tokio::sync::oneshot::channel();
        // From here on it is this task's, whoever called gives up or not.
        tokio::spawn(async move {
            if let Some(up) = up {
                let _ = inner.events.send(up).await;
            }
            let _ = say.send(());
            let keyed = inner.links.tunnels(|all| all.is_keyed(link.tunnel));
            let mut asks = 0;
            while let Ok(stream) = link.accept().await {
                if !inner.gate.lets_in(&peer) {
                    asks += 1;
                    if asks > STRANGER_ASKS {
                        link.close("");
                        break;
                    }
                }
                tokio::spawn(Arc::clone(&inner).serve(peer, keyed, stream));
            }
            let now = Instant::now();
            inner.links.tunnels(|all| all.let_go(link.tunnel, now));
            let left = {
                let mut peers = held(&inner.peers);
                let left = peers.get_mut(&peer).map_or(0, |peer| {
                    peer.links.retain(|(id, _)| *id != connection);
                    peer.links.len()
                });
                // A stranger leaves nothing: there is no end of them.
                if left == 0
                    && !inner.gate.lets_in(&peer)
                    && peers.get(&peer).is_some_and(Peer::is_nothing)
                {
                    peers.remove(&peer);
                }
                left
            };
            inner.hub_left(&peer, &link);
            if left == 0 {
                held(&inner.said).left(&peer);
            }
            let down = Event::Closed {
                peer,
                connection,
                left,
            };
            let _ = inner.events.send(down).await;
        });
        let _ = said.await;
        Ok(())
    }

    /// The peer at the far end of `link` is let in by the node.
    fn admit(&self, link: &Link) {
        self.links.tunnels(|all| all.admit(link.tunnel));
        link.let_open(super::link::STREAMS);
    }

    /// A stream `peer` opened: what it is for and asks read here, aside,
    /// and the node told. Of one that came without the private network's
    /// key (not `keyed`) only what its code is for is taken.
    async fn serve(self: Arc<Self>, peer: PeerId, keyed: bool, mut stream: Stream) {
        let most = if self.gate.lets_in(&peer) {
            wire::MOST_REQUEST
        } else {
            STRANGER_REQUEST
        };
        let read = async {
            let name = named(&mut stream).await?;
            if !keyed && name != wire::PROTOCOL {
                return None;
            }
            if name == EVENT {
                self.event_heard(peer, stream).await;
                return None;
            }
            let request: Request = wire::receive(&mut stream, most).await.ok()?;
            (keyed || request.method == "mesh.enroll").then_some((name, request, stream))
        };
        let Ok(Some((name, request, stream))) = tokio::time::timeout(SAY_WAIT, read).await else {
            return;
        };
        if name == HUB {
            self.hub_asked(peer, &request, stream);
            return;
        }
        let event = if name == wire::PROTOCOL {
            Event::Asked {
                peer,
                request,
                answer: Answering(stream),
            }
        } else if let Some(protocol) = self.served.iter().find(|served| **served == name) {
            Event::Opened {
                peer,
                protocol,
                request,
                stream,
            }
        } else {
            let response = Response {
                ok: false,
                result: format!("{} {name}", crate::node::OLDER),
            };
            Answering(stream).send(response);
            return;
        };
        let _ = self.events.send(event).await;
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;
    use crate::identity::Keypair;

    fn now() -> u64 {
        crate::node::now_ms() / 1000
    }

    fn id(key: &Keypair) -> PeerId {
        key.public().to_peer_id()
    }

    async fn node(key: &Keypair, allowed: Option<&[PeerId]>) -> Net {
        node_of(key, allowed, Gate::new(false)).await
    }

    async fn node_of(key: &Keypair, allowed: Option<&[PeerId]>, gate: Arc<Gate>) -> Net {
        let setup = Setup {
            identity: key,
            network: None,
            allowed: allowed.map(|allowed| allowed.iter().copied().collect()),
            gate,
            hub: false,
            joins: false,
            served: &[wire::FILE],
            now: now(),
        };
        Net::listen(SocketAddr::from(([127, 0, 0, 1], 0)), setup)
            .await
            .unwrap()
    }

    async fn next(net: &mut Net) -> Event {
        tokio::time::timeout(Duration::from_secs(20), net.event())
            .await
            .unwrap()
            .unwrap()
    }

    /// The next thing that is no coming or going.
    async fn next_said(net: &mut Net) -> Event {
        loop {
            match next(net).await {
                Event::Connected { .. }
                | Event::Closed { .. }
                | Event::Moved { .. }
                | Event::Hub { .. } => {}
                event => return event,
            }
        }
    }

    fn asking(method: &str) -> Request {
        crate::node::request(method, &serde_json::json!({}), None)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn peers_call_each_other_on_one_connection() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ecdsa());
        let mut a = node(&one, Some(&[id(&two)])).await;
        let mut b = node(&two, Some(&[id(&one)])).await;
        a.add_address(id(&two), b.at().unwrap());
        // Two at once, and one back the other way: b has no address of a's.
        let calls = [a.call(id(&two), asking("x")), a.call(id(&two), asking("x"))];
        for _ in 0..2 {
            let Event::Asked {
                peer,
                request,
                answer,
            } = next_said(&mut b).await
            else {
                panic!("not asked");
            };
            assert_eq!((peer, request.method.as_str()), (id(&one), "x"));
            answer.send(Response {
                ok: true,
                result: "7".to_owned(),
            });
        }
        for _ in 0..2 {
            let Event::Answered { call, answer } = next_said(&mut a).await else {
                panic!("not answered");
            };
            assert!(calls.contains(&call));
            assert_eq!(answer.unwrap().result, "7");
        }
        let back = b.call(id(&one), asking("y"));
        let Event::Asked { peer, answer, .. } = next_said(&mut a).await else {
            panic!("not asked");
        };
        assert_eq!(peer, id(&two));
        answer.send(Response::default());
        assert!(matches!(next_said(&mut b).await, Event::Answered { call, .. } if call == back));
        assert_eq!(held(&a.inner.peers).get(&id(&two)).unwrap().links.len(), 1);

        a.disconnect(&id(&two));
        assert!(matches!(next(&mut a).await, Event::Closed { left: 0, .. }));
        assert!(matches!(next(&mut b).await, Event::Closed { left: 0, .. }));
        assert!(!a.is_connected(&id(&two)) && b.connected().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stream_is_for_what_it_says_and_only_that() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let a = node(&one, None).await;
        let mut b = node(&two, None).await;
        a.add_address(id(&two), b.at().unwrap());
        let mut stream = a.opener().open(id(&two), wire::FILE).await.unwrap();
        wire::send(&mut stream, &asking("file")).await.unwrap();
        let Event::Opened {
            protocol,
            request,
            stream: mut theirs,
            ..
        } = next_said(&mut b).await
        else {
            panic!("not opened");
        };
        assert_eq!((protocol, request.method.as_str()), (wire::FILE, "file"));
        theirs.write_all(b"bytes").await.unwrap();
        theirs.close().await.unwrap();
        let mut got = Vec::new();
        stream.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"bytes");

        let mut stream = a.opener().open(id(&two), wire::RUN).await.unwrap();
        wire::send(&mut stream, &asking("run")).await.unwrap();
        let answer: Response = wire::receive(&mut stream, 1024).await.unwrap();
        assert!(!answer.ok && answer.result.contains(wire::RUN));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stranger_is_not_let_in() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let mut a = node(&one, None).await;
        let b = node(&two, Some(&[])).await;
        a.add_address(id(&two), b.at().unwrap());
        let _ = a.call(id(&two), asking("pane.list"));
        let Event::Answered { answer, .. } = next_said(&mut a).await else {
            panic!("not answered");
        };
        assert_eq!(answer, Err(NOT_LET_IN.to_owned()));
        assert_eq!(b.connected(), []);
        // Allowed, it is.
        b.allow(id(&one));
        assert!(a.opener().open(id(&two), wire::FILE).await.is_ok());
        assert_eq!(b.connected(), [id(&one)]);
    }

    /// A caller of `node` through a tunnel of its own, run key `run`, that
    /// says `vouch` and that it calls `to`: whether it was let in.
    async fn says(node: PeerId, at: SocketAddr, run: RunKey, vouch: &Vouch, to: PeerId) -> bool {
        let identity = Keypair::generate_ed25519();
        let own = Vouch::sign(&run, &identity, now()).unwrap();
        let tunnels = Tunnels::new(id(&identity), run, own, None);
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        let links = Links::listen(any, tunnels).await.unwrap();
        let link = links.call(node, at).await.unwrap();
        let mut stream = opened(&link, HELLO).await.unwrap();
        let hello = Hello {
            vouch: Some(vouch.clone()),
            to: to.to_bytes(),
        };
        wire::write(&mut stream, &hello).await.unwrap();
        wire::receive::<_, Response>(&mut stream, MOST_HELLO)
            .await
            .is_ok_and(|answer| answer.ok)
    }

    /// The vouch a node tells whoever asks is no way to be it.
    #[tokio::test(flavor = "multi_thread")]
    async fn anothers_vouch_lets_no_one_in() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let a = node(&one, None).await;
        let b = node(&two, Some(&[id(&one)])).await;
        let theirs = held(&a.inner.vouch).clone();
        assert_eq!(theirs.check(now()).unwrap().peer, id(&one));
        let (to, at) = (id(&two), b.at().unwrap());
        assert!(!says(to, at, RunKey::generate(), &theirs, to).await);
        assert_eq!(b.connected(), []);
    }

    /// One that meant to call another, whose vouch named this node's key.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_call_for_another_node_is_refused() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let b = node(&two, Some(&[id(&one)])).await;
        let (at, other) = (b.at().unwrap(), id(&Keypair::generate_ed25519()));
        for (to, let_in) in [(other, false), (id(&two), true)] {
            let run = RunKey::generate();
            let vouch = Vouch::sign(&run, &one, now()).unwrap();
            assert_eq!(says(id(&two), at, run, &vouch, to).await, let_in);
        }
    }

    /// Connections that say nothing take no one's place.
    #[tokio::test(flavor = "multi_thread")]
    async fn silent_callers_keep_no_one_out() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let a = node(&one, None).await;
        let b = node(&two, Some(&[id(&one)])).await;
        let at = b.at().unwrap();
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        let mut silent = Vec::new();
        for _ in 0..20 {
            let (key, run) = (Keypair::generate_ed25519(), RunKey::generate());
            let own = Vouch::sign(&run, &key, now()).unwrap();
            let links = Links::listen(any, Tunnels::new(id(&key), run, own, None))
                .await
                .unwrap();
            for _ in 0..3 {
                if let Ok(link) = links.call(id(&two), at).await {
                    silent.push((links.clone(), link));
                }
            }
        }
        assert!(silent.len() >= 20, "{}", silent.len());
        a.add_address(id(&two), at);
        let open = a.opener();
        let called = open.open(id(&two), wire::FILE);
        let called = tokio::time::timeout(Duration::from_secs(8), called).await;
        assert!(matches!(called, Ok(Ok(_))), "{called:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stranger_gone_is_forgotten() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let mut b = node_of(&two, None, Gate::new(true)).await;
        let a = node(&one, None).await;
        a.add_address(id(&two), b.at().unwrap());
        let _ = a.call(id(&two), asking("mesh.cert"));
        while !matches!(next(&mut b).await, Event::Asked { .. }) {}
        assert!(held(&b.inner.peers).contains_key(&id(&one)));
        a.close().await;
        while !matches!(next(&mut b).await, Event::Closed { left: 0, .. }) {}
        assert!(held(&b.inner.peers).is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_node_ended_while_it_calls_lets_its_address_go() {
        // Takes connections, and never says a word.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let place = Place {
            tcp: true,
            ..Place::from(silent.local_addr().unwrap())
        };
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let net = node(&one, Some(&[id(&two)])).await;
        let at = net.at().unwrap();
        net.add_address(id(&two), place);
        let _ = net.call(id(&two), asking("x"));
        let opener = net.opener();
        let opening = tokio::spawn(async move { opener.open(id(&two), wire::FILE).await.is_err() });
        tokio::time::sleep(TCP_WAIT + Duration::from_millis(500)).await;
        drop(net);
        assert!(opening.await.unwrap());
        let free = async {
            while std::net::UdpSocket::bind(at).is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let freed = tokio::time::timeout(Duration::from_secs(3), free).await;
        assert!(freed.is_ok(), "its address is still taken");
    }

    /// Told where a peer is while it is called where it is not: who waits
    /// on that call calls it there, not failed with it.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_address_learned_while_a_call_fails_is_called() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let place = Place {
            tcp: true,
            ..Place::from(silent.local_addr().unwrap())
        };
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let far = id(&two);
        let a = node(&one, Some(&[far])).await;
        let b = node(&two, Some(&[id(&one)])).await;
        a.add_address(far, place);
        let first = a.opener();
        let first = tokio::spawn(async move { first.open(far, wire::FILE).await.is_err() });
        tokio::time::sleep(Duration::from_millis(200)).await;
        a.add_address(far, b.at().unwrap());
        let opened = a.opener().open(far, wire::FILE).await;
        assert!(first.await.unwrap(), "the first had only the old address");
        assert_eq!(opened.err(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_peer_taken_off_the_list_while_called_is_not_kept() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let far = id(&two);
        let a = node(&one, Some(&[far])).await;
        let b = node(&two, None).await;
        let at = b.listen_tcp(SocketAddr::from(([127, 0, 0, 1], 0))).await;
        // Over TCP it is called only after a wait: time to change one's mind.
        let place = Place {
            tcp: true,
            ..Place::from(at.unwrap())
        };
        a.add_address(far, place);
        let opener = a.opener();
        let opening = tokio::spawn(async move { opener.open(far, wire::FILE).await });
        tokio::time::sleep(TCP_WAIT / 2).await;
        a.disallow(&far);
        a.disconnect(&far);
        // Not "not a peer allowed here": the call had begun.
        assert_eq!(opening.await.unwrap().err().unwrap(), "not allowed");
        assert!(!a.is_connected(&far));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_connection_whose_caller_gave_up_is_let_go_once_dead() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let far = id(&two);
        let mut a = node(&one, None).await;
        let b = node(&two, None).await;
        a.add_address(far, b.at().unwrap());
        // No room to say it is connected: who called waits, and gives up.
        let filler = || Event::Answered {
            call: 0,
            answer: Err(String::new()),
        };
        while a.inner.events.try_send(filler()).is_ok() {}
        let opener = a.opener();
        let opening = tokio::spawn(async move { opener.open(far, wire::FILE).await.is_ok() });
        let connected = async {
            while !a.is_connected(&far) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), connected)
            .await
            .unwrap();
        opening.abort();
        assert!(opening.await.unwrap_err().is_cancelled());
        b.close().await;
        while !matches!(next(&mut a).await, Event::Closed { left: 0, .. }) {}
        assert!(!a.is_connected(&far));
    }

    /// Until the node lets a peer in, it may show who it is and no more.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_not_let_in_yet_may_ask_only_so_much() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let mut a = node(&one, None).await;
        let mut b = node_of(&two, None, Gate::new(true)).await;
        a.add_address(id(&two), b.at().unwrap());
        let mut asked = 0;
        for _ in 0..=STRANGER_ASKS {
            let _ = a.call(id(&two), asking("mesh.cert"));
        }
        // One too many, and it is gone, with what it had under way.
        loop {
            match next(&mut b).await {
                Event::Closed { left: 0, .. } => break,
                Event::Asked { answer, .. } => {
                    asked += 1;
                    answer.send(Response::default());
                }
                _ => {}
            }
        }
        assert!((1..=STRANGER_ASKS).contains(&asked), "{asked}");
        drop(a.event().await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_node_is_vouched_for_again_in_time() {
        let key = Keypair::generate_ed25519();
        let a = node(&key, None).await;
        let vouch = || held(&a.inner.vouch).clone();
        let first = vouch();
        a.renew(&key, now()).unwrap();
        assert_eq!(vouch(), first, "too soon");
        let later = now() + super::super::vouch::LASTS_S - 60;
        a.renew(&key, later).unwrap();
        let (was, is) = (first.check(now()).unwrap(), vouch().check(later).unwrap());
        assert_eq!((was.peer, was.run), (is.peer, is.run));
        assert!(is.until > was.until);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_network_to_be_found_on_stops_no_node() {
        let a = node(&Keypair::generate_ed25519(), None).await;
        // An address kept for documents: no machine's.
        let nowhere = std::net::Ipv4Addr::new(198, 51, 100, 77);
        assert!(lan::listen(lan::GROUP, nowhere).is_err());
        assert_eq!(a.find_on_lan(lan::GROUP, nowhere), Ok(()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_peer_on_the_same_network_is_found() {
        let keys: [Keypair; 2] = std::array::from_fn(|_| Keypair::generate_ed25519());
        let [one, two] = &keys;
        let mut a = node(one, None).await;
        let mut b = node(two, None).await;
        // A port of the test's own: no node of this machine hears it.
        let free = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        let group = std::net::SocketAddrV4::new(*lan::GROUP.ip(), port);
        let on = std::net::Ipv4Addr::LOCALHOST;
        a.allow(id(two));
        a.find_on_lan(group, on).unwrap();
        b.find_on_lan(group, on).unwrap();
        for _ in 0..100 {
            if !a.inner.addresses(&id(two)).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let port = b.at().unwrap().port();
        let found = a.inner.addresses(&id(two));
        assert!(
            matches!(found.as_slice(), [at] if at.port == port),
            "{found:?}"
        );
        // b, which does not know a, is told nothing by it.
        assert_eq!(b.inner.addresses(&id(one)), []);
        let _ = (&mut a, &mut b);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stream_before_saying_who_goes_nowhere() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let mut b = node(&two, None).await;
        let run = RunKey::generate();
        let own = Vouch::sign(&run, &one, now()).unwrap();
        let tunnels = Tunnels::new(id(&one), run, own, None);
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        let links = Links::listen(any, tunnels).await.unwrap();
        let link = links.call(id(&two), b.at().unwrap()).await.unwrap();
        let mut stream = opened(&link, wire::PROTOCOL).await.unwrap();
        wire::write(&mut stream, &asking("pane.list"))
            .await
            .unwrap();
        assert!(
            wire::receive::<_, Response>(&mut stream, 1024)
                .await
                .is_err()
        );
        let none = tokio::time::timeout(Duration::from_millis(200), b.event()).await;
        assert!(none.is_err(), "{none:?}");
    }
}
