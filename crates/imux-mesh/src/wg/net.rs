//! The peers a node is connected to over WireGuard: who each is, calls to
//! and from it, and streams.
//!
//! A tunnel shows that its far end holds a run key. The first stream of a
//! connection says whose: the caller's [`Vouch`], which must name that
//! very key. A vouch is no secret (a node tells its own to whoever asks by
//! its ID), so one said through a tunnel of another key is refused. The
//! caller knows whom it called already.
//!
//! What a peer may do is not decided here but by the node, on each
//! request, as it is over libp2p.

mod events;
mod hub;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{Semaphore, mpsc};

use super::held;
use super::lan;
use super::link::{Link, Links};
use super::tunnels::Tunnels;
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
/// Callers saying who they are at once, at most.
const SAYING: usize = 32;
/// A vouch is smaller than this.
const MOST_HELLO: usize = 1024;
/// The name of what a stream is for is shorter than this.
const MOST_NAME: usize = 64;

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
    pub fn send(mut self, response: Response) {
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
    served: &'static [&'static str],
    gate: Arc<Gate>,
    hub: bool,
    hubs: Mutex<hub::Hubs>,
    said: Mutex<events::Events>,
    /// Where it listens over TCP.
    tcp: Mutex<Vec<SocketAddr>>,
    /// Ended with the node.
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    events: mpsc::Sender<Event>,
    next: AtomicU64,
}

#[derive(Debug, Default)]
struct Peer {
    /// Where to call it.
    addresses: Vec<Place>,
    /// Where it last said it is on this network.
    lan: Vec<SocketAddr>,
    /// Its connections, oldest first.
    links: Vec<(u64, Link)>,
    /// Held while it is called, so two calls to it make one connection.
    calling: Arc<tokio::sync::Mutex<()>>,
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
            peers: Mutex::default(),
            served: setup.served,
            gate: setup.gate,
            hub: setup.hub,
            hubs: Mutex::default(),
            said: Mutex::default(),
            tcp: Mutex::default(),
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

