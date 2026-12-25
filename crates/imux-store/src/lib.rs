//! `imux store`: part of imux, which runs it as `imux store`; its
//! program is [`cli::main`].
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod backup;
mod chunks;
pub mod cli;
mod database;
mod entity;
mod fleet;
pub mod kept;
mod key;
mod mesh;
mod pane;
mod perf;
#[cfg(test)]
mod scratch;
pub mod state;
