//! Typed cells, rows of them against a shared schema, and the changes a
//! source says.
//!
//! A row is a [`Record`]: its id and its [`Cell`]s, one a column, in the
//! order of a [`Schema`] shared by every row of a source. A column is
//! found once by its path and read by its place, so a cell is read by an
//! index, not a key looked up. Text is `Arc<str>`, cells and records are
//! shared: copying a row is two counts, never an allocation.
//!
//! A schema only grows: a column met for the first time is added at its
//! end ([`Schema::with`]). A row made before it has fewer cells, and
//! reads [`Cell::Empty`] past them.
//!
//! ```
//! use std::sync::Arc;
//! use ctm_data::cell::{Cell, Record, Schema};
//!
//! let schema = Schema::default().with("name").with("born");
//! let ada = Record::new("ada", vec![Cell::text("Ada"), Cell::Time(-559_008_000_000)]);
//! assert_eq!(ada.get(schema.position("name").unwrap()), &Cell::text("Ada"));
//! // A column added later: the row reads empty there.
//! let schema = schema.with("title");
//! assert_eq!(ada.get(schema.position("title").unwrap()), &Cell::Empty);
//! ```

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

/// A cell: what one column of one row holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    /// Nothing.
    Empty,
    /// Text.
    Text(Arc<str>),
    /// A number.
    Number(f64),
    /// A moment: milliseconds since the Unix epoch, UTC.
    Time(i64),
    /// True or false.
    Bool(bool),
    /// Several values.
    List(Arc<[Cell]>),
}

/// What kind a cell is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Nothing.
    Empty,
    /// Text.
    Text,
    /// A number.
    Number,
    /// A moment.
    Time,
    /// True or false.
    Bool,
    /// Several values.
    List,
}

/// The empty cell, lent for a column past a row's cells.
static EMPTY: Cell = Cell::Empty;

impl Cell {
    /// A text cell of `text`.
    #[must_use]
    pub fn text(text: &str) -> Self {
        Self::Text(Arc::from(text))
    }

    /// Its kind.
    #[must_use]
    pub const fn kind(&self) -> Kind {
        match self {
            Self::Empty => Kind::Empty,
            Self::Text(_) => Kind::Text,
            Self::Number(_) => Kind::Number,
            Self::Time(_) => Kind::Time,
            Self::Bool(_) => Kind::Bool,
            Self::List(_) => Kind::List,
        }
    }

    /// Its text, when it is text.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Its number, when it is one.
    #[must_use]
    pub const fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            _ => None,
        }
    }

    /// The order two cells sort in: empty last, then by kind (numbers,
    /// times, text, bools, lists), each kind by its value; numbers by
    /// their total order, so a NaN has its place.
    #[must_use]
    pub fn order(&self, other: &Self) -> Ordering {
        fn rank(cell: &Cell) -> u8 {
            match cell {
                Cell::Number(_) => 0,
                Cell::Time(_) => 1,
                Cell::Text(_) => 2,
                Cell::Bool(_) => 3,
                Cell::List(_) => 4,
                Cell::Empty => 5,
            }
        }
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Time(a), Self::Time(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::List(a), Self::List(b)) => a
                .iter()
                .zip(b.iter())
                .map(|(x, y)| x.order(y))
                .find(|order| order.is_ne())
                .unwrap_or_else(|| a.len().cmp(&b.len())),
            _ => rank(self).cmp(&rank(other)),
        }
    }
}

/// A source's columns, by path, in their order: it only grows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schema {
    paths: Vec<Arc<str>>,
    places: HashMap<Arc<str>, usize>,
}

impl Schema {
    /// This schema with column `path` at its end, unless it has it.
    #[must_use]
    pub fn with(mut self, path: &str) -> Self {
        self.add(path);
        self
    }

    /// Adds column `path` at its end, unless it has it: its place.
    pub fn add(&mut self, path: &str) -> usize {
        if let Some(at) = self.places.get(path) {
            return *at;
        }
        let path: Arc<str> = Arc::from(path);
        let at = self.paths.len();
        self.paths.push(Arc::clone(&path));
        self.places.insert(path, at);
        at
    }

    /// The place of column `path`, when it has it.
    #[must_use]
    pub fn position(&self, path: &str) -> Option<usize> {
        self.places.get(path).copied()
    }

    /// Its columns' paths, in order.
    #[must_use]
    pub fn paths(&self) -> &[Arc<str>] {
        &self.paths
    }

    /// How many columns it has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.paths.len()
    }

    /// Whether it has none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
}

/// A row: its id and its cells, in its schema's order.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// What it is kept by.
    pub id: Arc<str>,
    /// Its cells, a column each; fewer than the schema's columns when
    /// columns came after it.
    pub cells: Arc<[Cell]>,
}

impl Record {
    /// A row of id `id` and `cells`.
    #[must_use]
    pub fn new(id: &str, cells: Vec<Cell>) -> Self {
        Self {
            id: Arc::from(id),
            cells: Arc::from(cells),
        }
    }

    /// The cell at column `at`: empty past its cells.
    #[must_use]
    pub fn get(&self, at: usize) -> &Cell {
        self.cells.get(at).unwrap_or(&EMPTY)
    }

    /// Whether it is the very same row as `other` (the same cells,
    /// shared): what a view kept per row is kept by.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cells, &other.cells)
    }
}

/// What a source says changed.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// These rows, and no others: a first read, or a read that starts over.
    Reset(Vec<Record>),
    /// This row, new or in place of the one of its id.
    Upsert(Record),
    /// The row of this id is gone.
    Delete(Arc<str>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_order_empty_last_and_numbers_totally() {
        let mut cells = [
            Cell::Empty,
            Cell::text("b"),
            Cell::Number(f64::NAN),
            Cell::Number(2.0),
            Cell::text("a"),
            Cell::Number(-1.0),
        ];
        cells.sort_by(Cell::order);
        assert_eq!(
            cells.iter().map(Cell::kind).collect::<Vec<_>>(),
            [
                Kind::Number,
                Kind::Number,
                Kind::Number,
                Kind::Text,
                Kind::Text,
                Kind::Empty
            ]
        );
        assert_eq!(cells[0], Cell::Number(-1.0));
        assert_eq!(cells[3], Cell::text("a"));
    }

    #[test]
    fn a_schema_grows_and_keeps_each_column_s_place() {
        let mut schema = Schema::default().with("name");
        assert_eq!(schema.add("born"), 1);
        assert_eq!(schema.add("name"), 0, "had it");
        assert_eq!(schema.paths().len(), 2);
    }

    #[test]
    fn a_copied_row_is_the_same_row_and_a_new_one_is_not() {
        let ada = Record::new("ada", vec![Cell::text("Ada")]);
        let copy = ada.clone();
        assert!(ada.same(&copy));
        let again = Record::new("ada", vec![Cell::text("Ada")]);
        assert!(!ada.same(&again), "equal, but another");
        assert_eq!(ada, again);
    }
}
