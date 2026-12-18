//! The fleet's certificates (`docs/pki.md`): imux's own, Protobuf, each
//! signed by its issuer. A root signs a CA; a CA signs nodes and people;
//! a person signs short-lived session certificates for the keys they
//! work from, and so does a node whose own key is on a token, for the
//! key it runs with. A chain, leaf first, is checked up to the root's key.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use imux_kernel::Role;
use libp2p::PeerId;
use libp2p::identity::{Keypair, PublicKey};
use prost::Message as _;

/// What a certificate is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Kind {
    /// The fleet's CA, signed by the root.
    Ca = 0,
    /// A node: its libp2p key.
    Node = 1,
    /// A person: their PIV key.
    User = 2,
    /// A person's key for a while (a node's or a command's libp2p key), or
    /// a node's: the key it runs with, its own on a token.
    Session = 3,
}

impl Kind {
    /// Its name, as a person reads it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ca => "ca",
            Self::Node => "node",
            Self::User => "user",
            Self::Session => "session",
        }
    }

    /// Whether `issuer` issues this kind: none, the root.
    const fn issued_by(self, issuer: Option<Self>) -> bool {
        matches!(
            (self, issuer),
            (Self::Ca, None)
                | (Self::Node | Self::User, Some(Self::Ca))
                | (Self::Session, Some(Self::User | Self::Node))
        )
    }
}

/// What signs certificates: a key in a file, or one on a token.
pub trait Signer {
    /// Its public key.
    fn public(&self) -> PublicKey;
    /// `message` signed.
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String>;
}

impl Signer for Keypair {
    fn public(&self) -> PublicKey {
        Keypair::public(self)
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        Keypair::sign(self, message).map_err(|err| err.to_string())
    }
}

/// What a certificate says.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Body {
    /// Its kind.
    #[prost(enumeration = "Kind", tag = "1")]
    pub kind: i32,
    /// 16 random bytes: what a revocation names.
    #[prost(bytes = "vec", tag = "2")]
    pub serial: Vec<u8>,
    /// Who or what it is (`web1`, `alice`).
    #[prost(string, tag = "3")]
    pub name: String,
    /// The subject's public key, libp2p's Protobuf encoding.
    #[prost(bytes = "vec", tag = "4")]
    pub key: Vec<u8>,
    /// The role it gives (`none`, `viewer`, `operator`, `admin`).
    #[prost(string, tag = "5")]
    pub role: String,
    /// The nodes it applies to, by their tags: all, when none.
    #[prost(string, repeated, tag = "6")]
    pub tags: Vec<String>,
    /// As mesh.toml's: the sessions it is an operator in.
    #[prost(string, repeated, tag = "7")]
    pub sessions: Vec<String>,
    /// As mesh.toml's: the programs it may open panes with.
    #[prost(string, repeated, tag = "8")]
    pub open: Vec<String>,
    /// As mesh.toml's: the topics it may publish.
    #[prost(string, repeated, tag = "9")]
    pub publish: Vec<String>,
    /// Valid from, in seconds since the Unix epoch.
    #[prost(uint64, tag = "10")]
    pub not_before: u64,
    /// Valid until, in seconds since the Unix epoch.
    #[prost(uint64, tag = "11")]
    pub not_after: u64,
    /// The issuer's key, by its hash (its peer ID's bytes).
    #[prost(bytes = "vec", tag = "12")]
    pub issuer: Vec<u8>,
}

/// A certificate: its body as signed, and the signature.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Cert {
    /// [`Body`], encoded: the bytes signed.
    #[prost(bytes = "vec", tag = "1")]
    pub body: Vec<u8>,
    /// The issuer's signature of `body`.
    #[prost(bytes = "vec", tag = "2")]
    pub signature: Vec<u8>,
}

