//! A node's WireGuard tunnels, all on one UDP port: what comes in goes to
//! the tunnel it belongs to, what goes out is sealed. Nothing here touches
//! a socket: packets come in ([`Tunnels::heard`]), and what is to be sent
//! and told comes back ([`Out`]).
//!
//! A tunnel shows that its far end holds a run key, not who that is or
//! what it may do: its first stream says that. The `Tunn` of
//! `gotatun-noise` answers any handshake given to it, so every packet goes
//! through its rate limiter here first.
//!
//! A caller is new until the node lets it in ([`Tunnels::admit`]), and new
//! callers share [`WAITING`] places, from their first packet on: past half
//! of them each has to show it is where it says it is, and a full house
//! costs whoever has the most. A tunnel no connection is held in goes
//! after [`UNUSED`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::BytesMut;
use gotatun_crypto::x25519;
use gotatun_noise::handshake::parse_handshake_anon;
use gotatun_noise::index_table::IndexTable;
use gotatun_noise::rate_limiter::RateLimiter;
use gotatun_noise::{PresharedKey, Tunn, TunnResult};
use gotatun_packet::{Packet, WgKind};

use super::tcp::made_up;
use super::vouch::{RunKey, Vouch, Vouched};
use super::who::{self, Asked};
use crate::identity::PeerId;
use crate::netkey::NetworkKey;

/// The most a packet holds before it is sealed: IPv6's least, so it fits
/// every path, relayed ones too.
pub const MTU: u16 = 1280;
/// The most a datagram in a tunnel holds: its length goes with it.
pub const DATAGRAM: usize = MTU as usize - 2;
/// Tunnels at once, at most.
pub const MOST: usize = 1024;
/// Callers not let in yet, at most: a full handshake makes no difference.
pub const WAITING: usize = 128;
/// And of those, from one address.
pub const WAITING_FROM_ONE: usize = 8;
/// How long a tunnel stays with no connection held in it.
pub const UNUSED: Duration = Duration::from_secs(30);
/// One turned away counts as unused this long already: what is left is for
/// the word of it to get there.
const TURNED_AWAY: Duration = Duration::from_secs(28);
/// How long a caller has to show it.
pub const WAIT: Duration = Duration::from_secs(10);
/// Handshakes a second from one address before it must prove, with
/// WireGuard's cookie, that it is there.
const HANDSHAKES: u64 = 20;
/// And from all together: they may come from addresses made up.
const HANDSHAKES_IN_ALL: usize = 100;
/// How long one that showed a code has to come.
const JOINING: Duration = Duration::from_secs(30);
/// Questions answered a second, and to one address. An answer is never
/// longer than its question, and costs little to make.
const ANSWERS: usize = 5000;
const ANSWERS_TO_ONE: usize = 10;
/// How often a node is asked again, and how many times in all.
const ASK_AGAIN: Duration = Duration::from_secs(1);
const ASKS: u32 = 5;
/// The handshakes of a tunnel whose packets may still come: `Tunn` keeps
/// eight sessions, and the handshakes under way.
const INDEXES: usize = 12;

/// The most a relayed packet makes of the one that carries it: a whole
/// sealed one of [`MTU`], and whom it is for.
const CARRYING: u16 = 1360;
/// A tunnel whose way said nothing for this long goes by a worse one it
/// knows, a hub's say. A connection says something every five seconds.
const QUIET: Duration = Duration::from_secs(12);
/// The bytes a hub passes on for one peer in a second, at most.
const RELAYED: usize = 16 << 20;
/// In the length a packet begins with: it is one to pass on, or one passed
/// on. A datagram's own is always less.
const TO: u16 = 0x8000;
const CAME: u16 = 0x4000;

/// A node as a hub's packets name it: a hash of its ID, all of one length.
pub type Name = [u8; 32];

/// What hubs' packets call `peer`.
#[must_use]
pub fn name_of(peer: &PeerId) -> Name {
    blake3::derive_key("imux mesh 2026-12-25 relayed", &peer.to_bytes())
}

/// The way to a tunnel's far end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Path {
    /// Straight to an address.
    Direct(SocketAddr),
    /// Through the hub at the end of this tunnel, which knows the far end
    /// by this name. It passes on sealed packets, and cannot open them.
    Through(TunnelId, Name),
}

impl From<SocketAddr> for Path {
    fn from(at: SocketAddr) -> Self {
        Self::Direct(at)
    }
}

impl std::fmt::Display for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Direct(at) => at.fmt(f),
            Self::Through(..) => f.write_str("through a hub"),
        }
    }
}

impl Path {
    /// How good a way it is, the best 0: UDP, then TCP, then a hub.
    fn rank(self) -> u8 {
        match self {
            Self::Direct(at) if made_up(&at) => 1,
            Self::Direct(_) => 0,
            Self::Through(..) => 2,
        }
    }

    /// The address limits are counted by: a whole IPv6 network, which is
    /// one machine's to pick from; for a node behind a hub one made of its
    /// name, so its neighbours there have theirs.
    fn counted(self) -> SocketAddr {
        match self {
            Self::Direct(at) => SocketAddr::new(super::tcp::counted(at), at.port()),
            Self::Through(_, name) => {
                let mut ip = [0; 16];
                ip.copy_from_slice(&name[..16]);
                SocketAddr::from((ip, 0))
            }
        }
    }
}

/// When something came.
#[derive(Debug, Clone, Copy)]
struct When {
    now: Instant,
    /// Seconds since the Unix epoch.
    s: u64,
}

/// A packet inside a hub's tunnel: whom it is for or from, and itself.
fn relayed(plain: &Packet) -> Option<(u16, Name, &[u8])> {
    let (first, rest) = plain.split_first_chunk::<2>()?;
    let first = u16::from_be_bytes(*first);
    let (kind, length) = (first & (TO | CAME), usize::from(first & !(TO | CAME)));
    let (name, rest) = rest.split_first_chunk::<32>()?;
    (kind == TO || kind == CAME).then_some(())?;
    Some((kind, *name, rest.get(..length)?))
}

/// A tunnel, by a number never used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TunnelId(pub u64);

/// A datagram that came through a tunnel.
#[derive(Debug)]
pub struct Datagram(Packet);

impl Datagram {
    /// The one in `packet`, padded and its length first: none in a
    /// keepalive, or a packet that says more than it holds.
    fn of(packet: Packet) -> Option<Self> {
        let (length, rest) = packet.split_first_chunk::<2>()?;
        (usize::from(u16::from_be_bytes(*length)) <= rest.len()).then_some(Self(packet))
    }

    /// Its bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        let Some((length, rest)) = self.0.split_first_chunk::<2>() else {
            return &[];
        };
        rest.get(..usize::from(u16::from_be_bytes(*length)))
            .unwrap_or_default()
    }
}

/// What became of the tunnels.
#[derive(Debug)]
pub enum Event {
    /// A tunnel is up, its far end holding its run key. `peer` is set when
    /// this node called it: a caller has yet to say who it is.
    Up {
        /// The tunnel.
        tunnel: TunnelId,
        /// Whom this node called.
        peer: Option<PeerId>,
    },
    /// A datagram came.
    Got {
        /// Through this tunnel.
        tunnel: TunnelId,
        /// The datagram.
        datagram: Datagram,
    },
    /// A tunnel that was up is gone.
    Down {
        /// The tunnel.
        tunnel: TunnelId,
    },
    /// A node called did not answer, or not as itself.
    Unreached {
        /// The node.
        peer: PeerId,
        /// Where it was called.
        at: Path,
        /// What went wrong.
        why: String,
    },
}

/// What to send and tell.
#[derive(Debug, Default)]
pub struct Out {
    /// Packets for the socket, in order.
    pub send: Vec<(SocketAddr, Packet)>,
    /// What happened, in order.
    pub events: Vec<Event>,
}

