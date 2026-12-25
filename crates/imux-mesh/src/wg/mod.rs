//! The mesh over WireGuard, run inside imux: no kernel interface, no
//! root. Behind the `wireguard` feature while libp2p carries the mesh.
//!
//! A node keeps its identity key, which only signs. At each start it
//! makes a WireGuard key ([`vouch::RunKey`]) and vouches for it for a day
//! ([`vouch::Vouch`]). A caller that knows a node's ID asks it for that
//! ([`who`]); anyone else gets no answer.

pub mod lan;
pub mod link;
pub mod net;
pub mod tcp;
pub mod tunnels;
pub mod vouch;
pub mod who;

use std::sync::{Mutex, MutexGuard, PoisonError};

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}
