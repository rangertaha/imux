//! Events among the nodes: each signed by its author, and passed on once
//! by every node that takes it to the peers it is connected to and lets
//! in. A flood: right for hundreds of nodes around a few hubs.
//!
//! Whether an event is taken is the node's to say ([`Event::Heard`], then
//! [`Net::pass_on`]); here it is only shown to be its author's, and new.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;

use super::{EVENT, Event, Inner, Net, opened};
use crate::cert::Signer;
use crate::identity::{PeerId, PublicKey};
use crate::stream::Stream;
use crate::wg::held;
use crate::wire;

/// What a signature is over, after this.
const SIGNED_AS: &[u8] = b"imux mesh 2026-12-25 event\0";
/// How long an event may take to be sent to one peer.
const SEND_WAIT: Duration = Duration::from_secs(10);
/// Events being sent to one peer at once: more are lost on it.
const SENDING: usize = 64;
/// Events looked at from one peer in a second: more are dropped unread.
const FROM_ONE: usize = 200;
/// Events remembered as seen, at most.
const SEEN: usize = 100_000;

/// An event, as nodes send it.
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Signed {
    /// What it says, and a few bytes that make it like no other.
    #[prost(bytes = "vec", tag = "1")]
    said: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    fresh: Vec<u8>,
    /// Its author's key, Protobuf-encoded.
    #[prost(bytes = "vec", tag = "3")]
    key: Vec<u8>,
    #[prost(bytes = "vec", tag = "4")]
    signature: Vec<u8>,
}

fn signed_bytes(said: &[u8], fresh: &[u8]) -> Vec<u8> {
    // Hashed apart, so none of one passes for some of the other.
    [
        SIGNED_AS,
        blake3::hash(fresh).as_bytes(),
        blake3::hash(said).as_bytes(),
    ]
    .concat()
}

impl Signed {
    fn new(said: &[u8], author: &dyn Signer) -> Result<Self, String> {
        let fresh = rand::random::<[u8; 16]>().to_vec();
        Ok(Self {
            signature: author.sign(&signed_bytes(said, &fresh))?,
            said: said.to_vec(),
            fresh,
            key: author.public().encode_protobuf(),
        })
    }

    /// Its author, when it is signed as theirs.
    fn author(&self) -> Option<PeerId> {
        let key = PublicKey::try_decode_protobuf(&self.key).ok()?;
        key.verify(&signed_bytes(&self.said, &self.fresh), &self.signature)
            .then(|| key.to_peer_id())
    }

    /// What tells it from others: never its signature, which some keys
    /// have several of for the same words.
    fn id(&self) -> [u8; 32] {
        let mut all = blake3::Hasher::new();
        all.update(&signed_bytes(&self.said, &self.fresh));
        all.update(&self.key);
        *all.finalize().as_bytes()
    }

    /// What it says.
    #[must_use]
    pub fn said(&self) -> &[u8] {
        &self.said
    }
}

/// The events seen, and how many came from whom.
#[derive(Debug, Default)]
pub(super) struct Events {
    seen: HashMap<[u8; 32], Instant>,
    from: HashMap<PeerId, (Instant, usize)>,
    sending: HashMap<PeerId, Arc<Semaphore>>,
}

impl Events {
    /// Whether event `id` is new, noted as seen from now on.
    fn new_one(&mut self, id: [u8; 32], now: Instant) -> bool {
        let keep = Duration::from_millis(2 * crate::guard::MOST_AGE);
        if self.seen.len() >= SEEN {
            self.seen
                .retain(|_, at| now.saturating_duration_since(*at) < keep);
        }
        // Still full: none new is taken, rather than one twice.
        if self.seen.len() >= SEEN {
            return false;
        }
        self.seen
            .insert(id, now)
            .is_none_or(|at| now.saturating_duration_since(at) >= keep)
    }

    /// Whether one more from `peer` is looked at this second.
    fn room(&mut self, peer: PeerId, now: Instant) -> bool {
        let (since, count) = self.from.entry(peer).or_insert((now, 0));
        if now.saturating_duration_since(*since) >= Duration::from_secs(1) {
            (*since, *count) = (now, 0);
        }
        *count += 1;
        *count <= FROM_ONE
    }

    /// `peer` is gone.
    pub(super) fn left(&mut self, peer: &PeerId) {
        self.from.remove(peer);
        self.sending.remove(peer);
    }
}

