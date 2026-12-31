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
//! A machine with no token set up keeps its node key in the system's
//! keychain (`keychain`), as `mesh/node/ID`, and never in the store; the
//! state folder's `node.id` says which ID is the node's, so a keychain
//! emptied is an error and never a new node in the old one's place. A key
//! an older imux left open in the state folder (`key`) is moved there.
//!
//! A sealed key is text, `imux-sealed-1:piv:SLOT:` and, in base64, a
//! throwaway P-256 public key (65 bytes), a 24-byte nonce and the key
//! sealed with XChaCha20-Poly1305 under the secret that throwaway key
//! agrees with the token's (hashed with both public keys), its name bound
//! in (a key sealed as one name never opens as another).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::identity::Keypair;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead as _, Payload};
use chacha20poly1305::{KeyInit as _, XChaCha20Poly1305, XNonce};
use serde_json::{Value, json};
use sha2::Digest as _;

use crate::config;
use crate::identity::PeerId;
use crate::keychain::Keychain;
use crate::stored;

/// How a sealed key begins.
pub const SEALED: &str = "imux-sealed-1:piv:";

/// The unlock in the state folder: which token's key.
pub const UNLOCK: &str = "unlock";

/// The node's key, sealed, in the state folder: the store's copy.
pub const NODE_SEALED: &str = "key.sealed";

/// The node's key, open, as older versions kept it.
pub const NODE_PLAIN: &str = "key";

/// The open key once it is in the keychain: no longer read, the person's
/// to delete.
pub const NODE_MOVED: &str = "key.moved";

/// Whose key the keychain keeps for this state folder: the node's ID.
pub const NODE_ID: &str = "node.id";

/// The new key of a rotation under way: its ID when the keychain keeps
/// it, itself when it is sealed to a token.
pub(crate) const NEXT: &str = "node.next";

