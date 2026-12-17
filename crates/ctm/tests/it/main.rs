//! The integration tests of ctm, as one test binary.
//!
//! Each module below is a file under `tests/it/`; a module path narrows a
//! run to one of them:
//!
//! ```text
//! cargo test -p imux-ctm --test it moves::
//! ```
//!
//! A test that needs a process of its own (it sets an environment
//! variable, changes the working directory, or installs something
//! process-wide that the others must not see) stays a file of its own
//! under `tests/`, and is listed here with why. There are none.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

mod channels;
mod chrome;
mod command_mode;
mod i3;
mod i3_focus_audit;
mod i3_tree_audit;
mod items;
mod kept;
mod layers;
mod manager;
mod modes;
mod mouse;
mod moves;
mod notices;
mod operator;
mod pane_own;
mod persist;
mod places;
mod progress;
mod props;
mod quoting;
mod raw;
mod regress_chrome;
mod regress_config;
mod regress_core;
mod regress_focus;
mod regress_manager;
mod regress_undo;
mod screen;
mod shape;
mod simple_keys;
mod startup;
mod support;
mod tree;
mod views;
mod visual;
mod weights;
