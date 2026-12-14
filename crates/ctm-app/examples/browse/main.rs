//! A CSV and JSON browser, a small app on ctm-app: a file's records in a
//! list, sorted by any column, and the record under the cursor in an
//! inspector beside it.
//!
//! `make example NAME=browse FILE=data.csv` (or `.tsv`, `.json` (an array of
//! objects, or one object), `.ndjson` / `.jsonl`); with no file, a sample.
//! The list: `j` / `k`, `h` / `l` columns, `s` sorts by the cursor's
//! column. The inspector: `l` / `h` open and close, `y` copies a value,
//! `Y` its path. `$mod+h j k l` between panes; `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "../support/mod.rs"]
mod support;

use std::borrow::Cow;
use std::cell::RefCell;

use ctm::widget::Widget as _;
use ctm::{Act, Component, Keymaps, Outcome, PaneCtx, PaneView, Theme};
use ctm_widgets::inspector::{Inspector, InspectorWidget};
use ctm_widgets::list::{List, ListModel};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Map, Value};
use support::{Demo, Registry};

/// A sample, when no file is named.
const SAMPLE: &str = "name,nationality,born,title\n\
Ada Okafor,Nigeria,1952,Minister of Energy\n\
Bo Lindqvist,Sweden,1968,\"Port director, Gothenburg\"\n\
Chen Wei,China,1975,Shipping analyst\n\
Dara Mendes,Brazil,1981,Union leader\n\
Eli Navarro,Spain,1990,Trader\n";

/// The file's records: its columns, and each record's values by column.
struct Records {
    name: String,
    columns: Vec<String>,
    rows: Vec<Map<String, Value>>,
}

thread_local! {
    /// The records, and the one under the list's cursor.
    static RECORDS: RefCell<(Records, Option<usize>)> = RefCell::new((read(), None));
}

/// CSV's fields of a line (or more, for a quoted field holding a line
/// break), `sep` between them, `"` quoting, `""` a quote inside.
fn csv(text: &str, sep: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let (mut row, mut field) = (Vec::new(), String::new());
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (c, false) if c == sep => row.push(std::mem::take(&mut field)),
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            ('\r', false) => {}
            (c, _) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Records of objects: their keys, in the order first seen, the columns.
fn of_objects(name: String, objects: Vec<Map<String, Value>>) -> Records {
    let mut columns: Vec<String> = Vec::new();
    for object in &objects {
        for key in object.keys() {
            if !columns.contains(key) {
                columns.push(key.clone());
            }
        }
    }
    Records {
        name,
        columns,
        rows: objects,
    }
}

/// The file named on the command line, read by its kind; the sample with
/// none.
fn read() -> Records {
    let Some(path) = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("FILE").ok())
        .filter(|path| !path.is_empty())
    else {
        return of_csv("sample.csv".to_owned(), SAMPLE, ',');
    };
    let text = std::fs::read_to_string(&path).unwrap_or_else(|err| format!("error\n{err}"));
    // Its kind: its extension, lower case.
    let kind = std::path::Path::new(&path)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    if kind == ".json" {
        let objects = match serde_json::from_str::<Value>(&text) {
            Ok(Value::Array(items)) => items.into_iter().map(as_object).collect(),
            Ok(other) => vec![as_object(other)],
            Err(err) => vec![as_object(Value::String(err.to_string()))],
        };
        return of_objects(path, objects);
    }
    if kind == ".ndjson" || kind == ".jsonl" {
        let objects = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                as_object(serde_json::from_str(line).unwrap_or(Value::String(line.to_owned())))
            })
            .collect();
        return of_objects(path, objects);
    }
    let sep = if kind == ".tsv" { '\t' } else { ',' };
    of_csv(path, &text, sep)
}

/// A value as a record: an object as it is, anything else under `value`.
fn as_object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object,
        other => Map::from_iter([("value".to_owned(), other)]),
    }
}

