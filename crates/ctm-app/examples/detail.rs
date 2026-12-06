//! A field view: a record's fields, `name: value`, as a pane; `zv`
//! steps through its layouts (flow, grid, list, compact).
//!
//! `h` `j` `k` `l` move the cursor field to field (up and down the line
//! above or below); `$mod+j k l ;` walks them as items; `zv` the next
//! layout. `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use ctm::Theme;
use ctm::widget::WidgetPane;
use ctm_widgets::fields::{FieldList, Layout};
use support::{Demo, Registry};

fn ada() -> Vec<(String, String)> {
    [
        ("name", "Ada Okafor"),
        ("title", "Minister of Energy"),
        ("nationality", "Nigeria"),
        ("born", "1952-03-01"),
        ("party", "Unity"),
        ("office", "Abuja"),
        ("languages", "English, Yoruba"),
        ("completeness", "0.9"),
        ("updated", "2026-11-28 09:00"),
    ]
    .iter()
    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
    .collect()
}

fn main() {
    let registry = Registry::new(vec![("ada", "Ada Okafor", |_| {
        Box::new(WidgetPane::new(
            "Ada Okafor",
            FieldList::new(ada(), Layout::Flow, Theme::default()),
        ))
    })]);
    let mut demo = Demo::new(
        registry,
        "",
        "detail: hjkl field to field · zv the next layout · Alt+j k l ; as items · :q quits",
    );
    demo.command("open ada");
    demo.run();
}