#[expect(clippy::struct_excessive_bools, reason = "each a fact of its own")]
struct Tunnel {
    tunn: Tunn,
    run: [u8; 32],
    /// Whether both ends hold the private network's key, if there is one.
    keyed: bool,
    /// Where its packets go: where the last one that proved itself came
    /// from, so a peer whose address changes is followed. A better way is
    /// kept while it answers, whatever comes by a worse one.
    at: Path,
    /// A worse way it was heard by, for when this one goes quiet.
    fallback: Option<Path>,
    /// When a packet last came by the way it has.
    heard: Instant,
    /// What it had passed on in the second that began then, as a hub's
    /// peer.
    passed: (Instant, usize),
    /// Whom this node called through it. Each showed a vouch for its run
    /// key: anyone can sign one, so only [`Tunnel::proven`] says who it is.
    called: Vec<PeerId>,
    /// Who is at its far end, shown within it. Never another after.
    proven: Option<PeerId>,
    /// Whether the node lets them in.
    admitted: bool,
    /// The connections held in it.
    links: usize,
    up: bool,
    /// When it was made, came up, or had a connection last.
    since: Instant,
    /// Whether it was asked to show its address, and called again.
    showed: bool,
    indexes: VecDeque<u32>,
}

impl Tunnel {
    /// Whether it is a caller's that is not let in yet.
    fn is_new(&self) -> bool {
        self.called.is_empty() && !self.admitted
    }
}

/// A node asked for its run key.
struct Calling {
    asked: Asked,
    packet: Vec<u8>,
    peer: PeerId,
    at: Path,
    last: Instant,
    times: u32,
}

/// The tunnels.
pub struct Tunnels {
    me: PeerId,
    run: RunKey,
    vouch: Vouch,
    network: Option<PresharedKey>,
    limiter: Arc<RateLimiter>,
    /// The one asked while many call: everyone has to show their address.
    strict: RateLimiter,
    /// Handshakes begun by callers in this second.
    began: usize,
    table: IndexTable,
    open: HashMap<TunnelId, Tunnel>,
    by_run: HashMap<[u8; 32], TunnelId>,
    by_index: HashMap<u32, TunnelId>,
    calling: Vec<Calling>,
    /// Whether this node joins with a code, and shows it as it calls.
    joins: bool,
    /// The keys of the codes given out: whoever holds one may come without
    /// the private network's key, to be given it.
    expected: HashSet<PeerId>,
    /// The run keys that showed one, and when.
    joining: HashMap<[u8; 32], Instant>,
    /// The tunnels to this node's hubs: packets passed on are taken from
    /// them alone.
    hubs: HashSet<TunnelId>,
    /// The peers this node is a hub for.
    served: HashMap<Name, TunnelId>,
    answered: HashMap<IpAddr, usize>,
    answered_all: usize,
    second: Instant,
    next: u64,
}

impl std::fmt::Debug for Tunnels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnels")
            .field("me", &self.me)
            .field("open", &self.open.len())
            .finish_non_exhaustive()
    }
}

impl Tunnels {
    /// None yet, for node `me` running with key `run`, which `vouch`
    /// vouches for; in a private network when it has a key.
    #[must_use]
    pub fn new(me: PeerId, run: RunKey, vouch: Vouch, network: Option<&NetworkKey>) -> Self {
        let public = x25519::PublicKey::from(run.public());
        Self {
            me,
            run,
            vouch,
            network: network.map(|key| PresharedKey::copy_from(key.bytes())),
            limiter: Arc::new(RateLimiter::new(&public, HANDSHAKES)),
            strict: RateLimiter::new(&public, 0),
            began: 0,
            table: IndexTable::from_os_rng(),
            open: HashMap::new(),
            by_run: HashMap::new(),
            by_index: HashMap::new(),
            calling: Vec::new(),
            joins: false,
            expected: HashSet::new(),
            joining: HashMap::new(),
            hubs: HashSet::new(),
            served: HashMap::new(),
            answered: HashMap::new(),
            answered_all: 0,
            second: Instant::now(),
            next: 0,
        }
    }

    /// Vouched for afresh by `identity`, for the same run key.
    ///
    /// # Errors
    ///
    /// When it does not sign.
    pub fn vouched(&self, identity: &dyn crate::cert::Signer, now: u64) -> Result<Vouch, String> {
        Vouch::sign(&self.run, identity, now)
    }

    /// Vouched for afresh, for the same run key.
    pub fn renewed(&mut self, vouch: Vouch) {
        self.vouch = vouch;
    }

    /// The run key at the far end of `tunnel`: what the certificate its
    /// peer shows must name.
    #[must_use]
    pub fn run_of(&self, tunnel: TunnelId) -> Option<[u8; 32]> {
        self.open.get(&tunnel).map(|open| open.run)
    }

    /// Where `tunnel`'s packets go.
    #[must_use]
    pub fn at(&self, tunnel: TunnelId) -> Option<Path> {
        self.open.get(&tunnel).map(|open| open.at)
    }

    /// This node joins with a code: it shows the code's key as it calls.
    pub fn joins(&mut self) {
        self.joins = true;
    }

    /// Whoever holds the key of `peer`, a code's, may come without the
    /// private network's key; or, not `expected`, no longer.
    pub fn expect(&mut self, peer: PeerId, expected: bool) {
        if expected {
            self.expected.insert(peer);
        } else {
            self.expected.remove(&peer);
        }
    }

    /// `peer` showed, within `tunnel`, that it is at its far end: whether
    /// it may be. One tunnel is one node's; and one that came without the
    /// private network's key is a code's holder and no one else.
    pub fn prove(&mut self, tunnel: TunnelId, peer: &PeerId) -> bool {
        let expected = self.expected.contains(peer);
        let Some(open) = self.open.get_mut(&tunnel) else {
            return false;
        };
        if !open.keyed && !expected {
            return false;
        }
        *open.proven.get_or_insert(*peer) == *peer
    }

    /// Whether both ends of `tunnel` hold the private network's key, or
    /// there is none.
    #[must_use]
    pub fn is_keyed(&self, tunnel: TunnelId) -> bool {
        self.open.get(&tunnel).is_some_and(|open| open.keyed)
    }

    /// One more connection is held in `tunnel`: false when it went.
    pub fn hold(&mut self, tunnel: TunnelId) -> bool {
        let open = self.open.get_mut(&tunnel);
        open.map(|open| open.links += 1).is_some()
    }

    /// One less.
    pub fn let_go(&mut self, tunnel: TunnelId, now: Instant) {
        if let Some(open) = self.open.get_mut(&tunnel) {
            open.links = open.links.saturating_sub(1);
            open.since = now;
        }
    }

    /// The node lets in who is at the far end of `tunnel`: it has a place
    /// of its own from now on.
    pub fn admit(&mut self, tunnel: TunnelId) {
        if let Some(open) = self.open.get_mut(&tunnel) {
            open.admitted = true;
        }
    }

    /// Who is at the far end of `tunnel` was turned away: it goes soon,
    /// unless a connection is held in it or this node called it.
    pub fn turn_away(&mut self, tunnel: TunnelId, now: Instant) {
        if let Some(open) = self.open.get_mut(&tunnel)
            && open.links == 0
            && open.called.is_empty()
            && let Some(since) = now.checked_sub(TURNED_AWAY)
        {
            open.since = open.since.min(since);
        }
    }

    /// The node called through `tunnel` turned this one away: its end goes
    /// soon ([`Tunnels::turn_away`]), and what is sent into it then is
    /// heard by no one. Not used again, unless a connection is held in it.
    pub fn turned_away(&mut self, tunnel: TunnelId, now: Instant) {
        if let Some(open) = self.open.get_mut(&tunnel)
            && open.links == 0
            && let Some(since) = now.checked_sub(UNUSED)
        {
            open.since = open.since.min(since);
        }
    }

    /// The addresses the tunnels go by, or may again, that a connection is
    /// held in or this node called.
    #[must_use]
    pub fn ways_used(&self) -> HashSet<SocketAddr> {
        self.open
            .values()
            .filter(|open| open.links > 0 || !open.called.is_empty())
            .flat_map(|open| std::iter::once(open.at).chain(open.fallback))
            .filter_map(|way| match way {
                Path::Direct(at) => Some(at),
                Path::Through(..) => None,
            })
            .collect()
    }