/// The node's key as systemd may give it (`LoadCredentialEncrypted`).
pub const CREDENTIAL: &str = "imux-mesh-node";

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
        imux_kernel::complain!("imux mesh: touch the YubiKey to open the mesh's key {name}");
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
    imux_kernel::complain!("");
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
    /// Where the key is kept on a machine with no token set up.
    pub keychain: Keychain,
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
            .field("keychain", &self.keychain)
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
    /// the open file's or the keychain's, taken in. With none: the one
    /// systemd gives, else the keychain's.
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
            return match credential()? {
                Some(key) => Ok(key),
                None => self.keychain_key().map_err(|err| {
                    if err.contains(crate::keychain::NONE) {
                        format!("{err}: keep the key on a YubiKey (imux mesh key seal), or give it with systemd (LoadCredentialEncrypted={CREDENTIAL})")
                    } else {
                        err
                    }
                }),
            };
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
        } else if let Some(id) = self.kept_id()? {
            self.kept(id)?
        } else if let Err(why) = held {
            return Err(format!(
                "{}: no sealed copy here, and the store did not answer ({why}): start the session (its store keeps the node's key) and try again",
                sealed_at.display()
            ));
        } else {
            Keypair::generate_ed25519()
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
        if unlock.open(NODE, &sealed, self.pin().as_deref())? != *plain {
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
            Err(err) => {
                imux_kernel::complain!("imux mesh: the store takes the sealed key later: {err}");
            }
        }
        self.keep_copy(&sealed)?;
        remove(&self.dir.join(NODE_PLAIN))?;
        if let Some(id) = self.kept_id()? {
            self.keychain.delete(&entry(id), self.wait())?;
            remove(&self.dir.join(NODE_ID))?;
        }
        Ok(())
    }

    /// The node's key on a machine with no token: the keychain's, an open
    /// file from an older version moved there first; made when there is
    /// neither. One at a time (`key.lock`), so two starting at once end
    /// with the same key.
    fn keychain_key(&self) -> Result<Keypair, String> {
        let _lock = self.lock()?;
        let open = self.dir.join(NODE_PLAIN);
        let filed = if open.exists() {
            Some(config::existing_key(&open)?)
        } else {
            None
        };
        let key = match (self.kept_id()?, filed) {
            (Some(id), None) => return self.kept(id),
            (Some(id), Some(filed)) => {
                let other = filed.public().to_peer_id();
                if other != id {
                    return Err(format!(
                        "{}: another key ({other}) than the node's in the keychain ({id}): an imux of 0.0.5 or before makes one when it runs the mesh after this one. Remove the file to keep the node's own, the one its peers know; `imux mesh key import {0}` makes the file's the node's instead",
                        open.display(),
                    ));
                }
                // Moved, and cut off before the file was put aside.
                let key = self.kept(id)?;
                node_put_aside(&open)?;
                return Ok(key);
            }
            (None, filed) => filed.unwrap_or_else(Keypair::generate_ed25519),
        };
        self.put(&key)?;
        if open.exists() {
            node_put_aside(&open)?;
        }
        Ok(key)
    }

    /// `key` in the keychain, read back, and then said to be the node's.
    fn put(&self, key: &Keypair) -> Result<(), String> {
        let id = key.public().to_peer_id();
        let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
        self.keychain.set(&entry(id), &bytes, self.wait())?;
        self.write(NODE_ID, &format!("{id}\n"))
    }

    /// The ID of the node whose key the keychain keeps for this folder.
    pub fn kept_id(&self) -> Result<Option<PeerId>, String> {
        self.id_in(NODE_ID)
    }

    fn id_in(&self, file: &str) -> Result<Option<PeerId>, String> {
        let path = self.dir.join(file);
        match std::fs::read_to_string(&path) {
            Ok(text) => text
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| format!("{}: not a peer ID", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("{}: {err}", path.display())),
        }
    }

    /// `id`'s key from the keychain, which must hold it.
    fn kept(&self, id: PeerId) -> Result<Keypair, String> {
        let bytes = self.keychain.get(&entry(id), self.wait())?.ok_or_else(|| {
            format!(
                "the system keychain holds no key for this node ({id}): bring it back with imux mesh key import FILE, or remove {} to begin as a new node",
                self.dir.join(NODE_ID).display()
            )
        })?;
        let key = Keypair::from_protobuf_encoding(&bytes)
            .map_err(|err| format!("the system keychain's {}: {err}", entry(id)))?;
        if key.public().to_peer_id() == id {
            Ok(key)
        } else {
            Err(format!(
                "the system keychain's {} is another key",
                entry(id)
            ))
        }
    }

    /// How long the keychain is waited for: a person at a command has the
    /// time to unlock it, the session's node starts without.
    fn wait(&self) -> Duration {
        if self.ask {
            Duration::from_secs(60)
        } else {
            crate::keychain::SHORT
        }
    }

    fn write(&self, file: &str, text: &str) -> Result<(), String> {
        let path = self.dir.join(file);
        imux_kernel::dirs::write_whole(&path, text.as_bytes())
            .map_err(|err| format!("{}: {err}", path.display()))
    }

    /// The folder's lock for its key, held until dropped.
    fn lock(&self) -> Result<std::fs::File, String> {
        let path = self.dir.join("key.lock");
        let said = |err: std::io::Error| format!("{}: {err}", path.display());
        imux_kernel::dirs::private_dir(&self.dir).map_err(said)?;
        let lock = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::Append)
            .map_err(said)?;
        lock.lock().map_err(said)?;
        Ok(lock)
    }

    /// A rotation's new key kept before any peer hears of it: sealed to
    /// the token, or in the keychain beside the node's.
    pub fn keep_next(&self, key: &Keypair) -> Result<(), String> {
        let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
        let id = key.public().to_peer_id();
        let text = if let Some(unlock) = self.unlock()? {
            unlock.seal(NODE, &bytes)?
        } else {
            self.keychain.set(&entry(id), &bytes, self.wait())?;
            id.to_string()
        };
        self.write(NEXT, &format!("{text}\n"))
    }

    /// The new key a rotation kept and did not put in place.
    pub fn next(&self) -> Result<Keypair, String> {
        let path = self.dir.join(NEXT);
        let text = std::fs::read_to_string(&path).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => {
                "no rotation left a key behind: name a file to import".to_owned()
            }
            _ => format!("{}: {err}", path.display()),
        })?;
        if text.starts_with(SEALED) {
            let unlock = self.unlock()?.ok_or("no YubiKey is set up to open it")?;
            return opened(&unlock, text.trim(), self.pin().as_deref());
        }
        self.kept(self.id_in(NEXT)?.ok_or("no key kept")?)
    }

    /// The rotation's key no longer waits: in place, or not to be used.
    pub fn drop_next(&self) -> Result<(), String> {
        let path = self.dir.join(NEXT);
        let sealed = std::fs::read_to_string(&path).is_ok_and(|text| text.starts_with(SEALED));
        if !sealed
            && let Some(id) = self.id_in(NEXT)?
            && self.kept_id()? != Some(id)
        {
            self.keychain.delete(&entry(id), self.wait())?;
        }
        remove(&path)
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

    /// `key` made the node's key on a machine with no token set up: in the
    /// keychain, and the one it had taken out once it is.
    pub fn keep(&self, key: &Keypair) -> Result<(), String> {
        let _lock = self.lock()?;
        let was = self.kept_id()?;
        self.put(key)?;
        let open = self.dir.join(NODE_PLAIN);
        if open.exists() {
            node_put_aside(&open)?;
        }
        match was {
            Some(was) if was != key.public().to_peer_id() => {
                self.keychain.delete(&entry(was), self.wait())
            }
            _ => Ok(()),
        }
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
                "moved": has(NODE_MOVED),
            },
            "keychain": match self.kept_id() {
                Ok(id) => json!(id.map(|id| id.to_string())),
                Err(err) => json!({ "error": err }),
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
            "{}: another key ({}) than the node's sealed one ({}): remove the file to keep the sealed one, the one its peers know; `imux mesh key import {0}` makes the file's the node's instead",
            open.display(),
            other.public().to_peer_id(),
            key.public().to_peer_id(),
        ))
    }

    fn ask(&self, method: &str, params: &Value) -> Result<Value, String> {
        stored::call(&self.imux, self.session.as_deref(), method, params)
    }
}

