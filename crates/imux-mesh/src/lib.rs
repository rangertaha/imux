//! `imux-mesh`: imux sessions on many machines, over libp2p. Each node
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

pub mod cert;
pub mod config;
pub mod guard;
pub mod node;
pub mod stored;
pub mod token;
pub mod trust;
pub mod wire;

pub use config::{Config, Peer};
pub use node::{Answer, Ask, Audit, Here, LEAVE_WAIT, Local, MOST_PER_PEER, Node, Started};
