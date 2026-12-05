//! ctm-data: live data for ctm, on tokio.
//!
//! - [`cell`]: typed cells, rows of them against a shared schema that
//!   grows, and the changes a source says.
//! - [`store`]: a source's rows kept as its changes say, each change
//!   saying what it did, so what is drawn is changed in place.
//! - [`json`]: JSON objects as rows of typed cells.
//! - [`source`]: where rows come from, and the feeds that read and
//!   follow them in the background, kept as they change.
//! - [`pace`]: how often a background feed works, as its pane is seen.
//! - [`waker`]: how background work wakes the application's loop.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod cell;
pub mod json;
pub mod pace;
pub mod source;
pub mod store;
pub mod waker;
