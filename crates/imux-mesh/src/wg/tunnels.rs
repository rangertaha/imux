//! A node's WireGuard tunnels, all on one UDP port: what comes in goes to
//! the tunnel it belongs to, what goes out is sealed. Nothing here touches
//! a socket: packets come in ([`Tunnels::heard`]), and what is to be sent
//! and told comes back ([`Out`]).
//!
//! A tunnel shows that its far end holds a run key, not who that is or
//! what it may do: its first stream says that. The `Tunn` of
//! `gotatun-noise` answers any handshake given to it, so every packet goes
//! through its rate limiter here first, and how many callers may be
//! halfway in is held to [`WAITING`].

use std::collections::{HashMap, VecDeque};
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
/// Of those, callers that have not yet shown they hold their key.
pub const WAITING: usize = 64;
/// And of those, from one address.
pub const WAITING_FROM_ONE: usize = 8;
/// How long a caller has to show it.
pub const WAIT: Duration = Duration::from_secs(10);
/// Handshakes a second from one address before it must prove, with
/// WireGuard's cookie, that it is there.
const HANDSHAKES: u64 = 20;
/// Questions answered a second, and to one address.
const ANSWERS: usize = 200;
const ANSWERS_TO_ONE: usize = 10;
/// How often a node is asked again, and how many times in all.
const ASK_AGAIN: Duration = Duration::from_secs(1);
const ASKS: u32 = 5;
/// The handshakes of a tunnel whose packets may still come: `Tunn` keeps
/// eight sessions, and the handshakes under way.
const INDEXES: usize = 12;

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
        at: SocketAddr,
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

struct Tunnel {
    tunn: Tunn,
    run: [u8; 32],
    /// Where its packets go: where the last one that proved itself came
    /// from, so a peer whose address changes is followed.
    at: SocketAddr,
    /// Whom this node called.
    peer: Option<PeerId>,
    up: bool,
    since: Instant,
    indexes: VecDeque<u32>,
}

/// A node asked for its run key.
struct Calling {
    asked: Asked,
    packet: Vec<u8>,
    peer: PeerId,
    at: SocketAddr,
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
    table: IndexTable,
    open: HashMap<TunnelId, Tunnel>,
    by_run: HashMap<[u8; 32], TunnelId>,
    by_index: HashMap<u32, TunnelId>,
    calling: Vec<Calling>,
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
            table: IndexTable::from_os_rng(),
            open: HashMap::new(),
            by_run: HashMap::new(),
            by_index: HashMap::new(),
            calling: Vec::new(),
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
    pub fn at(&self, tunnel: TunnelId) -> Option<SocketAddr> {
        self.open.get(&tunnel).map(|open| open.at)
    }

