//! What imux keeps itself, sessions' layouts and the notes: in its own
//! encrypted database (`imux_store::state`, in `kept/` of the state
//! folder), whose key the system keychain holds.
//!
//! Where no keychain answers (most servers and containers), or in an imux
//! built without the store, they are files, as they were before it. One
//! that is there and locked is waited for a moment as the session starts,
//! then asked again now and then: meanwhile what is in the database cannot
//! be read or written, and what is still a file is used as it is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[cfg(feature = "store")]
pub(crate) use imux_store::state::State;

/// The database's folder, in the state folder.
#[cfg(feature = "store")]
pub(crate) const FOLDER: &str = "kept";

/// How long a session starting waits for the keychain: less than `imux
/// new` waits for the session.
const WAIT: Duration = Duration::from_secs(3);

/// How often a keychain that gave no key is asked again.
const AGAIN: Duration = Duration::from_secs(20);

/// A build without the store: no database.
#[cfg(not(feature = "store"))]
#[derive(Debug)]
pub(crate) enum State {}

/// A database asked for.
enum Asked {
    Open(Arc<State>),
    /// No keychain here: files.
    Files,
    /// Why not, and when it was last tried.
    Not(String, Instant),
}

/// The databases asked for, by state folder: one, but in tests.
static ASKED: Mutex<Option<HashMap<PathBuf, Asked>>> = Mutex::new(None);

fn asked() -> MutexGuard<'static, Option<HashMap<PathBuf, Asked>>> {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The database of state folder `folder` (`$XDG_STATE_HOME/imux`), opened
/// the first time it is asked for; none where files are kept instead. One
/// that did not open is tried again later, on a thread of its own: no
/// caller but the first waits for a keychain.
pub(crate) fn state(folder: &Path) -> Result<Option<Arc<State>>, String> {
    let mut all = asked();
    let all = all.get_or_insert_default();
    if !all.contains_key(folder) {
        all.insert(folder.to_owned(), open(folder));
    }
    match all.get_mut(folder) {
        Some(Asked::Open(state)) => Ok(Some(Arc::clone(state))),
        Some(Asked::Files) | None => Ok(None),
        Some(Asked::Not(why, at)) => {
            if at.elapsed() >= AGAIN {
                *at = Instant::now();
                let folder = folder.to_owned();
                let _ = std::thread::Builder::new()
                    .name("imux-kept".to_owned())
                    .spawn(move || {
                        let opened = open(&folder);
                        asked().get_or_insert_default().insert(folder, opened);
                    });
            }
            Err(why.clone())
        }
    }
}

/// The databases closed, before the program ends.
pub(crate) fn close() {
    drop(asked().take());
}

#[cfg(feature = "store")]
fn open(folder: &Path) -> Asked {
    let Some(keychain) = keychain(folder) else {
        return Asked::Files;
    };
    let kept = folder.join(FOLDER);
    match State::open(&kept, &keychain, WAIT) {
        Ok(state) => Asked::Open(Arc::new(state)),
        // None ever made here: files, as before. One there is not left
        // for files that know nothing of what is in it.
        Err(why)
            if why.contains(imux_kernel::keychain::NONE)
                && !kept.join(imux_store::state::FILE).exists() =>
        {
            Asked::Files
        }
        Err(why) => Asked::Not(why, Instant::now()),
    }
}

#[cfg(not(feature = "store"))]
fn open(_: &Path) -> Asked {
    let _ = (WAIT, Asked::Open, Asked::Not);
    Asked::Files
}

/// The keychain asked. In a unit test only a folder the test made, beside
/// its state folder's files: never a person's.
#[cfg(feature = "store")]
#[cfg_attr(not(test), expect(clippy::unnecessary_wraps, reason = "none in tests"))]
fn keychain(folder: &Path) -> Option<imux_kernel::keychain::Keychain> {
    use imux_kernel::keychain::Keychain;
    #[cfg(test)]
    return Some(folder.join("keychain"))
        .filter(|chain| chain.is_dir())
        .map(Keychain::Folder);
    #[cfg(not(test))]
    {
        let _ = folder;
        Some(Keychain::here())
    }
}

/// `path` renamed `PATH.moved`: what it held is in the database now, and
/// it is the person's to delete. One set aside before is written over
/// only by the same bytes; else this one takes a number.
pub(crate) fn set_aside(path: &Path) -> std::io::Result<()> {
    let named = |end: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        PathBuf::from(name)
    };
    let mut to = named(".moved");
    let mut n = 1;
    while to.exists() && std::fs::read(&to)? != std::fs::read(path)? {
        n += 1;
        to = named(&format!(".{n}.moved"));
    }
    std::fs::rename(path, to)
}

/// Milliseconds since 1970 of `time`.
pub(crate) fn millis(time: std::time::SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
