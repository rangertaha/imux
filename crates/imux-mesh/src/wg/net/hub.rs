//! Hubs: nodes with a public address, which the others are found and
//! reached through. A node keeps a connection to each hub it is told of
//! and says where it is; one that looks for it asks the hub, calls it
//! through the hub at once, and both try the straight way meanwhile.
//!
//! What a hub says is not signed: an address made up gets a call that
//! fails, as the node there answers as itself or not at all. A hub sees
//! who looks for whom and how much they say, never what.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Event, HUB, HubState, Inner, Way, opened};
use crate::identity::PeerId;
use crate::stream::Stream;
use crate::wg::held;
use crate::wg::link::Link;
use crate::wg::tcp::made_up;
use crate::wg::tunnels::{Path, TunnelId, name_of};
use crate::wire::{self, Request, Response};

/// How long a hub has to answer.
const HUB_WAIT: Duration = Duration::from_secs(5);
/// The longest wait before a hub that went is called again.
const AGAIN: Duration = Duration::from_secs(30);
/// The tries that fail before it is said: a hub may start a moment after
/// this node, or be restarted.
const UNSAID: u32 = 2;
/// How often a node says again where it is.
const HERE: Duration = Duration::from_secs(60);
/// The straight way's head start on the one through a hub.
const HEAD_START: Duration = Duration::from_millis(300);
/// How often the straight way is tried, and how many times.
const TRY_EVERY: Duration = Duration::from_millis(300);
const TRIES: u32 = 12;
/// The addresses a node may say it has, and that are tried.
const MOST_ADDRESSES: usize = 4;
/// What a hub is asked by one peer at most, in how long: each question
/// about another has that one send packets to where the asker says it is.
const MOST_ASKED: usize = 200;
const ASKED_IN: Duration = Duration::from_secs(10);
/// How often the ways to the peers are looked at.
const WATCH: Duration = Duration::from_secs(1);

/// What this node knows of hubs, and as one.
#[derive(Debug, Default)]
pub(super) struct Hubs {
    /// Its hubs, and the tunnel to each that is connected.
    mine: HashMap<PeerId, Option<TunnelId>>,
    /// How it goes with each of its hubs, once tried.
    how: HashMap<PeerId, HubState>,
    /// Where the peers that told this node so are.
    told: HashMap<PeerId, Told>,
    /// Where the straight way to a peer is being tried, and how many times
    /// more.
    trying: HashMap<PeerId, (Vec<SocketAddr>, u32)>,
    /// How much each peer asked of this hub, since when.
    asked: HashMap<PeerId, (Instant, usize)>,
}

impl Hubs {
    /// Whether one more question of `peer`'s is answered.
    fn room(&mut self, peer: PeerId, now: Instant) -> bool {
        let over = |since: Instant| now.saturating_duration_since(since) >= ASKED_IN;
        if !self.asked.contains_key(&peer) {
            // Kept past a peer's leaving: coming back gives it no more.
            self.asked.retain(|_, (since, _)| !over(*since));
        }
        let (since, count) = self.asked.entry(peer).or_insert((now, 0));
        if over(*since) {
            (*since, *count) = (now, 0);
        }
        *count += 1;
        *count <= MOST_ASKED
    }
}

#[derive(Debug)]
struct Told {
    link: Link,
    addresses: Vec<SocketAddr>,
}

impl Inner {
    /// `hub` is a hub of this node's from now on: kept connected.
    pub(super) fn add_hub(self: &Arc<Self>, hub: PeerId) {
        if hub == self.me {
            return;
        }
        // Told again, at each call to a peer behind it: as it is.
        match held(&self.hubs).mine.entry(hub) {
            Entry::Occupied(_) => return,
            Entry::Vacant(new) => new.insert(None),
        };
        let task = tokio::spawn(Arc::clone(self).stay_with(hub));
        held(&self.tasks).push(task.abort_handle());
    }