    /// Calls `peer` at `at`: [`Event::Up`] or [`Event::Unreached`] later.
    pub fn call(&mut self, peer: PeerId, at: SocketAddr, now: Instant, out: &mut Out) {
        if self
            .calling
            .iter()
            .any(|calling| calling.peer == peer && calling.at == at)
        {
            return;
        }
        let (asked, packet) = who::ask(&peer);
        out.send.push((at, packet_of(&packet)));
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
        if who::is_ours(packet) {
            if packet.len() == who::ASK {
                self.asked(from, packet, now, out);
            }
            // An answer may be as long as a question too.
            self.told(from, packet, now, now_s, out);
            return;
        }
        match self.limiter.verify_packet(from, packet_of(packet)) {
            Ok(WgKind::HandshakeInit(init)) => {
                let secret = self.run.secret();
                let public = x25519::PublicKey::from(secret);
                let Ok(caller) = parse_handshake_anon(secret, &public, &init) else {
                    return;
                };
                let run = caller.peer_static_public;
                let known = self.by_run.get(&run).copied();
                let Some(tunnel) = known.or_else(|| self.let_wait(run, from, now)) else {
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
                self.through(index, from, WgKind::HandshakeResp(answer), out);
            }
            Ok(WgKind::CookieReply(cookie)) => {
                let index = cookie.receiver_idx.get();
                self.through(index, from, WgKind::CookieReply(cookie), out);
            }
            Ok(WgKind::Data(data)) => {
                let index = data.header.receiver_idx.get();
                self.through(index, from, WgKind::Data(data), out);
            }
            Err(TunnResult::WriteToNetwork(cookie)) => out.send.push((from, cookie.into())),
            Err(_) => {}
        }
    }

    /// What is due at `now`: wanted a few times a second.
    pub fn tick(&mut self, now: Instant, out: &mut Out) {
        self.limiter.try_reset_count();
        let mut gone = Vec::new();
        let mut due = Vec::new();
        for (id, open) in &mut self.open {
            if !open.up && now.saturating_duration_since(open.since) >= WAIT {
                gone.push(*id);
                continue;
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
            let Some(open) = self.open.get(&tunnel) else {
                continue;
            };
            if open.up {
                out.events.push(Event::Down { tunnel });
            } else if let Some(peer) = open.peer {
                out.events.push(Event::Unreached {
                    peer,
                    at: open.at,
                    why: "no handshake (another network key?)".to_owned(),
                });
            }
            self.close(tunnel);
        }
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
            out.send.push((calling.at, packet_of(&calling.packet)));
            true
        });
    }

    /// A question from `from`: answered when it knows this node's ID, and
    /// not too often.
    fn asked(&mut self, from: SocketAddr, packet: &[u8], now: Instant, out: &mut Out) {
        if now.saturating_duration_since(self.second) >= Duration::from_secs(1) {
            self.second = now;
            self.answered.clear();
            self.answered_all = 0;
        }
        let to_one = self.answered.get(&from.ip()).copied().unwrap_or_default();
        if self.answered_all >= ANSWERS || to_one >= ANSWERS_TO_ONE {
            return;
        }
        if let Some(answer) = who::answer(packet, &self.me, &self.vouch) {
            self.answered_all += 1;
            self.answered.insert(from.ip(), to_one + 1);
            out.send.push((from, packet_of(&answer)));
        }
    }

    /// An answer from `from`: the node called there is handshaken with.
    fn told(&mut self, from: SocketAddr, packet: &[u8], now: Instant, now_s: u64, out: &mut Out) {
        // One that is no answer is as if it never came: anyone may send
        // one from the node's address.
        let found = self
            .calling
            .iter()
            .enumerate()
            .filter(|(_, calling)| calling.at == from)
            .find_map(|(n, calling)| Some((n, calling.asked.told(packet, now_s).ok()?)));
        if let Some((n, vouched)) = found {
            self.calling.swap_remove(n);
            self.start(&vouched, from, now, out);
        }
    }

