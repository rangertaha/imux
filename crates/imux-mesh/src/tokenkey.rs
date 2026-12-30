//! A node whose own key is on a token (a `YubiKey`, over PKCS#11): it
//! never leaves it. The node runs with a key made at each start, in
//! memory only, and its own key signs a session certificate for that one,
//! a day at a time; peers admit the chain (session, node, CA) as any
//! other (`docs/pki.md`). Unlocked with the token's PIN and a touch
//! (`imux mesh unlock`); renewed with a third of its day left, a touch
//! asked for each time (the slot's touch policy CACHED).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::identity::PublicKey;
use serde::{Deserialize, Serialize};

use crate::cert::{self, Cert, Kind};

/// In the mesh's state folder: where the node's key is, when on a token.
pub const MARK: &str = "key.token";

/// The slot a node's key is in by default: PIV's "card authentication",
/// never a person's (9a), a CA's (9c) or the one keys are sealed to (9d).
pub const SLOT: &str = "9e";

/// How long a session certificate lasts.
pub const DAY: u64 = 24 * 60 * 60;

/// How long after a renewal that failed (no touch) it is tried again.
pub const RETRY: Duration = Duration::from_mins(10);

/// What says the node's key is on a token: it waits, locked, for
/// `imux mesh unlock`.
pub const ON_TOKEN: &str = "the node's key is on a token";

/// Where the key is: the token's PKCS#11 module, and the slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Where {
    /// The module (`libykcs11.so`).
    pub pkcs11: PathBuf,
    /// The slot (`9e`).
    pub slot: String,
}

impl Where {
    /// As the state folder `dir` says it: none, the key is not on a token.
    ///
    /// # Errors
    /// The mark there and unreadable: never taken for "not on a token",
    /// which would make the node a new key of its own.
    pub fn read(dir: &Path) -> Result<Option<Self>, String> {
        let path = dir.join(MARK);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|err| format!("{}: {err}", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("{}: {err}", path.display())),
        }
    }

    /// Kept in the state folder `dir`.
    ///
    /// # Errors
    /// Not written.
    pub fn write(&self, dir: &Path) -> Result<(), String> {
        let path = dir.join(MARK);
        let text = serde_json::to_string_pretty(self).map_err(|err| err.to_string())?;
        imux_kernel::dirs::write_whole(&path, text.as_bytes())
            .map_err(|err| format!("{}: {err}", path.display()))
    }

    /// The key's public key, read without the PIN.
    ///
    /// # Errors
    /// No token, or no key in the slot.
    pub fn public(&self) -> Result<PublicKey, String> {
        let token = crate::token::Token::open(&self.pkcs11, &self.slot, None)?;
        Ok(cert::Signer::public(&token))
    }
}

/// The token and its PIN, held for the node's renewals.
#[derive(Clone)]
pub struct NodeToken {
    /// Where the key is.
    pub at: Where,
    /// Shared by its copies: the PIN given anew reaches the node's.
    held: Arc<Mutex<Held>>,
}

/// What a [`NodeToken`] is opened with.
struct Held {
    pin: String,
    /// The key's point, once it signed: from then on only the token that
    /// has it is tried, whichever others are in.
    point: Option<Vec<u8>>,
    /// Why the PIN was not taken: never tried again (three wrong ones
    /// lock the token), another is asked for.
    refused: Option<String>,
    /// Another PIN was given, and no signature tried since.
    anew: bool,
}

