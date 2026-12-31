//! Events among the nodes: each signed by its author, and passed on once
//! by every node that takes it to the peers it is connected to and lets
//! in. A flood: right for hundreds of nodes around a few hubs.
//!
//! Whether an event is taken is the node's to say ([`Event::Heard`], then
//! [`Net::pass_on`]); here it is only shown to be its author's, and new.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;

use super::{EVENT, Event, Inner, Net, opened};
use crate::cert::Signer;
use crate::identity::{PeerId, PublicKey};
use crate::stream::Stream;
use crate::wg::held;
use crate::wg::link::Link;
use crate::wire::{self, Response};

/// Whether an event was taken is said in less than this.
const MOST_ANSWER: usize = 64;
/// What a signature is over, after this.
const SIGNED_AS: &[u8] = b"imux mesh 2026-12-25 event\0";
/// How long an event may take to be sent to one peer.
const SEND_WAIT: Duration = Duration::from_secs(10);
/// Events being sent to one peer at once: more are lost on it.
const SENDING: usize = 64;
/// Events looked at from one peer in a second, whoever's they are: more
/// are dropped unread.
const FROM_ONE: usize = 1000;
/// And taken from one author, so one that says much leaves the others who
/// are heard through the same hub theirs.
const BY_ONE: usize = 200;
/// And from one peer by authors not known here. Such may be the CA's
/// revocations, which whoever holds them may pass on.
const BY_STRANGERS: usize = 5;
/// Events remembered as seen, at most: authors known here alone fill it.
const SEEN: usize = 1_000_000;
/// How long until an event a peer has to have is said to it again.
const TELL_AGAIN: Duration = Duration::from_secs(5);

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

/// How many events came from each, in the second that began then. Kept past
/// a peer's leaving: coming back gives it no more.
#[derive(Debug, Default)]
struct Counts(HashMap<PeerId, (Instant, usize)>);

impl Counts {
    /// Whether one more from `peer` is within `most` this second.
    fn room(&mut self, peer: PeerId, most: usize, now: Instant) -> bool {
        let over = |since: Instant| now.saturating_duration_since(since) >= Duration::from_secs(1);
        if !self.0.contains_key(&peer) {
            self.0.retain(|_, (since, _)| !over(*since));
        }
        let (since, count) = self.0.entry(peer).or_insert((now, 0));
        if over(*since) {
            (*since, *count) = (now, 0);
        }
        *count += 1;
        *count <= most
    }
}

/// The events seen, and how many came from whom.
#[derive(Debug, Default)]
pub(super) struct Events {
    seen: HashMap<[u8; 32], Instant>,
    from: Counts,
    by: Counts,
    strangers: Counts,
    sending: HashMap<PeerId, Sending>,
}

/// What is being sent to one peer.
#[derive(Debug)]
struct Sending {
    /// One for each event on its way: [`SENDING`] at once.
    turns: Arc<Semaphore>,
    /// Events that wait for the peer to be called, in order; and those
    /// that came since, until all of them are said.
    waiting: Option<VecDeque<Signed>>,
}

impl Default for Sending {
    fn default() -> Self {
        Self {
            turns: Arc::new(Semaphore::new(SENDING)),
            waiting: None,
        }
    }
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

    /// `peer` is gone.
    pub(super) fn left(&mut self, peer: &PeerId) {
        if self
            .sending
            .get(peer)
            .is_some_and(|sending| sending.waiting.is_none())
        {
            self.sending.remove(peer);
        }
    }
}

impl Net {
    /// Says `said`, signed by `author`, to every peer connected and let
    /// in, each passing it on: the event, for [`Net::say_to`], and how
    /// many it goes to.
    ///
    /// # Errors
    ///
    /// When the key does not sign.
    pub fn publish(&self, said: &[u8], author: &dyn Signer) -> Result<(Signed, usize), String> {
        let event = Signed::new(said, author)?;
        held(&self.inner.said).new_one(event.id(), Instant::now());
        let to = self.inner.send_on(&event, None);
        Ok((event, to))
    }

    /// Says `event` to `peer`, called when it is not connected: lost when
    /// it does not answer.
    pub fn say_to(&self, peer: PeerId, event: Signed) {
        self.inner.send_event(peer, event);
    }

    /// Says `said` to `peer` alone, again and again until it has it or is
    /// gone.
    ///
    /// # Errors
    ///
    /// When the key does not sign.
    pub fn tell(&self, peer: PeerId, said: &[u8], author: &dyn Signer) -> Result<(), String> {
        let event = Signed::new(said, author)?;
        let Some(link) = self.inner.linked(&peer) else {
            return Ok(());
        };
        tokio::spawn(async move {
            loop {
                let said = tokio::time::timeout(SEND_WAIT, say(&link, &event)).await;
                if matches!(said, Ok(Ok(true))) {
                    return;
                }
                tokio::select! {
                    _ = link.closed() => return,
                    () = tokio::time::sleep(TELL_AGAIN) => {}
                }
            }
        });
        Ok(())
    }