/// What the keychain keeps `id`'s key as.
pub(crate) fn entry(id: PeerId) -> String {
    format!("mesh/node/{id}")
}

/// The key systemd gives the service imux runs in, when it gives one: a
/// file in memory only, there while the service runs.
fn credential() -> Result<Option<Keypair>, String> {
    crate::keychain::credential(CREDENTIAL)?
        .map(|bytes| {
            Keypair::from_protobuf_encoding(&bytes).map_err(|err| format!("{CREDENTIAL}: {err}"))
        })
        .transpose()
}

/// The open key's file, its key safe in the keychain, out of the way:
/// kept for the person to delete, and no longer read.
fn node_put_aside(open: &Path) -> Result<(), String> {
    let moved = put_aside(open)?;
    imux_kernel::complain!(
        "imux mesh: the node's key is in the system keychain now; the old file is {}, delete it once the mesh runs",
        moved.display()
    );
    Ok(())
}

/// Key file `path`, its key safe elsewhere, renamed `PATH.moved`: where
/// it is now.
pub fn put_aside(path: &Path) -> Result<PathBuf, String> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".moved");
    let moved = path.with_file_name(name);
    std::fs::rename(path, &moved).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(moved)
}

/// Whether the keychain holds the key in file `path`, set aside there (a
/// node's, a CA's, or a joined network's): the file is not the only one.
pub fn in_keychain(path: &Path) -> Result<bool, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.contains(".pnet.") {
        return network_key_kept(path);
    }
    let key = config::existing_key(path)?;
    let id = key.public().to_peer_id();
    for name in [entry(id), ca_entry(id)] {
        let held = crate::keychain::here().get(&name, crate::keychain::SHORT)?;
        let held = held.and_then(|bytes| Keypair::from_protobuf_encoding(&bytes).ok());
        if held.is_some_and(|held| held.public() == key.public()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the network key in file `path` is the one the configuration
/// names in the keychain.
fn network_key_kept(path: &Path) -> Result<bool, String> {
    let file = std::fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let toml = config::default_path().ok_or("neither XDG_CONFIG_HOME nor HOME is set")?;
    let config = stored::fallback(&toml, crate::records::Records::here().as_ref())?;
    let named = config.as_ref().and_then(|config| config["pnet"].as_str());
    named
        .and_then(|named| named.strip_prefix(crate::keychain::NAMED))
        .map_or(Ok(false), |name| {
            crate::join::kept_key(name).map(|held| held.trim() == file.trim())
        })
}

/// `path` gone, there or not.
fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {err}", path.display()))
        }
        _ => Ok(()),
    }
}

/// Whether the CA's key `file` names is the keychain's: one in imux's own
/// folder. A folder the person names (a disk kept offline, a server's)
/// keeps its keys in files.
#[must_use]
pub fn ours(file: &Path) -> bool {
    config::state_dir().is_some_and(|state| file.parent() == Some(&state.join("ca")))
}

