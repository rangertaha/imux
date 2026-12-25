//! Who a node tells or gives anything: one predicate, [`Gate::lets_in`],
//! decided in one place, and asked by all that talks to a peer by itself
//! (events, finding peers, relaying) and by the node.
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
//! streams (refused by the guard the same way), and few of either.

use std::collections::HashSet;
use std::sync::{Arc, PoisonError, RwLock};

use crate::identity::PeerId;

/// The peers a node lets in: everyone, without `[ca]`; with it, the
/// peers it knows (by mesh.toml or a certificate), its bootstrap nodes
/// and relays. Shared by the transport and the node.
#[derive(Debug)]
pub(crate) struct Gate {
    /// Whether certificates admit peers here: fixed when the node
    /// starts (a `[ca]` added or taken away waits for a restart), as the
    /// allow list is.
    certified: bool,
    /// The peers let in, with `[ca]`.
    heard: RwLock<HashSet<PeerId>>,
    /// The peers barred: never let in, whatever [`Gate::set`] is told.
    /// Only ever added to.
    barred: RwLock<HashSet<PeerId>>,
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
        }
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
        gate.set([one]);
        assert!(gate.lets_in(&one) && !gate.lets_in(&two));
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
