//! The mesh's keys kept sealed to a `YubiKey`: in imux store's database
//! while it runs (`store.mesh.*key*`), and in the mesh's state folder as
//! its copy, for when no store answers. A key is sealed here, before it
//! goes to either: the database never holds one open.
//!
//! What unlocks them is a key on a token: a `YubiKey`'s PIV slot (`9d`
//! its usual one), made to want a touch. The state folder's `unlock` says
//! which (`pkcs11 MODULE SLOT POINT`, no secret in it). A key is sealed to
//! the token's public key, so sealing needs no token; opening needs the
//! token to agree the secret (ECDH): its PIN (PKCS#11 shows a private key
//! only once logged in) and a touch. Nothing on the disk opens the keys.
//!
//! A machine with no token set up keeps its node key as it always did,
//! open in the state folder (`key`, mode 0600), and never in the store.
//!
//! A sealed key is text, `imux-sealed-1:piv:SLOT:` and, in base64, a
//! throwaway P-256 public key (65 bytes), a 24-byte nonce and the key
//! sealed with XChaCha20-Poly1305 under the secret that throwaway key
//! agrees with the token's (hashed with both public keys), its name bound
//! in (a key sealed as one name never opens as another).

use std::path::{Path, PathBuf};

use base64::Engine as _;
use chacha20poly1305::aead::{Aead as _, Payload};
use chacha20poly1305::{KeyInit as _, XChaCha20Poly1305, XNonce};
use libp2p::identity::Keypair;
use serde_json::{Value, json};
use sha2::Digest as _;

use crate::config;
use crate::stored;

/// How a sealed key begins.
pub const SEALED: &str = "imux-sealed-1:piv:";

/// The unlock in the state folder: which token's key.
pub const UNLOCK: &str = "unlock";

/// The node's key, sealed, in the state folder: the store's copy.
pub const NODE_SEALED: &str = "key.sealed";

/// The node's key, open: a machine's with no token set up.
pub const NODE_PLAIN: &str = "key";

/// The node's key's name in the store.
pub const NODE: &str = "node";

/// What seals and opens the keys on this machine: a token's key, by its
/// module, its slot and its public key's point.
pub struct Unlock {
    module: PathBuf,
    slot: String,
    point: Vec<u8>,
}

impl std::fmt::Debug for Unlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unlock")
            .field("module", &self.module)
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