impl Net {
    /// Says `said`, signed by `author`, to every peer connected and let
    /// in, each passing it on.
    ///
    /// # Errors
    ///
    /// When there is none, or the key does not sign.
    pub fn publish(&self, said: &[u8], author: &dyn Signer) -> Result<(), String> {
        let event = Signed::new(said, author)?;
        held(&self.inner.said).new_one(event.id(), Instant::now());
        if self.inner.send_on(&event, None) == 0 {
            return Err("no peer is connected".to_owned());
        }
        Ok(())
    }

    /// Says `said` to `peer` alone.
    ///
    /// # Errors
    ///
    /// When the key does not sign.
    pub fn tell(&self, peer: PeerId, said: &[u8], author: &dyn Signer) -> Result<(), String> {
        self.inner.send_event(peer, Signed::new(said, author)?);
        Ok(())
    }

    /// Passes `event`, heard from `from`, on to the others.
    pub fn pass_on(&self, event: &Signed, from: &PeerId) {
        self.inner.send_on(event, Some(from));
    }
}

impl Inner {
    fn send_on(self: &Arc<Self>, event: &Signed, from: Option<&PeerId>) -> usize {
        let peers: Vec<PeerId> = held(&self.peers)
            .iter()
            .filter(|(peer, all)| !all.links.is_empty() && Some(*peer) != from)
            .map(|(peer, _)| *peer)
            .filter(|peer| self.gate.lets_in(peer) && !self.gate.bars(peer))
            .collect();
        for peer in &peers {
            self.send_event(*peer, event.clone());
        }
        peers.len()
    }

    fn send_event(self: &Arc<Self>, peer: PeerId, event: Signed) {
        let Some(link) = self.linked(&peer) else {
            return;
        };
        let turns = Arc::clone(
            held(&self.said)
                .sending
                .entry(peer)
                .or_insert_with(|| Arc::new(Semaphore::new(SENDING))),
        );
        let Ok(turn) = turns.try_acquire_owned() else {
            return;
        };
        tokio::spawn(async move {
            let sent = async {
                let mut stream = opened(&link, EVENT).await?;
                wire::write(&mut stream, &event)
                    .await
                    .map_err(|err| err.to_string())
            };
            let _ = tokio::time::timeout(SEND_WAIT, sent).await;
            drop(turn);
        });
    }

    /// An event from `peer`, on `stream`: told when it is new and its
    /// author's.
    pub(super) async fn event_heard(&self, peer: PeerId, mut stream: Stream) {
        if !self.gate.lets_in(&peer) || self.gate.bars(&peer) {
            return;
        }
        if !held(&self.said).room(peer, Instant::now()) {
            return;
        }
        let most = crate::node::MOST_EVENT + 1024;
        let Ok(event) = wire::receive::<_, Signed>(&mut stream, most).await else {
            return;
        };
        let id = event.id();
        if held(&self.said).seen.contains_key(&id) {
            return;
        }
        // Signed first, then seen: one spoilt on the way must not keep the
        // true one out.
        let Some(author) = event.author() else {
            return;
        };
        if author == self.me || !held(&self.said).new_one(id, Instant::now()) {
            return;
        }
        let heard = Event::Heard {
            from: peer,
            author,
            event,
        };
        let _ = self.events.send(heard).await;
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;
    use crate::identity::Keypair;

    #[test]
    fn an_event_is_its_author_s_and_none_else_s() {
        let key = Keypair::generate_ed25519();
        let event = Signed::new(b"deploy", &key).unwrap();
        assert_eq!(event.author(), Some(key.public().to_peer_id()));
        for spoil in [
            |event: &mut Signed| event.said = b"destroy".to_vec(),
            |event: &mut Signed| event.fresh.push(0),
            |event: &mut Signed| event.signature[0] ^= 1,
            |event: &mut Signed| {
                event.key = Keypair::generate_ed25519().public().encode_protobuf();
            },
        ] {
            let mut other = event.clone();
            spoil(&mut other);
            assert_eq!(other.author(), None);
        }
        // Said twice, it is two events.
        assert_ne!(event.id(), Signed::new(b"deploy", &key).unwrap().id());
    }

    #[test]
    fn an_event_is_new_once_and_a_peer_says_only_so_many() {
        let mut events = Events::default();
        let now = Instant::now();
        assert!(events.new_one([1; 32], now));
        assert!(!events.new_one([1; 32], now));
        assert!(events.new_one([2; 32], now));
        let peer = Keypair::generate_ed25519().public().to_peer_id();
        let taken = (0..FROM_ONE * 2).filter(|_| events.room(peer, now)).count();
        assert_eq!(taken, FROM_ONE);
        assert!(events.room(peer, now + Duration::from_secs(1)));
    }
}