    /// A tunnel to the node `vouched` for, at `at`.
    fn start(&mut self, vouched: &Vouched, at: SocketAddr, now: Instant, out: &mut Out) {
        let peer = vouched.peer;
        if vouched.run == self.run.public() {
            let why = "that is this node".to_owned();
            out.events.push(Event::Unreached { peer, at, why });
            return;
        }
        if let Some(&tunnel) = self.by_run.get(&vouched.run)
            && let Some(open) = self.open.get_mut(&tunnel)
        {
            // It called first, or was called at another of its addresses.
            open.peer = Some(peer);
            if open.up {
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

    /// A caller with key `run` let halfway in, when there is room.
    fn let_wait(&mut self, run: [u8; 32], from: SocketAddr, now: Instant) -> Option<TunnelId> {
        let waiting = || {
            self.open
                .values()
                .filter(|open| !open.up && open.peer.is_none())
        };
        let from_one = waiting().filter(|open| open.at.ip() == from.ip()).count();
        (self.open.len() < MOST && waiting().count() < WAITING && from_one < WAITING_FROM_ONE)
            .then(|| self.add(run, from, None, now))
    }

    fn add(
        &mut self,
        run: [u8; 32],
        at: SocketAddr,
        peer: Option<PeerId>,
        now: Instant,
    ) -> TunnelId {
        self.next += 1;
        let id = TunnelId(self.next);
        let tunn = Tunn::new(
            self.run.secret().clone(),
            x25519::PublicKey::from(run),
            self.network.clone(),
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
                at,
                peer,
                up: false,
                since: now,
                indexes: VecDeque::new(),
            },
        );
        id
    }

    /// A packet for the tunnel that said `index`.
    fn through(&mut self, index: u32, from: SocketAddr, packet: WgKind, out: &mut Out) {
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
        open.at = from;
        if !open.up {
            open.up = true;
            let peer = open.peer;
            out.events.push(Event::Up { tunnel, peer });
        }
        let queued: Vec<WgKind> = open.tunn.get_queued_packets(|| MTU).collect();
        for packet in answer.into_iter().chain(queued) {
            self.sent(tunnel, from, packet, out);
        }
        if let Some(datagram) = plain.and_then(Datagram::of) {
            out.events.push(Event::Got { tunnel, datagram });
        }
    }

    /// `packet` of `tunnel`'s to send, the index its answers will name
    /// noted.
    fn sent(&mut self, tunnel: TunnelId, at: SocketAddr, packet: WgKind, out: &mut Out) {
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
        out.send.push((at, packet.into()));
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
        assert_eq!(b.tunnels.at(theirs), Some(a.at));
        assert_eq!(b.tunnels.open.len(), 1);
        // Of all of it only the question is answered: it did nothing the
        // first time either.
        assert!(out.send.iter().all(|(_, packet)| who::is_ours(packet)));
    }

    #[test]
    fn a_flood_of_callers_is_held_to_a_few() {
        let mut node = end(1, None);
        let now = Instant::now();
        let mut answers = 0;
        for n in 0..200_u32 {
            // Each a new key, from one address, which knows the node's ID
            // and never finishes.
            let mut caller = end(2, None);
            let vouched = Vouched {
                peer: node.id,
                run: node.tunnels.run.public(),
                until: NOW,
            };
            let mut out = Out::default();
            caller.tunnels.start(&vouched, node.at, now, &mut out);
            let mut back = Out::default();
            let from = SocketAddr::from(([10, 0, 1, 1], 1000 + u16::try_from(n).unwrap()));
            for (_, packet) in out.send {
                node.tunnels.heard(from, &packet, now, NOW, &mut back);
            }
            // No answer is longer than what it answers.
            assert!(back.send.iter().all(|(_, packet)| packet.len() <= 148));
            answers += back
                .send
                .iter()
                .filter(|(_, p)| p.first() == Some(&2))
                .count();
        }
        assert_eq!(answers, WAITING_FROM_ONE);
        assert_eq!(node.tunnels.open.len(), WAITING_FROM_ONE);
        // From many addresses, more, but no more than may wait.
        for n in 0..200_u32 {
            let mut caller = end(2, None);
            let vouched = Vouched {
                peer: node.id,
                run: node.tunnels.run.public(),
                until: NOW,
            };
            let mut out = Out::default();
            caller.tunnels.start(&vouched, node.at, now, &mut out);
            let from = SocketAddr::from(([10, 0, 2, u8::try_from(n).unwrap()], 1000));
            for (_, packet) in out.send {
                node.tunnels
                    .heard(from, &packet, now, NOW, &mut Out::default());
            }
        }
        assert_eq!(node.tunnels.open.len(), WAITING);
        // They go, and one who means it gets in.
        node.tunnels.tick(now + WAIT, &mut Out::default());
        assert!(node.tunnels.open.is_empty());
        called(&mut end(3, None), &mut node);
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
        for n in 0..1000_u16 {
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
        assert_eq!(b.tunnels.at(theirs), Some(a.at));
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
}
