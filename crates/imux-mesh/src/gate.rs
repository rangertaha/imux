//! Who a node tells or gives anything: one predicate, [`Gate::lets_in`],
//! decided in one place, and every protocol that talks to a peer by
//! itself (Kademlia, gossip, identify, relaying, hole punching) wrapped
//! in [`Gated`], which holds its connections to a peer the gate does not
//! let in shut: nothing read from the peer, nothing sent to it, until the
//! gate lets it in (then all of it, in order, as if it had just come).
//!
//! A peer barred ([`Gate::bar`]: revoked here, or by the CA's list, by
//! its key or a certificate it held) is let in by nothing, `[ca]` or
//! not, whatever the peers set say: the one record of it, only ever
//! added to, read by every way in (the node's peers, bootstrap nodes and
//! relays are made without it; a connection of its is closed).
//!
//! A node without `[ca]` lets in everyone else that connects: its allow
//! list closes a stranger's connection before it says anything. With `[ca]` a
//! stranger may connect, to present its chain, and until it is admitted
//! only calls reach it (the guard refuses every one but `mesh.cert`) and
//! streams (refused by the guard the same way).
//!
//! A behaviour added to the node's swarm that talks to peers by itself
//! is a `Gated` one: the test
//! `a_stranger_to_a_ca_node_gets_nothing_from_any_protocol`
//! (tests/discovery.rs) asks each protocol as a stranger.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::task::{Context, Poll};

use libp2p::Multiaddr;
use libp2p::core::Endpoint;
use libp2p::core::transport::PortUse;
use libp2p::swarm::handler::ConnectionEvent;
use libp2p::swarm::{
    ConnectionDenied, ConnectionHandler, ConnectionHandlerEvent, ConnectionId, FromSwarm,
    NetworkBehaviour, NotifyHandler, SubstreamProtocol, THandler, THandlerInEvent,
    THandlerOutEvent, ToSwarm,
};

use crate::identity::PeerId;

/// The peers a node lets in: everyone, without `[ca]`; with it, the
/// peers it knows (by mesh.toml or a certificate), its bootstrap nodes
/// and relays. Shared by every [`Gated`] behaviour and the node.
#[derive(Debug)]
pub(crate) struct Gate {
    /// Whether certificates admit peers here: fixed when the swarm is
    /// built (a `[ca]` added or taken away waits for a restart), as the
    /// allow list is.
    certified: bool,
    /// The peers let in, with `[ca]`.
    heard: RwLock<HashSet<PeerId>>,
    /// The peers barred: never let in, whatever [`Gate::set`] is told.
    /// Only ever added to.
    barred: RwLock<HashSet<PeerId>>,
    /// Counts each change of `heard`: a [`Gated`] behaviour opens what
    /// it held shut when it sees a new one.
    generation: AtomicU64,
}

impl Gate {
    /// A gate: `certified`, letting in no one until told ([`Gate::set`]);
    /// else everyone.
    #[must_use]
    pub(crate) fn new(certified: bool) -> Arc<Self> {
        Arc::new(Self {
            certified,
            heard: RwLock::default(),
            barred: RwLock::default(),
            generation: AtomicU64::new(0),
        })
    }

    /// Whether certificates admit peers here (fixed at the start).
    #[must_use]
    pub(crate) const fn certified(&self) -> bool {
        self.certified
    }

    /// Whether `peer` is let in: told, and given, what this node's
    /// protocols tell and give. The one test of it: never a peer barred.
    #[must_use]
    pub(crate) fn lets_in(&self, peer: &PeerId) -> bool {
        !self.bars(peer)
            && (!self.certified
                || self
                    .heard
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(peer))
    }

    /// Whether `peer` is barred here, for good.
    #[must_use]
    pub(crate) fn bars(&self, peer: &PeerId) -> bool {
        self.barred
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(peer)
    }