impl Cert {
    /// `body` signed with `issuer`.
    pub fn sign(body: &Body, issuer: &dyn Signer) -> Result<Self, String> {
        let mut body = body.clone();
        body.issuer = issuer.public().to_peer_id().to_bytes();
        let body = body.encode_to_vec();
        let signature = issuer.sign(&body)?;
        Ok(Self { body, signature })
    }

    /// What it says (unchecked).
    pub fn body(&self) -> Result<Body, String> {
        Body::decode(self.body.as_slice()).map_err(|err| format!("a certificate: {err}"))
    }

    /// As text: base64.
    #[must_use]
    pub fn to_text(&self) -> String {
        STANDARD.encode(self.encode_to_vec())
    }

    /// From text: base64.
    pub fn from_text(text: &str) -> Result<Self, String> {
        let bytes = STANDARD
            .decode(text.trim())
            .map_err(|err| format!("a certificate: {err}"))?;
        Self::decode(bytes.as_slice()).map_err(|err| format!("a certificate: {err}"))
    }
}

/// When chain `chain` stops holding: the earliest end of any certificate
/// in it (a node's 90 days end with the CA's 30 if those end first).
/// None for an empty chain or one that does not read.
#[must_use]
pub fn chain_end(chain: &[Cert]) -> Option<u64> {
    chain
        .iter()
        .map(|cert| cert.body().map(|body| body.not_after))
        .collect::<Result<Vec<_>, _>>()
        .ok()?
        .into_iter()
        .min()
}

/// A chain as text: a certificate a line, leaf first.
pub fn chain_from_text(text: &str) -> Result<Vec<Cert>, String> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(Cert::from_text)
        .collect()
}

/// A public key as text: `ed25519:BASE64` or `ecdsa:BASE64` (libp2p's
/// Protobuf encoding).
#[must_use]
pub fn key_to_text(key: &PublicKey) -> String {
    let kind = match key.key_type() {
        libp2p::identity::KeyType::Ecdsa => "ecdsa",
        _ => "ed25519",
    };
    format!("{kind}:{}", STANDARD.encode(key.encode_protobuf()))
}

/// A public key from text: `ed25519:…`, `ecdsa:…`, or an Ed25519 peer ID
/// (which holds its key).
pub fn key_from_text(text: &str) -> Result<PublicKey, String> {
    let text = text.trim();
    if let Some((_, encoded)) = text.split_once(':') {
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|err| format!("a key: {err}"))?;
        return PublicKey::try_decode_protobuf(&bytes).map_err(|err| format!("a key: {err}"));
    }
    let peer: PeerId = text
        .parse()
        .map_err(|_| format!("{text}: a key (ed25519:…, ecdsa:…) or an Ed25519 peer ID"))?;
    key_of(&peer).ok_or_else(|| format!("{text}: this peer ID holds no key: give the key"))
}

/// The key an Ed25519 peer ID holds (an identity multihash).
#[must_use]
pub fn key_of(peer: &PeerId) -> Option<PublicKey> {
    let hash: &libp2p::multihash::Multihash<64> = peer.as_ref();
    (hash.code() == 0)
        .then(|| PublicKey::try_decode_protobuf(hash.digest()).ok())
        .flatten()
}

/// What a chain that checks out grants its peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    /// The name it goes by: the node's, or the person's for a session.
    pub name: String,
    /// The leaf's serial, hex.
    pub serial: String,
    /// The role: the lowest the chain gives (`None`: none).
    pub role: Option<Role>,
    /// The nodes it applies to, by tag.
    pub tags: Vec<String>,
    /// Its limits, as mesh.toml's.
    pub sessions: Vec<String>,
    /// The programs it may open panes with.
    pub open: Vec<String>,
    /// The topics it may publish.
    pub publish: Vec<String>,
    /// When the first certificate of the chain ends.
    pub until: u64,
}

fn role(text: &str) -> Result<Option<Role>, String> {
    match text {
        "" | "none" => Ok(None),
        other => other.parse().map(Some),
    }
}

