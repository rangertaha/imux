//! Who a node is: its key ([`Keypair`]: Ed25519, or P-256 as a token
//! makes them), the key others check it by ([`PublicKey`]) and its peer
//! ID ([`PeerId`]), read off the public key.
//!
//! Their bytes and text are libp2p's, which the mesh began with, to the
//! byte: keys on disk, chains, invitations and `mesh.toml` hold them, and
//! signatures are made over them.

use std::fmt;
use std::str::FromStr;

use ed25519_dalek::Signer as _;
use p256::ecdsa::signature::Verifier as _;
use prost::Message;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// The longest encoded key that is its own peer ID; a longer one's ID is
/// its hash.
const MOST_INLINE: usize = 42;

/// A peer ID holding the key itself (multihash's `identity`).
const INLINE: u8 = 0;

/// A peer ID holding the key's SHA-256.
const HASHED: u8 = 0x12;

/// A P-256 public key's DER up to its point: the two object identifiers
/// (`ecPublicKey`, `prime256v1`), then a bit string of 65 bytes.
const P256_HEAD: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// Bytes or text that are no key, or no peer ID, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable(String);

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unreadable {}

fn unreadable(what: &str, why: impl fmt::Display) -> Unreadable {
    Unreadable(format!("{what}: {why}"))
}

/// The kinds of key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum KeyType {
    /// RSA, which no node of the mesh uses: named so that it is refused
    /// by its name.
    Rsa = 0,
    /// Ed25519: a key made here, unless asked otherwise.
    Ed25519 = 1,
    /// secp256k1, refused as RSA is.
    Secp256k1 = 2,
    /// ECDSA on P-256: a token's.
    Ecdsa = 3,
}

/// A key as it is written, public or private.
#[derive(Clone, PartialEq, Eq, Message)]
struct Written {
    #[prost(enumeration = "KeyType", required, tag = "1")]
    kind: i32,
    #[prost(bytes = "vec", required, tag = "2")]
    data: Vec<u8>,
}

impl Written {
    fn read(bytes: &[u8]) -> Result<(KeyType, Zeroizing<Vec<u8>>), Unreadable> {
        let written = Self::decode(bytes).map_err(|err| unreadable("a key", err))?;
        let data = Zeroizing::new(written.data);
        let kind = KeyType::try_from(written.kind)
            .map_err(|_| unreadable("a key", format!("of an unknown kind ({})", written.kind)))?;
        Ok((kind, data))
    }
}

/// A node's key, private half and all.
#[derive(Clone)]
pub struct Keypair(Private);

#[derive(Clone)]
enum Private {
    Ed25519(ed25519_dalek::SigningKey),
    Ecdsa(p256::ecdsa::SigningKey),
}

impl fmt::Debug for Keypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Keypair").field(&self.public()).finish()
    }
}

impl Keypair {
    /// A new Ed25519 key.
    #[must_use]
    pub fn generate_ed25519() -> Self {
        let seed = Zeroizing::new(rand::random::<[u8; 32]>());
        Self::ed25519_from_seed(&seed)
    }

    /// A new P-256 key.
    #[must_use]
    pub fn generate_ecdsa() -> Self {
        loop {
            // All but about one in 2^32 numbers this long are a key.
            let number = Zeroizing::new(rand::random::<[u8; 32]>());
            if let Ok(key) = p256::ecdsa::SigningKey::from_slice(&*number) {
                return Self(Private::Ecdsa(key));
            }
        }
    }

    /// The Ed25519 key made from `seed`, always the same one.
    #[must_use]
    pub fn ed25519_from_seed(seed: &[u8; 32]) -> Self {
        Self(Private::Ed25519(ed25519_dalek::SigningKey::from_bytes(
            seed,
        )))
    }

