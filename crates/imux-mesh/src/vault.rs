//! The mesh's keys kept sealed: in imux store's database while it runs
//! (`store.mesh.*key*`), and in the mesh's state folder as its copy, for
//! when no store answers. A key is sealed here, before it goes to either:
//! the database never holds one open.
//!
//! What unlocks them is this machine's unlock key, a file of 32 random
//! bytes (`unlock` in the state folder, mode 0600), so a node starts on
//! its own after a reboot. A copy of the database, or of a backup, opens
//! nothing without it.
//!
//! A sealed key is text: `imux-sealed-1:file:` and, in base64, a 24-byte
//! nonce and the key sealed with XChaCha20-Poly1305 under the unlock key,
//! its name bound in (a key sealed as one name never opens as another).

use std::path::{Path, PathBuf};

use base64::Engine as _;
use chacha20poly1305::aead::{Aead as _, Payload};
use chacha20poly1305::{KeyInit as _, XChaCha20Poly1305, XNonce};
use libp2p::identity::Keypair;
use serde_json::{Value, json};

use crate::config;
use crate::stored;

/// How every sealed key begins, whatever unlocks it.
pub const SEALED: &str = "imux-sealed-1:";

/// A key sealed by the unlock key's file.
const BY_FILE: &str = "file:";

/// The unlock key's file in the state folder.
pub const UNLOCK: &str = "unlock";

/// The node's key, sealed, in the state folder: the store's copy.
pub const NODE_SEALED: &str = "key.sealed";

/// The node's key as it was kept before the store kept keys: taken in.
pub const NODE_PLAIN: &str = "key";

/// The node's key's name in the store.
pub const NODE: &str = "node";

/// What opens the keys sealed on this machine.
pub struct Unlock {
    key: [u8; 32],
}

impl std::fmt::Debug for Unlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unlock").finish_non_exhaustive()
    }
}

impl Unlock {
    /// The unlock key in `path`; an error when there is none, or others
    /// may read it.
    pub fn file(path: &Path) -> Result<Self, String> {
        let shown = path.display();
        let text = std::fs::read_to_string(path).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => format!(
                "{shown}: the unlock key is gone, so the keys sealed with it cannot be opened"
            ),
            _ => format!("{shown}: {err}"),
        })?;
        config::refuse_open(path)?;
        let bytes = hex(text.trim()).ok_or_else(|| format!("{shown}: not an unlock key"))?;
        let key = <[u8; 32]>::try_from(bytes.as_slice())
            .map_err(|_| format!("{shown}: not an unlock key"))?;
        Ok(Self { key })
    }

    /// The unlock key in `path`, made (mode 0600) when there is none.
    pub fn file_or_new(path: &Path) -> Result<Self, String> {
        if path.exists() {
            return Self::file(path);
        }
        let key: [u8; 32] = rand::random();
        let text = key.iter().fold(String::new(), |mut text, byte| {
            use std::fmt::Write as _;
            let _ = write!(text, "{byte:02x}");
            text
        });
        match config::write_private(path, format!("{text}\n").as_bytes()) {
            Ok(()) => Ok(Self { key }),
            // Made meanwhile by another: that one is the machine's.
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Self::file(path),
            Err(err) => Err(format!("{}: {err}", path.display())),
        }
    }

    /// `plain` sealed as `name`.
    pub fn seal(&self, name: &str, plain: &[u8]) -> Result<String, String> {
        let nonce: [u8; 24] = rand::random();
        let sealed = self
            .cipher()
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plain,
                    aad: name.as_bytes(),
                },
            )
            .map_err(|_| format!("{name}: could not be sealed"))?;
        let mut bytes = nonce.to_vec();
        bytes.extend_from_slice(&sealed);
        Ok(format!(
            "{SEALED}{BY_FILE}{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ))
    }

    /// Key `name` opened from `sealed`.
    pub fn open(&self, name: &str, sealed: &str) -> Result<Vec<u8>, String> {
        let body = sealed
            .strip_prefix(SEALED)
            .ok_or_else(|| format!("{name}: not a sealed key"))?;
        let body = body.strip_prefix(BY_FILE).ok_or_else(|| {
            format!("{name}: sealed by something other than this machine's unlock key")
        })?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body.trim())
            .map_err(|_| format!("{name}: not a sealed key"))?;
        if bytes.len() < 24 {
            return Err(format!("{name}: not a sealed key"));
        }
        let (nonce, sealed) = bytes.split_at(24);
        let nonce = <[u8; 24]>::try_from(nonce).map_err(|_| format!("{name}: not a sealed key"))?;
        self.cipher()
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: name.as_bytes(),
                },
            )
            .map_err(|_| {
                format!("{name}: does not open with this machine's unlock key (another machine's, or changed)")
            })
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&self.key.into())
    }
}

/// Hex text as bytes.
fn hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Where the node's key is kept and asked for.
#[derive(Debug, Clone)]
pub struct Place {
    /// The imux program, to ask the store through.
    pub imux: PathBuf,
    /// The session whose store is asked (none: imux's own choice).
    pub session: Option<String>,
    /// The mesh's state folder.
    pub dir: PathBuf,
}