impl Unlock {
    /// The unlock in `path`; none when there is none (no token set up).
    pub fn read(path: &Path) -> Result<Option<Self>, String> {
        let shown = path.display();
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("{shown}: {err}")),
        };
        Self::from_text(text.trim())
            .map(Some)
            .ok_or_else(|| format!("{shown}: not an unlock (pkcs11 MODULE SLOT POINT)"))
    }

    fn from_text(text: &str) -> Option<Self> {
        let rest = text.strip_prefix("pkcs11 ")?;
        // The module's path may hold spaces: the slot and point last.
        let mut words = rest.rsplitn(3, ' ');
        let point = hex(words.next()?)?;
        let slot = words.next()?.to_owned();
        let module = PathBuf::from(words.next()?);
        Some(Self {
            module,
            slot,
            point,
        })
    }

    fn to_text(&self) -> String {
        format!(
            "pkcs11 {} {} {}",
            self.module.display(),
            self.slot,
            to_hex(&self.point)
        )
    }

    /// The key on the token `module` finds, in `slot`: its public key read
    /// (no PIN, no touch).
    pub fn token(module: &Path, slot: &str) -> Result<Self, String> {
        let token = crate::token::Token::open(module, slot, None)?;
        Ok(Self {
            module: module.to_path_buf(),
            slot: slot.to_owned(),
            point: token.point().to_vec(),
        })
    }

    /// Written over the unlock in `path`, whole.
    pub fn write(&self, path: &Path) -> Result<(), String> {
        imux_kernel::dirs::write_whole(path, format!("{}\n", self.to_text()).as_bytes())
            .map_err(|err| format!("{}: {err}", path.display()))
    }

    /// What it is, as `imux mesh key list` says it.
    #[must_use]
    pub fn said(&self) -> Value {
        json!({ "module": self.module.display().to_string(), "slot": self.slot })
    }

    /// `plain` sealed as `name`, to the token's key: no token needed.
    pub fn seal(&self, name: &str, plain: &[u8]) -> Result<String, String> {
        let theirs = p256::PublicKey::from_sec1_bytes(&self.point)
            .map_err(|_| format!("{name}: the token's key is not P-256"))?;
        let ours = loop {
            if let Ok(secret) = p256::SecretKey::from_slice(&rand::random::<[u8; 32]>()) {
                break secret;
            }
        };
        let ours_point = ours.public_key().to_sec1_bytes().to_vec();
        let shared = p256::ecdh::diffie_hellman(ours.to_nonzero_scalar(), theirs.as_affine());
        let key = token_key(shared.raw_secret_bytes(), &ours_point, &self.point);
        let nonce: [u8; 24] = rand::random();
        let sealed = cipher(&key)
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plain,
                    aad: name.as_bytes(),
                },
            )
            .map_err(|_| format!("{name}: could not be sealed"))?;
        let mut bytes = ours_point;
        bytes.extend_from_slice(&nonce);
        bytes.extend_from_slice(&sealed);
        Ok(format!(
            "{SEALED}{}:{}",
            self.slot,
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ))
    }

    /// Key `name` opened from `sealed` by the token, in the slot it names,
    /// logged in with `pin`: a touch.
    pub fn open(&self, name: &str, sealed: &str, pin: Option<&str>) -> Result<Vec<u8>, String> {
        let not = || format!("{name}: not a sealed key");
        let body = sealed.strip_prefix(SEALED).ok_or_else(not)?;
        let (slot, body) = body.split_once(':').ok_or_else(not)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body.trim())
            .map_err(|_| not())?;
        if bytes.len() < 65 + 24 {
            return Err(not());
        }
        let (ours, rest) = bytes.split_at(65);
        let (nonce, sealed) = rest.split_at(24);
        let token = crate::token::Token::open_to(&self.module, slot, pin, Some(&self.point))?;
        eprintln!("imux mesh: touch the YubiKey to open the mesh's key {name}");
        let shared = token.agree(ours)?;
        let key = token_key(&shared, ours, token.point());
        let nonce = <[u8; 24]>::try_from(nonce).map_err(|_| not())?;
        cipher(&key)
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: name.as_bytes(),
                },
            )
            .map_err(|_| format!("{name}: does not open with the key in {slot} (another token's?)"))
    }
}

/// The PIV PIN asked on the terminal, not shown as it is typed: none
/// when there is no terminal.
#[must_use]
pub fn ask_pin() -> Option<String> {
    use std::io::{IsTerminal as _, Read as _};
    if !std::io::stdin().is_terminal() {
        return None;
    }
    eprint!("The YubiKey's PIV PIN: ");
    crossterm::terminal::enable_raw_mode().ok()?;
    let mut pin = String::new();
    for byte in std::io::BufReader::new(std::io::stdin()).bytes() {
        match byte {
            Ok(b'\r' | b'\n') | Err(_) => break,
            // Ctrl+C: nothing given.
            Ok(3) => {
                pin.clear();
                break;
            }
            Ok(8 | 127) => {
                pin.pop();
            }
            Ok(byte) => pin.push(char::from(byte)),
        }
    }
    let _ = crossterm::terminal::disable_raw_mode();
    eprintln!();
    (!pin.is_empty()).then_some(pin)
}

fn cipher(key: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(&(*key).into())
}

/// The key a token's agreed secret seals with: hashed with both public
/// keys, so it is this pair's alone.
fn token_key(shared: &[u8], ours: &[u8], theirs: &[u8]) -> [u8; 32] {
    let mut hash = sha2::Sha256::new();
    hash.update(b"imux-sealed-1 piv");
    hash.update(shared);
    hash.update(ours);
    hash.update(theirs);
    hash.finalize().into()
}

