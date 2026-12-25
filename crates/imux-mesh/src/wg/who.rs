//! Asking a node for its run key, before there is a tunnel to it. A
//! question is answered only when it was made from the node's ID, so a
//! scan of ports finds nothing. An ID is no secret, and nothing rests on
//! it but that quiet.
//!
//! A question is [`ASK`] bytes, never less than its answer: a node cannot
//! be made to send a third party more than was sent to it.

use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use prost::Message as _;

use super::vouch::{Vouch, Vouched};
use crate::identity::PeerId;

/// The bytes of a question.
pub const ASK: usize = 512;

/// How packets begin. WireGuard's are 1 to 4 and three zeros.
const ASKS: [u8; 4] = *b"iWh?";
const TELLS: [u8; 4] = *b"iWh!";
const FRESH: usize = 32;
const CODE: usize = 32;
const NONCE: usize = 24;
/// Where one that joins shows its vouch, in what is padding otherwise.
const SHOWN: usize = 4 + FRESH + CODE;

/// A question asked: what its answer is opened with.
#[derive(Debug, Clone)]
pub struct Asked {
    of: PeerId,
    fresh: [u8; FRESH],
}

/// A question to `node`, and what to read its answer with.
#[must_use]
pub fn ask(node: &PeerId) -> (Asked, Vec<u8>) {
    let fresh: [u8; FRESH] = rand::random();
    let mut packet = Vec::with_capacity(ASK);
    packet.extend_from_slice(&ASKS);
    packet.extend_from_slice(&fresh);
    packet.extend_from_slice(code(node, &fresh).as_bytes());
    packet.resize(ASK, 0);
    (Asked { of: *node, fresh }, packet)
}

/// [`ask`], by one that joins with a code: it shows the code's key's
/// `vouch`, so a node of a private network lets it in without that
/// network's key. Read only by those who know `node`'s ID.
#[must_use]
pub fn ask_to_join(node: &PeerId, vouch: &Vouch) -> (Asked, Vec<u8>) {
    let (asked, mut packet) = ask(node);
    let nonce: [u8; NONCE] = rand::random();
    let sealed = joining(node, &asked.fresh).encrypt(
        &XNonce::from(nonce),
        Payload {
            msg: &vouch.encode_to_vec(),
            aad: &ASKS,
        },
    );
    if let Ok(sealed) = sealed
        && let Ok(length) = u16::try_from(sealed.len())
    {
        let shown = [&length.to_be_bytes()[..], &nonce, &sealed].concat();
        if let Some(room) = packet.get_mut(SHOWN..SHOWN + shown.len()) {
            room.copy_from_slice(&shown);
        }
    }
    (asked, packet)
}

/// What the asker of `packet`, a question answered, showed to join.
#[must_use]
pub fn joiner(packet: &[u8], me: &PeerId) -> Option<Vouch> {
    let fresh = packet.strip_prefix(&ASKS)?.first_chunk::<FRESH>()?;
    let (length, rest) = packet.get(SHOWN..)?.split_first_chunk::<2>()?;
    let (nonce, rest) = rest.split_first_chunk::<NONCE>()?;
    let sealed = rest.get(..usize::from(u16::from_be_bytes(*length)))?;
    let plain = joining(me, fresh)
        .decrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: sealed,
                aad: &ASKS,
            },
        )
        .ok()?;
    Vouch::decode(plain.as_slice()).ok()
}

/// Whether `packet` is a question or an answer of this module's, and not
/// WireGuard's.
#[must_use]
pub fn is_ours(packet: &[u8]) -> bool {
    packet.starts_with(&ASKS) || packet.starts_with(&TELLS)
}

/// The answer of node `me` to `packet`: none when it is no question, or
/// one asked by someone who does not know the node's ID.
#[must_use]
pub fn answer(packet: &[u8], me: &PeerId, vouch: &Vouch) -> Option<Vec<u8>> {
    if packet.len() != ASK {
        return None;
    }
    let (fresh, rest) = packet.strip_prefix(&ASKS)?.split_first_chunk::<FRESH>()?;
    let theirs = rest.first_chunk::<CODE>()?;
    // blake3's hashes compare in constant time.
    if code(me, fresh) != *theirs {
        return None;
    }
    let nonce: [u8; NONCE] = rand::random();
    let sealed = cipher(me, fresh)
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &vouch.encode_to_vec(),
                aad: &TELLS,
            },
        )
        .ok()?;
    let answer = [&TELLS[..], &nonce, &sealed].concat();
    (answer.len() <= ASK).then_some(answer)
}

