//! The component tile manager, ctm: an i3-style tiling framework for
//! terminal interfaces.
//!
//! A host registers its components ([`Components`]) and ctm places them:
//! workspaces, containers in i3's layouts, panes, and a floating layer,
//! moved and focused as i3 moves and focuses them. Tree commands hang on
//! `$mod` keys and binding modes; every other key goes to the component
//! of the focused pane.
//!
//! * [`ctm_core`] is pure: the [`Tree`] and its commands, [`Command`]
//!   by name, keys, the [`Config`] in i3's grammar, and the [`Model`] of
//!   what follows what. It knows nothing of the terminal; ctm re-exports
//!   its modules (`ctm::tree`, `ctm::keymap`).
//! * [`Manager`] is what a host holds: it takes events, returns
//!   [`Effect`]s, and keeps the session, which [`persist`] stores.
//! * [`Component`] is the boundary: what a pane shows is the host's. It
//!   asks for things by typed outcomes ([`Outcome`]): one of ctm's
//!   commands, a copy, a pane to open, or a message of the application's
//!   own ([`App`]: `Manager<A: App>`, `Outcome::Send(A::Msg)`, handed back
//!   as `Effect::Send`). [`NoApp`], the default, is an application with no
//!   messages.
//! * The chrome is ctm's: the bar, the command line, the which-key panel
//!   of the leader, the picker, settings, help and the map, drawn by
//!   [`Manager::view`].
//!
//! ctm depends on no application crate and no runtime: its host owns
//! the terminal and the loop.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod actions;
pub mod app;
mod arranged;
mod chrome;
mod compact;
pub mod component;
pub mod components;
mod git;
pub mod input;
mod layout;
pub mod manager;
pub mod memo;
pub mod metrics;
pub mod persist;
mod render;
pub use crate::git::branch_of;
pub use crate::render::EDGE_FLASH;
pub mod state;
pub mod text;
pub mod theme;
pub mod time;
mod tour;
pub mod widget;

pub use crate::app::{App, NoApp};
pub use crate::chrome::frame::{Bars, Outline};
pub use crate::chrome::fuzzy;
pub use crate::chrome::help::{HelpRow, HelpTab};
pub use crate::chrome::map::{MapNode, MapRow};
pub use crate::compact::Task;
pub use crate::component::{
    Choice, ChooserSource, Component, Components, Group, METRICS, MenuEntry, Outcome, PaneCtx,
    PaneView, Panes, Pick, Progress, STATS, SegmentPane, Subject, Tone,
};
pub use crate::manager::{ChannelLook, Effect, Event, Manager, Notice, Signal, View};
pub use crate::state::{PaneState, State, StateError, keeping_shapes};
pub use crate::theme::{Glyphs, THEMES, Theme, contrast};
pub use ctm_core::command::{
    Command, CommandError, ErrorsArg, FocusArg, Level, NoticesArg, PickerTab, ScrollBy, Sibling,
    TimerArg, TimerSpan, WorkspaceArg, unquoted,
};
pub use ctm_core::config::{
    BUILT_IN_CONFIG, BUILT_IN_MODES, BarPosition, ChannelDef, Config, ConfigError, DEFAULT_CONFIG,
    DEFAULT_MODE, INPUT_MODE, IntentLauncher, Leader, MOST_CHANNELS, Map, Rgb, Role, Segment,
    StatusLine, VISUAL_MODE, channel_colour, mode_word, uncommented,
};
pub use ctm_core::keymap::{Act, Bind, Border, Keymaps, ModeMap, Motion};
pub use ctm_core::keys::{Chord, Key, KeyError, ModKey};
pub use ctm_core::line::{LineEdit, Recall};
pub use ctm_core::model::{LevelStats, Model, Table};
pub use ctm_core::note::{Note, Resized, What};
pub use ctm_core::ops::{Dimension, LayoutArg};
pub use ctm_core::scope::{Focus, ScopePart, ScopeStep};
pub use ctm_core::trace;
pub use ctm_core::tree::FocusState;
pub use ctm_core::tree::{
    Axis, Container, Direction, Float, Invalid, Kind, Layout, Node, NodeId, PaneId, Tree, Workspace,
};
pub use ctm_core::usage::{self, Usage};
pub use ctm_core::{
    command, config, floating, include, keymap, keys, model, moves, note, ops, scope, tree,
};