/// Shown with the PIN left out.
impl std::fmt::Debug for NodeToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeToken")
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl NodeToken {
    /// The token at `at`, opened with `pin` from now on.
    #[must_use]
    pub fn new(at: Where, pin: String) -> Self {
        let held = Held {
            pin,
            point: None,
            refused: None,
            anew: false,
        };
        Self {
            at,
            held: Arc::new(Mutex::new(held)),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Why its PIN was not taken, if it was not: it signs nothing until
    /// it is given another ([`Self::give_pin`]).
    #[must_use]
    pub fn refused(&self) -> Option<String> {
        self.held().refused.clone()
    }

    /// Opened with `pin` from now on.
    pub fn give_pin(&self, pin: String) {
        let mut held = self.held();
        held.pin = pin;
        held.refused = None;
        held.anew = true;
    }

    /// Whether another PIN was given since this was last asked.
    #[must_use]
    pub fn given_anew(&self) -> bool {
        std::mem::take(&mut self.held().anew)
    }

    /// A session certificate for `key` from `now`, for a [`DAY`], signed
    /// on the token: its PIN, and a touch. It asks for admin, and gets
    /// no more than the node's own certificate gives ([`cert::check`]).
    /// Slow (the touch waited for): never on a thread that may not wait.
    ///
    /// # Errors
    /// No token, a wrong PIN, no touch.
    pub fn sign(&self, key: &PublicKey, now: u64) -> Result<Cert, String> {
        let (pin, point) = {
            let held = self.held();
            if let Some(why) = &held.refused {
                return Err(why.clone());
            }
            (held.pin.clone(), held.point.clone())
        };
        let opened = crate::token::Token::open_to(
            &self.at.pkcs11,
            &self.at.slot,
            Some(&pin),
            point.as_deref(),
        );
        let token = match opened {
            Ok(token) => token,
            Err(why) => {
                if why.contains(crate::token::PIN_REFUSED) {
                    self.held().refused = Some(why.clone());
                }
                return Err(why);
            }
        };
        let mut body = cert::body(Kind::Session, &host(), key, "admin", now, 0);
        body.not_after = now.saturating_add(DAY);
        let session = Cert::sign(&body, &token)?;
        self.held().point = Some(token.point().to_vec());
        Ok(session)
    }
}

/// Whether session certificate `session` is due for renewal at `now`: a
/// third or less of its time left, or unreadable.
#[must_use]
pub fn due(session: &Cert, now: u64) -> bool {
    session.body().map_or(true, |body| {
        let whole = body.not_after.saturating_sub(body.not_before);
        body.not_after.saturating_sub(now) <= whole / 3
    })
}

/// This machine's name, for a session certificate's: `HOSTNAME`, else
/// `/etc/hostname`'s.
#[must_use]
pub fn host() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|name| name.trim().to_owned())
        })
        .unwrap_or_else(|| "node".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_is_kept_and_read_back_and_a_bad_mark_is_never_none() {
        let dir = std::env::temp_dir().join(format!("imux-tokenkey-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(Where::read(&dir), Ok(None));
        let at = Where {
            pkcs11: PathBuf::from("/usr/lib/libykcs11.so"),
            slot: SLOT.to_owned(),
        };
        at.write(&dir).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(Where::read(&dir), Ok(Some(at)));
        std::fs::write(dir.join(MARK), "{").unwrap_or_else(|err| panic!("{err}"));
        assert!(Where::read(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_is_due_with_a_third_of_its_day_left() {
        let key = crate::identity::Keypair::generate_ed25519();
        let now = 1_800_000_000;
        let mut body = cert::body(Kind::Session, "db1", &key.public(), "admin", now, 0);
        body.not_before = now;
        body.not_after = now + DAY;
        let session = Cert::sign(&body, &key).unwrap_or_else(|err| panic!("{err}"));
        assert!(!due(&session, now + 15 * 3600));
        assert!(due(&session, now + 16 * 3600));
        assert!(due(&session, now + 2 * DAY));
    }

    #[test]
    fn the_pin_is_never_shown() {
        let token = NodeToken::new(
            Where {
                pkcs11: PathBuf::from("/m.so"),
                slot: SLOT.to_owned(),
            },
            "123456".to_owned(),
        );
        assert!(!format!("{token:?}").contains("123456"));
    }

    #[test]
    fn a_pin_refused_is_not_tried_again_until_another_is_given() {
        let at = Where {
            pkcs11: PathBuf::from("/m.so"),
            slot: SLOT.to_owned(),
        };
        let token = NodeToken::new(at, "1".to_owned());
        let nodes = token.clone();
        token.held().refused = Some("the PIN: wrong".to_owned());
        let key = crate::identity::Keypair::generate_ed25519().public();
        // Said at once: the module, which is not there, is never opened.
        let said = nodes.sign(&key, 0).err();
        assert_eq!(said.as_deref(), Some("the PIN: wrong"));
        assert!(!nodes.given_anew());
        token.give_pin("2".to_owned());
        assert_eq!(nodes.refused(), None);
        assert!(nodes.given_anew() && !nodes.given_anew());
    }
}