    /// Keeps a connection to `hub`, which is told where this node is.
    async fn stay_with(self: Arc<Self>, hub: PeerId) {
        let mut tries = 0_u32;
        let mut said = None;
        loop {
            let joined = async {
                let link = self.reach_straight(hub).await?;
                let relays = self.say_here(&link).await?;
                Ok::<_, String>((link, relays))
            };
            let joined = joined.await;
            let how = joined.as_ref().map(|(_, relays)| *relays);
            let how = how.map_err(Clone::clone);
            held(&self.hubs).how.insert(hub, how.clone());
            // Once for each way it goes, not at each try.
            let news = match (&how, &said) {
                (Err(_), Some(Err(_))) => false,
                (Err(_), _) => tries + 1 >= UNSAID,
                (Ok(_), _) => said.as_ref() != Some(&how),
            };
            if news {
                said = Some(how.clone());
                let _ = self.events.send(Event::Hub { hub, how }).await;
            }
            if let Ok((link, _)) = joined {
                tries = 0;
                let was = held(&self.hubs)
                    .mine
                    .insert(hub, Some(link.tunnel))
                    .flatten();
                self.links.tunnels(|all| all.is_hub(link.tunnel, was));
                loop {
                    tokio::select! {
                        _ = link.closed() => break,
                        () = tokio::time::sleep(HERE) => {}
                    }
                    if self.say_here(&link).await.is_err() {
                        break;
                    }
                }
                let went = Err("its connection was lost".to_owned());
                held(&self.hubs).how.insert(hub, went);
            }
            // Its tunnel stays known until there is another: those through
            // it move over then.
            tokio::time::sleep(AGAIN.min(Duration::from_secs(1 << tries.min(5)))).await;
            tries += 1;
        }
    }

    /// Tells the hub at the far end of `link` where this node is: whether
    /// it relays.
    async fn say_here(&self, link: &Link) -> Result<bool, String> {
        let mut addresses = Vec::new();
        // The machine's own address on the way there, for those on its
        // network; the hub sees the one others do.
        if let (Path::Direct(hub), Ok(at)) = (link.at, self.links.at())
            && !made_up(&hub)
        {
            let ip = if at.ip().is_unspecified() {
                own_ip(hub).await
            } else {
                Some(at.ip())
            };
            addresses.extend(ip.map(|ip| SocketAddr::new(ip, at.port())));
        }
        ask(link, "here", &json!({ "addresses": addresses }))
            .await
            .map(|answer| answer["relays"] == true)
    }

    /// This node's hubs, and how it goes with each: none, not tried yet.
    pub(super) fn hubs(&self) -> Vec<(PeerId, Option<HubState>)> {
        let hubs = held(&self.hubs);
        hubs.mine
            .keys()
            .map(|hub| (*hub, hubs.how.get(hub).cloned()))
            .collect()
    }

    /// `peer` called through a hub that knows it, the straight way tried
    /// meanwhile.
    pub(super) async fn reach_through(self: &Arc<Self>, peer: PeerId) -> Result<Link, String> {
        let hubs = self.hubs_up(&peer).await?;
        let calls = hubs.into_iter().map(|(hub, tunnel)| {
            Box::pin(async move {
                let link = self.linked(&hub).ok_or("the hub went")?;
                let id = peer.to_string();
                let found = ask(&link, "find", &json!({ "id": id })).await?;
                let addresses = addresses_in(&found, self.is_near(&link));
                if found["relays"] == true {
                    let way = Path::Through(tunnel, name_of(&peer));
                    let link = self.links.call(peer, way).await?;
                    self.say_hello(&link, &peer).await?;
                    return Ok::<_, String>((link, addresses));
                }
                // It only knows where the peer is.
                let calls = addresses
                    .iter()
                    .map(|at| Box::pin(self.links.call(peer, *at)));
                if addresses.is_empty() {
                    return Err("the hub knows no address of it".to_owned());
                }
                let (link, _) = futures::future::select_ok(calls).await?;
                self.say_hello(&link, &peer).await?;
                Ok((link, addresses))
            })
        });
        let ((link, addresses), _) = futures::future::select_ok(calls).await?;
        self.try_straight(peer, addresses);
        Ok(link)
    }