    /// `peer` barred from now on, for good: let in by nothing. Whether it
    /// was not before.
    pub(crate) fn bar(&self, peer: PeerId) -> bool {
        let barred = self
            .barred
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(peer);
        self.heard
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&peer);
        barred
    }

    /// The peers let in from now, with `[ca]` (without, everyone is):
    /// those barred left out.
    pub(crate) fn set(&self, peers: impl IntoIterator<Item = PeerId>) {
        if !self.certified {
            return;
        }
        let peers: HashSet<PeerId> = peers.into_iter().filter(|peer| !self.bars(peer)).collect();
        let mut heard = self.heard.write().unwrap_or_else(PoisonError::into_inner);
        if *heard != peers {
            *heard = peers;
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
}

/// Behaviour `B`, its connections to a peer the [`Gate`] does not let in
/// held shut until it does. A peer let in and later not is closed by the
/// node (it is gone: revoked, expired, taken out of mesh.toml), never
/// held shut again.
pub(crate) struct Gated<B> {
    inner: B,
    gate: Arc<Gate>,
    /// The connections held shut, and their peers.
    shut: HashMap<ConnectionId, libp2p::PeerId>,
    /// The gate's generation last looked at.
    seen: u64,
    /// Connections let in since, to be told so.
    opening: VecDeque<(libp2p::PeerId, ConnectionId)>,
}

impl<B> Gated<B> {
    /// `inner`, behind `gate`.
    pub(crate) fn new(inner: B, gate: &Arc<Gate>) -> Self {
        Self {
            inner,
            gate: Arc::clone(gate),
            shut: HashMap::new(),
            seen: gate.generation(),
            opening: VecDeque::new(),
        }
    }

    /// A handler for a new connection to `peer`: open when the gate lets
    /// it in, else shut (and kept, to be opened).
    fn handler<H>(
        &mut self,
        connection: ConnectionId,
        peer: libp2p::PeerId,
        inner: H,
    ) -> GatedHandler<H> {
        let open = self.gate.lets_in(&peer.into());
        if !open {
            self.shut.insert(connection, peer);
        }
        GatedHandler { inner, open }
    }
}

impl<B> std::ops::Deref for Gated<B> {
    type Target = B;
    fn deref(&self) -> &B {
        &self.inner
    }
}

impl<B> std::ops::DerefMut for Gated<B> {
    fn deref_mut(&mut self) -> &mut B {
        &mut self.inner
    }
}

impl<B: NetworkBehaviour> NetworkBehaviour for Gated<B> {
    type ConnectionHandler = GatedHandler<THandler<B>>;
    type ToSwarm = B::ToSwarm;

    fn handle_pending_inbound_connection(
        &mut self,
        connection: ConnectionId,
        local: &Multiaddr,
        remote: &Multiaddr,
    ) -> Result<(), ConnectionDenied> {
        self.inner
            .handle_pending_inbound_connection(connection, local, remote)
    }

    fn handle_established_inbound_connection(
        &mut self,
        connection: ConnectionId,
        peer: libp2p::PeerId,
        local: &Multiaddr,
        remote: &Multiaddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        let inner = self
            .inner
            .handle_established_inbound_connection(connection, peer, local, remote)?;
        Ok(self.handler(connection, peer, inner))
    }

    fn handle_pending_outbound_connection(
        &mut self,
        connection: ConnectionId,
        peer: Option<libp2p::PeerId>,
        addrs: &[Multiaddr],
        role: Endpoint,
    ) -> Result<Vec<Multiaddr>, ConnectionDenied> {
        self.inner
            .handle_pending_outbound_connection(connection, peer, addrs, role)
    }

    fn handle_established_outbound_connection(
        &mut self,
        connection: ConnectionId,
        peer: libp2p::PeerId,
        addr: &Multiaddr,
        role: Endpoint,
        port: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        let inner = self
            .inner
            .handle_established_outbound_connection(connection, peer, addr, role, port)?;
        Ok(self.handler(connection, peer, inner))
    }

    fn on_swarm_event(&mut self, event: FromSwarm<'_>) {
        match event {
            FromSwarm::ConnectionClosed(closed) => {
                self.shut.remove(&closed.connection_id);
            }
            FromSwarm::DialFailure(failed) => {
                self.shut.remove(&failed.connection_id);
            }
            FromSwarm::ListenFailure(failed) => {
                self.shut.remove(&failed.connection_id);
            }
            _ => {}
        }
        self.inner.on_swarm_event(event);
    }

    fn on_connection_handler_event(
        &mut self,
        peer: libp2p::PeerId,
        connection: ConnectionId,
        event: THandlerOutEvent<Self>,
    ) {
        // A shut handler says nothing (it is not polled): nothing of a
        // stranger's is heard, whatever a handler does.
        if !self.shut.contains_key(&connection) {
            self.inner
                .on_connection_handler_event(peer, connection, event);
        }
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<ToSwarm<B::ToSwarm, THandlerInEvent<Self>>> {
        let generation = self.gate.generation();
        if generation != self.seen {
            self.seen = generation;
            let gate = &self.gate;
            let opened: Vec<(ConnectionId, libp2p::PeerId)> = self
                .shut
                .iter()
                .filter(|(_, peer)| gate.lets_in(&(**peer).into()))
                .map(|(connection, peer)| (*connection, *peer))
                .collect();
            for (connection, peer) in opened {
                self.shut.remove(&connection);
                self.opening.push_back((peer, connection));
            }
        }
        if let Some((peer_id, connection)) = self.opening.pop_front() {
            return Poll::Ready(ToSwarm::NotifyHandler {
                peer_id,
                handler: NotifyHandler::One(connection),
                event: GateIn::Open,
            });
        }
        self.inner.poll(cx).map(|event| event.map_in(GateIn::Inner))
    }
}

/// What a [`GatedHandler`] is told: open, or its own behaviour's event.
#[derive(Debug)]
pub(crate) enum GateIn<T> {
    /// Its peer is let in: what was held shut goes on.
    Open,
    /// The behaviour's own.
    Inner(T),
}

/// Handler `H` of a connection, not polled while shut: what its peer
/// sent waits unread, what is for its peer waits unsent.
pub(crate) struct GatedHandler<H> {
    inner: H,
    open: bool,
}

impl<H: ConnectionHandler> ConnectionHandler for GatedHandler<H> {
    type FromBehaviour = GateIn<H::FromBehaviour>;
    type ToBehaviour = H::ToBehaviour;
    type InboundProtocol = H::InboundProtocol;
    type OutboundProtocol = H::OutboundProtocol;
    type InboundOpenInfo = H::InboundOpenInfo;
    type OutboundOpenInfo = H::OutboundOpenInfo;

    fn listen_protocol(&self) -> SubstreamProtocol<Self::InboundProtocol, Self::InboundOpenInfo> {
        self.inner.listen_protocol()
    }

    fn connection_keep_alive(&self) -> bool {
        self.open && self.inner.connection_keep_alive()
    }

    fn poll(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Poll<
        ConnectionHandlerEvent<Self::OutboundProtocol, Self::OutboundOpenInfo, Self::ToBehaviour>,
    > {
        if !self.open {
            // Woken by [`GateIn::Open`], a command to the connection.
            return Poll::Pending;
        }
        self.inner.poll(cx)
    }

    fn poll_close(&mut self, cx: &mut Context<'_>) -> Poll<Option<Self::ToBehaviour>> {
        if !self.open {
            return Poll::Ready(None);
        }
        self.inner.poll_close(cx)
    }

    fn on_behaviour_event(&mut self, event: Self::FromBehaviour) {
        match event {
            GateIn::Open => self.open = true,
            GateIn::Inner(event) => self.inner.on_behaviour_event(event),
        }
    }

    fn on_connection_event(
        &mut self,
        event: ConnectionEvent<
            '_,
            Self::InboundProtocol,
            Self::OutboundProtocol,
            Self::InboundOpenInfo,
            Self::OutboundOpenInfo,
        >,
    ) {
        // Taken by the inner handler, which acts on it only when polled.
        self.inner.on_connection_event(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gate_without_ca_lets_everyone_in_and_with_it_only_those_set() {
        let (one, two) = (PeerId::random(), PeerId::random());
        let open = Gate::new(false);
        open.set([]);
        assert!(open.lets_in(&one));
        let gate = Gate::new(true);
        assert!(!gate.lets_in(&one), "no one until told");
        let before = gate.generation();
        gate.set([one]);
        assert!(gate.lets_in(&one) && !gate.lets_in(&two));
        assert_ne!(gate.generation(), before);
        let after = gate.generation();
        gate.set([one]);
        assert_eq!(gate.generation(), after, "the same set is no change");
    }

    #[test]
    fn a_peer_barred_is_let_in_by_nothing_ca_or_not() {
        let (one, two) = (PeerId::random(), PeerId::random());
        for certified in [false, true] {
            let gate = Gate::new(certified);
            gate.set([one, two]);
            assert!(gate.bar(one));
            assert!(!gate.bar(one), "barred once");
            assert!(!gate.lets_in(&one) && gate.lets_in(&two));
            // Set again, as a rebuild sets it: still out.
            gate.set([one, two]);
            assert!(!gate.lets_in(&one) && gate.bars(&one));
        }
    }
}
