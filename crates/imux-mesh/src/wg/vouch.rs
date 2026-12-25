//! The key a node's traffic is encrypted with, and its identity key's
//! word that it is the node's.

use std::fmt;

use gotatun_crypto::x25519;
use prost::Message as _;
use zeroize::Zeroizing;

use crate::cert::Signer;
use crate::identity::{PeerId, PublicKey};

/// How long a node vouches for its run key, in seconds: a day, renewed
/// with a third of it left.
pub const LASTS_S: u64 = 24 * 60 * 60;

/// How far apart two nodes' clocks may be, in seconds.
pub const SKEW_S: u64 = 300;

/// What is signed begins with this, so the signature is good for nothing
/// else the key signs: no Protobuf message begins with these two bytes
/// (they are a field of a wire type there is none of).
const SIGNED_AS: &[u8] = b"\xffimux mesh run key 1\0";

/// A node's WireGuard key: made at each start, held in memory only.
#[derive(Clone)]
pub struct RunKey(x25519::StaticSecret);

impl RunKey {
    /// A new one.
    #[must_use]
    pub fn generate() -> Self {
        let bytes: Zeroizing<[u8; 32]> = Zeroizing::new(rand::random());
        Self(x25519::StaticSecret::from(*bytes))
    }

    /// Its secret half, for the tunnels.
    #[must_use]
    pub const fn secret(&self) -> &x25519::StaticSecret {
        &self.0
    }

    /// Its public half.
    #[must_use]
    pub fn public(&self) -> [u8; 32] {
        x25519::PublicKey::from(&self.0).to_bytes()
    }
}

impl fmt::Debug for RunKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RunKey(..)")
    }
}

/// What a [`Vouch`] says.
#[derive(Clone, PartialEq, Eq, prost::Message)]
struct Said {
    /// The run key's public half.
    #[prost(bytes = "vec", tag = "1")]
    run: Vec<u8>,
    /// Holds from, in seconds since the Unix epoch.
    #[prost(uint64, tag = "2")]
    from: u64,
    /// Holds until.
    #[prost(uint64, tag = "3")]
    until: u64,
}

/// An identity key's word that a run key is its node's.
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Vouch {
    /// [`Said`], encoded: the bytes signed, after [`SIGNED_AS`].
    #[prost(bytes = "vec", tag = "1")]
    said: Vec<u8>,
    /// The identity key, Protobuf-encoded: a P-256 one's peer ID is only
    /// its hash.
    #[prost(bytes = "vec", tag = "2")]
    key: Vec<u8>,
    /// Its signature.
    #[prost(bytes = "vec", tag = "3")]
    signature: Vec<u8>,
}

/// A [`Vouch`] that checked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vouched {
    /// The node.
    pub peer: PeerId,
    /// Its run key's public half.
    pub run: [u8; 32],
    /// Until when, in seconds since the Unix epoch.
    pub until: u64,
}

impl Vouch {
    /// `identity`'s word for `run`, for a day from `now` (seconds since
    /// the Unix epoch).
    ///
    /// # Errors
    ///
    /// When it cannot sign: a token taken out, or not touched.
    pub fn sign(run: &RunKey, identity: &dyn Signer, now: u64) -> Result<Self, String> {
        let said = Said {
            run: run.public().to_vec(),
            // A peer whose clock is behind takes it too.
            from: now.saturating_sub(SKEW_S),
            until: now.saturating_add(LASTS_S),
        }
        .encode_to_vec();
        let signature = identity.sign(&signed(&said))?;
        Ok(Self {
            said,
            key: identity.public().encode_protobuf(),
            signature,
        })
    }

    /// Whose it says it is, nothing checked.
    #[must_use]
    pub fn claims(&self) -> Option<PeerId> {
        let key = PublicKey::try_decode_protobuf(&self.key).ok()?;
        Some(key.to_peer_id())
    }

