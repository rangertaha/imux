//! The database's key: 32 random bytes in the system's keychain, as
//! `store/ID`; the database's folder says which ID is its own (`key.id`),
//! so a keychain emptied is an error and never a database made anew over
//! one that is there. Where there is no keychain, systemd may give the
//! key (`LoadCredentialEncrypted=imux-store`); with neither the store does
//! not start: what it keeps holds typed passwords, never written plain.

use std::path::Path;
use std::time::Duration;

use imux_kernel::keychain::{self, Keychain};

/// The database's key, as `SQLCipher` takes it: `x'HEX'`, no passphrase to
/// stretch.
pub(crate) type Key = zeroize::Zeroizing<String>;

/// Whose key the keychain keeps for this database.
const ID: &str = "key.id";

/// The key as systemd may give it: 32 bytes.
const CREDENTIAL: &str = "imux-store";

/// How long the keychain is waited for: the store is its own program, and
/// a person may be unlocking it.
const WAIT: Duration = Duration::from_secs(60);

/// `bytes` as `SQLCipher` takes a key.
fn raw(bytes: &[u8]) -> Result<Key, String> {
    use std::fmt::Write as _;
    if bytes.len() != 32 {
        return Err(format!(
            "the database's key is {} bytes, not 32",
            bytes.len()
        ));
    }
    let mut key = Key::new(String::with_capacity(67));
    key.push_str("x'");
    for byte in bytes {
        let _ = write!(key, "{byte:02x}");
    }
    key.push('\'');
    Ok(key)
}

/// The keychain asked: a folder beside a unit test's database, never a
/// person's.
fn here(folder: &Path) -> Keychain {
    #[cfg(test)]
    return Keychain::Folder(folder.join("keychain"));
    #[cfg(not(test))]
    {
        let _ = folder;
        Keychain::here()
    }
}

/// SQLite started, whole, by one thread, the others waiting: it calls
/// itself started before `SQLCipher` in it is, and a database another
/// thread opens in between is refused its key. Here, as no encrypted
/// database is opened without a key.
fn started() -> Result<(), String> {
    static STARTED: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    STARTED
        .get_or_init(|| {
            use sqlx::Connection as _;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|err| err.to_string())?
                .block_on(async {
                    sqlx::SqliteConnection::connect("sqlite::memory:")
                        .await?
                        .close()
                        .await
                })
                .map_err(|err: sqlx::Error| format!("SQLite does not start: {err}"))
        })
        .clone()
}

/// The key of the database in `folder`; made when it has none and
/// `encrypted` says no database needs the one missing.
pub(crate) fn key(folder: &Path, encrypted: bool) -> Result<Key, String> {
    key_in(&here(folder), WAIT, folder, encrypted)
}

/// [`key`], of keychain `chain`, waited for as long as `wait`.
pub(crate) fn key_in(
    chain: &Keychain,
    wait: Duration,
    folder: &Path,
    encrypted: bool,
) -> Result<Key, String> {
    started()?;
    if let Some(given) = keychain::credential(CREDENTIAL)? {
        return raw(&given);
    }
    let path = folder.join(ID);
    let id = match std::fs::read_to_string(&path) {
        Ok(id) => Some(id.trim().to_owned()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    if let Some(id) = id {
        return match chain.get(&format!("store/{id}"), wait).map_err(asked)? {
            Some(bytes) => raw(&bytes),
            None if !encrypted => make(chain, wait, &path),
            None => Err(format!(
                "the system keychain no longer holds the key of {}: what it keeps cannot be read. Bring the keychain back, or move the folder away to begin afresh",
                folder.display()
            )),
        };
    }
    if encrypted {
        return Err(format!(
            "{}: gone, and the database is encrypted: which key opens it is not known",
            path.display()
        ));
    }
    make(chain, wait, &path)
}

/// The keychain's entry the key of the database in `folder` is, if one
/// is noted there.
pub(crate) fn entry(folder: &Path) -> Result<Option<String>, String> {
    let path = folder.join(ID);
    match std::fs::read_to_string(&path) {
        Ok(id) => Ok(Some(format!("store/{}", id.trim()))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("{}: {err}", path.display())),
    }
}

/// A new key in the keychain, `path` then saying which.
fn make(chain: &Keychain, wait: Duration, path: &Path) -> Result<Key, String> {
    let bytes = zeroize::Zeroizing::new(rand::random::<[u8; 32]>());
    let id = format!("{:032x}", rand::random::<u128>());
    chain
        .set(&format!("store/{id}"), &*bytes, wait)
        .map_err(asked)?;
    imux_kernel::dirs::write_whole(path, format!("{id}\n").as_bytes())
        .map_err(|err| format!("{}: {err}", path.display()))?;
    raw(&*bytes)
}

/// Why the keychain gave no key, and what to do where there is none.
fn asked(err: String) -> String {
    if err.contains(keychain::NONE) {
        format!(
            "{err}: the database is encrypted, its key kept there; without one, give it with systemd (LoadCredentialEncrypted={CREDENTIAL}, 32 random bytes)"
        )
    } else {
        err
    }
}