/// Checks `chain` (leaf first) for `peer` at `now` (seconds) up to
/// `root`: every signature, time window and kind, the leaf's key being
/// the peer's, nothing `revoked` (by serial, or by key's peer ID).
pub fn check(
    chain: &[Cert],
    root: &PublicKey,
    peer: &PeerId,
    now: u64,
    revoked: &dyn Fn(&[u8], &PeerId) -> bool,
) -> Result<Grant, String> {
    let bodies = chain
        .iter()
        .map(Cert::body)
        .collect::<Result<Vec<_>, _>>()?;
    let leaf = bodies.first().ok_or("no certificate")?;
    let leaf_kind = Kind::try_from(leaf.kind).map_err(|_| "an unknown kind")?;
    if !matches!(leaf_kind, Kind::Node | Kind::Session) {
        return Err("the first certificate is a node's or a session's".to_owned());
    }
    let leaf_key = PublicKey::try_decode_protobuf(&leaf.key).map_err(|err| err.to_string())?;
    if leaf_key.to_peer_id() != *peer {
        return Err("the certificate is for another key".to_owned());
    }
    let mut lowest = role(&leaf.role)?;
    for (at, (cert, body)) in chain.iter().zip(&bodies).enumerate() {
        let kind = Kind::try_from(body.kind).map_err(|_| "an unknown kind")?;
        let what = format!("{} {}", kind.name(), body.name);
        if now < body.not_before || now > body.not_after {
            return Err(format!("{what}: not valid now (expired, or not yet)"));
        }
        let key = PublicKey::try_decode_protobuf(&body.key).map_err(|err| err.to_string())?;
        if revoked(&body.serial, &key.to_peer_id()) {
            return Err(format!("{what}: revoked"));
        }
        // Its issuer: the next certificate's key, or the root.
        let (issuer, issuer_kind) = match bodies.get(at + 1) {
            Some(next) => (
                PublicKey::try_decode_protobuf(&next.key).map_err(|err| err.to_string())?,
                Kind::try_from(next.kind).ok(),
            ),
            None => (root.clone(), None),
        };
        if !kind.issued_by(issuer_kind) {
            return Err(format!("{what}: issued by the wrong kind of certificate"));
        }
        if body.issuer != issuer.to_peer_id().to_bytes()
            || !issuer.verify(&cert.body, &cert.signature)
        {
            return Err(format!("{what}: not signed by its issuer"));
        }
        // A session never gives more than its person's or node's role.
        if matches!(kind, Kind::User | Kind::Node) {
            lowest = lowest.min(role(&body.role)?);
        }
        if kind == Kind::Ca {
            // Nor any certificate more than its CA's, when it says one.
            if let Some(most) = role(&body.role)? {
                lowest = lowest.min(Some(most));
            }
            // An issuing CA (its key online) signs servers' nodes by
            // enrollment: never a person, whose certificate is the
            // fleet CA's alone.
            if body.name == crate::enroll::ISSUING
                && at
                    .checked_sub(1)
                    .and_then(|below| bodies.get(below))
                    .is_none_or(|below| below.kind != Kind::Node as i32)
            {
                return Err(format!("{what}: an issuing CA signs nodes only"));
            }
        }
    }
    // A session's limits are its person's or node's; a node's its own.
    let holder = if leaf_kind == Kind::Session {
        bodies
            .get(1)
            .ok_or("a session certificate needs its person's")?
    } else {
        leaf
    };
    Ok(Grant {
        name: holder.name.clone(),
        serial: hex(&leaf.serial),
        role: lowest,
        tags: holder.tags.clone(),
        sessions: holder.sessions.clone(),
        open: holder.open.clone(),
        publish: holder.publish.clone(),
        until: bodies
            .iter()
            .map(|body| body.not_after)
            .min()
            .unwrap_or_default(),
    })
}

