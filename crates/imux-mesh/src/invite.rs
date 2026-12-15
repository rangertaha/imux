//! Invitations: two nodes made peers without either's ID copied by hand.
//!
//! `imux mesh invite NAME` asks the session's node for an invitation: a
//! throwaway key of its own (its seed in the code), let through the
//! node's allow list until it is used or [`MOST_MINUTES`] pass, and
//! allowed one request, `mesh.invited`, nothing else. The code says the
//! inviting node's peer ID, where it listens and the seed.
//!
//! `imux mesh accept CODE` on the other machine adds the inviting node
//! as a peer there (with the role given there), then connects to it as
//! the throwaway key and sends `mesh.invited`: its own peer ID and public
//! key, where it listens, and its signature, by its own key, over both
//! nodes' IDs and the throwaway key's. The inviting node checks that the
//! key is the ID's and the signature good, adds it as peer NAME with the
//! role the invitation gave, and forgets the invitation: it works once.
//!
//! A code grants nothing by itself: each side gives the other the role it
//! chose. It holds no node's key, only the throwaway one, worth one
//! `mesh.invited` for a few minutes. Keep it as a password until used.

use base64::Engine as _;
use libp2p::PeerId;
use libp2p::identity::{Keypair, PublicKey};
use serde_json::{Value, json};

/// How an invitation's code begins.
pub const CODE: &str = "imux-invite-1:";

/// The longest an invitation waits to be used.
pub const MOST_MINUTES: u64 = 60;

/// What an invitation's code says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    /// The inviting node's peer ID.
    pub from: PeerId,
    /// Where it listens.
    pub addrs: Vec<String>,
    /// The throwaway key's seed.
    pub seed: [u8; 32],
    /// What the inviting node calls itself: the name it is given at the
    /// other end, unless that end names it.
    pub name: String,
}

impl Code {
    /// The code as text.
    #[must_use]
    pub fn encode(&self) -> String {
        let body = json!({
            "from": self.from.to_string(),
            "addrs": self.addrs,
            "seed": base64::engine::general_purpose::STANDARD.encode(self.seed),
            "name": self.name,
        });
        format!(
            "{CODE}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body.to_string())
        )
    }

    /// The code in `text`.
    pub fn decode(text: &str) -> Result<Self, String> {
        let not = || "not an invitation's code (imux mesh invite prints one)".to_owned();
        let body = text.trim().strip_prefix(CODE).ok_or_else(not)?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| not())?;
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| not())?;
        let seed = base64::engine::general_purpose::STANDARD
            .decode(body["seed"].as_str().ok_or_else(not)?)
            .map_err(|_| not())?;
        Ok(Self {
            from: body["from"]
                .as_str()
                .and_then(|id| id.parse().ok())
                .ok_or_else(not)?,
            addrs: body["addrs"]
                .as_array()
                .ok_or_else(not)?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            seed: <[u8; 32]>::try_from(seed.as_slice()).map_err(|_| not())?,
            name: body["name"].as_str().unwrap_or("inviter").to_owned(),
        })
    }

    /// The throwaway key.
    pub fn key(&self) -> Result<Keypair, String> {
        throwaway(self.seed)
    }
}

/// The throwaway key of seed `seed`.
pub fn throwaway(mut seed: [u8; 32]) -> Result<Keypair, String> {
    Keypair::ed25519_from_bytes(&mut seed).map_err(|err| err.to_string())
}

/// What an invitation's acceptance signs under: never taken for an
/// enrollment's, nor the other way.
pub const INVITED: &str = "imux-invite-1";

/// What an enrollment signs under ([`crate::enroll`]).
pub const ENROLLED: &str = "imux-enroll-1";

/// What is signed, under `domain`: both nodes' IDs and the throwaway
/// key's.
fn signed(domain: &str, inviter: &PeerId, throwaway: &PeerId, joining: &PeerId) -> Vec<u8> {
    let mut message = domain.as_bytes().to_vec();
    message.extend_from_slice(&inviter.to_bytes());
    message.extend_from_slice(&throwaway.to_bytes());
    message.extend_from_slice(&joining.to_bytes());
    message
}

