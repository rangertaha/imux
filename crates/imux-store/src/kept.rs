//! The database of what imux keeps ([`crate::state`]), as each program
//! holds it: opened the first time it is asked for, its keychain waited
//! for a moment then, and asked again now and then when it gave no key.
//! Who asks says which keychain, so a test never reaches a person's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use imux_kernel::keychain::Keychain;

use crate::state::{FILE, State};

/// The database's folder, in the state folder.
pub const FOLDER: &str = "kept";

/// How long the keychain is waited for: less than `imux new` waits for
/// its session.
const WAIT: Duration = Duration::from_secs(3);

/// How often a keychain that gave no key is asked again.
const AGAIN: Duration = Duration::from_secs(20);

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

/// The database of state folder `folder` (`$XDG_STATE_HOME/imux`), its
/// key in what `keychain` gives; none where files are kept instead. One
/// that did not open is tried again later, on a thread of its own: no
/// caller but the first waits for a keychain.
pub fn state(
    folder: &Path,
    keychain: fn(&Path) -> Option<Keychain>,
) -> Result<Option<Arc<State>>, String> {
    let mut all = asked();
    let all = all.get_or_insert_default();
    if !all.contains_key(folder) {
        all.insert(folder.to_owned(), open(folder, keychain));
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
                        let opened = open(&folder, keychain);
                        asked().get_or_insert_default().insert(folder, opened);
                    });
            }
            Err(why.clone())
        }
    }
}

/// The databases closed, before the program ends.
pub fn close() {
    drop(asked().take());
}

fn open(folder: &Path, keychain: fn(&Path) -> Option<Keychain>) -> Asked {
    let Some(keychain) = keychain(folder) else {
        return Asked::Files;
    };
    let kept = folder.join(FOLDER);
    match State::open(&kept, &keychain, WAIT) {
        Ok(state) => Asked::Open(Arc::new(state)),
        // None ever made here: files, as before. One there is not left
        // for files that know nothing of what is in it.
        Err(why) if why.contains(imux_kernel::keychain::NONE) && !kept.join(FILE).exists() => {
            Asked::Files
        }
        Err(why) => Asked::Not(why, Instant::now()),
    }
}
