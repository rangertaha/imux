//! `imux search`: part of imux, which runs it as `imux search`; its
//! program is [`cli::main`].
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod cli;