    /// `message`, signed: 64 bytes by an Ed25519 key, DER by a P-256 one.
    #[must_use]
    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        match &self.0 {
            Private::Ed25519(key) => key.sign(message).to_bytes().to_vec(),
            Private::Ecdsa(key) => {
                let signature: p256::ecdsa::DerSignature = key.sign(message);
                signature.as_bytes().to_vec()
            }
        }
    }

    /// The half others know.
    #[must_use]
    pub fn public(&self) -> PublicKey {
        PublicKey(match &self.0 {
            Private::Ed25519(key) => Public::Ed25519(key.verifying_key()),
            Private::Ecdsa(key) => Public::Ecdsa(*key.verifying_key()),
        })
    }

    /// Which kind it is.
    #[must_use]
    pub const fn key_type(&self) -> KeyType {
        match self.0 {
            Private::Ed25519(_) => KeyType::Ed25519,
            Private::Ecdsa(_) => KeyType::Ecdsa,
        }
    }

    /// Its bytes as kept on disk, private half and all.
    ///
    /// # Errors
    ///
    /// When a P-256 key cannot be written as DER.
    pub fn to_protobuf_encoding(&self) -> Result<Zeroizing<Vec<u8>>, Unreadable> {
        let data = match &self.0 {
            Private::Ed25519(key) => key.to_keypair_bytes().to_vec(),
            Private::Ecdsa(key) => p256::SecretKey::from(key)
                .to_sec1_der()
                .map_err(|err| unreadable("an ECDSA key", err))?
                .to_vec(),
        };
        let mut written = Written {
            kind: self.key_type().into(),
            data,
        };
        let bytes = Zeroizing::new(written.encode_to_vec());
        zeroize::Zeroize::zeroize(&mut written.data);
        Ok(bytes)
    }

    /// The key `bytes` hold, as [`Self::to_protobuf_encoding`] writes it.
    ///
    /// # Errors
    ///
    /// When they hold none, or one of a kind the mesh does not use.
    pub fn from_protobuf_encoding(bytes: &[u8]) -> Result<Self, Unreadable> {
        let (kind, data) = Written::read(bytes)?;
        match kind {
            KeyType::Ed25519 => <[u8; 64]>::try_from(data.as_slice())
                .map_err(|err| unreadable("an Ed25519 key", err))
                .map(Zeroizing::new)
                .and_then(|pair| {
                    ed25519_dalek::SigningKey::from_keypair_bytes(&pair)
                        .map_err(|err| unreadable("an Ed25519 key", err))
                })
                .map(|key| Self(Private::Ed25519(key))),
            KeyType::Ecdsa => p256::SecretKey::from_sec1_der(&data)
                .map_err(|err| unreadable("an ECDSA key", err))
                .map(|key| Self(Private::Ecdsa(key.into()))),
            KeyType::Rsa | KeyType::Secp256k1 => Err(unused(kind)),
        }
    }
}

fn unused(kind: KeyType) -> Unreadable {
    unreadable("a key", format!("the mesh uses no {kind:?} keys"))
}

/// The half of a key others know, and check signatures by.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(Public);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Public {
    Ed25519(ed25519_dalek::VerifyingKey),
    Ecdsa(p256::ecdsa::VerifyingKey),
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({:?} {})", self.key_type(), self.to_peer_id())
    }
}

impl std::hash::Hash for PublicKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.encode_protobuf().hash(state);
    }
}

impl PublicKey {
    /// A P-256 key from its point (SEC 1, compressed or not), as a token
    /// tells it.
    ///
    /// # Errors
    ///
    /// When it is no point of the curve.
    pub fn ecdsa_from_point(point: &[u8]) -> Result<Self, Unreadable> {
        p256::ecdsa::VerifyingKey::from_sec1_bytes(point)
            .map_err(|err| unreadable("an ECDSA public key", err))
            .map(|key| Self(Public::Ecdsa(key)))
    }