/// `mesh.invited`'s parameters: `key`'s node joining `inviter` by the
/// invitation of throwaway key `throwaway`, listening at `addrs`.
pub fn accepted(
    key: &Keypair,
    inviter: &PeerId,
    throwaway: &PeerId,
    addrs: &[String],
) -> Result<Value, String> {
    accepted_under(INVITED, key, inviter, throwaway, addrs)
}

/// [`accepted`], signed under `domain`.
pub fn accepted_under(
    domain: &str,
    key: &Keypair,
    inviter: &PeerId,
    throwaway: &PeerId,
    addrs: &[String],
) -> Result<Value, String> {
    let id = key.public().to_peer_id();
    let signature = key
        .sign(&signed(domain, inviter, throwaway, &id))
        .map_err(|err| err.to_string())?;
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(json!({
        "id": id.to_string(),
        "key": encode(&key.public().encode_protobuf()),
        "sig": encode(&signature),
        "addrs": addrs,
    }))
}

/// The joining node `params` (`mesh.invited`'s) says, checked: its key is
/// its ID's, and it signed both nodes' IDs and the throwaway key's.
pub fn check(params: &Value, inviter: &PeerId, throwaway: &PeerId) -> Result<PeerId, String> {
    check_under(INVITED, params, inviter, throwaway).map(|(id, _)| id)
}

/// [`check`], signed under `domain`; the joining node's key too.
pub fn check_under(
    domain: &str,
    params: &Value,
    inviter: &PeerId,
    throwaway: &PeerId,
) -> Result<(PeerId, PublicKey), String> {
    let bad = |what: &str| format!("mesh.invited: {what}");
    let decode = |field: &str| {
        params[field]
            .as_str()
            .and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok())
            .ok_or_else(|| bad(field))
    };
    let id: PeerId = params["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| bad("id"))?;
    let key = PublicKey::try_decode_protobuf(&decode("key")?).map_err(|_| bad("key"))?;
    if key.to_peer_id() != id {
        return Err(bad("the key is not the ID's"));
    }
    if !key.verify(&signed(domain, inviter, throwaway, &id), &decode("sig")?) {
        return Err(bad("the signature does not hold"));
    }
    Ok((id, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_says_where_and_who_and_an_acceptance_checks_out_once_signed() -> Result<(), String> {
        let inviter = Keypair::generate_ed25519().public().to_peer_id();
        let code = Code {
            from: inviter,
            addrs: vec!["/ip4/10.0.0.1/udp/4001/quic-v1".to_owned()],
            seed: [5; 32],
            name: "laptop".to_owned(),
        };
        let text = code.encode();
        assert!(text.starts_with(CODE), "{text}");
        assert_eq!(Code::decode(&text)?, code);
        assert!(Code::decode("imux-invite-1:nonsense").is_err());
        assert!(Code::decode("hello").is_err());

        let throwaway = code.key()?.public().to_peer_id();
        assert_eq!(
            throwaway,
            code.key()?.public().to_peer_id(),
            "the seed's key"
        );
        let joining = Keypair::generate_ed25519();
        let params = accepted(
            &joining,
            &inviter,
            &throwaway,
            &["/ip4/10.0.0.2/tcp/4001".to_owned()],
        )?;
        assert_eq!(
            check(&params, &inviter, &throwaway)?,
            joining.public().to_peer_id()
        );
        assert_eq!(params["addrs"][0], "/ip4/10.0.0.2/tcp/4001");

        // Signed for another invitation, or another node: refused.
        let other = Keypair::generate_ed25519().public().to_peer_id();
        assert!(check(&params, &other, &throwaway).is_err());
        assert!(check(&params, &inviter, &other).is_err());
        // Signed for an enrollment: no invitation's.
        let enrolled = accepted_under(ENROLLED, &joining, &inviter, &throwaway, &[])?;
        assert!(check(&enrolled, &inviter, &throwaway).is_err());
        assert!(check_under(ENROLLED, &enrolled, &inviter, &throwaway).is_ok());
        // An ID that is not the key's: refused.
        let mut forged = params.clone();
        forged["id"] = other.to_string().into();
        assert!(check(&forged, &inviter, &throwaway).is_err());
        Ok(())
    }
}
