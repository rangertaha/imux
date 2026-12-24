//! The system's keychain ([`imux_kernel::keychain`]), as the mesh asks it.

pub use imux_kernel::keychain::{CLOSED, Keychain, NAMED, NONE, SHORT, credential};

/// The keychain this mesh keeps its keys in; a folder of this process's
/// in a unit test, never a person's.
#[must_use]
pub fn here() -> Keychain {
    #[cfg(test)]
    return Keychain::Folder(
        std::env::temp_dir().join(format!("imux-keychain-{}", std::process::id())),
    );
    #[cfg(not(test))]
    Keychain::here()
}