/// Beside where a CA's key file would be: whose key the keychain keeps.
fn ca_id_file(file: &Path) -> PathBuf {
    file.with_extension("id")
}

/// Whether there is a CA's key `file` names, in the keychain or a file.
#[must_use]
pub fn has_ca_key(file: &Path) -> bool {
    file.exists() || (ours(file) && ca_id_file(file).exists())
}

/// The CA's key `file` names, which must be there. One an older imux left
/// open in its own folder is moved to the keychain first; used from its
/// file, and said, when no keychain takes it.
pub fn ca_key(file: &Path) -> Result<Keypair, String> {
    if file.exists() || !ours(file) {
        let key = config::existing_key(file)?;
        if ours(file) {
            match keep_ca_key(file, &key).and_then(|()| put_aside(file)) {
                Ok(moved) => imux_kernel::complain!(
                    "imux mesh: the CA's key is in the system keychain now; the old file is {}, delete it once a certificate is signed",
                    moved.display()
                ),
                Err(why) => {
                    imux_kernel::complain!("imux mesh: the CA's key stays in its file: {why}");
                }
            }
        }
        return Ok(key);
    }
    let id_file = ca_id_file(file);
    let id: PeerId = match std::fs::read_to_string(&id_file) {
        Ok(text) => text
            .trim()
            .parse()
            .map_err(|_| format!("{}: not a key's ID", id_file.display()))?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("{}: no key there", file.display()));
        }
        Err(err) => return Err(format!("{}: {err}", id_file.display())),
    };
    let bytes = crate::keychain::here()
        .get(&ca_entry(id), crate::keychain::SHORT)?
        .ok_or_else(|| format!("the system keychain holds no key for this CA ({id})"))?;
    let key = Keypair::from_protobuf_encoding(&bytes)
        .map_err(|err| format!("the system keychain's {}: {err}", ca_entry(id)))?;
    if key.public().to_peer_id() == id {
        Ok(key)
    } else {
        Err(format!(
            "the system keychain's {} is another key",
            ca_entry(id)
        ))
    }
}

/// The CA's key `file` names, made (P-256) when there is none.
pub fn make_ca_key(file: &Path) -> Result<Keypair, String> {
    if has_ca_key(file) {
        return ca_key(file);
    }
    if !ours(file) {
        return config::key_of_kind(file, true);
    }
    let key = Keypair::generate_ecdsa();
    keep_ca_key(file, &key)?;
    Ok(key)
}

pub(crate) fn ca_entry(id: PeerId) -> String {
    format!("mesh/ca/{id}")
}

fn keep_ca_key(file: &Path, key: &Keypair) -> Result<(), String> {
    let id = key.public().to_peer_id();
    let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
    crate::keychain::here().set(&ca_entry(id), &bytes, crate::keychain::SHORT)?;
    let id_file = ca_id_file(file);
    imux_kernel::dirs::write_whole(&id_file, format!("{id}\n").as_bytes())
        .map_err(|err| format!("{}: {err}", id_file.display()))
}

/// The node's key opened from `sealed`.
fn opened(unlock: &Unlock, sealed: &str, pin: Option<&str>) -> Result<Keypair, String> {
    let plain = unlock.open(NODE, sealed, pin)?;
    Keypair::from_protobuf_encoding(&plain).map_err(|err| format!("{NODE}: {err}"))
}