    /// Passes `event`, heard from `from`, on to the others.
    pub fn pass_on(&self, event: &Signed, from: &PeerId) {
        self.inner.send_on(event, Some(from));
    }
}

/// Says `event` on `link`: whether the peer there has it now.
async fn say(link: &Link, event: &Signed) -> Result<bool, String> {
    let mut stream = opened(link, EVENT).await?;
    wire::write(&mut stream, event)
        .await
        .map_err(|err| err.to_string())?;
    // An end with no answer: it was not looked at.
    let answer = wire::receive::<_, Response>(&mut stream, MOST_ANSWER).await;
    Ok(answer.is_ok_and(|answer| answer.ok))
}

impl Inner {
    /// Whether events of `author`'s may be the node's to take: a peer it
    /// knows.
    fn knows(&self, author: &PeerId) -> bool {
        if self.gate.certified() {
            self.gate.lets_in(author)
        } else {
            self.allows(author)
        }
    }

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
        let link = self.linked(&peer);
        let mut said = held(&self.said);
        let sending = said.sending.entry(peer).or_default();
        if let Some(waiting) = &mut sending.waiting {
            if waiting.len() < SENDING {
                waiting.push_back(event);
            }
            return;
        }
        let Some(link) = link else {
            sending.waiting = Some(VecDeque::from([event]));
            drop(said);
            let inner = Arc::clone(self);
            tokio::spawn(async move {
                tokio::select! {
                    () = inner.send_waiting(peer) => {}
                    () = inner.ended.cancelled() => {}
                }
            });
            return;
        };
        let turn = Arc::clone(&sending.turns).try_acquire_owned();
        drop(said);
        let Ok(turn) = turn else {
            return;
        };
        tokio::spawn(async move {
            let _ = tokio::time::timeout(SEND_WAIT, say(&link, &event)).await;
            drop(turn);
        });
    }

    /// Calls `peer` once for all the events that wait for it, then says
    /// them one after another; lost when it does not answer.
    async fn send_waiting(self: &Arc<Self>, peer: PeerId) {
        let link = tokio::time::timeout(SEND_WAIT, self.reach_key(peer)).await;
        loop {
            let next = {
                let mut said = held(&self.said);
                let Some(sending) = said.sending.get_mut(&peer) else {
                    return;
                };
                let next = sending.waiting.as_mut().and_then(VecDeque::pop_front);
                if next.is_none() || !matches!(link, Ok(Ok(_))) {
                    sending.waiting = None;
                    return;
                }
                next
            };
            if let (Some(event), Ok(Ok(link))) = (next, &link) {
                let _ = tokio::time::timeout(SEND_WAIT, say(link, &event)).await;
            }
        }
    }

    /// An event from `peer`, on `stream`: told when it is new and its
    /// author's.
    pub(super) async fn event_heard(&self, peer: PeerId, mut stream: Stream) {
        if !self.gate.lets_in(&peer) || self.gate.bars(&peer) {
            return;
        }
        let now = Instant::now();
        if !held(&self.said).from.room(peer, FROM_ONE, now) {
            return;
        }
        let most = crate::node::MOST_EVENT + 1024;
        let Ok(event) = wire::receive::<_, Signed>(&mut stream, most).await else {
            return;
        };
        let id = event.id();
        let had = Response {
            ok: true,
            result: String::new(),
        };
        if held(&self.said).seen.contains_key(&id) {
            let _ = wire::write(&mut stream, &had).await;
            return;
        }
        // Signed first, then seen: one spoilt on the way must not keep the
        // true one out.
        let Some(author) = event.author() else {
            return;
        };
        if author == self.me {
            return;
        }
        // One of an author not known here is not remembered, or anyone
        // could fill the memory: the node says no to it, or finds nothing
        // new in it the second time.
        let taken = if self.knows(&author) {
            let mut said = held(&self.said);
            said.by.room(author, BY_ONE, now) && said.new_one(id, now)
        } else {
            held(&self.said).strangers.room(peer, BY_STRANGERS, now)
        };
        if !taken {
            return;
        }
        let heard = Event::Heard {
            from: peer,
            author,
            event,
        };
        if self.events.send(heard).await.is_ok() {
            let _ = wire::write(&mut stream, &had).await;
        }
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
        let mut room = |now| events.from.room(peer, FROM_ONE, now);
        assert_eq!((0..FROM_ONE * 2).filter(|_| room(now)).count(), FROM_ONE);
        assert!(room(now + Duration::from_secs(1)));
        // Gone and back, it has no more.
        assert!(events.by.room(peer, 1, now));
        events.left(&peer);
        assert!(!events.by.room(peer, 1, now));
    }
}