    /// Whether `signature` is this key's, of `message`.
    #[must_use]
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        match &self.0 {
            Public::Ed25519(key) => ed25519_dalek::Signature::try_from(signature)
                .and_then(|signature| key.verify(message, &signature))
                .is_ok(),
            Public::Ecdsa(key) => p256::ecdsa::Signature::from_der(signature)
                .and_then(|signature| key.verify(message, &signature))
                .is_ok(),
        }
    }

    /// Which kind it is.
    #[must_use]
    pub const fn key_type(&self) -> KeyType {
        match self.0 {
            Public::Ed25519(_) => KeyType::Ed25519,
            Public::Ecdsa(_) => KeyType::Ecdsa,
        }
    }

    /// Its bytes, as certificates and requests hold it.
    #[must_use]
    pub fn encode_protobuf(&self) -> Vec<u8> {
        let data = match &self.0 {
            Public::Ed25519(key) => key.to_bytes().to_vec(),
            Public::Ecdsa(key) => [&P256_HEAD[..], key.to_sec1_point(false).as_bytes()].concat(),
        };
        Written {
            kind: self.key_type().into(),
            data,
        }
        .encode_to_vec()
    }

    /// The key `bytes` hold, as [`Self::encode_protobuf`] writes it.
    ///
    /// # Errors
    ///
    /// When they hold none, or one of a kind the mesh does not use.
    pub fn try_decode_protobuf(bytes: &[u8]) -> Result<Self, Unreadable> {
        let (kind, data) = Written::read(bytes)?;
        match kind {
            KeyType::Ed25519 => <[u8; 32]>::try_from(data.as_slice())
                .map_err(|err| unreadable("an Ed25519 public key", err))
                .and_then(|key| {
                    ed25519_dalek::VerifyingKey::from_bytes(&key)
                        .map_err(|err| unreadable("an Ed25519 public key", err))
                })
                .map(|key| Self(Public::Ed25519(key))),
            KeyType::Ecdsa => data
                .strip_prefix(&P256_HEAD)
                .filter(|point| point.len() == 65)
                .ok_or_else(|| unreadable("an ECDSA public key", "not a P-256 key's DER"))
                .and_then(Self::ecdsa_from_point),
            KeyType::Rsa | KeyType::Secp256k1 => Err(unused(kind)),
        }
    }

    /// The peer ID of the node whose key it is.
    #[must_use]
    pub fn to_peer_id(&self) -> PeerId {
        let key = self.encode_protobuf();
        if key.len() <= MOST_INLINE {
            PeerId::holding(INLINE, &key)
        } else {
            PeerId::holding(HASHED, &Sha256::digest(&key))
        }
    }
}

/// A node's name on the mesh (`12D3KooW…`, `Qm…`): its public key, or for
/// a key longer than an Ed25519 one, its hash.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PeerId {
    /// [`INLINE`] or [`HASHED`].
    how: u8,
    len: u8,
    /// `len` bytes, then zeros.
    held: [u8; MOST_INLINE],
}

impl PeerId {
    /// `bytes` has at most [`MOST_INLINE`].
    fn holding(how: u8, bytes: &[u8]) -> Self {
        let mut held = [0; MOST_INLINE];
        let len = bytes.len().min(MOST_INLINE);
        held[..len].copy_from_slice(&bytes[..len]);
        Self {
            how,
            len: u8::try_from(len).unwrap_or(u8::MAX),
            held,
        }
    }

    /// An ID that is no node's, for tests.
    #[cfg(test)]
    pub(crate) fn random() -> Self {
        Self::holding(INLINE, &rand::random::<[u8; 32]>())
    }

    fn held(&self) -> &[u8] {
        &self.held[..usize::from(self.len)]
    }

    /// Its bytes, as certificates and signed messages hold it.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        [&[self.how, self.len], self.held()].concat()
    }

    /// The ID `bytes` hold, as [`Self::to_bytes`] gives them.
    ///
    /// # Errors
    ///
    /// When they are none.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Unreadable> {
        let bad = |why| Err(unreadable("a peer ID", why));
        let [how, len, held @ ..] = bytes else {
            return bad("too short");
        };
        if usize::from(*len) != held.len() {
            return bad("not as long as it says");
        }
        match (*how, held.len()) {
            (INLINE, ..=MOST_INLINE) | (HASHED, 32) => Ok(Self::holding(*how, held)),
            (INLINE | HASHED, _) => bad("of the wrong length"),
            _ => bad("neither a key nor its SHA-256"),
        }
    }

    /// The public key, when the ID holds it: an Ed25519 one's does.
    #[must_use]
    pub fn key(&self) -> Option<PublicKey> {
        (self.how == INLINE)
            .then(|| PublicKey::try_decode_protobuf(self.held()).ok())
            .flatten()
    }
}

