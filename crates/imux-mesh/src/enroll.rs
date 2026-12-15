//! Enrollment: a server joins a fleet CA's mesh by a one-time code, and
//! keeps its certificate renewed without anyone touching a key
//! (`docs/pki.md`, enrollment).
//!
//! The issuing node is a session's mesh node whose `[ca] issue` names an
//! issuing CA's folder (`ca init`'s: `ca.key`, `ca.cert`). `imux mesh ca
//! enroll NAME` asks it for codes: each holds the issuer's peer ID, where
//! it listens, the root's key, and a throwaway key's seed, let through for
//! one `mesh.enroll` within the hours given (one unless said, 24 at most).
//! The issuer keeps what the certificate is to hold: the name, tags and
//! role given there; the code holds none of it, so a code read on the way
//! grants nothing more than its one use.
//!
//! `imux mesh enroll CODE` on the server connects as the throwaway key and
//! sends its own peer ID and key, signed by that key over both IDs and the
//! throwaway key's ([`crate::invite::ENROLLED`]): the issuer signs a node
//! certificate for it and answers with the chain, which the server joins
//! the network with (`mesh.join`: the root, the chain, the issuer).
//!
//! Renewal (`mesh.renew`): a node whose chain this issuer signed presents
//! it while it still holds; the issuer signs the same certificate again,
//! name, tags and role unchanged, with new dates only.

use std::path::Path;

use base64::Engine as _;
use libp2p::PeerId;
use libp2p::identity::PublicKey;
use serde_json::{Value, json};

use crate::cert::{self, Cert, Kind};

/// How a code begins.
pub const CODE: &str = "imux-enroll-1:";

/// How long a code works unless said, and at most.
pub const HOURS: u64 = 1;
/// The longest a code works.
pub const MOST_HOURS: u64 = 24;

/// How long a node's certificate lasts.
pub const DAYS: u64 = 90;

/// An issuing CA's name in its certificate (`ca init --issuing`): a chain
/// any of them signed is renewed by another (one replaced by the next
/// each month), never one the fleet's own CA signed by hand.
pub const ISSUING: &str = "issuing";

/// What a code says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    /// The issuing node's peer ID.
    pub from: PeerId,
    /// Where it listens.
    pub addrs: Vec<String>,
    /// The root's key, as text: what the server's `[ca] root` becomes.
    pub root: String,
    /// The throwaway key's seed.
    pub seed: [u8; 32],
}

impl Code {
    /// The code as text.
    #[must_use]
    pub fn encode(&self) -> String {
        let body = json!({
            "from": self.from.to_string(),
            "addrs": self.addrs,
            "root": self.root,
            "seed": base64::engine::general_purpose::STANDARD.encode(self.seed),
        });
        format!(
            "{CODE}{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(body.to_string())
        )
    }

    /// The code in `text`.
    pub fn decode(text: &str) -> Result<Self, String> {
        let not = || "not an enrollment code (imux mesh ca enroll prints them)".to_owned();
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
            root: body["root"].as_str().ok_or_else(not)?.to_owned(),
            seed: <[u8; 32]>::try_from(seed.as_slice()).map_err(|_| not())?,
        })
    }
}

/// What an enrollment's certificate holds, as the issuer was told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The node's name.
    pub name: String,
    /// Its tags.
    pub tags: Vec<String>,
    /// Its role.
    pub role: String,
}

/// The issuing CA in folder `dir`: its key and its certificate's text.
fn issuing(dir: &Path) -> Result<(libp2p::identity::Keypair, String), String> {
    // The issuing CA's own: one made here would not be the key its
    // certificate names.
    let key = crate::config::existing_key(&dir.join("ca.key"))?;
    let cert = std::fs::read_to_string(dir.join("ca.cert"))
        .map_err(|err| format!("{}: {err}", dir.join("ca.cert").display()))?;
    Ok((key, cert.trim().to_owned()))
}

/// A node certificate for `key` as `grant` says, signed by the issuing CA
/// in `dir` at `now`: its chain, the CA's certificate after it.
pub fn issue(dir: &Path, grant: &Grant, key: &PublicKey, now: u64) -> Result<String, String> {
    let (ca, ca_cert) = issuing(dir)?;
    let mut body = cert::body(Kind::Node, &grant.name, key, &grant.role, now, DAYS);
    body.tags.clone_from(&grant.tags);
    Ok(format!("{}\n{ca_cert}", Cert::sign(&body, &ca)?.to_text()))
}