/// What the CA revokes: certificates by serial, keys by peer ID.
#[derive(Clone, PartialEq, prost::Message)]
pub struct RevocationList {
    /// When it was issued, in seconds: a later list replaces an earlier.
    #[prost(uint64, tag = "1")]
    pub issued: u64,
    /// Certificates' serials.
    #[prost(bytes = "vec", repeated, tag = "2")]
    pub serials: Vec<Vec<u8>>,
    /// Keys, by their peer IDs' bytes.
    #[prost(bytes = "vec", repeated, tag = "3")]
    pub keys: Vec<Vec<u8>>,
}

/// What a signed revocation list (as [`sign_revocations`] writes it)
/// lists, read without checking its signature: for the CA carrying what
/// it revoked before into a new list, where an entry can only revoke
/// more, never let anyone in.
pub fn listed_revocations(text: &str) -> Result<RevocationList, String> {
    let lines = chain_from_text(text)?;
    let signed = lines.first().ok_or("an empty revocation list")?;
    RevocationList::decode(signed.body.as_slice()).map_err(|err| err.to_string())
}

/// A revocation list that checked out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Revocations {
    /// When it was issued.
    pub issued: u64,
    /// Certificates revoked, by serial.
    pub serials: std::collections::HashSet<Vec<u8>>,
    /// Keys revoked.
    pub keys: std::collections::HashSet<PeerId>,
    /// The CA that signed it: its certificate's serial and its key. A
    /// list from a CA revoked since is refused ([`Revocations::revokes`]
    /// on it), or a CA's key, once lost, could bar the whole fleet.
    pub signer: Option<(Vec<u8>, PeerId)>,
}

impl Revocations {
    /// Whether a certificate of `serial`, or `key`, is revoked.
    #[must_use]
    pub fn revokes(&self, serial: &[u8], key: &PeerId) -> bool {
        self.serials.contains(serial) || self.keys.contains(key)
    }
}

/// `list` signed by the CA (`ca`, its certificate `ca_cert`): as text,
/// the signed list, then the CA's certificate.
pub fn sign_revocations(
    list: &RevocationList,
    ca: &dyn Signer,
    ca_cert: &Cert,
) -> Result<String, String> {
    let body = list.encode_to_vec();
    let signature = ca.sign(&body)?;
    Ok(format!(
        "{}\n{}\n",
        Cert { body, signature }.to_text(),
        ca_cert.to_text()
    ))
}

/// A revocation list as text, checked: signed by a CA under `root` (the
/// fleet's: never an issuing CA, whose key is online, so one taken from
/// it bars no one), whose certificate held when the list was signed.
/// Held when signed, not now: a list kept stays in force after the CA
/// that signed it ends, what it revoked revoked for good. Its date is
/// never weighed against this machine's clock: a list only adds, so one
/// refused for a clock behind (or set back) would let revoked peers in.
pub fn check_revocations(text: &str, root: &PublicKey) -> Result<Revocations, String> {
    let lines = chain_from_text(text)?;
    let [signed, ca_cert] = lines.as_slice() else {
        return Err("a revocation list is two lines: the list, the CA's certificate".to_owned());
    };
    let ca = ca_cert.body()?;
    if ca.kind != Kind::Ca as i32 {
        return Err("a revocation list is signed by the CA".to_owned());
    }
    if ca.name == crate::enroll::ISSUING {
        return Err("an issuing CA revokes nothing: the fleet's CA does".to_owned());
    }
    if ca.issuer != root.to_peer_id().to_bytes() || !root.verify(&ca_cert.body, &ca_cert.signature)
    {
        return Err("the CA's certificate is not the root's".to_owned());
    }
    let ca_key = PublicKey::try_decode_protobuf(&ca.key).map_err(|err| err.to_string())?;
    if !ca_key.verify(&signed.body, &signed.signature) {
        return Err("the list is not signed by the CA".to_owned());
    }
    let list = RevocationList::decode(signed.body.as_slice()).map_err(|err| err.to_string())?;
    // Signed while the CA held.
    if list.issued < ca.not_before || list.issued > ca.not_after {
        return Err("the list was not signed while the CA's certificate held".to_owned());
    }
    Ok(Revocations {
        signer: Some((ca.serial.clone(), ca_key.to_peer_id())),
        issued: list.issued,
        serials: list.serials.into_iter().collect(),
        keys: list
            .keys
            .iter()
            .filter_map(|key| PeerId::from_bytes(key).ok())
            .collect(),
    })
}