    /// The far end of `tunnel` is one of this node's hubs: what it passes
    /// on is taken.
    ///
    /// `was` is the tunnel to it before this one: what goes through that
    /// goes through this now.
    pub fn is_hub(&mut self, tunnel: TunnelId, was: Option<TunnelId>) {
        if !self.open.contains_key(&tunnel) {
            return;
        }
        self.hubs.insert(tunnel);
        let Some(was) = was.filter(|was| *was != tunnel) else {
            return;
        };
        self.hubs.remove(&was);
        for open in self.open.values_mut() {
            for way in std::iter::once(&mut open.at).chain(open.fallback.as_mut()) {
                if let Path::Through(hub, _) = way
                    && *hub == was
                {
                    *hub = tunnel;
                }
            }
        }
    }

    /// No longer a hub for the far end of `tunnel`.
    pub fn unserve(&mut self, tunnel: TunnelId) {
        self.served.retain(|_, to| *to != tunnel);
    }

    /// This node is a hub for `peer`, at the end of `tunnel`: what its
    /// other peers send it is passed on, and what it sends them.
    pub fn serve(&mut self, tunnel: TunnelId, peer: &PeerId) {
        if self.open.contains_key(&tunnel) {
            self.served.insert(name_of(peer), tunnel);
        }
    }

    /// Tries whether the far end of `tunnel`, reached through a hub, is
    /// reached at `at` too: the first packet to come straight from it
    /// moves the tunnel. Both ends try at once, so each one's packet lets
    /// the other's in where there is NAT.
    pub fn punch(&mut self, tunnel: TunnelId, at: SocketAddr, out: &mut Out) {
        if let Some(open) = self.open.get(&tunnel)
            && open.up
            && open.at.rank() > 0
        {
            self.say_nothing(tunnel, at.into(), out);
        }
    }

    /// An empty packet through `tunnel`: it shows whom it is from.
    fn say_nothing(&mut self, tunnel: TunnelId, at: Path, out: &mut Out) {
        if let Some(open) = self.open.get_mut(&tunnel)
            && let Some(sealed) = open
                .tunn
                .handle_outgoing_packet(Packet::from_bytes(BytesMut::new()), || MTU)
        {
            self.sent(tunnel, at, sealed, out);
        }
    }

    /// Calls `peer` at `at`: [`Event::Up`] or [`Event::Unreached`] later.
    pub fn call(&mut self, peer: PeerId, at: impl Into<Path>, now: Instant, out: &mut Out) {
        let at = at.into();
        if self
            .calling
            .iter()
            .any(|calling| calling.peer == peer && calling.at == at)
        {
            return;
        }
        let (asked, packet) = if self.joins {
            who::ask_to_join(&peer, &self.vouch)
        } else {
            who::ask(&peer)
        };
        self.dispatch(at, packet_of(&packet), out);
        self.calling.push(Calling {
            asked,
            packet,
            peer,
            at,
            last: now,
            times: 1,
        });
    }

    /// Sends `datagram` through `tunnel`: dropped, as a network drops
    /// one, when there is no such tunnel or it is past [`DATAGRAM`].
    pub fn send(&mut self, tunnel: TunnelId, datagram: &[u8], out: &mut Out) {
        let Some(open) = self.open.get_mut(&tunnel) else {
            return;
        };
        let Some(length) = u16::try_from(datagram.len())
            .ok()
            .filter(|_| datagram.len() <= DATAGRAM)
        else {
            return;
        };
        let mut bytes = BytesMut::with_capacity(usize::from(MTU));
        bytes.extend_from_slice(&length.to_be_bytes());
        bytes.extend_from_slice(datagram);
        if let Some(sealed) = open
            .tunn
            .handle_outgoing_packet(Packet::from_bytes(bytes), || MTU)
        {
            let at = open.at;
            self.sent(tunnel, at, sealed, out);
        }
    }

    /// Lets `tunnel` go: nothing more through it, and no word to its far
    /// end, which learns it from the stream above.
    pub fn close(&mut self, tunnel: TunnelId) {
        if let Some(gone) = self.open.remove(&tunnel) {
            self.by_run.remove(&gone.run);
            self.hubs.remove(&tunnel);
            self.served.retain(|_, to| *to != tunnel);
            for index in gone.indexes {
                self.by_index.remove(&index);
            }
        }
    }

    /// `packet` came from `from`, at `now`, `now_s` seconds since the Unix
    /// epoch.
    pub fn heard(
        &mut self,
        from: SocketAddr,
        packet: &[u8],
        now: Instant,
        now_s: u64,
        out: &mut Out,
    ) {
        self.came(from.into(), packet, When { now, s: now_s }, out);
    }

    fn came(&mut self, from: Path, packet: &[u8], when: When, out: &mut Out) {
        if who::is_ours(packet) {
            if packet.len() == who::ASK {
                self.asked(from, packet, when, out);
            }
            // An answer may be as long as a question too.
            self.told(from, packet, when, out);
            return;
        }
        // The first byte of a handshake's first packet.
        let begins = packet.first() == Some(&1);
        let limiter = if begins && self.is_pressed(from, when.now) {
            &self.strict
        } else {
            &*self.limiter
        };
        match limiter.verify_packet(from.counted(), packet_of(packet)) {
            Ok(WgKind::HandshakeInit(init)) => {
                let secret = self.run.secret();
                let public = x25519::PublicKey::from(secret);
                let Ok(caller) = parse_handshake_anon(secret, &public, &init) else {
                    return;
                };
                let run = caller.peer_static_public;
                let known = self.by_run.get(&run).copied();
                let Some(tunnel) = known.or_else(|| self.let_wait(run, from, when.now, out)) else {
                    return;
                };
                let answer = self.open.get_mut(&tunnel).map(|open| {
                    open.tunn
                        .handle_incoming_packet(WgKind::HandshakeInit(init))
                });
                match answer {
                    // To where it came from: the tunnel's own address
                    // waits until the caller has shown it holds the key.
                    Some(TunnResult::WriteToNetwork(answer)) => {
                        self.sent(tunnel, from, answer, out);
                    }
                    _ if known.is_none() => self.close(tunnel),
                    _ => {}
                }
            }
            Ok(WgKind::HandshakeResp(answer)) => {
                let index = answer.receiver_idx.get();
                self.through(index, from, WgKind::HandshakeResp(answer), when, out);
            }
            Ok(WgKind::CookieReply(cookie)) => {
                let index = cookie.receiver_idx.get();
                self.through(index, from, WgKind::CookieReply(cookie), when, out);
                self.call_again(index, from, out);
            }
            Ok(WgKind::Data(data)) => {
                let index = data.header.receiver_idx.get();
                self.through(index, from, WgKind::Data(data), when, out);
            }
            Err(TunnResult::WriteToNetwork(cookie)) => self.dispatch(from, cookie.into(), out),
            Err(_) => {}
        }
    }

    /// What is due at `now`: wanted a few times a second.
    pub fn tick(&mut self, now: Instant, out: &mut Out) {
        self.limiter.try_reset_count();
        self.strict.try_reset_count();
        self.joining
            .retain(|_, at| now.saturating_duration_since(*at) < JOINING);
        let mut gone = Vec::new();
        let mut due = Vec::new();
        for (id, open) in &mut self.open {
            let wait = if open.up { UNUSED } else { WAIT };
            if open.links == 0 && now.saturating_duration_since(open.since) >= wait {
                gone.push(*id);
                continue;
            }
            if let Some(worse) = open.fallback
                && worse.rank() > open.at.rank()
                && now.saturating_duration_since(open.heard) >= QUIET
            {
                open.at = worse;
                open.heard = now;
            }
            match open.tunn.update_timers() {
                Ok(None) => {}
                Ok(Some(packet)) => due.push((*id, open.at, packet)),
                Err(_) => gone.push(*id),
            }
        }
        for (id, at, packet) in due {
            self.sent(id, at, packet, out);
        }
        for tunnel in gone {
            self.end(tunnel, out);
        }
        let mut again = Vec::new();
        self.calling.retain_mut(|calling| {
            if now.saturating_duration_since(calling.last) < ASK_AGAIN {
                return true;
            }
            if calling.times >= ASKS {
                out.events.push(Event::Unreached {
                    peer: calling.peer,
                    at: calling.at,
                    why: "no answer".to_owned(),
                });
                return false;
            }
            calling.times += 1;
            calling.last = now;
            again.push((calling.at, packet_of(&calling.packet)));
            true
        });
        for (at, packet) in again {
            self.dispatch(at, packet, out);
        }
    }