/// To libp2p's types and back, where the swarm still wants them.
impl From<PeerId> for libp2p::PeerId {
    #[allow(clippy::expect_used, reason = "every ID of ours is one of libp2p's")]
    fn from(id: PeerId) -> Self {
        Self::from_bytes(&id.to_bytes()).expect("a peer ID is libp2p's to the byte")
    }
}

impl From<libp2p::PeerId> for PeerId {
    fn from(id: libp2p::PeerId) -> Self {
        // One that is neither a key nor a SHA-256 is no node's: an ID
        // nobody can have, so nothing knows it.
        Self::from_bytes(&id.to_bytes()).unwrap_or_else(|_| Self::holding(INLINE, &[]))
    }
}

impl TryFrom<&Keypair> for libp2p::identity::Keypair {
    type Error = String;

    fn try_from(key: &Keypair) -> Result<Self, String> {
        let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
        Self::from_protobuf_encoding(&bytes).map_err(|err| err.to_string())
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&bs58::encode(self.to_bytes()).into_string())
    }
}

impl fmt::Debug for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PeerId({self})")
    }
}

impl FromStr for PeerId {
    type Err = Unreadable;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bytes = bs58::decode(text)
            .into_vec()
            .map_err(|err| unreadable("a peer ID", err))?;
        Self::from_bytes(&bytes)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use libp2p::identity as theirs;

    fn hex(bytes: &[u8]) -> String {
        use fmt::Write as _;
        bytes.iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
    }

    /// A key libp2p wrote is the same key here, and one written here the
    /// same there: bytes, ID, text and signatures.
    #[test]
    fn keys_and_ids_are_libp2ps_to_the_byte() {
        for n in 0..40 {
            let (their, ours) = if n % 2 == 0 {
                let their = theirs::Keypair::generate_ed25519();
                let ours = Keypair::from_protobuf_encoding(&their.to_protobuf_encoding().unwrap());
                (their, ours.unwrap())
            } else if n % 4 == 1 {
                let their = theirs::Keypair::generate_ecdsa();
                let ours = Keypair::from_protobuf_encoding(&their.to_protobuf_encoding().unwrap());
                (their, ours.unwrap())
            } else {
                let ours = Keypair::generate_ecdsa();
                let their =
                    theirs::Keypair::from_protobuf_encoding(&ours.to_protobuf_encoding().unwrap());
                (their.unwrap(), ours)
            };
            assert_eq!(
                *ours.to_protobuf_encoding().unwrap(),
                their.to_protobuf_encoding().unwrap()
            );
            let (key, theirs_public) = (ours.public(), their.public());
            assert_eq!(key.encode_protobuf(), theirs_public.encode_protobuf());
            assert_eq!(
                PublicKey::try_decode_protobuf(&theirs_public.encode_protobuf()).unwrap(),
                key
            );
            let (id, their_id) = (key.to_peer_id(), theirs_public.to_peer_id());
            assert_eq!(id.to_bytes(), their_id.to_bytes());
            assert_eq!(id.to_string(), their_id.to_string());
            assert_eq!(their_id.to_string().parse::<PeerId>().unwrap(), id);
            assert_eq!(PeerId::from_bytes(&their_id.to_bytes()).unwrap(), id);
            // Both sign the same bytes: neither draws a number to do it.
            let (signed, theirs_signed) = (ours.sign(b"hello"), their.sign(b"hello").unwrap());
            assert_eq!(signed, theirs_signed);
            assert!(key.verify(b"hello", &theirs_signed));
            assert!(theirs_public.verify(b"hello", &signed));
            assert!(!key.verify(b"hullo", &signed) && !key.verify(b"hello", &signed[1..]));
        }
    }