/// A key's kind, as the store lists it.
fn kind(key: &Keypair) -> &'static str {
    match key.key_type() {
        crate::identity::KeyType::Ed25519 => "ed25519",
        crate::identity::KeyType::Ecdsa => "ecdsa",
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

    fn place(name: &str) -> Place {
        let dir = std::env::temp_dir().join(format!("imux-vault-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Place {
            imux: dir.join("no-imux"),
            session: None,
            keychain: Keychain::Folder(dir.join("keychain")),
            dir: dir.join("mesh"),
            pin: None,
            ask: false,
        }
    }

    fn gone(place: &Place) {
        let _ = std::fs::remove_dir_all(place.dir.parent().unwrap_or(&place.dir));
    }

    fn refused(place: &Place) -> String {
        place.node_key().err().unwrap_or_default()
    }

    #[test]
    fn with_no_yubikey_the_node_key_is_the_keychain_s() -> Result<(), String> {
        let place = place("kept");
        let first = place.node_key()?;
        assert_eq!(place.node_key()?.public(), first.public());
        assert!(!place.dir.join(NODE_PLAIN).exists(), "no open file");
        // Another folder's node is another node, in the same keychain.
        let other = Place {
            dir: place.dir.with_file_name("other"),
            ..place.clone()
        };
        assert_ne!(other.node_key()?.public(), first.public());
        assert_eq!(place.node_key()?.public(), first.public());
        // A sealed copy with no token named: said, never a new key made.
        place.write(NODE_SEALED, "imux-sealed-1:piv:9d:AAAA")?;
        assert!(refused(&place).contains("sealed to a YubiKey"));
        gone(&place);
        Ok(())
    }

    #[test]
    fn a_keychain_locked_or_emptied_never_makes_a_new_node() -> Result<(), String> {
        let place = place("locked");
        let key = place.node_key()?;
        let Keychain::Folder(chain) = &place.keychain else {
            return Err("a folder".to_owned());
        };
        std::fs::write(chain.join("LOCKED"), "").map_err(|e| e.to_string())?;
        assert!(refused(&place).contains(crate::keychain::CLOSED));
        // Nor when the folder is new: no answer is not "none".
        let fresh = Place {
            dir: place.dir.with_file_name("fresh"),
            ..place.clone()
        };
        assert!(refused(&fresh).contains(crate::keychain::CLOSED));
        assert!(!fresh.dir.join(NODE_ID).exists());
        remove(&chain.join("LOCKED"))?;
        assert_eq!(place.node_key()?.public(), key.public());
        std::fs::remove_dir_all(chain).map_err(|e| e.to_string())?;
        assert!(refused(&place).contains("holds no key for this node"));
        // Brought back.
        place.keep(&key)?;
        assert_eq!(place.node_key()?.public(), key.public());
        gone(&place);
        Ok(())
    }

    #[test]
    fn an_older_version_s_open_key_moves_to_the_keychain() -> Result<(), String> {
        let place = place("moved");
        let open = place.dir.join(NODE_PLAIN);
        let key = config::key(&open)?;
        let bytes = std::fs::read(&open).map_err(|e| e.to_string())?;
        assert_eq!(place.node_key()?.public(), key.public());
        assert!(!open.exists());
        let moved = std::fs::read(place.dir.join(NODE_MOVED)).map_err(|e| e.to_string())?;
        assert!(moved == bytes, "the old file as it was");
        // Cut off before the file was put aside: finished.
        std::fs::rename(place.dir.join(NODE_MOVED), &open).map_err(|e| e.to_string())?;
        assert_eq!(place.node_key()?.public(), key.public());
        assert!(!open.exists());
        // Another key put there: whose the node is, the person says.
        config::key(&open)?;
        assert!(refused(&place).contains("another key"));
        assert_eq!(place.kept_id()?, Some(key.public().to_peer_id()));
        gone(&place);
        Ok(())
    }

    #[test]
    fn two_starting_at_once_are_one_node() -> Result<(), String> {
        let place = place("once");
        let ids = std::thread::scope(|scope| {
            let starts: Vec<_> = (0..8).map(|_| scope.spawn(|| place.node_key())).collect();
            starts
                .into_iter()
                .map(|start| start.join().map_err(|_| "a start".to_owned())?)
                .map(|key| key.map(|key| key.public().to_peer_id()))
                .collect::<Result<std::collections::BTreeSet<_>, String>>()
        })?;
        assert_eq!(ids.len(), 1, "{ids:?}");
        gone(&place);
        Ok(())
    }

    #[test]
    fn a_rotation_s_key_waits_and_is_put_in_place_or_dropped() -> Result<(), String> {
        let place = place("next");
        let old = place.node_key()?;
        let new = Keypair::generate_ed25519();
        assert!(place.next().is_err());
        place.keep_next(&new)?;
        assert_eq!(place.node_key()?.public(), old.public());
        place.drop_next()?;
        let held = |key: &Keypair| {
            place
                .keychain
                .get(&entry(key.public().to_peer_id()), place.wait())
                .map(|held| held.is_some())
        };
        assert!(!held(&new)?, "refused: not left behind");
        place.keep_next(&new)?;
        assert_eq!(place.next()?.public(), new.public());
        place.keep(&new)?;
        place.drop_next()?;
        assert_eq!(place.node_key()?.public(), new.public());
        assert!(held(&new)? && !held(&old)?);
        gone(&place);
        Ok(())
    }
}