    /// The hubs connected that may know `peer`: waited for a moment when
    /// none is yet, as when this node has just started.
    async fn hubs_up(&self, peer: &PeerId) -> Result<Vec<(PeerId, TunnelId)>, String> {
        let since = tokio::time::Instant::now();
        loop {
            {
                let hubs = held(&self.hubs);
                let mut others = hubs.mine.iter().filter(|(hub, _)| *hub != peer).peekable();
                if others.peek().is_none() {
                    return Err("no address to reach it at, and no hub".to_owned());
                }
                let up: Vec<_> = others
                    .filter_map(|(hub, tunnel)| Some((*hub, (*tunnel)?)))
                    .collect();
                if !up.is_empty() {
                    return Ok(up);
                }
            }
            if since.elapsed() >= HUB_WAIT {
                return Err("no hub is reached".to_owned());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// After the straight way's head start.
    pub(super) async fn reach_through_later(
        self: &Arc<Self>,
        peer: PeerId,
        straight: bool,
    ) -> Result<Link, String> {
        if straight {
            tokio::time::sleep(HEAD_START).await;
        }
        self.reach_through(peer).await
    }

    /// Tries `addresses` for `peer` a while, aside, until its tunnel goes
    /// straight. Asked again meanwhile it goes on longer, never faster.
    fn try_straight(self: &Arc<Self>, peer: PeerId, addresses: Vec<SocketAddr>) {
        let trying = held(&self.hubs).trying.insert(peer, (addresses, TRIES));
        if trying.is_some() {
            return;
        }
        let inner = Arc::clone(self);
        let task = tokio::spawn(async move {
            while let Some(addresses) = inner.next_try(&peer) {
                if let Some(link) = inner.linked(&peer) {
                    if !matches!(inner.links.way(link.tunnel), Some(Path::Through(..))) {
                        held(&inner.hubs).trying.remove(&peer);
                        return;
                    }
                    for at in &addresses {
                        inner.links.punch(link.tunnel, *at);
                    }
                }
                tokio::time::sleep(TRY_EVERY).await;
            }
        });
        drop(task);
    }

    /// Where to try `peer` now: none once it was tried often enough.
    fn next_try(&self, peer: &PeerId) -> Option<Vec<SocketAddr>> {
        let mut hubs = held(&self.hubs);
        let (addresses, left) = hubs.trying.get_mut(peer)?;
        if *left == 0 {
            hubs.trying.remove(peer);
            return None;
        }
        *left -= 1;
        Some(addresses.clone())
    }

    /// Whether `link` goes to this very machine: only then may what comes
    /// by it say an address of that kind.
    fn is_near(&self, link: &Link) -> bool {
        matches!(self.links.way(link.tunnel), Some(Path::Direct(at)) if at.ip().is_loopback())
    }

    /// `peer` asks something of this node as a hub, or as a hub of its.
    pub(super) fn hub_asked(self: &Arc<Self>, peer: PeerId, asked: &Request, stream: Stream) {
        let answer = self.hub_answer(peer, asked);
        let response = match answer {
            Ok(result) => Response {
                ok: true,
                result: result.to_string(),
            },
            Err(result) => Response { ok: false, result },
        };
        super::Answering(stream).send(response);
    }

    fn hub_answer(self: &Arc<Self>, peer: PeerId, asked: &Request) -> Result<Value, String> {
        if !held(&self.hubs).room(peer, Instant::now()) {
            return Err("asked too often".to_owned());
        }
        let params: Value = serde_json::from_str(&asked.params).map_err(|err| err.to_string())?;
        let near = self.linked(&peer).is_some_and(|link| self.is_near(&link));
        if asked.method == "try" {
            // From a hub of this node's: `id` calls it, from there.
            if !held(&self.hubs).mine.contains_key(&peer) {
                return Err("no hub of this node's".to_owned());
            }
            let caller = id_in(&params)?;
            if self.allows(&caller) {
                self.try_straight(caller, addresses_in(&params, near));
            }
            return Ok(Value::Null);
        }
        // Whoever has a place here, as the node decides.
        if !self.gate.lets_in(&peer) || self.gate.bars(&peer) {
            return Err("not let in here".to_owned());
        }
        match asked.method.as_str() {
            "here" => {
                let link = self.linked(&peer).ok_or("it went")?;
                if self.hub {
                    self.links.tunnels(|all| all.serve(link.tunnel, &peer));
                }
                let addresses = addresses_in(&params, near);
                held(&self.hubs).told.insert(peer, Told { link, addresses });
                Ok(json!({ "relays": self.hub }))
            }
            "find" => {
                let wanted = id_in(&params)?;
                let (link, addresses) = {
                    let hubs = held(&self.hubs);
                    let told = hubs.told.get(&wanted).ok_or("not here")?;
                    (told.link.clone(), told.addresses.clone())
                };
                if self.gate.bars(&wanted) {
                    return Err("not here".to_owned());
                }
                let theirs = self.seen(&link, addresses);
                if self.hub
                    && let Some(own) = self.linked(&peer)
                {
                    let said = held(&self.hubs)
                        .told
                        .get(&peer)
                        .map(|told| told.addresses.clone())
                        .unwrap_or_default();
                    let ours = self.seen(&own, said);
                    let id = peer.to_string();
                    // Aside: the caller goes through this node meanwhile.
                    tokio::spawn(async move {
                        let _ = ask(&link, "try", &json!({ "id": id, "addresses": ours })).await;
                    });
                }
                Ok(json!({ "relays": self.hub, "addresses": theirs }))
            }
            other => Err(format!("no {other} here")),
        }
    }

    /// Where the node at the far end of `link` may be: where this one sees
    /// it, then where it says it is.
    fn seen(&self, link: &Link, said: Vec<SocketAddr>) -> Vec<SocketAddr> {
        let seen = match self.links.way(link.tunnel) {
            Some(Path::Direct(at)) if !made_up(&at) => Some(at),
            _ => None,
        };
        let mut all: Vec<SocketAddr> = seen.into_iter().chain(said).collect();
        let mut had = std::collections::HashSet::new();
        all.retain(|at| had.insert(*at));
        all
    }

    /// `link`, a connection of `peer`'s, is gone: so is its place here,
    /// unless it has another, which keeps it.
    pub(super) fn hub_left(&self, peer: &PeerId, link: &Link) {
        let other = self.linked(peer);
        let mut hubs = held(&self.hubs);
        let Some(told) = hubs.told.get_mut(peer).filter(|told| told.link.is(link)) else {
            return;
        };
        if let Some(other) = other {
            let tunnel = other.tunnel;
            told.link = other;
            drop(hubs);
            if self.hub {
                self.links.tunnels(|all| all.serve(tunnel, peer));
            }
        } else {
            hubs.told.remove(peer);
            drop(hubs);
            self.links.tunnels(|all| all.unserve(link.tunnel));
        }
    }

    /// The way `path` goes, for people.
    pub(super) fn way(&self, path: Path) -> Option<Way> {
        match path {
            Path::Direct(at) => Some(Way::At(at)),
            Path::Through(tunnel, _) => held(&self.hubs)
                .mine
                .iter()
                .find_map(|(hub, at)| (*at == Some(tunnel)).then_some(Way::Hub(*hub))),
        }
    }

    /// Says when a connection's way changes: straight, or through a hub
    /// again.
    pub(super) async fn watch(self: Arc<Self>) {
        let mut told: HashMap<u64, Way> = HashMap::new();
        let mut admitted: HashSet<u64> = HashSet::new();
        loop {
            tokio::time::sleep(WATCH).await;
            let links: Vec<(PeerId, u64, Link)> = held(&self.peers)
                .iter()
                .flat_map(|(peer, all)| {
                    all.links
                        .iter()
                        .map(|(id, link)| (*peer, *id, link.clone()))
                })
                .collect();
            told.retain(|id, _| links.iter().any(|(_, link, _)| link == id));
            admitted.retain(|id| links.iter().any(|(_, link, _)| link == id));
            for (peer, connection, link) in links {
                if !admitted.contains(&connection) && self.gate.lets_in(&peer) {
                    self.admit(&link);
                    admitted.insert(connection);
                }
                let Some(path) = self.links.way(link.tunnel) else {
                    // Nothing comes or goes any more.
                    link.close("");
                    continue;
                };
                let Some(at) = self.way(path) else {
                    continue;
                };
                if told.insert(connection, at) != Some(at) {
                    let moved = Event::Moved {
                        peer,
                        connection,
                        at,
                    };
                    let _ = self.events.send(moved).await;
                }
            }
        }
    }
}

/// This machine's address on the way to `to`: nothing is sent.
async fn own_ip(to: SocketAddr) -> Option<std::net::IpAddr> {
    let any = if to.is_ipv4() {
        SocketAddr::from(([0, 0, 0, 0], 0))
    } else {
        SocketAddr::from(([0_u16; 8], 0))
    };
    let socket = tokio::net::UdpSocket::bind(any).await.ok()?;
    socket.connect(to).await.ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Asks the node at the far end of `link` `method`, as a hub or its node.
async fn ask(link: &Link, method: &str, params: &Value) -> Result<Value, String> {
    let asked = async {
        let mut stream = opened(link, HUB).await?;
        wire::write(&mut stream, &crate::node::request(method, params, None))
            .await
            .map_err(|err| err.to_string())?;
        let response: Response = wire::receive(&mut stream, wire::MOST_REQUEST)
            .await
            .map_err(|err| err.to_string())?;
        if !response.ok {
            return Err(response.result);
        }
        serde_json::from_str(&response.result).map_err(|err| err.to_string())
    };
    tokio::time::timeout(HUB_WAIT, asked)
        .await
        .unwrap_or_else(|_| Err("the hub does not answer".to_owned()))
}

fn id_in(params: &Value) -> Result<PeerId, String> {
    params["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| "no id".to_owned())
}

/// Those of `said`'s addresses that a node can have: this machine's own
/// only from one that is `near`, on it.
fn addresses_in(said: &Value, near: bool) -> Vec<SocketAddr> {
    said["addresses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|at| at.as_str()?.parse::<SocketAddr>().ok())
        .filter(|at| {
            let ip = at.ip().to_canonical();
            at.port() != 0
                && !made_up(at)
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && ip != std::net::IpAddr::V4(std::net::Ipv4Addr::BROADCAST)
                && (near || !ip.is_loopback())
        })
        .take(MOST_ADDRESSES)
        .collect()
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::super::{Net, Place, Setup};
    use super::*;
    use crate::gate::Gate;
    use crate::identity::Keypair;

    async fn node(key: &Keypair, hub: bool, gate: Arc<Gate>) -> Net {
        let setup = Setup {
            identity: key,
            network: None,
            allowed: None,
            gate,
            hub,
            joins: false,
            served: &[],
            now: crate::node::now_ms() / 1000,
        };
        Net::listen(SocketAddr::from(([127, 0, 0, 1], 0)), setup)
            .await
            .unwrap()
    }

    fn id(key: &Keypair) -> PeerId {
        key.public().to_peer_id()
    }

    /// Answers what `net` is asked, and tells the ways to its peers.
    fn answering(mut net: Net) -> tokio::sync::mpsc::UnboundedReceiver<(PeerId, Way)> {
        let (told, ways) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(event) = net.event().await {
                match event {
                    Event::Asked { answer, .. } => answer.send(Response {
                        ok: true,
                        result: "here".to_owned(),
                    }),
                    Event::Connected { peer, at, .. } | Event::Moved { peer, at, .. } => {
                        let _ = told.send((peer, at));
                    }
                    _ => {}
                }
            }
        });
        ways
    }

    /// Asks `peer`, again until it answers: a hub takes a moment to know
    /// it.
    async fn answered(net: &mut Net, peer: PeerId) -> Vec<Way> {
        let mut ways = Vec::new();
        for _ in 0..100 {
            let call = net.call(peer, crate::node::request("x", &json!({}), None));
            loop {
                match net.event().await.unwrap() {
                    Event::Answered { call: done, answer } if done == call => {
                        if answer.is_ok() {
                            return ways;
                        }
                        break;
                    }
                    Event::Connected { peer: to, at, .. } | Event::Moved { peer: to, at, .. }
                        if to == peer =>
                    {
                        ways.push(at);
                    }
                    _ => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("never answered: {ways:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_peer_with_no_address_is_reached_through_a_hub_then_straight() {
        let keys: [Keypair; 3] = std::array::from_fn(|_| Keypair::generate_ed25519());
        let [hub, one, two] = &keys;
        let middle = node(hub, true, Gate::new(false)).await;
        let at = middle.at().unwrap();
        let mut a = node(one, false, Gate::new(false)).await;
        let b = node(two, false, Gate::new(false)).await;
        for net in [&a, &b] {
            net.add_address(id(hub), at);
            net.add_hub(id(hub));
        }
        let here = b.at().unwrap();
        let _hub = answering(middle);
        let _b = answering(b);
        let ways = answered(&mut a, id(two)).await;
        assert_eq!(ways.first(), Some(&Way::Hub(id(hub))), "{ways:?}");
        let straight = async {
            loop {
                if let Some(Event::Moved { peer, at, .. }) = a.event().await
                    && peer == id(two)
                    && at == Way::At(here)
                {
                    return;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), straight)
            .await
            .unwrap();
        answered(&mut a, id(two)).await;
        // Its hub told again, it is still connected to it.
        a.add_hub(id(hub));
        assert!(held(&a.inner.hubs).mine[&id(hub)].is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_node_whose_udp_is_blocked_reaches_its_hub_and_peers_over_tcp() {
        let keys: [Keypair; 3] = std::array::from_fn(|_| Keypair::generate_ed25519());
        let [hub, one, two] = &keys;
        let middle = node(hub, true, Gate::new(false)).await;
        let udp = middle.at().unwrap();
        let on = SocketAddr::from(([127, 0, 0, 1], 0));
        let tcp = middle.listen_tcp(on).await.unwrap();
        let over_tcp = Place {
            host: "localhost".to_owned(),
            port: tcp.port(),
            tcp: true,
        };
        let mut a = node(one, false, Gate::new(false)).await;
        let b = node(two, false, Gate::new(false)).await;
        // Only the hub's TCP is told to a.
        a.add_address(id(hub), over_tcp);
        b.add_address(id(hub), udp);
        a.add_hub(id(hub));
        b.add_hub(id(hub));
        let _hub = answering(middle);
        let _b = answering(b);
        answered(&mut a, id(two)).await;
        let link = a.inner.linked(&id(hub)).unwrap();
        assert!(matches!(link.at, Path::Direct(at) if made_up(&at)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hub_serves_no_one_the_node_does_not_let_in() {
        let keys: [Keypair; 2] = std::array::from_fn(|_| Keypair::generate_ed25519());
        let [hub, one] = &keys;
        // With certificates, and none shown.
        let gate = Gate::new(true);
        let middle = node(hub, true, Arc::clone(&gate)).await;
        let a = node(one, false, Gate::new(false)).await;
        a.add_address(id(hub), middle.at().unwrap());
        let link = a.inner.reach_straight(id(hub)).await.unwrap();
        for (method, params) in [
            ("here", json!({ "addresses": [] })),
            ("find", json!({ "id": id(hub).to_string() })),
        ] {
            let refused = ask(&link, method, &params).await.unwrap_err();
            assert_eq!(refused, "not let in here");
        }
        // Nor does anyone but a hub of its say where to call.
        let refused = ask(&link, "try", &json!({ "id": id(one).to_string() })).await;
        assert_eq!(refused.unwrap_err(), "no hub of this node's");
        gate.set([id(one)]);
        let told = ask(&link, "here", &json!({ "addresses": [] })).await;
        assert_eq!(told.unwrap(), json!({ "relays": true }));
        gate.bar(id(one));
        let refused = ask(&link, "find", &json!({ "id": id(one).to_string() })).await;
        assert_eq!(refused.unwrap_err(), "not let in here");
    }

    #[test]
    fn a_hub_is_asked_so_often_and_takes_no_address_no_node_has() {
        let mut hubs = Hubs::default();
        let (peer, now) = (id(&Keypair::generate_ed25519()), Instant::now());
        let took =
            |hubs: &mut Hubs, now| (0..MOST_ASKED * 2).filter(|_| hubs.room(peer, now)).count();
        assert_eq!(took(&mut hubs, now), MOST_ASKED);
        assert_eq!(took(&mut hubs, now + ASKED_IN), MOST_ASKED);
        let said = json!({ "addresses": [
            "127.0.0.1:1", "[::ffff:127.0.0.1]:1", "[::1]:1", "255.255.255.255:1",
            "224.0.0.1:1", "0.0.0.0:1", "10.0.0.1:0", "10.0.0.1:1",
        ] });
        let ours = SocketAddr::from(([10, 0, 0, 1], 1));
        assert_eq!(addresses_in(&said, false), [ours]);
        assert_eq!(addresses_in(&said, true).len(), 4);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_straight_way_is_tried_at_one_pace_however_often_asked() {
        let key = Keypair::generate_ed25519();
        let net = node(&key, false, Gate::new(false)).await;
        let peer = id(&Keypair::generate_ed25519());
        let at = SocketAddr::from(([10, 0, 0, 1], 1));
        for _ in 0..200 {
            net.inner.try_straight(peer, vec![at]);
        }
        tokio::time::sleep(2 * TRY_EVERY).await;
        let left = held(&net.inner.hubs).trying[&peer].1;
        assert!((TRIES - 4..TRIES).contains(&left), "{left}");
    }
}
