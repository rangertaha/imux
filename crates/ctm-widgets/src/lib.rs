//! ctm-widgets: widgets for ctm, an i3-style tiling framework for
//! terminal interfaces, drawn in ctm's theme by role.
//!
//! Each widget is a pure model and a ratatui widget that draws it: the
//! model is tested without a terminal or a clock, and the time it is
//! drawn at is handed to it. Each is a ctm `Widget` too: a part of a
//! pane, with its keys.
//!
//! - [`auth`]: login, lockout and logout screens: a passphrase typed
//!   hidden, a lockout after wrong tries counting down, a logout
//!   confirm with a countdown; passphrases kept as Argon2 hashes (the
//!   `passphrase` feature).
//! - [`chart`]: series as lines or bars, a cursor's tooltip, zoomed and
//!   panned along x; a histogram.
//! - [`choice`]: checkboxes, a radio group, toggles, a multi-select
//!   list: options, one or many chosen.
//! - [`datepick`]: a day (and time) on a month's calendar, and a range
//!   of days on two months, with presets and typed dates.
//! - [`dialog`]: an alert, a confirm or a prompt, centred over what is
//!   behind, answered with a typed [`dialog::Answer`].
//! - [`fields`]: a record's fields, `name: value`, laid out in flow,
//!   grid, list or compact form, and drawn with a cursor.
//! - [`form`]: labelled fields (text, a number, a toggle, an option),
//!   checked as they are submitted, Tab between them.
//! - [`gauge`]: one reading against its range, coloured by its
//!   thresholds.
//! - `highlight` (the `highlight` feature): text coloured by its
//!   language, with syntect.
//! - `image` (the `images` feature): images drawn in the terminal, with
//!   ratatui-image.
//! - [`inspector`]: any JSON (or serde) value as a tree, its path and
//!   values copied.
//! - [`list`]: rows of cells under headings, a cursor, sorted by a
//!   column, its columns fitted to the width.
//! - [`logview`]: a log by level, filtered, following the end, up to a
//!   million lines.
//! - [`miller`]: a tree browsed a level at a time, the level above and a
//!   preview beside it.
//! - [`preview`]: previews of files: listings, JSON, zip and tar
//!   members, text.
//! - [`progress`]: progress bars, alone or in a group, with their rate
//!   and the time left, and a sweep when the total is not known.
//! - [`sparks`]: sparklines, a series a line, the biggest total first.
//! - [`spinner`]: work of no known length going on, in a cell.
//! - [`timer`]: a countdown or a stopwatch in large seven-segment
//!   digits, signalling zero and the marks set.
//! - [`tasks`]: work in the background, its progress, cancelled, a
//!   count for the bar.
//! - [`textarea`]: lines of text edited with vim's keys, soft-wrapped,
//!   a gutter of line numbers, a search.
//! - [`textview`]: text and Markdown read, wrapped, searched.
//! - [`timeline`]: a vertical time axis with cards of entries hung on it,
//!   by the hour, day, week or month.
//! - [`toast`]: short notices coming and going in a corner, by level.
//! - [`tree`]: nodes in levels, opened and closed, children read as they
//!   open.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod auth;
pub mod chart;
pub mod choice;
pub mod datepick;
pub mod dialog;
pub mod fields;
pub mod form;
pub mod gauge;
#[cfg(feature = "highlight")]
pub mod highlight;
#[cfg(feature = "images")]
pub mod image;
pub mod inspector;
pub mod list;
pub mod logview;
pub mod miller;
pub mod preview;
pub mod progress;
pub mod sparks;
pub mod spinner;
pub mod tasks;
pub mod textarea;
pub mod textview;
pub mod timeline;
pub mod timer;
pub mod toast;
pub mod tree;