    /// The same, held to values written down: what is on people's disks
    /// must still read once libp2p is not here to compare with.
    #[test]
    fn keys_and_ids_stay_what_they_were() {
        let key = Keypair::ed25519_from_seed(&[7; 32]);
        let token = Keypair(Private::Ecdsa(
            p256::ecdsa::SigningKey::from_slice(&[7; 32]).unwrap(),
        ));
        let now = [key, token].map(|key| {
            [
                key.public().to_peer_id().to_string(),
                hex(&key.to_protobuf_encoding().unwrap()),
                hex(&key.sign(b"hello")),
            ]
        });
        let then = [
            [
                "12D3KooWRawPbxPtP1eZaJpumGnyWX2DcUyd3RQnydr3eAto4Az7",
                concat!(
                    "0801124007070707070707070707070707070707070707070707070707070707",
                    "07070707ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea69",
                    "1446d22c"
                ),
                concat!(
                    "359a315920d9541c3cc2a1dd1839f3e40bf23358a1d93a6ebd8303c0310ceb50",
                    "25e679222ab016b4d822c5001e787e00c0ceaa6ac3c6e80248a944bd47104f0c"
                ),
            ],
            [
                "QmTYA9UebbztUdrrPXdThRNXxLdJszAXVqRCWy6Do3DUH1",
                concat!(
                    "0803127930770201010420070707070707070707070707070707070707070707",
                    "0707070707070707070707a00a06082a8648ce3d030107a144034200041e1853",
                    "2fd4754c02f3041d9c75ceb33b83ffd81ac7ce4fe882ccb1c98bc5896ea46c31",
                    "1c4e2ff40dd96a3653e6e45445d32dfe486eced75c7a90c6a18881c0a3"
                ),
                concat!(
                    "3045022100a75ec4b912e7212d050fe9c449235c6b2365f4980b92cc701b2a22",
                    "98889f62f3022070226a1aeeb9fd7d1964aae88c877ad0cf41560732163175ea",
                    "e71f56e4f230da"
                ),
            ],
        ];
        assert_eq!(now, then);
    }

    #[test]
    fn only_an_ed25519_id_holds_its_key() {
        let (key, token) = (Keypair::generate_ed25519(), Keypair::generate_ecdsa());
        assert_eq!(key.public().to_peer_id().key(), Some(key.public()));
        assert_eq!(token.public().to_peer_id().key(), None);
        assert_eq!(PeerId::random().key(), None);
    }

    #[test]
    fn what_is_no_key_or_id_is_refused() {
        let key = Keypair::generate_ed25519();
        let id = key.public().to_peer_id();
        let bytes = id.to_bytes();
        let long = [&bytes[..], &[0]].concat();
        let sha = |len: u8| [&[HASHED, len][..], &vec![1; len.into()]].concat();
        for bad in [
            &[][..],
            &[0],
            &bytes[..9],
            &long,
            &sha(31),
            &sha(33),
            &[1, 1, 1],
        ] {
            assert!(PeerId::from_bytes(bad).is_err(), "{bad:?}");
        }
        assert!(PeerId::from_bytes(&sha(32)).is_ok());
        assert!("".parse::<PeerId>().is_err() && "0OIl".parse::<PeerId>().is_err());

        let written = |kind, data: &[u8]| {
            let data = data.to_vec();
            Written { kind, data }.encode_to_vec()
        };
        for kind in [0, 2, 9] {
            assert!(PublicKey::try_decode_protobuf(&written(kind, &[1; 32])).is_err());
            assert!(Keypair::from_protobuf_encoding(&written(kind, &[1; 32])).is_err());
        }
        for len in [0, 31, 33, 91] {
            assert!(PublicKey::try_decode_protobuf(&written(1, &vec![1; len])).is_err());
            assert!(PublicKey::try_decode_protobuf(&written(3, &vec![1; len])).is_err());
            assert!(Keypair::from_protobuf_encoding(&written(3, &vec![1; len])).is_err());
        }
        // A pair whose halves are not one key's.
        let mut pair = key.to_protobuf_encoding().unwrap().to_vec();
        *pair.last_mut().unwrap() ^= 1;
        assert!(Keypair::from_protobuf_encoding(&pair).is_err());
    }

    #[test]
    fn a_key_printed_shows_no_secret() {
        let key = Keypair::ed25519_from_seed(&[7; 32]);
        let shown = format!("{key:?}");
        assert!(shown.contains("12D3KooW"), "{shown}");
        assert!(
            !shown.contains("7, 7") && !shown.contains("0707"),
            "{shown}"
        );
    }
}
