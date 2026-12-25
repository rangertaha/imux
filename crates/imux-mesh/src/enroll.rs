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

use crate::identity::PeerId;
use crate::identity::PublicKey;
use base64::Engine as _;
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
    /// The network's bootstrap nodes and relays, by the issuer's own
    /// configuration, beside itself.
    pub bootstrap: Vec<String>,
    /// Its relays.
    pub relays: Vec<String>,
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
            "bootstrap": self.bootstrap,
            "relays": self.relays,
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
            addrs: words(&body["addrs"]).ok_or_else(not)?,
            // An older issuer's says neither.
            bootstrap: words(&body["bootstrap"]).unwrap_or_default(),
            relays: words(&body["relays"]).unwrap_or_default(),
            root: body["root"].as_str().ok_or_else(not)?.to_owned(),
            seed: <[u8; 32]>::try_from(seed.as_slice()).map_err(|_| not())?,
        })
    }
}

/// The words of the list `said`.
pub(crate) fn words(said: &Value) -> Option<Vec<String>> {
    let words = said.as_array()?.iter().filter_map(Value::as_str);
    Some(words.map(str::to_owned).collect())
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

/// The issuing CA in folder `dir`, checked before it signs anything: its
/// key the one its certificate names, a CA named `issuing` (never the
/// fleet's own, whose chains are signed by hand), valid at `now`. Its
/// key, its certificate, and the certificate as text.
fn issuing(dir: &Path, now: u64) -> Result<(crate::identity::Keypair, cert::Body, String), String> {
    let shown = dir.display();
    // The issuing CA's own: one made here would not be the key its
    // certificate names.
    let key = crate::vault::ca_key(&dir.join("ca.key"))?;
    let text = std::fs::read_to_string(dir.join("ca.cert"))
        .map_err(|err| format!("{}: {err}", dir.join("ca.cert").display()))?;
    let text = text.trim().to_owned();
    let body = Cert::from_text(&text)?.body()?;
    if body.kind != Kind::Ca as i32 || body.name != ISSUING {
        return Err(format!(
            "{shown}: not an issuing CA's folder (ca init --issuing makes one)"
        ));
    }
    if body.key != key.public().encode_protobuf() {
        return Err(format!("{shown}: ca.key is not the key ca.cert names"));
    }
    if now < body.not_before || now > body.not_after {
        return Err(format!(
            "{shown}: the issuing CA's certificate is not valid now: make the next (ca init --issuing)"
        ));
    }
    Ok((key, body, text))
}

/// A node certificate for `key` as `grant` says, signed by the issuing CA
/// in `dir` at `now`: its chain, the CA's certificate after it. It ends
/// when the CA's does, if that is sooner: a chain holds only as long as
/// its every certificate, so one promising more would only mislead
/// [`due`].
pub fn issue(dir: &Path, grant: &Grant, key: &PublicKey, now: u64) -> Result<String, String> {
    let (ca, ca_body, ca_cert) = issuing(dir, now)?;
    let mut body = cert::body(Kind::Node, &grant.name, key, &grant.role, now, DAYS);
    body.not_after = body.not_after.min(ca_body.not_after);
    body.tags.clone_from(&grant.tags);
    Ok(format!("{}\n{ca_cert}", Cert::sign(&body, &ca)?.to_text()))
}

/// `peer`'s chain `text` signed again by the issuing CA in `dir`, at
/// `now`: when it holds up to `root` for that peer (none of it
/// `revoked`), an issuing CA signed its node certificate (this one, or
/// another under the root: never the fleet's CA, by hand), and it is
/// [`due`]. The same name, tags and role (sessions, programs, topics),
/// and the same serial, so revoking it revokes every renewal of it; new
/// dates, [`DAYS`] from now (never the old certificate's span), ending
/// with this CA's at the latest.
pub fn renew(
    dir: &Path,
    root: &PublicKey,
    peer: &PeerId,
    text: &str,
    now: u64,
    revoked: &dyn Fn(&[u8], &PeerId) -> bool,
) -> Result<String, String> {
    let (ca, ca_body, ca_cert) = issuing(dir, now)?;
    let whole = cert::chain_from_text(text)?;
    cert::check(&whole, root, peer, now, revoked)
        .map_err(|err| format!("mesh.renew: the chain: {err}"))?;
    // A node whose key is on a token leads with its day's session: its
    // node certificate, behind it, is what is renewed.
    let chain = match whole.as_slice() {
        [session, node, ..]
            if session.body()?.kind == Kind::Session as i32
                && node.body()?.kind == Kind::Node as i32 =>
        {
            &whole[1..]
        }
        chain => chain,
    };
    if !due(chain, now) {
        return Err("mesh.renew: not due yet (a third of its time left)".to_owned());
    }
    let old = chain.first().ok_or("mesh.renew: an empty chain")?.body()?;
    let signer = chain
        .get(1)
        .ok_or("mesh.renew: no CA in the chain")?
        .body()?;
    if old.kind != Kind::Node as i32 {
        return Err("mesh.renew: a node's certificate only".to_owned());
    }
    if signer.kind != Kind::Ca as i32 || signer.name != ISSUING {
        return Err("mesh.renew: not a chain an issuing CA signed".to_owned());
    }
    let key = PublicKey::try_decode_protobuf(&old.key).map_err(|err| err.to_string())?;
    let mut body = cert::body(Kind::Node, &old.name, &key, &old.role, now, DAYS);
    body.not_after = body.not_after.min(ca_body.not_after);
    if body.not_after <= old.not_after {
        return Err(
            "mesh.renew: this issuing CA ends no later than the chain: its next is not made yet"
                .to_owned(),
        );
    }
    body.serial = old.serial;
    body.tags = old.tags;
    body.sessions = old.sessions;
    body.open = old.open;
    body.publish = old.publish;
    Ok(format!("{}\n{ca_cert}", Cert::sign(&body, &ca)?.to_text()))
}

/// Whether chain `chain` is due for renewal at `now`: a third or less
/// left of its node certificate's time, counted to when the chain ends
/// ([`cert::chain_end`]: the CA's end, when that comes first), so a node
/// asks before its CA lapses, never after.
#[must_use]
pub fn due(chain: &[Cert], now: u64) -> bool {
    let (Some(start), Some(end)) = (
        chain
            .first()
            .and_then(|cert| cert.body().ok())
            .map(|body| body.not_before),
        cert::chain_end(chain),
    ) else {
        return false;
    };
    let whole = end.saturating_sub(start);
    end.saturating_sub(now) <= whole / 3
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use crate::identity::Keypair;

    /// A CA named `name` in a folder of its own, under `root`, valid
    /// from `now` for `days`.
    fn ca_named(root: &Keypair, name: &str, now: u64, days: u64) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "imux-enroll-{}-{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let key = crate::config::key_of_kind(&dir.join("ca.key"), true).unwrap();
        let body = cert::body(Kind::Ca, name, &key.public(), "admin", now, days);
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
            bootstrap: Vec::new(),
            relays: vec!["/ip4/10.0.0.2/udp/4001/quic-v1".to_owned()],
            root: "ecdsa:AAAA".to_owned(),
            seed: [3; 32],
        };
        assert_eq!(Code::decode(&code.encode()).unwrap(), code);
        assert!(Code::decode("imux-invite-1:abc").is_err());
    }

    #[test]
    fn an_issued_chain_holds_and_renews_with_new_dates_alone() {
        const DAY: u64 = 86_400;
        let now = 1_800_000_000;
        let root_key = Keypair::generate_ecdsa();
        // This month's issuing CA: 30 days.
        let dir = ca_named(&root_key, ISSUING, now, 30);
        let node = Keypair::generate_ed25519();
        let grant = Grant {
            name: "web-1".to_owned(),
            tags: vec!["web".to_owned()],
            role: "viewer".to_owned(),
        };
        let text = issue(&dir, &grant, &node.public(), now).unwrap();
        let chain = cert::chain_from_text(&text).unwrap();
        let root = root_key.public();
        let id = node.public().to_peer_id();
        let held = cert::check(&chain, &root, &id, now, &|_, _| false).unwrap();
        assert_eq!(held.name, "web-1");
        assert_eq!(held.tags, ["web"]);
        // Its node certificate ends with its CA's 30 days, never past
        // them; due with a third of those left, before the CA lapses.
        let first = chain[0].body().unwrap();
        assert_eq!(first.not_after, now + 30 * DAY);
        assert!(!due(&chain, now + 15 * DAY));
        assert!(due(&chain, now + 21 * DAY), "a third left");

        let kept = |_: &[u8], _: &PeerId| false;
        // Not due: refused, a node asking early gets nothing.
        assert!(renew(&dir, &root, &id, &text, now + 5 * DAY, &kept).is_err());
        // Due, but this CA ends no later than the chain: the next one is
        // not made yet.
        assert!(renew(&dir, &root, &id, &text, now + 21 * DAY, &kept).is_err());
        // Next month's issuing CA (made in time): renewed, the same name,
        // tags and serial, 90 days from then (its CA lasting longer).
        let next = ca_named(&root_key, ISSUING, now + 20 * DAY, 120);
        let renewed = renew(&next, &root, &id, &text, now + 21 * DAY, &kept).unwrap();
        let body = cert::chain_from_text(&renewed).unwrap()[0].body().unwrap();
        assert_eq!(
            (body.name.as_str(), body.tags.as_slice()),
            ("web-1", &["web".to_owned()][..])
        );
        assert_eq!(
            body.serial, first.serial,
            "revoking it revokes its renewals"
        );
        // A minute's leeway for clocks before it, as every certificate.
        assert_eq!(body.not_before, now + 21 * DAY - 60);
        assert_eq!(body.not_after, now + 21 * DAY + 90 * DAY);
        // Past the CA's end, the chain no longer holds: too late.
        assert!(renew(&next, &root, &id, &text, now + 31 * DAY, &kept).is_err());

        // A node whose key is on a token: its day's session leads the
        // chain, and its node certificate behind it is what is renewed.
        let running = Keypair::generate_ed25519();
        let at = now + 21 * DAY;
        let mut session = cert::body(Kind::Session, "web-1", &running.public(), "admin", at, 1);
        session.not_after = at + DAY;
        let led = format!(
            "{}\n{text}",
            cert::Cert::sign(&session, &node).unwrap().to_text()
        );
        let running_id = running.public().to_peer_id();
        let renewed = renew(&next, &root, &running_id, &led, at, &kept).unwrap();
        let body = cert::chain_from_text(&renewed).unwrap()[0].body().unwrap();
        assert_eq!(body.kind, Kind::Node as i32);
        assert_eq!(body.key, node.public().encode_protobuf());
        assert_eq!(body.serial, first.serial);
        // Its session's key is never taken for the node's.
        assert!(renew(&next, &root, &id, &led, at, &kept).is_err());

        // Another peer's chain, one revoked, or one the fleet's CA signed
        // by hand: refused. A fleet CA's folder issues nothing.
        let at = now + 21 * DAY;
        let other = Keypair::generate_ed25519().public().to_peer_id();
        assert!(renew(&next, &root, &other, &text, at, &kept).is_err());
        assert!(renew(&next, &root, &id, &text, at, &|_, _| true).is_err());
        let fleet = ca_named(&root_key, "fleet", now, 3650);
        assert!(issue(&fleet, &grant, &node.public(), now).is_err());
        let mut by_hand = cert::body(Kind::Node, "web-1", &node.public(), "viewer", now, 30);
        by_hand.tags = vec!["web".to_owned()];
        let fleet_key = crate::config::existing_key(&fleet.join("ca.key")).unwrap();
        let fleet_cert = std::fs::read_to_string(fleet.join("ca.cert")).unwrap();
        let by_hand = format!(
            "{}\n{}",
            Cert::sign(&by_hand, &fleet_key).unwrap().to_text(),
            fleet_cert.trim()
        );
        assert!(renew(&next, &root, &id, &by_hand, at, &kept).is_err());
        for dir in [dir, next, fleet] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
