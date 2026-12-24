//! The system's keychain: the Secret Service on Linux (GNOME Keyring,
//! `KWallet`, `KeePassXC`), Keychain on macOS, Credential Manager on
//! Windows. Where a machine keeps its secrets: a mesh node's keys, the
//! database's.
//!
//! Each answer is waited for on a thread of its own and for so long only:
//! a locked keychain asks the person on their desktop, who may be away.

use std::sync::mpsc;
use std::time::Duration;

use zeroize::Zeroizing;

/// The entries' service: the program they are kept for.
const SERVICE: &str = "imux";

/// What says the keychain is there and closed: unlocked, it may answer.
pub const CLOSED: &str = "the system keychain is locked";

/// How the configuration names a secret kept here (`pnet =
/// "keychain:NAME"`), in place of a file's path.
pub const NAMED: &str = "keychain:";

/// How long a session's node waits for an answer.
pub const SHORT: Duration = Duration::from_secs(5);

/// What says there is no keychain to ask: most servers and containers.
pub const NONE: &str = "no system keychain answers";

/// The secret systemd gives the service imux runs in as `name`
/// (`LoadCredentialEncrypted=NAME`), when it gives one: a file in memory
/// only, there while the service runs.
pub fn credential(name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") else {
        return Ok(None);
    };
    let path = std::path::Path::new(&dir).join(name);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("{}: {err}", path.display())),
    }
}

/// A keychain, and where it is.
#[derive(Clone, Debug)]
pub enum Keychain {
    /// The system's.
    System,
    /// A folder of open files, for tests: no released build has it.
    #[cfg(debug_assertions)]
    Folder(std::path::PathBuf),
}

/// Something done with one entry.
enum Job {
    Get,
    Set(Zeroizing<Vec<u8>>),
    Delete,
}

impl Keychain {
    /// The system's; in a debug build, the folder `IMUX_KEYCHAIN_DIR`
    /// names instead, so that a test never touches a person's.
    #[must_use]
    pub fn here() -> Self {
        #[cfg(debug_assertions)]
        if let Some(dir) = std::env::var_os("IMUX_KEYCHAIN_DIR") {
            return Self::Folder(dir.into());
        }
        Self::System
    }

    /// The secret kept as `name`; none only when the keychain answered
    /// that it holds none.
    pub fn get(&self, name: &str, wait: Duration) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        self.asked(name, Job::Get, wait)
    }

    /// `secret` kept as `name`, over what was, and read back.
    pub fn set(&self, name: &str, secret: &[u8], wait: Duration) -> Result<(), String> {
        self.asked(name, Job::Set(Zeroizing::new(secret.to_vec())), wait)?;
        match self.get(name, wait)? {
            Some(kept) if *kept == *secret => Ok(()),
            _ => Err(format!(
                "the system keychain did not give {name} back as it was"
            )),
        }
    }

    /// Nothing kept as `name` any more.
    pub fn delete(&self, name: &str, wait: Duration) -> Result<(), String> {
        self.asked(name, Job::Delete, wait).map(drop)
    }

    fn asked(
        &self,
        name: &str,
        job: Job,
        wait: Duration,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let (answer, answered) = mpsc::sync_channel(1);
        let (keychain, entry) = (self.clone(), name.to_owned());
        std::thread::Builder::new()
            .name("keychain".to_owned())
            .spawn(move || {
                let _ = answer.send(keychain.done(&entry, job));
            })
            .map_err(|err| format!("the system keychain: {err}"))?;
        answered.recv_timeout(wait).unwrap_or_else(|_| {
            Err(format!(
                "{CLOSED}, or does not answer: unlock it (log in on the desktop), then try again"
            ))
        })
    }

    fn done(&self, name: &str, job: Job) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        match self {
            Self::System => system(name, job),
            #[cfg(debug_assertions)]
            Self::Folder(dir) => folder(dir, name, job).map_err(|err| format!("{name}: {err}")),
        }
    }
}

fn system(name: &str, job: Job) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    use keyring_core::{Entry, Error};
    let entry = store()
        .and_then(|store| Entry::new_in_store(&store, SERVICE, name))
        .map_err(|err| format!("{NONE} ({err})"))?;
    let done = match job {
        Job::Get => entry
            .get_secret()
            .map(|secret| Some(Zeroizing::new(secret))),
        Job::Set(secret) => entry.set_secret(&secret).map(|()| None),
        Job::Delete => entry.delete_credential().map(|()| None),
    };
    match done {
        Err(Error::NoEntry) => Ok(None),
        Err(Error::NoStorageAccess(err)) => Err(format!(
            "{CLOSED} ({err}): unlock it (log in on the desktop), then try again"
        )),
        // Never the error's own text for the rest: some carry the bytes.
        Err(Error::PlatformFailure(err)) => Err(format!("the system keychain: {err}")),
        Err(Error::Ambiguous(_)) => Err(format!("the system keychain holds {name} twice")),
        Err(_) => Err(format!("the system keychain could not take or give {name}")),
        Ok(secret) => Ok(secret),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn store() -> keyring_core::Result<std::sync::Arc<keyring_core::api::CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn store() -> keyring_core::Result<std::sync::Arc<keyring_core::api::CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(windows)]
fn store() -> keyring_core::Result<std::sync::Arc<keyring_core::api::CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(debug_assertions)]
fn folder(
    dir: &std::path::Path,
    name: &str,
    job: Job,
) -> std::io::Result<Option<Zeroizing<Vec<u8>>>> {
    let none = |err: std::io::Error| match err.kind() {
        std::io::ErrorKind::NotFound => Ok(None),
        _ => Err(err),
    };
    if dir.join("NONE").exists() {
        return Err(std::io::Error::other(NONE));
    }
    if dir.join("LOCKED").exists() {
        return Err(std::io::Error::other(CLOSED));
    }
    let path = dir.join(name.replace('/', "."));
    match job {
        Job::Get => std::fs::read(path).map_or_else(none, |held| Ok(Some(Zeroizing::new(held)))),
        Job::Set(secret) => {
            crate::dirs::private_dir(dir)?;
            crate::dirs::write_whole(&path, &secret).map(|()| None)
        }
        Job::Delete => std::fs::remove_file(path).map_or_else(none, |()| Ok(None)),
    }
}
