//! Items: the scope below a pane. A record's fields, one under another,
//! and a table's columns, side by side, are items the scope's keys walk,
//! move and lock.
//!
//! `$mod+j` / `$mod+k` go field to field (past the last, the pane that
//! way); `$mod+Shift+j` / `k` move a field, a locked one jumped over;
//! `$mod+Shift+x` locks one. In the table, `$mod+h` / `$mod+l` and
//! `$mod+Shift+h` / `l`. `$mod+a` lifts the scope to the pane (the bar's
//! path loses the item), `$mod+Shift+a` takes it back down. `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use support::{Board, Demo, Fields, Registry};

fn main() {
    let registry = Registry::new(vec![
        ("record", "Ada Okafor", |_| {
            Box::new(Fields::new(
                "Ada Okafor",
                &[
                    "name: Ada Okafor",
                    "title: Minister of Energy",
                    "nationality: Nigeria",
                    "born: 1952-03-01",
                    "party: Unity",
                ],
            ))
        }),
        ("people", "People", |_| {
            Box::new(Board::new(
                "People",
                &["name", "nationality", "born", "title"],
                &[
                    &["Ada Okafor", "Nigeria", "1952-03-01", "Minister"],
                    &["Bo Lindqvist", "Sweden", "1968-07-12", "Director"],
                    &["Chen Wei", "China", "1975-01-30", "Analyst"],
                ],
            ))
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "items: Alt+j k l ; item to item · Alt+Shift+j k l Right moves one · Alt+Shift+x locks \
         · Alt+a the pane · :q quits",
    );
    demo.command("open people");
    demo.command("open record");
    demo.run();
}
