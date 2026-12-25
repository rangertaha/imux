//! The database's key, as [`imux_state::key`] keeps it.

use std::path::Path;
use std::time::Duration;

use imux_kernel::keychain::Keychain;
pub(crate) use imux_state::key::{Key, entry};

/// How long the keychain is waited for: the store is its own program, and
/// a person may be unlocking it.
const WAIT: Duration = Duration::from_secs(60);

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

/// The key of the database in `folder`; made when it has none and
/// `encrypted` says no database needs the one missing.
pub(crate) fn key(folder: &Path, encrypted: bool) -> Result<Key, String> {
    imux_state::key::key_in(&here(folder), WAIT, folder, encrypted)
}
