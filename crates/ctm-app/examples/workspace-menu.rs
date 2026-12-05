//! The workspace menu: the `:::` at the bar's left.
//!
//! A click on it, or `Space W`, opens it: each workspace to go to, New,
//! Rename, Close (on the command line, Enter to confirm), Save layout,
//! Map. Three workspaces are open to try it on. `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use support::{Demo, Lines, Registry};

fn main() {
    let registry = Registry::new(vec![
        ("desk", "Desk", |_| {
            Box::new(Lines::new("Desk", &["the news desk"]))
        }),
        ("wire", "Wire", |_| {
            Box::new(Lines::new("Wire", &["the wire"]))
        }),
        ("notes", "Notes", |_| {
            Box::new(Lines::new("Notes", &["your notes"]))
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "workspace menu: click ::: (top left) or Space W · :q quits",
    );
    demo.command("open desk");
    demo.command("rename workspace to desk");
    demo.command("workspace 2");
    demo.command("open wire");
    demo.command("rename workspace to wire");
    demo.command("workspace 3");
    demo.command("open notes");
    demo.command("workspace 1");
    demo.run();
}