/// `bytes` as hex.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// A body of kind `kind` for `name` and `key`, valid from `now` for
/// `days`, with a fresh serial.
#[must_use]
pub fn body(kind: Kind, name: &str, key: &PublicKey, role: &str, now: u64, days: u64) -> Body {
    Body {
        kind: kind as i32,
        serial: rand::random::<[u8; 16]>().to_vec(),
        name: name.to_owned(),
        key: key.encode_protobuf(),
        role: role.to_owned(),
        not_before: now.saturating_sub(60),
        not_after: now.saturating_add(days.saturating_mul(24 * 60 * 60)),
        ..Body::default()
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    const NOW: u64 = 1_800_000_000;

    struct Fleet {
        root: Keypair,
        ca: Keypair,
        ca_cert: Cert,
    }

    fn fleet() -> Fleet {
        // The CA on P-256, as on a YubiKey; the root too.
        let (root, ca) = (Keypair::generate_ecdsa(), Keypair::generate_ecdsa());
        let ca_cert = Cert::sign(
            &body(Kind::Ca, "fleet", &ca.public(), "admin", NOW, 365),
            &root,
        )
        .unwrap();
        Fleet { root, ca, ca_cert }
    }

    fn never(_: &[u8], _: &PeerId) -> bool {
        false
    }

    #[test]
    fn a_node_and_a_persons_session_check_out_and_carry_their_grants() {
        let fleet = fleet();
        let node = Keypair::generate_ed25519();
        let mut node_body = body(Kind::Node, "web1", &node.public(), "viewer", NOW, 90);
        node_body.tags = vec!["web".into()];
        let node_cert = Cert::sign(&node_body, &fleet.ca).unwrap();
        let chain = [node_cert, fleet.ca_cert.clone()];
        let grant = check(
            &chain,
            &fleet.root.public(),
            &node.public().to_peer_id(),
            NOW,
            &never,
        )
        .unwrap();
        assert_eq!(
            (grant.name.as_str(), grant.role, grant.tags.as_slice()),
            ("web1", Some(Role::Viewer), ["web".to_owned()].as_slice())
        );

        // Alice: an operator on web nodes, narrowed to make; her laptop's
        // key for eight hours, the session asking for admin gets operator.
        let (alice, laptop) = (Keypair::generate_ecdsa(), Keypair::generate_ed25519());
        let mut user = body(Kind::User, "alice", &alice.public(), "operator", NOW, 365);
        user.tags = vec!["web".into()];
        user.open = vec!["make".into()];
        let user_cert = Cert::sign(&user, &fleet.ca).unwrap();
        let mut session = body(
            Kind::Session,
            "alice@laptop",
            &laptop.public(),
            "admin",
            NOW,
            0,
        );
        session.not_after = NOW + 8 * 3600;
        let session_cert = Cert::sign(&session, &alice).unwrap();
        let chain = [session_cert, user_cert, fleet.ca_cert.clone()];
        let grant = check(
            &chain,
            &fleet.root.public(),
            &laptop.public().to_peer_id(),
            NOW,
            &never,
        )
        .unwrap();
        assert_eq!(grant.name, "alice");
        assert_eq!(grant.role, Some(Role::Operator));
        assert_eq!(grant.open, ["make"]);
        assert_eq!(grant.until, NOW + 8 * 3600);

        // As text, and back.
        let text: String = chain.iter().map(|cert| cert.to_text() + "\n").collect();
        assert_eq!(chain_from_text(&text).unwrap(), chain);
    }

    #[test]
    fn an_issuing_ca_signs_nodes_only_and_no_certificate_passes_its_cas_role() {
        let fleet = fleet();
        let online = Keypair::generate_ecdsa();
        let issuing = |role: &str| {
            Cert::sign(
                &body(
                    Kind::Ca,
                    crate::enroll::ISSUING,
                    &online.public(),
                    role,
                    NOW,
                    30,
                ),
                &fleet.root,
            )
            .unwrap()
        };
        let node = Keypair::generate_ed25519();
        let node_cert = Cert::sign(
            &body(Kind::Node, "web1", &node.public(), "admin", NOW, 30),
            &online,
        )
        .unwrap();
        let checked = |chain: &[Cert], peer: &Keypair| {
            check(
                chain,
                &fleet.root.public(),
                &peer.public().to_peer_id(),
                NOW,
                &never,
            )
        };
        // A server's node: as enrolled.
        let grant = checked(&[node_cert.clone(), issuing("admin")], &node).unwrap();
        assert_eq!(grant.role, Some(Role::Admin));
        // Never above the CA's own role.
        let grant = checked(&[node_cert, issuing("viewer")], &node).unwrap();
        assert_eq!(grant.role, Some(Role::Viewer));
        // A person, and the session behind them: the fleet CA's alone.
        let (mallory, laptop) = (Keypair::generate_ecdsa(), Keypair::generate_ed25519());
        let user_cert = Cert::sign(
            &body(Kind::User, "mallory", &mallory.public(), "admin", NOW, 30),
            &online,
        )
        .unwrap();
        let session_cert = Cert::sign(
            &body(Kind::Session, "m@laptop", &laptop.public(), "admin", NOW, 1),
            &mallory,
        )
        .unwrap();
        let refused = checked(&[session_cert, user_cert, issuing("admin")], &laptop).unwrap_err();
        assert!(refused.contains("signs nodes only"), "{refused}");
    }

    #[test]
    fn a_node_on_a_token_vouches_for_the_key_it_runs_with_never_past_its_own() {
        let fleet = fleet();
        // The node's own key, P-256 as on a YubiKey; the one it runs with,
        // made at its start.
        let (on_token, running) = (Keypair::generate_ecdsa(), Keypair::generate_ed25519());
        let mut node_body = body(Kind::Node, "db1", &on_token.public(), "operator", NOW, 90);
        node_body.tags = vec!["db".into()];
        node_body.publish = vec!["db.*".into()];
        let node_cert = Cert::sign(&node_body, &fleet.ca).unwrap();
        let mut session = body(Kind::Session, "db1", &running.public(), "admin", NOW, 1);
        session.not_after = NOW + 24 * 3600;
        let session_cert = Cert::sign(&session, &on_token).unwrap();
        let chain = [session_cert, node_cert.clone(), fleet.ca_cert.clone()];
        let peer = running.public().to_peer_id();
        let grant = check(&chain, &fleet.root.public(), &peer, NOW, &never).unwrap();
        // The node's name, tags and limits; asking admin gets the node's
        // operator; it ends with the session.
        assert_eq!(
            (grant.name.as_str(), grant.role, grant.tags.as_slice()),
            ("db1", Some(Role::Operator), ["db".to_owned()].as_slice())
        );
        assert_eq!(grant.publish, ["db.*"]);
        assert_eq!(grant.until, NOW + 24 * 3600);
        // Past its day, refused; and with the node revoked, at once.
        assert!(check(&chain, &fleet.root.public(), &peer, NOW + 25 * 3600, &never).is_err());
        let node_serial = node_cert.body().unwrap().serial;
        let revoked = |serial: &[u8], _: &PeerId| serial == node_serial.as_slice();
        assert!(
            check(&chain, &fleet.root.public(), &peer, NOW, &revoked)
                .unwrap_err()
                .contains("revoked")
        );
        // A session signs no session.
        let other = Keypair::generate_ed25519();
        let mut second = body(Kind::Session, "db1", &other.public(), "admin", NOW, 1);
        second.not_after = NOW + 3600;
        let second = Cert::sign(&second, &running).unwrap();
        let mut longer = vec![second];
        longer.extend(chain);
        assert!(
            check(
                &longer,
                &fleet.root.public(),
                &other.public().to_peer_id(),
                NOW,
                &never
            )
            .unwrap_err()
            .contains("wrong kind")
        );
    }

    #[test]
    fn forged_expired_misplaced_and_revoked_chains_are_refused() {
        let fleet = fleet();
        let node = Keypair::generate_ed25519();
        let peer = node.public().to_peer_id();
        let good = Cert::sign(
            &body(Kind::Node, "web1", &node.public(), "viewer", NOW, 90),
            &fleet.ca,
        )
        .unwrap();
        let root = fleet.root.public();
        let refused = |chain: &[Cert], peer: &PeerId, now: u64| {
            check(chain, &root, peer, now, &never).unwrap_err()
        };

        // For another key.
        let other = Keypair::generate_ed25519().public().to_peer_id();
        assert!(
            refused(&[good.clone(), fleet.ca_cert.clone()], &other, NOW).contains("another key")
        );
        // Signed by a key that is not the CA: a CA of its own making.
        let impostor = Keypair::generate_ecdsa();
        let forged = Cert::sign(
            &body(Kind::Node, "web1", &node.public(), "admin", NOW, 90),
            &impostor,
        )
        .unwrap();
        assert!(refused(&[forged, fleet.ca_cert.clone()], &peer, NOW).contains("not signed"));
        let fake_ca = Cert::sign(
            &body(Kind::Ca, "fleet", &impostor.public(), "admin", NOW, 365),
            &impostor,
        )
        .unwrap();
        let forged = Cert::sign(
            &body(Kind::Node, "web1", &node.public(), "admin", NOW, 90),
            &impostor,
        )
        .unwrap();
        assert!(refused(&[forged, fake_ca], &peer, NOW).contains("not signed"));
        // A body changed after signing.
        let mut tampered = good.clone();
        let mut changed = tampered.body().unwrap();
        changed.role = "admin".into();
        tampered.body = changed.encode_to_vec();
        assert!(refused(&[tampered, fleet.ca_cert.clone()], &peer, NOW).contains("not signed"));
        // Expired, or not yet.
        assert!(
            refused(
                &[good.clone(), fleet.ca_cert.clone()],
                &peer,
                NOW + 91 * 86_400
            )
            .contains("not valid now")
        );
        // The wrong kinds: a node signing a node, a CA as a leaf, no CA.
        let child = Keypair::generate_ed25519();
        let by_node = Cert::sign(
            &body(Kind::Node, "x", &child.public(), "viewer", NOW, 1),
            &node,
        )
        .unwrap();
        assert!(
            check(
                &[by_node, good.clone(), fleet.ca_cert.clone()],
                &root,
                &child.public().to_peer_id(),
                NOW,
                &never
            )
            .is_err()
        );
        assert!(
            refused(
                std::slice::from_ref(&fleet.ca_cert),
                &fleet.ca.public().to_peer_id(),
                NOW
            )
            .contains("first certificate")
        );
        assert!(refused(std::slice::from_ref(&good), &peer, NOW).contains("wrong kind"));
        // Revoked, by serial or by key.
        let serial = good.body().unwrap().serial;
        let by_serial = |revoked: &[u8], _: &PeerId| revoked == serial.as_slice();
        assert!(
            check(
                &[good.clone(), fleet.ca_cert.clone()],
                &root,
                &peer,
                NOW,
                &by_serial
            )
            .unwrap_err()
            .contains("revoked")
        );
        let by_key = |_: &[u8], key: &PeerId| *key == peer;
        assert!(
            check(&[good, fleet.ca_cert.clone()], &root, &peer, NOW, &by_key)
                .unwrap_err()
                .contains("revoked")
        );
    }

    #[test]
    fn keys_go_to_text_and_back_and_an_ed25519_peer_id_holds_its_key() {
        for key in [
            Keypair::generate_ed25519().public(),
            Keypair::generate_ecdsa().public(),
        ] {
            assert_eq!(key_from_text(&key_to_text(&key)).unwrap(), key);
        }
        let node = Keypair::generate_ed25519().public();
        assert_eq!(key_from_text(&node.to_peer_id().to_string()).unwrap(), node);
        let hashed = Keypair::generate_ecdsa().public().to_peer_id();
        assert!(
            key_from_text(&hashed.to_string())
                .unwrap_err()
                .contains("holds no key")
        );
    }

    #[test]
    fn a_revocation_list_is_the_cas_or_nothing() {
        let fleet = fleet();
        let gone = Keypair::generate_ed25519().public().to_peer_id();
        let list = RevocationList {
            issued: NOW,
            serials: vec![vec![7; 16]],
            keys: vec![gone.to_bytes()],
        };
        let text = sign_revocations(&list, &fleet.ca, &fleet.ca_cert).unwrap();
        let revocations = check_revocations(&text, &fleet.root.public()).unwrap();
        assert!(revocations.revokes(&[7; 16], &Keypair::generate_ed25519().public().to_peer_id()));
        assert!(revocations.revokes(&[1; 16], &gone));
        // Signed by another key, or with another root: nothing.
        let impostor = Keypair::generate_ecdsa();
        let forged = sign_revocations(&list, &impostor, &fleet.ca_cert).unwrap();
        assert!(check_revocations(&forged, &fleet.root.public()).is_err());
        assert!(check_revocations(&text, &Keypair::generate_ecdsa().public()).is_err());
        // Its signer named, for a CA revoked since to be refused.
        assert_eq!(
            revocations.signer.as_ref().map(|(_, key)| *key),
            Some(fleet.ca.public().to_peer_id())
        );
        // Dated ahead of this clock (one behind): taken, a list only adds.
        let ahead = RevocationList {
            issued: NOW + 3600,
            ..list.clone()
        };
        let ahead = sign_revocations(&ahead, &fleet.ca, &fleet.ca_cert).unwrap();
        assert!(check_revocations(&ahead, &fleet.root.public()).is_ok());
        // Outside the CA's time: refused.
        let after = RevocationList {
            issued: NOW + 400 * 86_400,
            ..list.clone()
        };
        let after = sign_revocations(&after, &fleet.ca, &fleet.ca_cert).unwrap();
        assert!(check_revocations(&after, &fleet.root.public()).is_err());
        // An issuing CA, under the same root, revokes nothing.
        let online = Keypair::generate_ecdsa();
        let online_cert = Cert::sign(
            &body(
                Kind::Ca,
                crate::enroll::ISSUING,
                &online.public(),
                "admin",
                NOW,
                30,
            ),
            &fleet.root,
        )
        .unwrap();
        let from_online = sign_revocations(&list, &online, &online_cert).unwrap();
        assert!(check_revocations(&from_online, &fleet.root.public()).is_err());
    }

    #[test]
    fn a_chain_ends_with_its_first_certificate_to_end() {
        let fleet = fleet();
        let node = Keypair::generate_ed25519();
        let node_cert = Cert::sign(
            &body(Kind::Node, "web1", &node.public(), "viewer", NOW, 900),
            &fleet.ca,
        )
        .unwrap();
        let chain = [node_cert, fleet.ca_cert.clone()];
        assert_eq!(chain_end(&chain), Some(NOW + 365 * 86_400), "the CA's year");
        assert_eq!(chain_end(&[]), None);
    }
}