    /// A question from `from`: answered when it knows this node's ID, and
    /// not too often.
    fn asked(&mut self, from: Path, packet: &[u8], when: When, out: &mut Out) {
        let now = when.now;
        self.this_second(now);
        let ip = from.counted().ip();
        let to_one = self.answered.get(&ip).copied().unwrap_or_default();
        if self.answered_all >= ANSWERS || to_one >= ANSWERS_TO_ONE {
            return;
        }
        if let Some(answer) = who::answer(packet, &self.me, &self.vouch) {
            self.answered_all += 1;
            self.answered.insert(ip, to_one + 1);
            if !self.expected.is_empty()
                && let Some(shown) = who::joiner(packet, &self.me)
                // Whose it says it is first: checking a signature costs.
                && shown.claims().is_some_and(|peer| self.expected.contains(&peer))
                && let Ok(vouched) = shown.check(when.s)
            {
                self.joining.insert(vouched.run, now);
            }
            self.dispatch(from, packet_of(&answer), out);
        }
    }

    /// An answer from `from`: the node called there is handshaken with.
    fn told(&mut self, from: Path, packet: &[u8], when: When, out: &mut Out) {
        // One that is no answer is as if it never came: anyone may send
        // one from the node's address.
        let found = self
            .calling
            .iter()
            .enumerate()
            .filter(|(_, calling)| calling.at == from)
            .find_map(|(n, calling)| Some((n, calling.asked.told(packet, when.s).ok()?)));
        if let Some((n, vouched)) = found {
            self.calling.swap_remove(n);
            self.start(&vouched, from, when.now, out);
        }
    }

    /// A tunnel to the node `vouched` for, at `at`.
    fn start(&mut self, vouched: &Vouched, at: impl Into<Path>, now: Instant, out: &mut Out) {
        let at = at.into();
        let peer = vouched.peer;
        if vouched.run == self.run.public() {
            let why = "that is this node".to_owned();
            out.events.push(Event::Unreached { peer, at, why });
            return;
        }
        if let Some(&tunnel) = self.by_run.get(&vouched.run)
            && let Some(open) = self.open.get_mut(&tunnel)
        {
            // Anyone can vouch for a key they saw: not for one that is
            // another's, nor through a tunnel for a code's holder alone.
            if !open.keyed || open.proven.is_some_and(|proven| proven != peer) {
                let why = "its key is another node's".to_owned();
                out.events.push(Event::Unreached { peer, at, why });
                return;
            }
            // The way it goes by is dead (a TCP connection gone, another
            // network): one begun anew goes by the way that answered. Or
            // it is past its time, its far end let go already.
            let past = |since, most| now.saturating_duration_since(since) >= most;
            if open.up
                && open.links == 0
                && (past(open.since, UNUSED) || open.at != at && past(open.heard, QUIET))
            {
                self.close(tunnel);
            }
        }
        if let Some(&tunnel) = self.by_run.get(&vouched.run)
            && let Some(open) = self.open.get_mut(&tunnel)
        {
            // It called first, or was called at another of its addresses.
            if !open.called.contains(&peer) {
                open.called.push(peer);
            }
            if open.up {
                if open.links == 0 {
                    open.since = now;
                }
                let peer = Some(peer);
                out.events.push(Event::Up { tunnel, peer });
                return;
            }
        }
        let tunnel = match self.by_run.get(&vouched.run) {
            Some(&tunnel) => tunnel,
            None if self.open.len() >= MOST => {
                let why = format!("{MOST} tunnels are open already");
                out.events.push(Event::Unreached { peer, at, why });
                return;
            }
            None => self.add(vouched.run, at, Some(peer), now),
        };
        let first = self
            .open
            .get_mut(&tunnel)
            .and_then(|open| open.tunn.format_handshake_initiation(false));
        if let Some(first) = first {
            self.sent(tunnel, at, first.into(), out);
        }
    }

    /// The counts of a second begin again with the next.
    fn this_second(&mut self, now: Instant) {
        if now.saturating_duration_since(self.second) >= Duration::from_secs(1) {
            self.second = now;
            self.answered.clear();
            self.answered_all = 0;
            self.began = 0;
        }
    }

    /// The new callers, by the address they count by, the one that has
    /// waited longest first.
    fn new_ones(&self) -> Vec<(IpAddr, Instant, TunnelId)> {
        let mut new: Vec<_> = self
            .open
            .iter()
            .filter(|(_, open)| open.is_new())
            .map(|(id, open)| (open.at.counted().ip(), open.since, *id))
            .collect();
        new.sort_by_key(|(_, since, id)| (*since, *id));
        new
    }

    /// Whether so many call that one from `from` has to show it is there:
    /// from half of any limit on, so whoever loses a place to another
    /// loses it to one at an address of its own.
    fn is_pressed(&mut self, from: Path, now: Instant) -> bool {
        self.this_second(now);
        self.began += 1;
        let new = self.new_ones();
        let ip = from.counted().ip();
        let from_one = new.iter().filter(|(at, ..)| *at == ip).count();
        self.began > HANDSHAKES_IN_ALL
            || new.len() >= WAITING / 2
            || from_one >= WAITING_FROM_ONE / 2
    }

    /// A caller with key `run` given a place among the new ones: its
    /// address's oldest goes for it, or, all taken, the oldest of whichever
    /// address has the most.
    fn let_wait(
        &mut self,
        run: [u8; 32],
        from: Path,
        now: Instant,
        out: &mut Out,
    ) -> Option<TunnelId> {
        let new = self.new_ones();
        let ip = from.counted().ip();
        let count = |ip: IpAddr| new.iter().filter(|(at, ..)| *at == ip).count();
        let goes = if count(ip) >= WAITING_FROM_ONE {
            Some(ip)
        } else if new.len() >= WAITING {
            // Of those with as many, the first is the oldest.
            new.iter()
                .map(|(at, ..)| *at)
                .rev()
                .max_by_key(|at| count(*at))
        } else {
            None
        };
        if let Some(goes) = goes {
            let (.., oldest) = *new.iter().find(|(at, ..)| *at == goes)?;
            self.end(oldest, out);
        } else if self.open.len() >= MOST - WAITING {
            // The rest is for the calls this node makes.
            return None;
        }
        Some(self.add(run, from, None, now))
    }

    /// `tunnel` closed, and told so.
    fn end(&mut self, tunnel: TunnelId, out: &mut Out) {
        let Some(open) = self.open.get(&tunnel) else {
            return;
        };
        if open.up {
            out.events.push(Event::Down { tunnel });
        } else {
            for peer in &open.called {
                out.events.push(Event::Unreached {
                    peer: *peer,
                    at: open.at,
                    why: "no handshake (another network key?)".to_owned(),
                });
            }
        }
        self.close(tunnel);
    }

    /// The node called through the tunnel that said `index` wants to see
    /// that this one is where it says, and said how: called again at once,
    /// that one time. (`Tunn` waits five seconds.)
    fn call_again(&mut self, index: u32, from: Path, out: &mut Out) {
        let Some(&tunnel) = self.by_index.get(&index) else {
            return;
        };
        let again = self.open.get_mut(&tunnel).and_then(|open| {
            if open.up || open.called.is_empty() || std::mem::replace(&mut open.showed, true) {
                return None;
            }
            open.tunn.format_handshake_initiation(true)
        });
        if let Some(again) = again {
            self.sent(tunnel, from, again.into(), out);
        }
    }

