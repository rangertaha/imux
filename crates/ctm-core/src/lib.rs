//! ctm-core, the pure core of ctm: the tree and its commands, keys, the
//! config and the model, with nothing of the terminal in them.
//!
//! Everything here knows `std`, `serde` and `slotmap` only, so every
//! change of state is a function tested without a screen. The terminal,
//! the chrome and the [`Component`]s a pane shows are the `ctm` crate's,
//! which re-exports these modules.
//!
//! - [`tree`]: workspaces, containers in i3's layouts, panes, the focus.
//! - [`ops`], [`moves`], [`floating`], [`scope`]: what changes the tree.
//! - [`command`]: i3's commands and ctm's own, read from their text.
//! - [`keys`], [`keymap`]: chords, and modes of bindings read with vim's
//!   grammar (counts, operators, motions, sequences).
//! - [`config`]: the config in i3's grammar (`bindsym`, `mode`, `set`).
//! - [`model`]: what follows what, learned as you work.
//!
//! ```
//! use ctm_core::command::Command;
//! use ctm_core::config::Config;
//! use ctm_core::tree::{Layout, Tree};
//!
//! // Two panes side by side, the second split to put a third below it.
//! let mut tree = Tree::new();
//! let first = tree.new_pane();
//! tree.insert_pane(first);
//! let second = tree.new_pane();
//! tree.insert_pane(second);
//! tree.split(Layout::SplitV);
//! let third = tree.new_pane();
//! tree.insert_pane(third);
//! assert_eq!(tree.panes().len(), 3);
//! assert_eq!(tree.focused(), Some(third));
//!
//! // A command by its text, and a config by i3's grammar.
//! let command: Command = "focus left".parse().unwrap();
//! assert_eq!(command.to_string(), "focus left");
//! let config = Config::parse("bindsym $mod+Return open\nbindsym $mod+q kill");
//! assert!(config.is_ok());
//! assert!(Config::parse("bindsym $mod+Return no-such-command").is_err());
//! ```
//!
//! [`Component`]: https://docs.rs/ctm
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod command;
pub mod config;
pub mod duration;
pub mod floating;
pub mod hmm;
pub mod include;
pub mod keymap;
pub mod keys;
pub mod line;
pub mod model;
pub mod moves;
pub mod note;
pub mod operator;
pub mod ops;
#[cfg(test)]
mod reference;
pub mod scope;
pub mod trace;
pub mod tree;
pub mod usage;
