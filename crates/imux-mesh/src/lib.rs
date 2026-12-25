//! `imux mesh`: imux sessions on many machines, over libp2p. Each node
//! is an extension of one session; peers are allowed by their key's ID,
//! each with a role checked by the node that owns the panes (the
//! session's own check, as for its services); every request a node
//! answers is audited. The design and threat model are in
//! `docs/mesh.md`; this is its first step: identity, the allow list,
//! roles, the audit log, and calls between static peers.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod addr;
pub mod backup;
pub mod cert;
pub mod cli;
pub mod config;
#[cfg(unix)]
mod door;
mod edit;
pub mod enroll;
pub mod files;
pub mod forward;
mod gate;
pub mod guard;
pub mod handover;
pub mod identity;
pub mod invite;
pub mod join;
pub mod keychain;
pub mod netkey;
pub mod node;
#[cfg(feature = "piv")]
pub mod piv;
mod pki;
pub mod records;
mod remote;
pub mod slotcert;
pub mod stored;
pub mod stream;
mod swarm;
pub mod token;
pub mod tokenkey;
mod tree;
pub mod trust;
pub mod vault;
#[cfg(feature = "wireguard")]
pub mod wg;
pub mod wire;

pub use config::{Config, Peer};

/// The words that run `imux mesh ARGS`: the mesh is part of imux.
#[must_use]
pub fn command(args: &[&str]) -> Vec<String> {
    let imux = imux_kernel::client::imux_program(None);
    [imux.display().to_string(), "mesh".to_owned()]
        .into_iter()
        .chain(args.iter().map(|&arg| arg.to_owned()))
        .collect()
}
pub use node::{Answer, Ask, Audit, Here, LEAVE_WAIT, Local, MOST_PER_PEER, Node, Started};
