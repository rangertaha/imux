//! What imux keeps of its own: sessions' layouts, the notes, the mesh's
//! records, who one is in the chat, a session's agents. In an encrypted
//! database (`state`, `kept`; the `database` feature), its key in the
//! system's keychain, or in files where there is none ([`Place`]).
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

#[cfg(feature = "database")]
pub mod kept;
#[cfg(feature = "database")]
pub mod key;
mod place;
#[cfg(all(test, feature = "database"))]
mod scratch;
#[cfg(feature = "database")]
pub mod state;

pub use place::{Place, Slot};