/// Bytes as hex text.
fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// Hex text as bytes.
pub(crate) fn hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Where the node's key is kept and asked for.
#[derive(Clone)]
pub struct Place {
    /// The imux program, to ask the store through.
    pub imux: PathBuf,
    /// The session whose store is asked (none: imux's own choice).
    pub session: Option<String>,
    /// The mesh's state folder.
    pub dir: PathBuf,
    /// The `YubiKey`'s PIN, when given: else `IMUX_PKCS11_PIN`, else asked
    /// on the terminal when `ask`.
    pub pin: Option<String>,
    /// Whether the PIN may be asked on the terminal (a shell command's
    /// place; never the session's node's).
    pub ask: bool,
}

/// Shown with the PIN left out: a `Place` printed (a log, an error) never
/// shows it.
impl std::fmt::Debug for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Place")
            .field("imux", &self.imux)
            .field("session", &self.session)
            .field("dir", &self.dir)
            .field("pin", &self.pin.as_ref().map(|_| "…"))
            .field("ask", &self.ask)
            .finish()
    }
}

/// What says a key could not be opened for want of the `YubiKey`'s PIN: the
/// node waits, locked, for `imux mesh unlock`.
pub const LOCKED: &str = "without the PIN";

impl Place {
    /// The PIN to open a sealed key with.
    fn pin(&self) -> Option<String> {
        self.pin
            .clone()
            .or_else(|| std::env::var("IMUX_PKCS11_PIN").ok())
            .or_else(|| if self.ask { ask_pin() } else { None })
    }

    /// The token this machine's keys are sealed to; none when no token is
    /// set up.
    pub fn unlock(&self) -> Result<Option<Unlock>, String> {
        Unlock::read(&self.dir.join(UNLOCK))
    }

    /// The node's key. With a token set up: its sealed copy in the state
    /// folder (no store asked), else the store's (its copy written), else
    /// the open file's, taken in. With none: the open file, made when
    /// there is none, as always.
    pub fn node_key(&self) -> Result<Keypair, String> {
        let open = self.dir.join(NODE_PLAIN);
        let Some(unlock) = self.unlock()? else {
            if self.dir.join(NODE_SEALED).exists() {
                return Err(format!(
                    "{}: the node's key is sealed to a YubiKey, and {} names none",
                    self.dir.join(NODE_SEALED).display(),
                    self.dir.join(UNLOCK).display(),
                ));
            }
            return config::key(&open);
        };
        // A failure is never taken for "none": a key made then would be a
        // new identity in the old one's place. Only a copy not there, and
        // a store that answered it holds none, are.
        let sealed_at = self.dir.join(NODE_SEALED);
        match std::fs::read_to_string(&sealed_at) {
            Ok(sealed) => {
                let key = opened(&unlock, sealed.trim(), self.pin().as_deref())?;
                self.no_other_plain(&key)?;
                return Ok(key);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("{}: {err}", sealed_at.display())),
        }
        let held = self.ask("store.mesh.sealed", &json!({ "name": NODE }));
        if let Ok(answer) = &held
            && let Some(sealed) = answer["sealed"].as_str()
        {
            let key = opened(&unlock, sealed, self.pin().as_deref())?;
            self.no_other_plain(&key)?;
            self.keep_copy(sealed)?;
            return Ok(key);
        }
        // Set up, never sealed (the token set, the key file put back):
        // the file taken in now. Made only when neither the folder nor the
        // store, which answered, holds one: the node's first.
        let key = if open.exists() {
            config::existing_key(&open)?
        } else if let Err(why) = held {
            return Err(format!(
                "{}: no sealed copy here, and the store did not answer ({why}): start the session (its store keeps the node's key) and try again",
                sealed_at.display()
            ));
        } else {
            config::key(&open)?
        };
        self.take_in(&unlock, &key)?;
        Ok(key)
    }