impl Asked {
    /// The node's run key, from its answer `packet`, at `now` (seconds
    /// since the Unix epoch).
    ///
    /// # Errors
    ///
    /// When it is no answer to this question, or its run key does not
    /// check out as the node's.
    pub fn told(&self, packet: &[u8], now: u64) -> Result<Vouched, String> {
        let no = || "no answer to this question".to_owned();
        let (nonce, sealed) = packet
            .strip_prefix(&TELLS)
            .and_then(|rest| rest.split_first_chunk::<NONCE>())
            .ok_or_else(no)?;
        let plain = cipher(&self.of, &self.fresh)
            .decrypt(
                &XNonce::from(*nonce),
                Payload {
                    msg: sealed,
                    aad: &TELLS,
                },
            )
            .map_err(|_| no())?;
        let vouched = Vouch::decode(plain.as_slice())
            .map_err(|err| err.to_string())?
            .check(now)?;
        if vouched.peer != self.of {
            return Err(format!("{} answered for {}", vouched.peer, self.of));
        }
        Ok(vouched)
    }
}

/// What shows a question was made from `node`'s ID.
fn code(node: &PeerId, fresh: &[u8; FRESH]) -> blake3::Hash {
    let key = blake3::derive_key("imux mesh 2026-12-25 who asks", &node.to_bytes());
    blake3::keyed_hash(&key, fresh)
}

/// What one that joins seals its vouch with.
fn joining(node: &PeerId, fresh: &[u8; FRESH]) -> XChaCha20Poly1305 {
    let made = [fresh.as_slice(), &node.to_bytes()].concat();
    let key = blake3::derive_key("imux mesh 2026-12-25 who joins", &made);
    XChaCha20Poly1305::new(&key.into())
}

/// What an answer is sealed with: its key from the ID and the question.
fn cipher(node: &PeerId, fresh: &[u8; FRESH]) -> XChaCha20Poly1305 {
    let made = [fresh.as_slice(), &node.to_bytes()].concat();
    let key = blake3::derive_key("imux mesh 2026-12-25 who tells", &made);
    XChaCha20Poly1305::new(&key.into())
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::super::vouch::RunKey;
    use super::*;
    use crate::identity::Keypair;

    const NOW: u64 = 1_800_000_000;

    fn node(identity: &Keypair) -> (PeerId, RunKey, Vouch) {
        let run = RunKey::generate();
        let vouch = Vouch::sign(&run, identity, NOW).unwrap();
        (identity.public().to_peer_id(), run, vouch)
    }

    #[test]
    fn a_node_asked_by_its_id_tells_its_run_key() {
        for identity in [Keypair::generate_ed25519(), Keypair::generate_ecdsa()] {
            let (id, run, vouch) = node(&identity);
            let (asked, question) = ask(&id);
            assert_eq!(question.len(), ASK);
            let told = answer(&question, &id, &vouch).unwrap();
            assert!(told.len() <= question.len(), "{}", told.len());
            assert!(is_ours(&question) && is_ours(&told));
            assert_eq!(asked.told(&told, NOW).unwrap().run, run.public());
        }
    }

    #[test]
    fn a_question_without_the_id_gets_silence() {
        let (id, _, vouch) = node(&Keypair::generate_ed25519());
        let other = Keypair::generate_ed25519().public().to_peer_id();
        let (_, wrong) = ask(&other);
        assert_eq!(answer(&wrong, &id, &vouch), None);
        let (_, right) = ask(&id);
        assert_eq!(answer(&right[..ASK - 1], &id, &vouch), None, "short");
        assert_eq!(answer(&[&right[..], &[0]].concat(), &id, &vouch), None);
        assert_eq!(answer(&[], &id, &vouch), None);
        assert_eq!(answer(&[0; ASK], &id, &vouch), None);
        for at in 0..ASKS.len() + FRESH + CODE {
            let mut changed = right.clone();
            changed[at] ^= 1;
            assert_eq!(answer(&changed, &id, &vouch), None, "byte {at}");
        }
    }

    #[test]
    fn an_answer_is_for_one_question_from_one_node() {
        let (id, _, vouch) = node(&Keypair::generate_ed25519());
        let (asked, question) = ask(&id);
        let told = answer(&question, &id, &vouch).unwrap();
        let (again, _) = ask(&id);
        assert!(again.told(&told, NOW).is_err(), "another question's");
        for at in 0..told.len() {
            let mut changed = told.clone();
            changed[at] ^= 1;
            assert!(asked.told(&changed, NOW).is_err(), "byte {at}");
            assert!(asked.told(&told[..at], NOW).is_err(), "cut at {at}");
        }
        // One that knows the ID answers in the node's place: its own word
        // is not the node's.
        let (_, _, theirs) = node(&Keypair::generate_ed25519());
        let posed = answer(&question, &id, &theirs).unwrap();
        assert!(
            asked
                .told(&posed, NOW)
                .unwrap_err()
                .contains("answered for")
        );
        // And the node's own word, a day old.
        assert!(asked.told(&told, NOW + 2 * 24 * 60 * 60).is_err());
    }
}
