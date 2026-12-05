//! The menu's MODES: a pane's modes by name, the one it is in marked.
//!
//! `$mod+Shift+m` (or a click on the `:::` at the pane's top left) opens
//! the menu; MODES lists NORMAL, VISUAL, INSERT and REVIEW, each with
//! the key entering it; REVIEW is dimmed (no key here enters it).
//! Choosing one enters it. `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use support::{Demo, Moded, Registry};

fn main() {
    let registry = Registry::new(vec![("modes", "Modes", |_| Box::new(Moded::new()))]);
    let mut demo = Demo::new(
        registry,
        "",
        "menu modes: Alt+Shift+m opens the menu · MODES · v VISUAL, i INSERT · :q quits",
    );
    demo.command("open modes");
    demo.run();
}