    fn add(&mut self, run: [u8; 32], at: Path, peer: Option<PeerId>, now: Instant) -> TunnelId {
        self.next += 1;
        let id = TunnelId(self.next);
        // Without the network's key only for one that showed a code's, and
        // only when it calls.
        let keyless = peer.is_none() && self.joining.contains_key(&run);
        let network = self.network.clone().filter(|_| !keyless);
        let keyed = self.network.is_none() || network.is_some();
        let tunn = Tunn::new(
            self.run.secret().clone(),
            x25519::PublicKey::from(run),
            network,
            None,
            self.table.clone(),
            Arc::clone(&self.limiter),
        );
        self.by_run.insert(run, id);
        self.open.insert(
            id,
            Tunnel {
                tunn,
                run,
                keyed,
                at,
                fallback: matches!(at, Path::Through(..)).then_some(at),
                heard: now,
                passed: (now, 0),
                called: peer.into_iter().collect(),
                proven: None,
                admitted: false,
                links: 0,
                up: false,
                since: now,
                showed: false,
                indexes: VecDeque::new(),
            },
        );
        id
    }

    /// A packet for the tunnel that said `index`.
    fn through(&mut self, index: u32, from: Path, packet: WgKind, when: When, out: &mut Out) {
        let Some(&tunnel) = self.by_index.get(&index) else {
            return;
        };
        let Some(open) = self.open.get_mut(&tunnel) else {
            return;
        };
        let (answer, plain) = match open.tunn.handle_incoming_packet(packet) {
            // Its handshake answered: the keepalive that shows this end
            // holds its key.
            TunnResult::WriteToNetwork(answer) => (Some(answer), None),
            TunnResult::WriteToTunnel(plain) => (None, Some(plain)),
            TunnResult::Done | TunnResult::Err(_) => return,
        };
        let before = open.at;
        if from.rank() <= before.rank() || when.now.saturating_duration_since(open.heard) >= QUIET {
            open.at = from;
            open.heard = when.now;
        }
        // A better way at last: it is the far end's too, once it hears so.
        let moved = from.rank() < before.rank();
        if moved {
            open.fallback = Some(before);
        } else if from.rank() > open.at.rank() {
            open.fallback = Some(from);
        }
        if !open.up {
            open.up = true;
            open.since = when.now;
            if open.called.is_empty() {
                out.events.push(Event::Up { tunnel, peer: None });
            }
            for peer in &open.called {
                let peer = Some(*peer);
                out.events.push(Event::Up { tunnel, peer });
            }
        }
        let queued: Vec<WgKind> = open.tunn.get_queued_packets(|| MTU).collect();
        for packet in answer.into_iter().chain(queued) {
            self.sent(tunnel, from, packet, out);
        }
        if moved {
            self.say_nothing(tunnel, from, out);
        }
        let Some(plain) = plain else {
            return;
        };
        match relayed(&plain) {
            // A hub is reached straight: packets within packets within
            // packets fit no path.
            Some(_) if !matches!(from, Path::Direct(_)) => {}
            Some((TO, to, packet)) => self.pass_on(tunnel, &to, packet, when.now, out),
            Some((_, name, packet)) => {
                if self.hubs.contains(&tunnel) {
                    self.came(Path::Through(tunnel, name), packet, when, out);
                }
            }
            None => {
                if let Some(datagram) = Datagram::of(plain) {
                    out.events.push(Event::Got { tunnel, datagram });
                }
            }
        }
    }

    /// `packet` from the far end of `tunnel` passed on to the peer it
    /// names, when this node is a hub for both.
    fn pass_on(&mut self, tunnel: TunnelId, to: &Name, packet: &[u8], now: Instant, out: &mut Out) {
        let Some(&next) = self.served.get(to) else {
            return;
        };
        let Some(from) = self
            .served
            .iter()
            .find_map(|(name, at)| (*at == tunnel).then_some(*name))
        else {
            return;
        };
        let Some(open) = self.open.get_mut(&tunnel) else {
            return;
        };
        if now.saturating_duration_since(open.passed.0) >= Duration::from_secs(1) {
            open.passed = (now, 0);
        }
        open.passed.1 += packet.len();
        if open.passed.1 <= RELAYED {
            self.carry(next, CAME, &from, packet, out);
        }
    }

    /// `packet` inside `tunnel`, to a hub or from this one.
    fn carry(&mut self, tunnel: TunnelId, kind: u16, name: &Name, packet: &[u8], out: &mut Out) {
        let Some(open) = self.open.get_mut(&tunnel) else {
            return;
        };
        let Path::Direct(at) = open.at else {
            return;
        };
        let Some(length) = u16::try_from(packet.len())
            .ok()
            .filter(|length| *length <= CARRYING - 2 - 32)
        else {
            return;
        };
        let mut bytes = BytesMut::with_capacity(usize::from(CARRYING));
        bytes.extend_from_slice(&(kind | length).to_be_bytes());
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(packet);
        if let Some(sealed) = open
            .tunn
            .handle_outgoing_packet(Packet::from_bytes(bytes), || CARRYING)
        {
            self.sent(tunnel, at.into(), sealed, out);
        }
    }

    /// `packet`, sealed, on its way.
    fn dispatch(&mut self, at: Path, packet: Packet, out: &mut Out) {
        match at {
            Path::Direct(at) => out.send.push((at, packet)),
            Path::Through(hub, name) => self.carry(hub, TO, &name, &packet, out),
        }
    }

    /// `packet` of `tunnel`'s to send, the index its answers will name
    /// noted.
    fn sent(&mut self, tunnel: TunnelId, at: Path, packet: WgKind, out: &mut Out) {
        let index = match &packet {
            WgKind::HandshakeInit(init) => Some(init.sender_idx.get()),
            WgKind::HandshakeResp(answer) => Some(answer.sender_idx.get()),
            WgKind::CookieReply(_) | WgKind::Data(_) => None,
        };
        if let (Some(index), Some(open)) = (index, self.open.get_mut(&tunnel)) {
            open.indexes.push_back(index);
            self.by_index.insert(index, tunnel);
            if open.indexes.len() > INDEXES
                && let Some(old) = open.indexes.pop_front()
            {
                self.by_index.remove(&old);
            }
        }
        self.dispatch(at, packet.into(), out);
    }
}