    /// `key` made the node's key, sealed to `unlock`'s token: into the
    /// store (when one answers) and the state folder; opened again (a
    /// touch) before the open file is removed, so a key that would not
    /// open is never the only one left.
    pub fn take_in(&self, unlock: &Unlock, key: &Keypair) -> Result<(), String> {
        let plain = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
        let sealed = unlock.seal(NODE, &plain)?;
        if unlock.open(NODE, &sealed, self.pin().as_deref())? != plain {
            return Err("the sealed key did not open as it was".to_owned());
        }
        let params = json!({
            "name": NODE,
            "kind": kind(key),
            "public": key.public().to_peer_id().to_string(),
            "sealed": sealed,
        });
        // The copy is what counts: a store that cannot take it now is
        // given it as it comes up (`give_store`).
        match self.ask("store.mesh.seal", &params) {
            Ok(_) => {}
            Err(err) if stored::absent(&err) || err.contains("no session") => {}
            Err(err) => eprintln!("imux mesh: the store takes the sealed key later: {err}"),
        }
        self.keep_copy(&sealed)?;
        let open = self.dir.join(NODE_PLAIN);
        match std::fs::remove_file(&open) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("{}: {err}", open.display())),
        }
    }

    /// The sealed copy in the state folder given to the store when the
    /// store holds none (it was sealed while no store ran): no touch, it
    /// stays sealed. Nothing to give with no token set up.
    pub fn give_store(&self, key: &Keypair) -> Result<(), String> {
        let Ok(sealed) = std::fs::read_to_string(self.dir.join(NODE_SEALED)) else {
            return Ok(());
        };
        // The store's the same as the folder's, or given it: the folder's
        // is the one the node runs with (it is read first), so a store
        // left behind (slow when the key was imported or sealed again)
        // is brought up to it, never left to bring an old key back.
        let held = self.ask("store.mesh.sealed", &json!({ "name": NODE }))?;
        if held["sealed"].as_str() == Some(sealed.trim()) {
            return Ok(());
        }
        let params = json!({
            "name": NODE,
            "kind": kind(key),
            "public": key.public().to_peer_id().to_string(),
            "sealed": sealed.trim(),
        });
        self.ask("store.mesh.seal", &params).map(drop)
    }

    /// `key` made the node's key on a machine with no token set up: the
    /// open file, written over.
    pub fn keep_open(&self, key: &Keypair) -> Result<(), String> {
        let open = self.dir.join(NODE_PLAIN);
        let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
        imux_kernel::dirs::write_whole(&open, &bytes)
            .map_err(|err| format!("{}: {err}", open.display()))
    }

    /// What `imux mesh key list` says: the store's keys (none when no
    /// store answers), the token they are sealed to, and what the state
    /// folder holds.
    #[must_use]
    pub fn list(&self) -> Value {
        let store = self
            .ask("store.mesh.keys", &json!({}))
            .unwrap_or(Value::Null);
        let has = |file: &str| self.dir.join(file).exists();
        let unlock = match self.unlock() {
            Ok(Some(unlock)) => unlock.said(),
            Ok(None) => Value::Null,
            Err(err) => json!({ "error": err }),
        };
        json!({
            "store": store,
            "yubikey": unlock,
            "folder": {
                "path": self.dir.display().to_string(),
                "sealed": has(NODE_SEALED),
                "open": has(NODE_PLAIN),
            },
        })
    }

    /// The peer ID of the node key the store keeps sealed, read without
    /// opening it: none when the store does not answer or holds none.
    #[must_use]
    pub fn sealed_id(&self) -> Option<String> {
        let keys = self.ask("store.mesh.keys", &json!({})).ok()?;
        keys.get(0)?.get("public")?.as_str().map(str::to_owned)
    }

    /// The sealed key's copy in the state folder, written whole.
    fn keep_copy(&self, sealed: &str) -> Result<(), String> {
        let copy = self.dir.join(NODE_SEALED);
        imux_kernel::dirs::write_whole(&copy, format!("{sealed}\n").as_bytes())
            .map_err(|err| format!("{}: {err}", copy.display()))
    }

    /// An open key file beside the sealed one: removed when it is the same
    /// key, refused when it is another (which one is the node's is the
    /// person's to say).
    fn no_other_plain(&self, key: &Keypair) -> Result<(), String> {
        let open = self.dir.join(NODE_PLAIN);
        if !open.exists() {
            return Ok(());
        }
        let other = config::existing_key(&open)?;
        if other.public() == key.public() {
            return std::fs::remove_file(&open).map_err(|err| format!("{}: {err}", open.display()));
        }
        Err(format!(
            "{}: another key ({}) than the node's sealed one ({}): `imux mesh key import {0}` makes it the node's, or remove it to keep the sealed one",
            open.display(),
            other.public().to_peer_id(),
            key.public().to_peer_id(),
        ))
    }

    fn ask(&self, method: &str, params: &Value) -> Result<Value, String> {
        stored::call(&self.imux, self.session.as_deref(), method, params)
    }
}