    /// Whose run key it is, at `now`: the signature, its time, and that it
    /// is for no longer than a node ever vouches.
    ///
    /// # Errors
    ///
    /// When any of it does not hold.
    pub fn check(&self, now: u64) -> Result<Vouched, String> {
        let key = PublicKey::try_decode_protobuf(&self.key).map_err(|err| err.to_string())?;
        if !key.verify(&signed(&self.said), &self.signature) {
            return Err("a run key its node did not sign".to_owned());
        }
        let said = Said::decode(self.said.as_slice()).map_err(|err| err.to_string())?;
        let run = <[u8; 32]>::try_from(said.run.as_slice())
            .map_err(|_| "a run key of the wrong length".to_owned())?;
        if said.until.saturating_sub(said.from) > LASTS_S + SKEW_S {
            return Err("a run key vouched for too long".to_owned());
        }
        if now < said.from || now > said.until {
            return Err("a run key not vouched for now (check both clocks)".to_owned());
        }
        Ok(Vouched {
            peer: key.to_peer_id(),
            run,
            until: said.until,
        })
    }

    /// Whether to renew it at `now`: a third of its day is left, or less.
    #[must_use]
    pub fn due(&self, now: u64) -> bool {
        Said::decode(self.said.as_slice())
            .map_or(true, |said| said.until.saturating_sub(now) <= LASTS_S / 3)
    }
}

fn signed(said: &[u8]) -> Vec<u8> {
    [SIGNED_AS, said].concat()
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;
    use crate::cert::Body;
    use crate::identity::Keypair;

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn a_run_key_is_vouched_for_a_day() {
        for identity in [Keypair::generate_ed25519(), Keypair::generate_ecdsa()] {
            let run = RunKey::generate();
            let vouch = Vouch::sign(&run, &identity, NOW).unwrap();
            let vouched = vouch.check(NOW).unwrap();
            assert_eq!(vouched.peer, identity.public().to_peer_id());
            assert_eq!(vouched.run, run.public());
            assert!(vouch.check(NOW - SKEW_S).is_ok());
            assert!(vouch.check(NOW - SKEW_S - 1).is_err());
            assert!(vouch.check(NOW + LASTS_S).is_ok());
            assert!(vouch.check(NOW + LASTS_S + 1).is_err());
            assert!(!vouch.due(NOW + LASTS_S / 2));
            assert!(vouch.due(NOW + LASTS_S * 2 / 3));
        }
    }

    #[test]
    fn a_vouch_changed_or_made_for_long_is_refused() {
        let (one, two) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let vouch = Vouch::sign(&RunKey::generate(), &one, NOW).unwrap();
        let other = Vouch::sign(&RunKey::generate(), &one, NOW).unwrap();

        let mut changed = vouch.clone();
        changed.said.clone_from(&other.said);
        assert!(changed.check(NOW).is_err(), "another run key");
        let mut changed = vouch;
        changed.key = Keypair::public(&two).encode_protobuf();
        assert!(changed.check(NOW).is_err(), "another node");

        let said = Said {
            run: vec![7; 32],
            from: NOW,
            until: NOW + 10 * LASTS_S,
        }
        .encode_to_vec();
        let long = Vouch {
            signature: Keypair::sign(&one, &signed(&said)),
            key: Keypair::public(&one).encode_protobuf(),
            said: said.clone(),
        };
        assert!(long.check(NOW).unwrap_err().contains("too long"));
        // Signed as anything else, it is no vouch.
        let bare = Vouch {
            signature: Keypair::sign(&one, &said),
            ..long
        };
        assert!(bare.check(NOW).is_err());
    }

    /// Nor is a vouch anything else the key signs: what is signed reads
    /// as no certificate.
    #[test]
    fn what_is_signed_is_no_certificate() {
        assert!(Body::decode(signed(&[]).as_slice()).is_err());
        assert!(Body::decode(signed(&[0; 64]).as_slice()).is_err());
    }

    #[test]
    fn a_run_key_is_never_shown() {
        assert_eq!(format!("{:?}", RunKey::generate()), "RunKey(..)");
    }
}
