//! ctm-app: the runner of an application built on ctm.
//!
//! An application is what [`Application`] says: a [`ctm::Manager`] it
//! holds, the events it is handed, the work it does as time passes, what
//! it says and copies, and how it saves. [`run`] does the rest: the
//! terminal set up (the alternate screen, raw mode, the mouse, a bar for
//! a cursor) and put back on any way out, a panic included; a signal to
//! end (SIGTERM, SIGINT, SIGHUP) taken as a key to leave; the loop that
//! draws only when something changed; a copy put on the clipboard by OSC
//! 52, so over SSH too; and each frame's costs in the debug metrics.
//!
//! [`testing`] is the headless harness for an application's tests: keys
//! handed over, the screen as text at a size, waits on what it shows.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

mod run;
pub mod testing;

pub use run::{Application, Flow, RunError, run};
