//! Items: the scope below a pane. A record's fields, one under another,
//! and a table's columns, side by side, are items the scope's keys walk,
//! move and lock.
//!
//! `Alt+j` / `Alt+k` go field to field (past the last, the pane that
//! way); `Alt+Shift+j` / `k` move a field, a locked one jumped over;
//! `Alt+Shift+x` locks one. In the table, `Alt+h` / `Alt+l` and
//! `Alt+Shift+h` / `l`. `Alt+a` lifts the scope to the pane (the bar's
//! path loses the item), `Alt+Shift+a` takes it back down. `:q` quits.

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
        "items: Alt+hjkl item to item · Alt+Shift+hjkl moves one · Alt+Shift+x locks \
         · Alt+a the pane · :q quits",
    );
    demo.command("open people");
    demo.command("open record");
    demo.run();
}
