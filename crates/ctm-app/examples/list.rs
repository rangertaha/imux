//! A list view: people in rows under headings, as a pane, beside a
//! second list of places.
//!
//! `j` / `k` rows, `g` / `G` the first and the last, `h` / `l` columns,
//! `s` sorts by the cursor's column (up, down, off); `$mod+h` / `$mod+l`
//! walk the columns as items and `$mod+Shift+h` / `l` move one. `:q`
//! quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use ctm::Theme;
use ctm::widget::WidgetPane;
use ctm_widgets::list::{List, ListModel};
use support::{Demo, Registry};

fn people() -> ListModel {
    let mut model = ListModel::new(
        ["name", "nationality", "born", "title"]
            .map(str::to_owned)
            .to_vec(),
    );
    let rows = [
        (
            "ada",
            ["Ada Okafor", "Nigeria", "1952", "Minister of Energy"],
        ),
        ("bo", ["Bo Lindqvist", "Sweden", "1968", "Port director"]),
        ("chen", ["Chen Wei", "China", "1975", "Shipping analyst"]),
        ("dara", ["Dara Mendes", "Brazil", "1981", "Union leader"]),
        ("eli", ["Eli Navarro", "Spain", "1990", "Trader"]),
    ];
    model.set_rows(
        rows.iter()
            .map(|(key, cells)| ((*key).to_owned(), cells.map(str::to_owned).to_vec()))
            .collect(),
    );
    model
}

fn places() -> ListModel {
    let mut model = ListModel::new(["name", "kind", "country"].map(str::to_owned).to_vec());
    let rows = [
        ("santos", ["Santos", "port", "BR"]),
        ("lagos", ["Lagos", "city", "NG"]),
        ("rotterdam", ["Rotterdam", "port", "NL"]),
    ];
    model.set_rows(
        rows.iter()
            .map(|(key, cells)| ((*key).to_owned(), cells.map(str::to_owned).to_vec()))
            .collect(),
    );
    model
}

fn main() {
    let registry = Registry::new(vec![
        ("people", "People", |_| {
            Box::new(WidgetPane::new(
                "People",
                List::new(people(), Theme::default()),
            ))
        }),
        ("places", "Places", |_| {
            Box::new(WidgetPane::new(
                "Places",
                List::new(places(), Theme::default()),
            ))
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "list: j/k rows · h/l columns · s sorts · Alt+Shift+h/l moves a column · :q quits",
    );
    demo.command("open people");
    demo.command("open places");
    demo.command("focus left");
    demo.run();
}