    /// Says on the local network that this node is there, and takes the
    /// addresses of the peers it knows that say so, in `group` on the
    /// network of address `on`.
    ///
    /// # Errors
    ///
    /// When the network cannot be listened to.
    pub fn find_on_lan(
        &self,
        group: std::net::SocketAddrV4,
        on: std::net::Ipv4Addr,
    ) -> Result<(), String> {
        let said = |err: std::io::Error| format!("mdns: {err}");
        let socket = lan::listen(group, on).map_err(said)?;
        let port = self.at().map_err(said)?.port();
        let finding = tokio::spawn(Arc::clone(&self.inner).on_lan(socket, group, port));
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
                let link = inner.reach(peer).await?;
                let mut stream = opened(&link, wire::PROTOCOL).await?;
                wire::write(&mut stream, &request)
                    .await
                    .map_err(|err| err.to_string())?;
                wire::receive(&mut stream, wire::MOST_RESPONSE)
                    .await
                    .map_err(|err| err.to_string())
            };
            let answer = tokio::time::timeout(ANSWER_WAIT, asked)
                .await
                .unwrap_or_else(|_| Err("no answer in time".to_owned()));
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
        let link = self.0.reach(peer).await?;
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
                    let _ = socket.send_to(&lan::here(&self.me, port), group).await;
                }
                came = socket.recv_from(&mut buffer) => {
                    let Ok((length, from)) = came else {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    };
                    let packet = buffer.get(..length).unwrap_or_default();
                    let known: Vec<PeerId> = held(&self.peers).keys().copied().collect();
                    if let Some((peer, port)) = lan::heard(packet, known) {
                        self.is_on_lan(peer, SocketAddr::new(from.ip(), port));
                    }
                }
            }
        }
    }

    fn is_on_lan(&self, peer: PeerId, at: SocketAddr) {
        let mut peers = held(&self.peers);
        let lan = &mut peers.entry(peer).or_default().lan;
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

    /// A connection to `peer`: the one there is, or one made now, at
    /// whichever of its addresses answers first.
    async fn reach(self: &Arc<Self>, peer: PeerId) -> Result<Link, String> {
        if let Some(link) = self.linked(&peer) {
            return Ok(link);
        }
        let calling = {
            let mut peers = held(&self.peers);
            Arc::clone(&peers.entry(peer).or_default().calling)
        };
        let _calling = calling.lock().await;
        if let Some(link) = self.linked(&peer) {
            return Ok(link);
        }
        if !self.allows(&peer) {
            return Err("not a peer allowed here".to_owned());
        }
        let straight = !self.addresses(&peer).is_empty();
        let link = if straight {
            let ways = [
                futures::future::Either::Left(self.call_straight(peer)),
                futures::future::Either::Right(self.reach_through_later(peer, true)),
            ];
            let ways = ways.into_iter().map(Box::pin);
            futures::future::select_ok(ways).await?.0
        } else {
            self.reach_through(peer).await?
        };
        self.keep(peer, &link).await?;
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
        self.keep(peer, &link).await?;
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
                self.say_hello(&link).await?;
                Ok::<_, String>(link)
            })
        });
        let (link, _) = futures::future::select_ok(calls).await?;
        Ok(link)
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
        Ok(futures::future::select_ok(calls).await?.0)
    }

    /// Says who this node is, first thing on `link`.
    async fn say_hello(&self, link: &Link) -> Result<(), String> {
        let vouch = held(&self.vouch).clone();
        let said = async {
            let mut stream = opened(link, HELLO).await?;
            wire::write(&mut stream, &vouch)
                .await
                .map_err(|err| err.to_string())?;
            wire::receive::<_, Response>(&mut stream, MOST_HELLO)
                .await
                .map_err(|err| err.to_string())
        };
        match tokio::time::timeout(SAY_WAIT, said).await {
            Ok(Ok(answer)) if answer.ok => Ok(()),
            Ok(Ok(answer)) => Err(answer.result),
            Ok(Err(_)) => Err("it does not let this node in".to_owned()),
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
        let vouch: Vouch = wire::receive(&mut stream, MOST_HELLO)
            .await
            .map_err(|err| err.to_string())?;
        let vouched = vouch.check(crate::node::now_ms() / 1000)?;
        // The tunnel is what shows it holds the key: a vouch for another
        // is someone else's, repeated.
        if vouched.run != link.run {
            return Err("a vouch for another's key".to_owned());
        }
        let may = |all: &mut Tunnels| all.may_be(link.tunnel, &vouched.peer);
        if !self.links.tunnels(may) {
            return Err("without the network's key".to_owned());
        }
        if vouched.peer == self.me || !self.allows(&vouched.peer) {
            return Err("not allowed".to_owned());
        }
        let welcome = Response {
            ok: true,
            result: String::new(),
        };
        // Before its answer, so it may open streams as soon as it has it.
        link.let_in();
        wire::write(&mut stream, &welcome)
            .await
            .map_err(|err| err.to_string())?;
        Ok(vouched.peer)
    }

    async fn accept(self: Arc<Self>) {
        let saying = Arc::new(Semaphore::new(SAYING));
        while let Some(link) = self.links.accept().await {
            // Too many at once who have not said who they are: the newest
            // goes, and a peer calls again.
            let Ok(turn) = Arc::clone(&saying).try_acquire_owned() else {
                link.close("busy");
                continue;
            };
            let inner = Arc::clone(&self);
            tokio::spawn(async move {
                let hello = tokio::time::timeout(SAY_WAIT, inner.hear_hello(&link)).await;
                drop(turn);
                match hello {
                    Ok(Ok(peer)) => {
                        let _ = inner.keep(peer, &link).await;
                    }
                    // No word of why: that is for who is known here.
                    _ => link.close(""),
                }
            });
        }
    }

    /// `link` is `peer`'s from now on: told, its streams served, until it
    /// closes.
    async fn keep(self: &Arc<Self>, peer: PeerId, link: &Link) -> Result<(), String> {
        let connection = self.number();
        {
            let mut peers = held(&self.peers);
            let links = &mut peers.entry(peer).or_default().links;
            if links.len() >= usize::try_from(crate::node::MOST_PER_PEER).unwrap_or(usize::MAX) {
                link.close("too many connections");
                return Err("too many connections to it".to_owned());
            }
            links.push((connection, link.clone()));
        }
        if let Some(at) = self.way(link.at) {
            let up = Event::Connected {
                peer,
                connection,
                at,
            };
            let _ = self.events.send(up).await;
        }
        let (inner, link) = (Arc::clone(self), link.clone());
        tokio::spawn(async move {
            while let Ok(stream) = link.accept().await {
                tokio::spawn(Arc::clone(&inner).serve(peer, stream));
            }
            let left = {
                let mut peers = held(&inner.peers);
                peers.get_mut(&peer).map_or(0, |peer| {
                    peer.links.retain(|(id, _)| *id != connection);
                    peer.links.len()
                })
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
        Ok(())
    }

    /// A stream `peer` opened: what it is for and asks read here, aside,
    /// and the node told.
    async fn serve(self: Arc<Self>, peer: PeerId, mut stream: Stream) {
        let read = async {
            let name = named(&mut stream).await?;
            if name == EVENT {
                self.event_heard(peer, stream).await;
                return None;
            }
            let request: Request = wire::receive(&mut stream, wire::MOST_REQUEST).await.ok()?;
            Some((name, request, stream))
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
        let setup = Setup {
            identity: key,
            network: None,
            allowed: allowed.map(|allowed| allowed.iter().copied().collect()),
            gate: Gate::new(false),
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
                Event::Connected { .. } | Event::Closed { .. } | Event::Moved { .. } => {}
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
        assert!(answer.is_err(), "{answer:?}");
        assert_eq!(b.connected(), []);
        // Allowed, it is.
        b.allow(id(&one));
        assert!(a.opener().open(id(&two), wire::FILE).await.is_ok());
        assert_eq!(b.connected(), [id(&one)]);
    }

    /// A caller through a tunnel of its own that says `vouch`: whether it
    /// was let in.
    async fn says(node: PeerId, at: SocketAddr, vouch: &Vouch) -> bool {
        let identity = Keypair::generate_ed25519();
        let run = RunKey::generate();
        let own = Vouch::sign(&run, &identity, now()).unwrap();
        let tunnels = Tunnels::new(id(&identity), run, own, None);
        let any = SocketAddr::from(([127, 0, 0, 1], 0));
        let links = Links::listen(any, tunnels).await.unwrap();
        let link = links.call(node, at).await.unwrap();
        let mut stream = opened(&link, HELLO).await.unwrap();
        wire::write(&mut stream, vouch).await.unwrap();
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
        assert!(!says(id(&two), b.at().unwrap(), &theirs).await);
        assert_eq!(b.connected(), []);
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