/// The node's key opened from `sealed`.
fn opened(unlock: &Unlock, sealed: &str, pin: Option<&str>) -> Result<Keypair, String> {
    let plain = unlock.open(NODE, sealed, pin)?;
    Keypair::from_protobuf_encoding(&plain).map_err(|err| format!("{NODE}: {err}"))
}

/// A key's kind, as the store lists it.
fn kind(key: &Keypair) -> &'static str {
    match key.key_type() {
        libp2p::identity::KeyType::Ed25519 => "ed25519",
        libp2p::identity::KeyType::Ecdsa => "ecdsa",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(clippy::expect_used, reason = "tests")]
    fn an_unlock_names_its_token_and_nothing_secret() {
        let text = "pkcs11 /usr/lib/x86_64-linux-gnu/libykcs11.so 9d 04ab";
        let unlock = Unlock::from_text(text).expect("an unlock");
        assert_eq!(unlock.slot, "9d");
        assert_eq!(unlock.point, vec![0x04, 0xab]);
        assert_eq!(unlock.to_text(), text);
        // A module's path with spaces in it.
        let spaced = Unlock::from_text("pkcs11 /opt/my keys/lib.so 9a 00").expect("an unlock");
        assert_eq!(spaced.module, PathBuf::from("/opt/my keys/lib.so"));
        // A key file's hex is no unlock, nor half a line.
        assert!(Unlock::from_text(&"ab".repeat(32)).is_none());
        assert!(Unlock::from_text("pkcs11 9d").is_none());
    }

    #[test]
    #[expect(clippy::expect_used, reason = "tests")]
    fn sealed_to_a_token_s_key_needs_its_private_half_to_open() {
        // The token's key, here in software: sealing needs its public
        // key only, and what was sealed opens with its secret.
        let token = p256::SecretKey::from_slice(&[9; 32]).expect("a key");
        let point = token.public_key().to_sec1_bytes().to_vec();
        let unlock = Unlock {
            module: PathBuf::new(),
            slot: "9d".to_owned(),
            point: point.clone(),
        };
        let sealed = unlock.seal("node", b"secret").expect("sealed");
        assert!(sealed.starts_with("imux-sealed-1:piv:9d:"), "{sealed}");
        assert!(!sealed.contains("secret"));
        assert_ne!(unlock.seal("node", b"secret").expect("sealed"), sealed);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(sealed.trim_start_matches("imux-sealed-1:piv:9d:"))
            .expect("base64");
        let (ours, rest) = bytes.split_at(65);
        let (nonce, body) = rest.split_at(24);
        let theirs = p256::PublicKey::from_sec1_bytes(ours).expect("a point");
        let shared = p256::ecdh::diffie_hellman(token.to_nonzero_scalar(), theirs.as_affine());
        let key = token_key(shared.raw_secret_bytes(), ours, &point);
        let nonce = <[u8; 24]>::try_from(nonce).expect("24 bytes");
        let open = |name: &str| {
            cipher(&key).decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: body,
                    aad: name.as_bytes(),
                },
            )
        };
        assert_eq!(open("node").expect("opened"), b"secret");
        // Another name: refused.
        assert!(open("ca").is_err());
    }

    #[test]
    fn with_no_yubikey_the_node_key_stays_an_open_file() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("imux-vault-node-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let place = Place {
            imux: dir.join("no-imux"),
            session: None,
            dir: dir.clone(),
            pin: None,
            ask: false,
        };
        let first = place.node_key()?;
        assert!(dir.join(NODE_PLAIN).exists(), "made open, as always");
        assert_eq!(place.node_key()?.public(), first.public());
        assert!(!dir.join(NODE_SEALED).exists());
        // A sealed copy with no token named: said, never a new key made.
        std::fs::write(dir.join(NODE_SEALED), "imux-sealed-1:piv:9d:AAAA")
            .map_err(|e| e.to_string())?;
        let refused = place.node_key().err().unwrap_or_default();
        assert!(refused.contains("sealed to a YubiKey"), "{refused}");
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
