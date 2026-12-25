//! Relays of a mesh on a cloud, made and taken away with OpenTofu
//! (`imux cloud`): what each command would change is shown and asked
//! about first, and then exactly that is done.
//!
//! Nothing of it is in a file that matters. The setup, the relays and
//! OpenTofu's state are in imux's encrypted database ([`kept`]); OpenTofu
//! reaches its state at an address of this machine's own ([`backend`]). A
//! relay's key goes from memory to the cloud's secret store. The person's
//! login stays with the cloud's own tool.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod backend;
pub mod cli;
pub mod getting;
pub mod kept;
pub mod plan;
pub mod tools;