/// CSV's records: its first line the columns.
fn of_csv(name: String, text: &str, sep: char) -> Records {
    let mut lines = csv(text, sep).into_iter();
    let columns = lines.next().unwrap_or_default();
    let rows = lines
        .map(|cells| {
            columns
                .iter()
                .zip(cells)
                .map(|(column, cell)| {
                    // A whole number whole, a number a number, else text.
                    let value = cell
                        .parse::<i64>()
                        .map(Value::from)
                        .ok()
                        .or_else(|| {
                            cell.parse::<f64>()
                                .ok()
                                .and_then(serde_json::Number::from_f64)
                                .map(Value::Number)
                        })
                        .unwrap_or(Value::String(cell));
                    (column.clone(), value)
                })
                .collect()
        })
        .collect();
    Records {
        name,
        columns,
        rows,
    }
}

/// A value as a cell shows it.
fn cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

/// The records' list: its cursor's record the one inspected.
struct Rows {
    list: List,
}

impl Rows {
    fn new() -> Self {
        let model = RECORDS.with(|records| {
            let records = &records.borrow().0;
            let mut model = ListModel::new(records.columns.clone());
            model.set_rows(
                records
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(at, row)| {
                        (
                            at.to_string(),
                            records
                                .columns
                                .iter()
                                .map(|column| cell(row.get(column)))
                                .collect(),
                        )
                    })
                    .collect(),
            );
            model
        });
        Self {
            list: List::new(model, Theme::default()),
        }
    }
}

impl Component for Rows {
    fn title(&self) -> Cow<'_, str> {
        Cow::Owned(RECORDS.with(|records| records.borrow().0.name.clone()))
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        self.list.render(area, buf, pane);
        let at = self
            .list
            .model()
            .selected()
            .and_then(|row| row.key.parse::<usize>().ok());
        RECORDS.with(|records| records.borrow_mut().1 = at);
    }

    fn keymaps(&self) -> Keymaps {
        self.list.keymaps()
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.list.act(act, pane)
    }

    fn status(&self) -> Option<String> {
        self.list.status()
    }
}

/// The record under the list's cursor, inspected.
struct Record {
    shown: Option<usize>,
    inspector: InspectorWidget,
}

impl Component for Record {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("record")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let (at, record) = RECORDS.with(|records| {
            let records = records.borrow();
            let at = records.1;
            (at, at.and_then(|at| records.0.rows.get(at).cloned()))
        });
        if at != self.shown {
            self.shown = at;
            let value = record.map_or(Value::Null, Value::Object);
            self.inspector = InspectorWidget::new(Inspector::new(value), Theme::default());
        }
        self.inspector.render(area, buf, pane);
    }

    fn keymaps(&self) -> Keymaps {
        self.inspector.keymaps()
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.inspector.act(act, pane)
    }

    fn status(&self) -> Option<String> {
        self.inspector.status()
    }

    fn animating(&self) -> bool {
        RECORDS.with(|records| records.borrow().1) != self.shown
    }
}

fn main() {
    let registry = Registry::new(vec![
        ("rows", "Records", |_| Box::new(Rows::new())),
        ("record", "Record", |_| {
            Box::new(Record {
                shown: None,
                inspector: InspectorWidget::new(Inspector::new(Value::Null), Theme::default()),
            })
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "browse: j/k rows · h/l columns · s sorts · Alt+l record · y/Y copy · :q",
    );
    demo.command("open rows");
    demo.command("open record");
    demo.command("focus left");
    demo.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_takes_quotes_doubled_quotes_and_breaks_inside_them() {
        let rows = csv("a,b\n\"x, y\",\"say \"\"hi\"\"\"\n\"two\nlines\",3", ',');
        assert_eq!(
            rows,
            [
                vec!["a", "b"],
                vec!["x, y", "say \"hi\""],
                vec!["two\nlines", "3"]
            ]
        );
    }
}
