//! The gallery: every widget of ctm-widgets, live, a tab each, its keys
//! on its pane's status line.
//!
//! `make example NAME=gallery`, or `make example NAME=gallery TAB=tree`
//! to open on one. The tabs run down the left: `$mod+j` / `$mod+k` tab to tab;
//! each part's own keys inside it (`?` lists them). `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "../support/mod.rs"]
mod support;

mod parts;

use support::{Demo, Registry};

fn main() {
    let mut registry = Registry::new(Vec::new());
    for (name, _) in parts::TABS {
        registry = registry.with(name, name, move |_| {
            parts::part(name).unwrap_or_else(|| {
                Box::new(ctm::widget::WidgetPane::new(
                    name,
                    ctm::widget::Text::new("?"),
                ))
            })
        });
    }
    let mut demo = Demo::new(
        registry,
        "",
        "gallery: Alt+j/k tab to tab · each part's keys inside it · ? keys · :q",
    );
    for (name, _) in parts::TABS {
        demo.command(&format!("open {name}"));
    }
    demo.command("layout tabbed v");
    // The tab asked for, else the first.
    let wanted = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("TAB").ok())
        .unwrap_or_default();
    let at = parts::TABS
        .iter()
        .position(|(name, _)| *name == wanted)
        .unwrap_or(0);
    for _ in 0..=at {
        demo.command("focus next");
    }
    demo.run();
}
