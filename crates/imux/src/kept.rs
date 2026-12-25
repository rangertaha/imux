//! What imux keeps itself, sessions' layouts and the notes: in its own
//! encrypted database (`imux_state::state`, in `kept/` of the state
//! folder), whose key the system keychain holds.
//!
//! Where no keychain answers (most servers and containers), or in an imux
//! built without the store, they are files, as they were before it. One
//! that is there and locked is waited for a moment as the session starts,
//! then asked again now and then: meanwhile what is in the database cannot
//! be read or written, and what is still a file is used as it is.

use std::path::Path;
use std::sync::Arc;

#[cfg(feature = "store")]
pub(crate) use imux_state::kept::close;
#[cfg(feature = "store")]
pub(crate) use imux_state::state::State;

/// A build without the store: no database.
#[cfg(not(feature = "store"))]
#[derive(Debug)]
pub(crate) enum State {}

/// The database of state folder `folder` ([`imux_state::kept::state`]).
#[cfg(feature = "store")]
pub(crate) fn state(folder: &Path) -> Result<Option<Arc<State>>, String> {
    imux_state::kept::state(folder, keychain)
}

/// Files, in a build without the store.
#[cfg(not(feature = "store"))]
#[expect(clippy::unnecessary_wraps, reason = "as the store's")]
pub(crate) fn state(_: &Path) -> Result<Option<Arc<State>>, String> {
    Ok(None)
}

/// Nothing open to close.
#[cfg(not(feature = "store"))]
pub(crate) fn close() {}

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

pub(crate) use imux_kernel::dirs::set_aside;

/// Milliseconds since 1970 of `time`.
pub(crate) fn millis(time: std::time::SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// State folder `folder` as what is one text's place, its keychain as
/// [`state`]'s.
pub(crate) fn place(folder: &Path) -> imux_state::Place {
    #[cfg(feature = "store")]
    return imux_state::Place::of(folder, keychain);
    #[cfg(not(feature = "store"))]
    imux_state::Place::files(folder)
}
