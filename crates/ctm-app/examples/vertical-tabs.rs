//! Vertical tabs: a container's tabs in a column at its left.
//!
//! `$mod+j` / `$mod+k` go tab to tab, `$mod+a` then `$mod+Shift+j` / `k`
//! moves the tab, `$mod+w` puts the tabs in a row on top and `$mod+Shift+w`
//! back in the column; a click on a tab shows it. `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use support::{Demo, Lines, Registry};

fn main() {
    let registry = Registry::new(vec![
        ("energy", "Energy", |_| {
            Box::new(Lines::new(
                "Energy",
                &[
                    "LNG supply pact signed",
                    "Grid tender reopened",
                    "Oil at a 3-week low",
                ],
            ))
        }),
        ("shipping", "Shipping", |_| {
            Box::new(Lines::new(
                "Shipping",
                &["Maersk reroutes sailings", "Santos strike talks resume"],
            ))
        }),
        ("markets", "Markets", |_| {
            Box::new(Lines::new(
                "Markets",
                &["China freight index up", "Rand steady"],
            ))
        }),
        ("people", "People", |_| {
            Box::new(Lines::new(
                "People",
                &["Ada Okafor, minister", "Bo Lindqvist, port director"],
            ))
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "vertical tabs: Alt+j/k tab to tab · Alt+a then Alt+Shift+j/k moves one · \
         Alt+w a row · Alt+Shift+w the column · :q quits",
    );
    for name in ["energy", "shipping", "markets", "people"] {
        demo.command(&format!("open {name}"));
    }
    demo.command("layout tabbed v");
    demo.run();
}
