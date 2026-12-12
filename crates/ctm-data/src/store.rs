//! [`Rows`]: a source's rows, kept as its changes say, each change saying
//! what it did ([`Applied`]) so what is drawn from them is changed in
//! place, not made again.
//!
//! ```
//! use ctm_data::cell::{Cell, Change, Record};
//! use ctm_data::store::{Applied, Rows};
//!
//! let mut rows = Rows::default();
//! rows.apply(Change::Reset(vec![Record::new("ada", vec![Cell::text("Ada")])]));
//! let bo = Record::new("bo", vec![Cell::text("Bo")]);
//! assert_eq!(rows.apply(Change::Upsert(bo)), Applied::Inserted(1));
//! assert_eq!(rows.apply(Change::Delete("ada".into())), Applied::Deleted(0));
//! assert_eq!(rows.len(), 1);
//! ```

use std::collections::HashMap;
use std::sync::Arc;

use crate::cell::{Cell, Change, Record};

/// Whether two rows' cells are the same: a number by its bits, so a NaN
/// read again is the same NaN, never a change each read.
fn same_cells(held: &[Cell], read: &[Cell]) -> bool {
    held.len() == read.len()
        && held.iter().zip(read).all(|pair| match pair {
            (Cell::Number(a), Cell::Number(b)) => a.to_bits() == b.to_bits(),
            (Cell::List(a), Cell::List(b)) => same_cells(a, b),
            (a, b) => a == b,
        })
}

/// What a change did to the rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// All of them are new.
    Reset,
    /// A row came, at this place (the last).
    Inserted(usize),
    /// The row at this place is another.
    Updated(usize),
    /// The row at this place went; those after it moved up one.
    Deleted(usize),
    /// Nothing: the very same row again, or a row gone that was not here.
    Nothing,
}

/// A source's rows, in the order they came, each kept once by its id.
#[derive(Debug, Clone, Default)]
pub struct Rows {
    records: Vec<Record>,
    places: HashMap<Arc<str>, usize>,
    version: u64,
}

impl Rows {
    /// Applies `change`: what it did.
    pub fn apply(&mut self, change: Change) -> Applied {
        let applied = match change {
            Change::Reset(records) => {
                // One row an id, as upserts keep it: an id read twice is
                // the later record in the first one's place, so a delete
                // of it takes it away whole.
                self.records.clear();
                self.places.clear();
                for record in records {
                    if let Some(at) = self.places.get(&record.id).copied() {
                        self.records[at] = record;
                    } else {
                        self.places
                            .insert(Arc::clone(&record.id), self.records.len());
                        self.records.push(record);
                    }
                }
                Applied::Reset
            }
            Change::Upsert(record) => match self.places.get(&record.id).copied() {
                Some(at) if self.records[at].same(&record) => Applied::Nothing,
                Some(at) => {
                    self.records[at] = record;
                    Applied::Updated(at)
                }
                None => {
                    let at = self.records.len();
                    self.places.insert(Arc::clone(&record.id), at);
                    self.records.push(record);
                    Applied::Inserted(at)
                }
            },
            Change::Delete(id) => match self.places.remove(&id) {
                Some(at) => {
                    self.records.remove(at);
                    self.reindex(at);
                    Applied::Deleted(at)
                }
                None => Applied::Nothing,
            },
        };
        if applied != Applied::Nothing {
            self.version = self.version.wrapping_add(1);
        }
        applied
    }

    /// Takes `records`, a whole fresh read, as the changes it comes to:
    /// rows gone deleted, rows changed (by value) or new upserted, the
    /// rest left as they are. A read of rows into none is a reset; of
    /// none into none, nothing.
    pub fn merge(&mut self, records: Vec<Record>) -> Vec<Applied> {
        if self.records.is_empty() {
            if records.is_empty() {
                return Vec::new();
            }
            return vec![self.apply(Change::Reset(records))];
        }
        let mut applied = self.delete_gone(&records);
        for record in records {
            let same = self
                .get(&record.id)
                .is_some_and(|held| same_cells(&held.cells, &record.cells));
            if !same {
                applied.push(self.apply(Change::Upsert(record)));
            }
        }
        applied
    }

    /// The rows `fresh` has not, deleted at once: each said as its own
    /// delete would say it (where it was once those before it went), the
    /// rows kept and found again once, not after each (a read whose ids
    /// all changed is linear in the rows, never their square).
    fn delete_gone(&mut self, fresh: &[Record]) -> Vec<Applied> {
        let fresh: std::collections::HashSet<&str> =
            fresh.iter().map(|record| &*record.id).collect();
        let mut applied = Vec::new();
        let mut gone = 0usize;
        for (at, record) in self.records.iter().enumerate() {
            if !fresh.contains(&*record.id) {
                applied.push(Applied::Deleted(at - gone));
                gone += 1;
            }
        }
        if gone == 0 {
            return applied;
        }
        self.records.retain(|record| fresh.contains(&*record.id));
        self.reindex(0);
        self.version = self.version.wrapping_add(gone as u64);
        applied
    }

