//! Borders: only what the focus is on is outlined, heavy in the accent;
//! every other line faint, the titles kept.
//!
//! `$mod+h j k l` moves the focus and the outline with it; `$mod+a` selects
//! the container (its outline goes round all its panes). `:set
//! focus_border box` boxes the focused pane, `:set focus_border lines`
//! outlines it on the lines that part panes (the default). `:q`
//! quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use support::{Demo, Lines, Registry};

fn main() {
    let registry = Registry::new(vec![("note", "Note", |_| {
        Box::new(Lines::new("Note", &["a pane", "Alt+h j k l to another"]))
    })]);
    let mut demo = Demo::new(
        registry,
        "",
        "borders: Alt+h j k l the focus · Alt+a its container · :set focus_border box|lines · :q quits",
    );
    // h[1 v[2 3] 4]
    demo.command("open note");
    demo.command("open note");
    demo.command("split v");
    demo.command("open note");
    demo.command("focus parent");
    demo.command("open note");
    demo.run();
}