impl Place {
    /// The node's key. Its sealed copy in the state folder when there is
    /// one (no store asked: a shell command's start stays quick); else
    /// the store's, its copy written; else, with a store answering, the
    /// key kept in the state folder before (or a new one) taken in,
    /// sealed into both and the open file removed; with no store, that
    /// open file as before, made when there is none.
    pub fn node_key(&self) -> Result<Keypair, String> {
        let copy = self.dir.join(NODE_SEALED);
        if let Ok(sealed) = std::fs::read_to_string(&copy) {
            let key = self.opened(sealed.trim())?;
            self.no_other_plain(&key)?;
            return Ok(key);
        }
        let asked = self.ask("store.mesh.sealed", &json!({ "name": NODE }));
        match asked {
            Ok(answer) => {
                if let Some(sealed) = answer["sealed"].as_str() {
                    let key = self.opened(sealed)?;
                    self.no_other_plain(&key)?;
                    self.keep_copy(sealed)?;
                    return Ok(key);
                }
                let key = config::key(&self.dir.join(NODE_PLAIN))?;
                self.take_in(&key)?;
                Ok(key)
            }
            Err(_) => config::key(&self.dir.join(NODE_PLAIN)),
        }
    }

    /// `key` made the node's key: sealed into the store (when one
    /// answers) and the state folder, the open file removed.
    pub fn take_in(&self, key: &Keypair) -> Result<(), String> {
        let plain = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
        let unlock = Unlock::file_or_new(&self.dir.join(UNLOCK))?;
        let sealed = unlock.seal(NODE, &plain)?;
        let params = json!({
            "name": NODE,
            "kind": kind(key),
            "public": key.public().to_peer_id().to_string(),
            "sealed": sealed,
        });
        match self.ask("store.mesh.seal", &params) {
            Ok(_) => {}
            Err(err) if stored::absent(&err) => {}
            Err(err) => return Err(format!("the store: {err}")),
        }
        self.keep_copy(&sealed)?;
        let open = self.dir.join(NODE_PLAIN);
        match std::fs::remove_file(&open) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(format!("{}: {err}", open.display())),
        }
    }

    /// What `imux mesh key list` says: the store's keys (none when no
    /// store answers) and what the state folder holds.
    #[must_use]
    pub fn list(&self) -> Value {
        let store = self
            .ask("store.mesh.keys", &json!({}))
            .unwrap_or(Value::Null);
        let has = |file: &str| self.dir.join(file).exists();
        json!({
            "store": store,
            "folder": {
                "path": self.dir.display().to_string(),
                "sealed": has(NODE_SEALED),
                "open": has(NODE_PLAIN),
                "unlock": has(UNLOCK),
            },
        })
    }

    fn opened(&self, sealed: &str) -> Result<Keypair, String> {
        let unlock = Unlock::file(&self.dir.join(UNLOCK))?;
        let plain = unlock.open(NODE, sealed)?;
        Keypair::from_protobuf_encoding(&plain).map_err(|err| format!("{NODE}: {err}"))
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
        let other = config::key(&open)?;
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
    fn a_sealed_key_opens_with_its_unlock_key_and_name_only() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("imux-vault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let unlock = Unlock::file_or_new(&dir.join(UNLOCK))?;
        // Made once: the same key read back.
        let again = Unlock::file_or_new(&dir.join(UNLOCK))?;
        let sealed = unlock.seal("node", b"secret")?;
        assert!(sealed.starts_with("imux-sealed-1:file:"), "{sealed}");
        assert!(!sealed.contains("secret"));
        assert_eq!(again.open("node", &sealed)?, b"secret");
        // Another name, another machine's key, a changed byte: refused.
        assert!(unlock.open("ca", &sealed).is_err());
        let other = Unlock { key: [7; 32] };
        assert!(other.open("node", &sealed).is_err());
        let mut changed = sealed.clone();
        changed.pop();
        changed.push(if sealed.ends_with('A') { 'B' } else { 'A' });
        assert!(unlock.open("node", &changed).is_err());
        assert!(unlock.open("node", "CAESQ").is_err());
        // Sealed twice, never the same text.
        assert_ne!(unlock.seal("node", b"secret")?, sealed);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn with_no_store_the_node_key_is_taken_in_and_sealed() -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("imux-vault-node-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // An imux whose session runs no store, saying so as imux does.
        let imux = dir.join("imux");
        std::fs::write(
            &imux,
            "#!/bin/sh\necho 'imux: no store extension is running' >&2\nexit 1\n",
        )
        .map_err(|e| e.to_string())?;
        std::fs::set_permissions(&imux, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
        let place = Place {
            imux,
            session: None,
            dir: dir.clone(),
        };
        let first = place.node_key()?;
        assert!(dir.join(NODE_PLAIN).exists(), "made open, as before");
        assert_eq!(place.node_key()?.public(), first.public());
        // Taken in: sealed beside, the open file gone, the same key.
        place.take_in(&first)?;
        assert!(!dir.join(NODE_PLAIN).exists());
        let sealed = std::fs::read_to_string(dir.join(NODE_SEALED)).map_err(|e| e.to_string())?;
        assert!(sealed.starts_with(SEALED));
        assert_eq!(place.node_key()?.public(), first.public());
        // Another open key put back beside it: refused, never taken.
        let other = Keypair::generate_ed25519();
        config::write_private(
            &dir.join(NODE_PLAIN),
            &other.to_protobuf_encoding().map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let refused = place.node_key().err().unwrap_or_default();
        assert!(refused.contains("imux mesh key import"), "{refused}");
        // The unlock key gone: said so.
        std::fs::remove_file(dir.join(NODE_PLAIN)).map_err(|e| e.to_string())?;
        std::fs::remove_file(dir.join(UNLOCK)).map_err(|e| e.to_string())?;
        let gone = place.node_key().err().unwrap_or_default();
        assert!(gone.contains("unlock key is gone"), "{gone}");
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