    /// Places from `from` on, found again.
    fn reindex(&mut self, from: usize) {
        if from == 0 {
            self.places.clear();
        }
        for (at, record) in self.records.iter().enumerate().skip(from) {
            self.places.insert(Arc::clone(&record.id), at);
        }
    }

    /// The rows, in the order they came.
    #[must_use]
    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// The row of id `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Record> {
        self.places.get(id).map(|at| &self.records[*at])
    }

    /// How many times what it holds changed.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// How many rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether it has none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::Cell;

    fn row(id: &str, name: &str) -> Record {
        Record::new(id, vec![Cell::text(name)])
    }

    #[test]
    fn an_id_read_twice_is_one_row_a_delete_takes_away() {
        let mut rows = Rows::default();
        rows.apply(Change::Reset(vec![
            row("a", "A"),
            row("b", "B"),
            row("a", "A2"),
        ]));
        assert_eq!(rows.records().len(), 2);
        rows.merge(vec![row("b", "B")]);
        assert_eq!(rows.records().len(), 1, "a gone whole");
    }

    #[test]
    fn a_row_holding_a_nan_read_again_is_no_change() {
        let mut rows = Rows::default();
        let nan = || Record::new("a", vec![Cell::Number(f64::NAN)]);
        rows.merge(vec![nan()]);
        assert_eq!(rows.merge(vec![nan()]), Vec::<Applied>::new());
    }

    #[test]
    fn a_fresh_read_merges_as_deletes_and_upserts_and_leaves_the_rest() {
        let mut rows = Rows::default();
        assert_eq!(
            rows.merge(vec![row("a", "A"), row("b", "B"), row("c", "C")]),
            [Applied::Reset]
        );
        let kept = rows.get("c").cloned();
        let applied = rows.merge(vec![row("b", "B2"), row("c", "C"), row("d", "D")]);
        assert_eq!(
            applied,
            [
                Applied::Deleted(0),
                Applied::Updated(0),
                Applied::Inserted(2)
            ]
        );
        // c, equal by value, was left as it was: the very same row.
        assert!(
            rows.get("c")
                .zip(kept.as_ref())
                .is_some_and(|(now, then)| now.same(then))
        );
    }

    #[test]
    fn rows_gone_are_said_as_deletes_one_after_another_would_say_them() {
        let names = ["a", "b", "c", "d", "e", "f"];
        let mut rows = Rows::default();
        rows.merge(names.iter().map(|n| row(n, n)).collect());
        let version = rows.version();
        // a, c, d and f gone: each where it was once those before it went.
        let applied = rows.merge(vec![row("b", "b"), row("e", "e")]);
        assert_eq!(
            applied,
            [
                Applied::Deleted(0),
                Applied::Deleted(1),
                Applied::Deleted(1),
                Applied::Deleted(2)
            ]
        );
        assert_eq!(rows.version(), version + 4, "one change a delete");
        assert_eq!(
            rows.get("e").map(|r| r.id.to_string()),
            Some("e".to_owned())
        );
        assert_eq!(rows.records().len(), 2);
    }

    #[test]
    fn no_rows_read_into_none_changes_nothing() {
        let mut rows = Rows::default();
        for _ in 0..3 {
            assert_eq!(rows.merge(Vec::new()), []);
        }
        assert_eq!(rows.version(), 0);
    }

    #[test]
    fn a_read_of_every_id_new_is_linear_in_the_rows() {
        let read = |from: usize| -> Vec<Record> {
            (from..from + 40_000)
                .map(|n| row(&n.to_string(), "x"))
                .collect()
        };
        let mut rows = Rows::default();
        rows.merge(read(0));
        let began = std::time::Instant::now();
        let applied = rows.merge(read(40_000));
        assert_eq!(applied.len(), 80_000);
        assert_eq!(rows.records().len(), 40_000);
        assert!(
            began.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            began.elapsed()
        );
    }

    #[test]
    fn changes_keep_each_row_once_and_say_what_they_did() {
        let mut rows = Rows::default();
        assert_eq!(
            rows.apply(Change::Reset(vec![row("a", "A"), row("b", "B")])),
            Applied::Reset
        );
        assert_eq!(
            rows.apply(Change::Upsert(row("c", "C"))),
            Applied::Inserted(2)
        );
        assert_eq!(
            rows.apply(Change::Upsert(row("a", "A2"))),
            Applied::Updated(0)
        );
        let same = rows.records()[0].clone();
        let version = rows.version();
        assert_eq!(rows.apply(Change::Upsert(same)), Applied::Nothing);
        assert_eq!(rows.version(), version, "nothing moved");
        assert_eq!(rows.apply(Change::Delete("a".into())), Applied::Deleted(0));
        assert_eq!(
            rows.get("c").map(|r| r.get(0).clone()),
            Some(Cell::text("C"))
        );
        assert_eq!(rows.apply(Change::Delete("zz".into())), Applied::Nothing);
        let ids: Vec<&str> = rows.records().iter().map(|r| &*r.id).collect();
        assert_eq!(ids, ["b", "c"]);
        // After a delete, the rows behind it are found at their new places.
        assert_eq!(
            rows.apply(Change::Upsert(row("c", "C2"))),
            Applied::Updated(1)
        );
    }
}