fn packet_of(bytes: &[u8]) -> Packet {
    Packet::from_bytes(BytesMut::from(bytes))
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;
    use crate::identity::Keypair;

    const NOW: u64 = 1_800_000_000;

    struct End {
        id: PeerId,
        at: SocketAddr,
        tunnels: Tunnels,
    }

    fn end(n: u8, network: Option<&NetworkKey>) -> End {
        let identity = Keypair::generate_ed25519();
        let id = identity.public().to_peer_id();
        let run = RunKey::generate();
        let vouch = Vouch::sign(&run, &identity, NOW).unwrap();
        End {
            id,
            at: SocketAddr::from(([10, 0, 0, n], 4001)),
            tunnels: Tunnels::new(id, run, vouch, network),
        }
    }

    /// What `from` sent carried to `to`, its answers back, and so on until
    /// neither says more: what happened at each, and every packet.
    fn carry(from: &mut End, to: &mut End, first: Out) -> (Vec<Event>, Vec<Event>, Vec<Vec<u8>>) {
        let now = Instant::now();
        let (mut here, mut there, mut all) = (first.events, Vec::new(), Vec::new());
        let mut going: Vec<(bool, Packet)> =
            first.send.into_iter().map(|(_, p)| (true, p)).collect();
        while !going.is_empty() {
            let mut next = Vec::new();
            for (out_bound, packet) in going {
                all.push(packet.to_vec());
                let mut out = Out::default();
                let (end, source, told) = if out_bound {
                    (&mut *to, from.at, &mut there)
                } else {
                    (&mut *from, to.at, &mut here)
                };
                end.tunnels.heard(source, &packet, now, NOW, &mut out);
                told.append(&mut out.events);
                next.extend(out.send.into_iter().map(|(_, p)| (!out_bound, p)));
            }
            going = next;
        }
        (here, there, all)
    }

    fn called(a: &mut End, b: &mut End) -> (TunnelId, TunnelId, Vec<Vec<u8>>) {
        let mut out = Out::default();
        a.tunnels.call(b.id, b.at, Instant::now(), &mut out);
        let (here, there, all) = carry(a, b, out);
        let [
            Event::Up {
                tunnel: ours,
                peer: Some(peer),
            },
        ] = here.as_slice()
        else {
            panic!("{here:?}");
        };
        assert_eq!(*peer, b.id);
        let [
            Event::Up {
                tunnel: theirs,
                peer: None,
            },
        ] = there.as_slice()
        else {
            panic!("{there:?}");
        };
        (*ours, *theirs, all)
    }

    fn got(events: &[Event]) -> Vec<Vec<u8>> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Got { datagram, .. } => Some(datagram.bytes().to_vec()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn two_nodes_talk_both_ways() {
        let network = NetworkKey::generate();
        for key in [None, Some(&network)] {
            let (mut a, mut b) = (end(1, key), end(2, key));
            let (ours, theirs, _) = called(&mut a, &mut b);
            assert_eq!(b.tunnels.run_of(theirs), Some(a.tunnels.run.public()));
            for size in [0, 1, 13, 14, 15, 1000, DATAGRAM] {
                let said = vec![7; size];
                let mut out = Out::default();
                a.tunnels.send(ours, &said, &mut out);
                let (_, there, all) = carry(&mut a, &mut b, out);
                assert_eq!(got(&there), std::slice::from_ref(&said), "{size}");
                assert!(
                    all.iter()
                        .all(|packet| packet.len() <= usize::from(MTU) + 32)
                );
                let mut out = Out::default();
                b.tunnels.send(theirs, &said, &mut out);
                assert_eq!(got(&carry(&mut b, &mut a, out).1), [said]);
            }
            let mut out = Out::default();
            a.tunnels.send(ours, &[0; DATAGRAM + 1], &mut out);
            assert!(out.send.is_empty());
        }
    }

    #[test]
    fn another_network_key_gets_no_tunnel() {
        let (one, two) = (NetworkKey::generate(), NetworkKey::generate());
        for (ours, theirs) in [
            (None, Some(&one)),
            (Some(&one), None),
            (Some(&one), Some(&two)),
        ] {
            let (mut a, mut b) = (end(1, ours), end(2, theirs));
            let mut out = Out::default();
            a.tunnels.call(b.id, b.at, Instant::now(), &mut out);
            let (here, there, _) = carry(&mut a, &mut b, out);
            assert!(here.is_empty() && there.is_empty(), "{here:?} {there:?}");
            // And what is left of it goes.
            let later = Instant::now() + WAIT;
            let mut out = Out::default();
            b.tunnels.tick(later, &mut out);
            a.tunnels.tick(later, &mut out);
            assert!(a.tunnels.open.is_empty() && b.tunnels.open.is_empty());
            assert!(a.tunnels.by_index.is_empty() && b.tunnels.by_index.is_empty());
            assert!(matches!(out.events.as_slice(), [Event::Unreached { .. }]));
        }
    }

    #[test]
    fn a_code_s_holder_comes_without_the_network_s_key_and_no_one_else() {
        let network = NetworkKey::generate();
        let tries = |shows: bool, expected: bool| {
            let (mut new, mut issuer) = (end(1, None), end(2, Some(&network)));
            if shows {
                new.tunnels.joins();
            }
            if expected {
                issuer.tunnels.expect(new.id, true);
            }
            let mut out = Out::default();
            new.tunnels
                .call(issuer.id, issuer.at, Instant::now(), &mut out);
            let (_, there, _) = carry(&mut new, &mut issuer, out);
            let up = there.iter().find_map(|event| match event {
                Event::Up { tunnel, .. } => Some(*tunnel),
                _ => None,
            });
            (new, issuer, up)
        };
        for (shows, expected) in [(false, false), (true, false), (false, true)] {
            assert!(tries(shows, expected).2.is_none(), "{shows} {expected}");
        }
        let (new, mut issuer, up) = tries(true, true);
        let tunnel = up.unwrap();
        // As no one else, nor once the code is used.
        let other = end(3, None).id;
        assert!(!issuer.tunnels.prove(tunnel, &other));
        assert!(issuer.tunnels.prove(tunnel, &new.id));
        assert!(!issuer.tunnels.is_keyed(tunnel));
        issuer.tunnels.expect(new.id, false);
        assert!(!issuer.tunnels.prove(tunnel, &new.id));
        // And a call to one that says that key is its own does not go
        // through it.
        let vouched = Vouched {
            peer: other,
            run: new.tunnels.run.public(),
            until: NOW,
        };
        let mut out = Out::default();
        issuer
            .tunnels
            .start(&vouched, new.at, Instant::now(), &mut out);
        assert!(matches!(out.events.as_slice(), [Event::Unreached { .. }]));
    }

    #[test]
    fn a_stranger_hears_nothing() {
        let mut node = end(1, None);
        let stranger = end(2, None);
        let mut out = Out::default();
        let (_, wrong) = who::ask(&stranger.id);
        for packet in [
            wrong,
            Vec::new(),
            vec![0; 1],
            vec![1, 0, 0, 0],
            vec![0; 148],
            [&[1, 0, 0, 0][..], &[9; 144]].concat(),
            [&[2, 0, 0, 0][..], &[9; 88]].concat(),
            [&[3, 0, 0, 0][..], &[9; 60]].concat(),
            [&[4, 0, 0, 0][..], &[9; 60]].concat(),
            b"iWh!".to_vec(),
            [b"iWh!".as_slice(), &[0; 508]].concat(),
        ] {
            node.tunnels
                .heard(stranger.at, &packet, Instant::now(), NOW, &mut out);
        }
        assert!(out.send.is_empty() && out.events.is_empty(), "{out:?}");
        assert!(node.tunnels.open.is_empty());
    }

    #[test]
    fn a_packet_said_again_does_nothing() {
        let (mut a, mut b) = (end(1, None), end(2, None));
        let (ours, theirs, mut all) = called(&mut a, &mut b);
        let mut out = Out::default();
        a.tunnels.send(ours, b"rm -r", &mut out);
        let (_, there, more) = carry(&mut a, &mut b, out);
        assert_eq!(got(&there).len(), 1);
        all.extend(more);
        // From elsewhere: what is said again must not move the tunnel.
        let elsewhere = SocketAddr::from(([10, 6, 6, 6], 666));
        let mut out = Out::default();
        for packet in &all {
            b.tunnels
                .heard(elsewhere, packet, Instant::now(), NOW, &mut out);
        }
        assert!(out.events.is_empty(), "{:?}", out.events);
        assert_eq!(b.tunnels.at(theirs), Some(a.at.into()));
        assert_eq!(b.tunnels.open.len(), 1);
        // Of all of it only the question is answered: it did nothing the
        // first time either.
        assert!(out.send.iter().all(|(_, packet)| who::is_ours(packet)));
    }

    /// The first packet of a caller with a key of its own to `node`, which
    /// never finishes.
    fn begins(node: &End, now: Instant) -> Packet {
        let mut caller = end(2, None);
        let vouched = Vouched {
            peer: node.id,
            run: node.tunnels.run.public(),
            until: NOW,
        };
        let mut out = Out::default();
        caller.tunnels.start(&vouched, node.at, now, &mut out);
        out.send.pop().unwrap().1
    }

    #[test]
    fn a_flood_of_callers_is_held_to_a_few_and_keeps_no_one_out() {
        let network = NetworkKey::generate();
        let mut node = end(1, Some(&network));
        let now = Instant::now();
        // From one address, then from many, all made up: no answer to any
        // comes back.
        for n in 0..400_u16 {
            let [high, low] = n.to_be_bytes();
            let from = if n < 50 {
                SocketAddr::from(([10, 0, 1, 1], 1000 + n))
            } else {
                SocketAddr::from(([10, 1, high, low], 1000))
            };
            let packet = begins(&node, now);
            let mut back = Out::default();
            node.tunnels.heard(from, &packet, now, NOW, &mut back);
            // No answer is longer than what it answers.
            assert!(back.send.iter().all(|(_, packet)| packet.len() <= 148));
            if n == 49 {
                assert_eq!(node.tunnels.open.len(), WAITING_FROM_ONE / 2);
            }
        }
        assert!(node.tunnels.open.len() <= WAITING / 2);
        // One who means it shows where it is, and gets in meanwhile.
        called(&mut end(3, Some(&network)), &mut node);
        node.tunnels
            .tick(Instant::now() + UNUSED, &mut Out::default());
        assert!(node.tunnels.open.is_empty());
    }

    /// `caller` through its handshake with `node`: its tunnel there,
    /// whoever makes room for it.
    fn comes(caller: &mut End, node: &mut End) -> TunnelId {
        let mut out = Out::default();
        caller
            .tunnels
            .call(node.id, node.at, Instant::now(), &mut out);
        let (_, there, _) = carry(caller, node, out);
        there
            .iter()
            .find_map(|event| match event {
                Event::Up { tunnel, .. } => Some(*tunnel),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn callers_that_never_say_who_they_are_make_room_and_go() {
        let mut node = end(1, None);
        // Sixteen real addresses, eight finished handshakes each.
        for n in 0..WAITING + 8 {
            let mut stranger = end(2, None);
            stranger.at = SocketAddr::from(([10, 2, 0, u8::try_from(n / 8).unwrap()], 1));
            comes(&mut stranger, &mut node);
        }
        assert_eq!(node.tunnels.open.len(), WAITING);
        // One more address has its place, and what one address takes past
        // its own costs itself.
        let theirs = comes(&mut end(3, None), &mut node);
        assert_eq!(node.tunnels.open.len(), WAITING);
        for _ in 0..WAITING_FROM_ONE + 4 {
            let mut greedy = end(2, None);
            greedy.at = SocketAddr::from(([10, 2, 0, 5], 1));
            // (Its questions are counted apart: a second each.)
            node.tunnels.answered.clear();
            comes(&mut greedy, &mut node);
        }
        assert_eq!(node.tunnels.open.len(), WAITING);
        assert!(node.tunnels.run_of(theirs).is_some());
        // Let in, and a connection held, it stays; the rest go.
        node.tunnels.admit(theirs);
        assert!(node.tunnels.hold(theirs));
        let mut out = Out::default();
        let later = Instant::now() + UNUSED;
        node.tunnels.tick(later, &mut out);
        assert_eq!(out.events.len(), WAITING - 1);
        assert_eq!(node.tunnels.open.len(), 1);
        node.tunnels.let_go(theirs, later);
        node.tunnels.tick(later, &mut Out::default());
        assert_eq!(node.tunnels.open.len(), 1);
        node.tunnels.tick(later + UNUSED, &mut Out::default());
        assert!(node.tunnels.open.is_empty());
    }

    #[test]
    fn anothers_key_vouched_for_is_not_taken_for_ones_own() {
        let (mut a, mut b) = (end(1, None), end(2, None));
        let (ours, _, _) = called(&mut a, &mut b);
        assert!(a.tunnels.prove(ours, &b.id));
        // A third node, whom a calls, says b's key is its own.
        let third = Vouched {
            peer: end(3, None).id,
            run: b.tunnels.run.public(),
            until: NOW,
        };
        let mut out = Out::default();
        a.tunnels.start(&third, b.at, Instant::now(), &mut out);
        assert!(
            matches!(out.events.as_slice(), [Event::Unreached { peer, .. }] if *peer == third.peer),
            "{out:?}"
        );
        assert!(!a.tunnels.prove(ours, &third.peer));
        assert!(a.tunnels.prove(ours, &b.id));
    }

    #[test]
    fn a_flood_of_questions_is_answered_now_and_then() {
        let mut node = end(1, None);
        let now = Instant::now();
        let (_, question) = who::ask(&node.id);
        let mut out = Out::default();
        for n in 0..1000_u16 {
            let from = SocketAddr::from(([10, 0, 0, 9], n));
            node.tunnels.heard(from, &question, now, NOW, &mut out);
        }
        assert_eq!(out.send.len(), ANSWERS_TO_ONE);
        for n in 0..6000_u16 {
            let [high, low] = n.to_be_bytes();
            let from = SocketAddr::from(([10, 1, high, low], 1));
            node.tunnels.heard(from, &question, now, NOW, &mut out);
        }
        assert_eq!(out.send.len(), ANSWERS);
        let later = now + Duration::from_secs(1);
        let from = SocketAddr::from(([10, 0, 0, 9], 1));
        node.tunnels.heard(from, &question, later, NOW, &mut out);
        assert_eq!(out.send.len(), ANSWERS + 1);
    }

    #[test]
    fn a_peer_whose_address_changes_is_followed() {
        let (mut a, mut b) = (end(1, None), end(2, None));
        let (ours, theirs, _) = called(&mut a, &mut b);
        a.at = SocketAddr::from(([10, 9, 9, 9], 9));
        let mut out = Out::default();
        a.tunnels.send(ours, b"moved", &mut out);
        assert_eq!(got(&carry(&mut a, &mut b, out).1), [b"moved"]);
        assert_eq!(b.tunnels.at(theirs), Some(a.at.into()));
    }

    #[test]
    fn a_node_that_does_not_answer_is_given_up() {
        let mut a = end(1, None);
        let b = end(2, None);
        let mut now = Instant::now();
        let mut out = Out::default();
        a.tunnels.call(b.id, b.at, now, &mut out);
        a.tunnels.call(b.id, b.at, now, &mut out);
        assert_eq!(out.send.len(), 1, "called once");
        for _ in 0..ASKS {
            now += ASK_AGAIN;
            a.tunnels.tick(now, &mut out);
        }
        assert_eq!(out.send.len(), usize::try_from(ASKS).unwrap());
        assert!(matches!(out.events.as_slice(), [Event::Unreached { peer, .. }] if *peer == b.id));
        assert!(a.tunnels.calling.is_empty());
    }

    #[test]
    fn both_calling_at_once_have_one_tunnel() {
        let (mut a, mut b) = (end(1, None), end(2, None));
        let now = Instant::now();
        let (mut from_a, mut from_b) = (Out::default(), Out::default());
        a.tunnels.call(b.id, b.at, now, &mut from_a);
        b.tunnels.call(a.id, a.at, now, &mut from_b);
        for _ in 0..8 {
            let (sent_a, sent_b) = (
                std::mem::take(&mut from_a.send),
                std::mem::take(&mut from_b.send),
            );
            for (_, packet) in sent_a {
                b.tunnels.heard(a.at, &packet, now, NOW, &mut from_b);
            }
            for (_, packet) in sent_b {
                a.tunnels.heard(b.at, &packet, now, NOW, &mut from_a);
            }
        }
        assert_eq!((a.tunnels.open.len(), b.tunnels.open.len()), (1, 1));
        let ours = *a.tunnels.open.keys().next().unwrap();
        let mut out = Out::default();
        a.tunnels.send(ours, b"hello", &mut out);
        assert_eq!(got(&carry(&mut a, &mut b, out).1), [b"hello"]);
    }

    /// A TCP connection gone without a word, a laptop on another network:
    /// called again where it answers, it is not sent to where it was.
    #[test]
    fn one_called_again_elsewhere_goes_there_and_not_the_dead_way() {
        let (mut a, mut b) = (end(1, None), end(2, None));
        let (ours, _, _) = called(&mut a, &mut b);
        let moved = SocketAddr::from(([10, 0, 9, 2], 4001));
        let sent_to = |a: &mut End, b: &mut End, now: Instant| {
            let mut asked = Out::default();
            a.tunnels.call(b.id, moved, now, &mut asked);
            let mut answers = Out::default();
            for (_, packet) in asked.send {
                b.tunnels.heard(a.at, &packet, now, NOW, &mut answers);
            }
            let mut out = Out::default();
            for (_, packet) in answers.send {
                a.tunnels.heard(moved, &packet, now, NOW, &mut out);
            }
            out
        };
        // Heard a moment ago: the way it has is good.
        let out = sent_to(&mut a, &mut b, Instant::now());
        assert!(matches!(out.events[..], [Event::Up { tunnel, .. }] if tunnel == ours));
        a.tunnels.hold(ours);
        let later = Instant::now() + QUIET;
        a.tunnels.let_go(ours, later);
        let out = sent_to(&mut a, &mut b, later);
        assert!(out.events.is_empty(), "{:?}", out.events);
        assert!(!out.send.is_empty());
        assert!(out.send.iter().all(|(to, _)| *to == moved));
    }

    #[test]
    fn one_turned_away_calls_again_through_a_tunnel_anew() {
        let (mut a, mut b) = (end(1, None), end(2, None));
        let (ours, theirs, _) = called(&mut a, &mut b);
        let now = Instant::now();
        b.tunnels.turn_away(theirs, now);
        a.tunnels.turned_away(ours, now);
        // The far end's is gone before this one was looked at.
        b.tunnels.close(theirs);
        let (again, _, _) = called(&mut a, &mut b);
        assert_ne!(again, ours);
    }

    #[test]
    fn a_tunnel_closed_leaves_nothing() {
        let (mut a, mut b) = (end(1, None), end(2, None));
        let (ours, _, _) = called(&mut a, &mut b);
        a.tunnels.close(ours);
        let left = &a.tunnels;
        assert!(left.open.is_empty() && left.by_run.is_empty() && left.by_index.is_empty());
        let mut out = Out::default();
        a.tunnels.send(ours, b"x", &mut out);
        assert!(out.send.is_empty());
    }

    /// `ends` and the packets going between them: each to whoever is at
    /// its address, unless `lets` drops it, until none are left.
    fn settle(
        ends: &mut [&mut End],
        first: Vec<(SocketAddr, SocketAddr, Packet)>,
        now: Instant,
        lets: impl Fn(SocketAddr, SocketAddr) -> bool,
    ) -> Vec<(PeerId, Event)> {
        let (mut going, mut told) = (VecDeque::from(first), Vec::new());
        while let Some((from, to, packet)) = going.pop_front() {
            if !lets(from, to) {
                continue;
            }
            let Some(end) = ends.iter_mut().find(|end| end.at == to) else {
                continue;
            };
            let mut out = Out::default();
            end.tunnels.heard(from, &packet, now, NOW, &mut out);
            told.extend(out.events.into_iter().map(|event| (end.id, event)));
            going.extend(out.send.into_iter().map(|(next, p)| (to, next, p)));
        }
        told
    }

    fn from(end: &End, out: Out) -> Vec<(SocketAddr, SocketAddr, Packet)> {
        out.send
            .into_iter()
            .map(|(to, packet)| (end.at, to, packet))
            .collect()
    }

    /// Two nodes that reach each other only through a hub, connected: the
    /// tunnel between them, at each.
    fn behind(hub: &mut End, a: &mut End, b: &mut End) -> (TunnelId, TunnelId) {
        let mut ways = Vec::new();
        for node in [&mut *a, &mut *b] {
            let (ours, theirs, _) = called(node, hub);
            node.tunnels.is_hub(ours, None);
            hub.tunnels.serve(theirs, &node.id);
            ways.push(ours);
        }
        let mut out = Out::default();
        let now = Instant::now();
        let to_b = Path::Through(ways[0], name_of(&b.id));
        a.tunnels.call(b.id, to_b, now, &mut out);
        let first = from(a, out);
        let (one, two) = (a.at, b.at);
        let told = settle(&mut [hub, a, b], first, now, |x, y| {
            (x, y) != (one, two) && (x, y) != (two, one)
        });
        let up = |id: PeerId| {
            told.iter()
                .find_map(|(at, event)| match event {
                    Event::Up { tunnel, .. } if *at == id => Some(*tunnel),
                    _ => None,
                })
                .unwrap()
        };
        (up(a.id), up(b.id))
    }

    #[test]
    fn two_nodes_behind_a_hub_reach_each_other_through_it() {
        let (mut hub, mut a, mut b) = (end(1, None), end(2, None), end(3, None));
        let (ours, theirs) = behind(&mut hub, &mut a, &mut b);
        assert!(matches!(a.tunnels.at(ours), Some(Path::Through(..))));
        assert_eq!(b.tunnels.run_of(theirs), Some(a.tunnels.run.public()));
        for size in [0, 1, 1000, DATAGRAM] {
            let said = vec![9; size];
            let mut out = Out::default();
            a.tunnels.send(ours, &said, &mut out);
            // On the wire it fits what a home line takes, IPv6 and all.
            assert!(out.send.iter().all(|(_, packet)| packet.len() + 48 <= 1492));
            let first = from(&a, out);
            let told = settle(
                &mut [&mut hub, &mut a, &mut b],
                first,
                Instant::now(),
                |_, _| true,
            );
            let [(at, Event::Got { datagram, .. })] = told.as_slice() else {
                panic!("{size}: {told:?}");
            };
            assert_eq!((*at, datagram.bytes()), (b.id, said.as_slice()));
        }
    }

    #[test]
    fn a_tunnel_through_a_hub_goes_straight_once_it_can_and_back_when_it_cannot() {
        let (mut hub, mut a, mut b) = (end(1, None), end(2, None), end(3, None));
        let (ours, theirs) = behind(&mut hub, &mut a, &mut b);
        let now = Instant::now();
        let mut out = Out::default();
        a.tunnels.punch(ours, b.at, &mut out);
        let first = from(&a, out);
        // Dropped on the way: nothing changes.
        assert!(settle(&mut [&mut hub, &mut a, &mut b], first, now, |_, _| false).is_empty());
        assert!(matches!(a.tunnels.at(ours), Some(Path::Through(..))));
        let mut out = Out::default();
        a.tunnels.punch(ours, b.at, &mut out);
        let first = from(&a, out);
        settle(&mut [&mut hub, &mut a, &mut b], first, now, |_, _| true);
        assert_eq!(a.tunnels.at(ours), Some(b.at.into()));
        assert_eq!(b.tunnels.at(theirs), Some(a.at.into()));
        // A late packet through the hub does not move it back.
        let mut out = Out::default();
        let hub_way = a.tunnels.open[&ours].fallback.unwrap();
        a.tunnels.say_nothing(ours, hub_way, &mut out);
        let first = from(&a, out);
        settle(&mut [&mut hub, &mut a, &mut b], first, now, |_, _| true);
        assert_eq!(b.tunnels.at(theirs), Some(a.at.into()));
        // The straight way silent, it goes through the hub again.
        a.tunnels.tick(now + QUIET, &mut Out::default());
        assert_eq!(a.tunnels.at(ours), Some(hub_way));
        let mut out = Out::default();
        a.tunnels.send(ours, b"still here", &mut out);
        let first = from(&a, out);
        let told = settle(
            &mut [&mut hub, &mut a, &mut b],
            first,
            now + QUIET,
            |_, _| true,
        );
        assert!(told.iter().any(|(at, event)| *at == b.id
            && matches!(event, Event::Got { datagram, .. } if datagram.bytes() == b"still here")));
        assert!(matches!(b.tunnels.at(theirs), Some(Path::Through(..))));
    }

    #[test]
    fn a_hub_passes_on_only_between_those_it_serves_and_so_much() {
        let (mut hub, mut a, mut b) = (end(1, None), end(2, None), end(3, None));
        let (ours, _) = behind(&mut hub, &mut a, &mut b);
        let now = Instant::now();
        let passed = |hub: &mut End, a: &mut End| {
            let mut out = Out::default();
            a.tunnels.send(ours, b"x", &mut out);
            let mut on = Out::default();
            for (_, packet) in out.send {
                hub.tunnels.heard(a.at, &packet, now, NOW, &mut on);
            }
            on.send.len()
        };
        assert_eq!(passed(&mut hub, &mut a), 1);
        // Past its bytes for this second.
        let from_a = hub.tunnels.served[&name_of(&a.id)];
        hub.tunnels.open.get_mut(&from_a).unwrap().passed = (now, RELAYED);
        assert_eq!(passed(&mut hub, &mut a), 0);
        hub.tunnels.open.get_mut(&from_a).unwrap().passed = (now, 0);
        // One of them not served (any more).
        hub.tunnels.served.remove(&name_of(&a.id));
        assert_eq!(passed(&mut hub, &mut a), 0);
        // And what a node that is no hub of b's passes on is not taken.
        hub.tunnels.serve(from_a, &a.id);
        b.tunnels.hubs.clear();
        let mut out = Out::default();
        a.tunnels.send(ours, b"y", &mut out);
        let first = from(&a, out);
        assert!(settle(&mut [&mut hub, &mut a, &mut b], first, now, |_, _| true).is_empty());
    }
}