/// `peer`'s chain `text` signed again by the issuing CA in `dir`, at
/// `now`: when it holds up to `root` for that peer (none of it
/// `revoked`) and an issuing CA signed its node certificate (this one,
/// or another under the root), the same name, tags and role (sessions,
/// programs, topics) for as long as before, from now. Nothing else
/// changes.
pub fn renew(
    dir: &Path,
    root: &PublicKey,
    peer: &PeerId,
    text: &str,
    now: u64,
    revoked: &dyn Fn(&[u8], &PeerId) -> bool,
) -> Result<String, String> {
    let (ca, ca_cert) = issuing(dir)?;
    let chain = cert::chain_from_text(text)?;
    cert::check(&chain, root, peer, now, revoked)
        .map_err(|err| format!("mesh.renew: the chain: {err}"))?;
    let old = chain.first().ok_or("mesh.renew: an empty chain")?.body()?;
    let signer = chain
        .get(1)
        .ok_or("mesh.renew: no CA in the chain")?
        .body()?;
    if old.kind != Kind::Node as i32 {
        return Err("mesh.renew: a node's certificate only".to_owned());
    }
    if signer.key != ca.public().encode_protobuf() && signer.name != ISSUING {
        return Err("mesh.renew: not a chain an issuing CA signed".to_owned());
    }
    let key = PublicKey::try_decode_protobuf(&old.key).map_err(|err| err.to_string())?;
    let days = old.not_after.saturating_sub(old.not_before) / 86_400;
    let mut body = cert::body(Kind::Node, &old.name, &key, &old.role, now, days.max(1));
    body.tags = old.tags;
    body.sessions = old.sessions;
    body.open = old.open;
    body.publish = old.publish;
    Ok(format!("{}\n{ca_cert}", Cert::sign(&body, &ca)?.to_text()))
}

/// Whether chain `chain` is due for renewal at `now`: a third of its
/// node certificate's time or less left.
#[must_use]
pub fn due(chain: &[Cert], now: u64) -> bool {
    chain
        .first()
        .and_then(|cert| cert.body().ok())
        .is_some_and(|body| {
            let whole = body.not_after.saturating_sub(body.not_before);
            body.not_after.saturating_sub(now) <= whole / 3
        })
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use libp2p::identity::Keypair;

    /// A CA named `name` in a folder of its own, under `root`.
    fn ca_named(root: &Keypair, name: &str, now: u64) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "imux-enroll-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let key = crate::config::key_of_kind(&dir.join("ca.key"), true).unwrap();
        let body = cert::body(Kind::Ca, name, &key.public(), "admin", now, 30);
        std::fs::write(
            dir.join("ca.cert"),
            Cert::sign(&body, root).unwrap().to_text(),
        )
        .unwrap();
        dir
    }

    #[test]
    fn a_code_says_where_and_whose_root() {
        let code = Code {
            from: Keypair::generate_ed25519().public().to_peer_id(),
            addrs: vec!["/ip4/10.0.0.1/udp/4001/quic-v1".to_owned()],
            root: "ecdsa:AAAA".to_owned(),
            seed: [3; 32],
        };
        assert_eq!(Code::decode(&code.encode()).unwrap(), code);
        assert!(Code::decode("imux-invite-1:abc").is_err());
    }

    #[test]
    fn an_issued_chain_holds_and_renews_with_new_dates_alone() {
        let now = 1_800_000_000;
        let root_key = Keypair::generate_ecdsa();
        let root = &root_key;
        let dir = ca_named(root, ISSUING, now);
        let node = Keypair::generate_ed25519();
        let grant = Grant {
            name: "web-1".to_owned(),
            tags: vec!["web".to_owned()],
            role: "viewer".to_owned(),
        };
        let text = issue(&dir, &grant, &node.public(), now).unwrap();
        let chain = cert::chain_from_text(&text).unwrap();
        let held = cert::check(
            &chain,
            &root.public(),
            &node.public().to_peer_id(),
            now,
            &|_, _| false,
        )
        .unwrap();
        assert_eq!(held.name, "web-1");
        assert_eq!(held.tags, ["web"]);
        assert!(!due(&chain, now));
        assert!(due(&chain, now + 61 * 86_400), "a third left");

        // Renewed 70 days on: the CA itself lasts 30 days here, its
        // chain no longer holds.
        let kept = |_: &[u8], _: &PeerId| false;
        let id = node.public().to_peer_id();
        let root = root.public();
        assert!(renew(&dir, &root, &id, &text, now + 70 * 86_400, &kept).is_err());
        let renewed = renew(&dir, &root, &id, &text, now + 20 * 86_400, &kept).unwrap();
        let body = cert::chain_from_text(&renewed).unwrap()[0].body().unwrap();
        assert_eq!(
            (body.name.as_str(), body.tags.as_slice()),
            ("web-1", &["web".to_owned()][..])
        );
        // A minute's leeway for clocks before it, as every certificate.
        assert_eq!(body.not_before, now + 20 * 86_400 - 60);
        assert_eq!(body.not_after, now + 20 * 86_400 + 90 * 86_400);

        // The next month's issuing CA renews it too.
        let next = ca_named(&root_key, ISSUING, now);
        assert!(renew(&next, &root, &id, &text, now, &kept).is_ok());

        // Another peer's chain, one revoked, or one the fleet's CA signed
        // by hand: refused.
        let other = Keypair::generate_ed25519().public().to_peer_id();
        assert!(renew(&dir, &root, &other, &text, now, &kept).is_err());
        assert!(renew(&dir, &root, &id, &text, now, &|_, _| true).is_err());
        let fleet = ca_named(&root_key, "fleet", now);
        let by_hand = issue(&fleet, &grant, &node.public(), now).unwrap();
        assert!(renew(&dir, &root, &id, &by_hand, now, &kept).is_err());
        for dir in [dir, next, fleet] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
