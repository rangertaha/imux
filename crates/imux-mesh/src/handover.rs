//! Handovers: a node's key changed without its peers losing it.
//!
//! `imux mesh key rotate` makes the node a new key and a handover: both
//! keys' public halves, when, and each key's signature over both IDs and
//! the time. The new key is put in place at once (as `key import` puts
//! one, sealed to the `YubiKey` when one is set up); the running node goes
//! on with the old one and gives the handover to each peer, now and as
//! each connects, until it is restarted and runs the new key.
//!
//! A peer takes a handover only from the old key itself (it is connected
//! as that key) and only while it knows it by that ID: it keeps it with
//! its revocations (the trust record) and from then on knows the peer
//! by the new ID, under the same name, with all it was let do, nothing
//! more. The old ID is let in beside it for [`GRACE_S`] or until the new
//! one connects, whichever is first.
//!
//! A revoked key hands nothing over, and revoking a key revokes every key
//! it handed over to: a stolen key cannot move itself out of reach.

use base64::Engine as _;
use libp2p::PeerId;
use libp2p::identity::{Keypair, PublicKey};
use serde_json::{Value, json};

/// How a handover begins.
pub const CODE: &str = "imux-handover-1:";

/// How long a peer lets the old ID in beside the new one: the node
/// runs the old key until it is restarted.
pub const GRACE_S: u64 = 7 * 24 * 3600;

/// A handover, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handover {
    /// The key handed over from.
    pub old: PeerId,
    /// The key handed over to.
    pub new: PeerId,
    /// When it was made (seconds since the epoch).
    pub at_s: u64,
}

/// How far ahead of this machine's clock a handover may be dated: two
/// machines' clocks apart. One later is refused, else its old key's
/// grace would last as long as it says.
pub const MOST_AHEAD_S: u64 = 300;

/// How long a peer's key, once handed over to, waits before it may be
/// handed over again: each handover is kept for good, so a peer may not
/// add them without end.
pub const BETWEEN_S: u64 = 24 * 3600;

impl Handover {
    /// Whether the old ID is still let in beside the new one at `now_s`.
    #[must_use]
    pub fn lasting(&self, now_s: u64) -> bool {
        now_s < self.at_s.saturating_add(GRACE_S)
    }

    /// Whether it is dated later than `now_s` allows ([`MOST_AHEAD_S`]).
    #[must_use]
    pub fn ahead(&self, now_s: u64) -> bool {
        self.at_s > now_s.saturating_add(MOST_AHEAD_S)
    }
}

/// What each key signs.
fn signed(old: &PeerId, new: &PeerId, at_s: u64) -> Vec<u8> {
    format!("imux mesh handover 1\n{old}\n{new}\n{at_s}\n").into_bytes()
}

/// A handover from `old` to `new`, made at `at_s`, as text.
pub fn make(old: &Keypair, new: &Keypair, at_s: u64) -> Result<String, String> {
    let (old_id, new_id) = (old.public().to_peer_id(), new.public().to_peer_id());
    if old_id == new_id {
        return Err("a key is not handed over to itself".to_owned());
    }
    let message = signed(&old_id, &new_id, at_s);
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let sign = |key: &Keypair| key.sign(&message).map_err(|err| err.to_string());
    let body = json!({
        "old": b64(&old.public().encode_protobuf()),
        "new": b64(&new.public().encode_protobuf()),
        "at": at_s,
        "old_sig": b64(&sign(old)?),
        "new_sig": b64(&sign(new)?),
    });
    Ok(format!(
        "{CODE}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body.to_string())
    ))
}

/// Handover `text` checked: both keys' signatures good, two keys.
pub fn check(text: &str) -> Result<Handover, String> {
    let body = text
        .trim()
        .strip_prefix(CODE)
        .ok_or("not a handover (imux mesh key rotate's)")?;
    let body: Value = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(body)
        .map_err(|err| format!("a handover: {err}"))
        .and_then(|bytes| {
            serde_json::from_slice(&bytes).map_err(|err| format!("a handover: {err}"))
        })?;
    let bytes = |key: &str| {
        body[key]
            .as_str()
            .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok())
            .ok_or_else(|| format!("a handover: no {key}"))
    };
    let key = |name: &str| {
        PublicKey::try_decode_protobuf(&bytes(name)?)
            .map_err(|err| format!("a handover's {name} key: {err}"))
    };
    let (old, new) = (key("old")?, key("new")?);
    let at_s = body["at"].as_u64().ok_or("a handover: no time")?;
    let (old_id, new_id) = (old.to_peer_id(), new.to_peer_id());
    if old_id == new_id {
        return Err("a handover to the same key".to_owned());
    }
    let message = signed(&old_id, &new_id, at_s);
    if !old.verify(&message, &bytes("old_sig")?) {
        return Err("a handover: the old key's signature is wrong".to_owned());
    }
    if !new.verify(&message, &bytes("new_sig")?) {
        return Err("a handover: the new key's signature is wrong".to_owned());
    }
    Ok(Handover {
        old: old_id,
        new: new_id,
        at_s,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handover_checks_out_only_signed_by_both_keys() -> Result<(), String> {
        let (old, new) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let text = make(&old, &new, 1000)?;
        let taken = check(&text)?;
        assert_eq!(taken.old, old.public().to_peer_id());
        assert_eq!(taken.new, new.public().to_peer_id());
        assert!(taken.lasting(1000 + GRACE_S - 1));
        assert!(!taken.lasting(1000 + GRACE_S));
        assert!(!taken.ahead(1000 - MOST_AHEAD_S));
        assert!(taken.ahead(1000 - MOST_AHEAD_S - 1));
        // Its time changed: neither signature holds.
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let mut body: Value =
            serde_json::from_slice(&b64.decode(&text[CODE.len()..]).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        body["at"] = json!(2000);
        let forged = format!("{CODE}{}", b64.encode(body.to_string()));
        assert!(check(&forged).is_err());
        // Another new key put in, signed by itself but not by the old.
        let thief = Keypair::generate_ed25519();
        let theirs = make(&thief, &new, 1000)?;
        let mut swapped: Value = serde_json::from_slice(
            &b64.decode(&theirs[CODE.len()..])
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        swapped["old"] = Value::String(
            base64::engine::general_purpose::STANDARD.encode(old.public().encode_protobuf()),
        );
        let swapped = format!("{CODE}{}", b64.encode(swapped.to_string()));
        assert!(check(&swapped).is_err_and(|err| err.contains("old key")));
        assert!(make(&old, &old, 1).is_err());
        assert!(check("imux-invite-1:abc").is_err());
        Ok(())
    }
}
