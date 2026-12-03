//! [`JsonRows`]: JSON objects as rows of typed cells.
//!
//! An object's fields become columns by their path, nested objects
//! flattened (`fields.nationality`); the schema grows as new fields come.
//! A string that is a date or a moment (RFC 3339, or `YYYY-MM-DD`) is a
//! [`Cell::Time`]; numbers, booleans and lists their own; null and a
//! missing field empty.
//!
//! ```
//! use ctm_data::cell::Cell;
//! use ctm_data::json::JsonRows;
//! use serde_json::json;
//!
//! let mut rows = JsonRows::default();
//! let ada = rows.record("ada", &json!({
//!     "name": "Ada", "fields": {"born": "1952-03-01"}, "score": 0.9,
//! }));
//! let born = rows.schema().position("fields.born").unwrap();
//! assert!(matches!(ada.get(born), Cell::Time(_)));
//! assert_eq!(ada.get(rows.schema().position("score").unwrap()), &Cell::Number(0.9));
//! ```

use std::sync::Arc;

use chrono::{DateTime, NaiveDate};
use serde_json::Value;

use crate::cell::{Cell, Record, Schema};

/// Rows made from JSON objects, against a schema that grows.
#[derive(Debug, Clone, Default)]
pub struct JsonRows {
    schema: Schema,
}

impl JsonRows {
    /// The schema so far.
    #[must_use]
    pub const fn schema(&self) -> &Schema {
        &self.schema
    }

    /// The row of id `id` from object `value`: its fields at their
    /// columns, columns added for fields not met before.
    pub fn record(&mut self, id: &str, value: &Value) -> Record {
        let mut cells: Vec<Cell> = Vec::new();
        self.flatten("", value, &mut cells);
        Record {
            id: Arc::from(id),
            cells: Arc::from(cells),
        }
    }

    /// Puts `value`'s fields under `prefix` into `cells`, at their columns.
    fn flatten(&mut self, prefix: &str, value: &Value, cells: &mut Vec<Cell>) {
        let Value::Object(fields) = value else {
            return;
        };
        for (key, field) in fields {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            if field.is_object() {
                self.flatten(&path, field, cells);
                continue;
            }
            let at = self.schema.add(&path);
            if cells.len() <= at {
                cells.resize(at + 1, Cell::Empty);
            }
            cells[at] = cell_of(field);
        }
    }
}

/// The cell `value` is: a moment's text a time.
#[must_use]
pub fn cell_of(value: &Value) -> Cell {
    match value {
        Value::Null => Cell::Empty,
        Value::Bool(flag) => Cell::Bool(*flag),
        Value::Number(number) => number.as_f64().map_or(Cell::Empty, Cell::Number),
        Value::String(text) => time_of(text).map_or_else(|| Cell::text(text), Cell::Time),
        Value::Array(items) => Cell::List(items.iter().map(cell_of).collect()),
        Value::Object(_) => Cell::text(&value.to_string()),
    }
}

/// The moment `text` names, in milliseconds since the epoch: RFC 3339,
/// or a date at its midnight, UTC.
fn time_of(text: &str) -> Option<i64> {
    if let Ok(time) = DateTime::parse_from_rfc3339(text) {
        return Some(time.timestamp_millis());
    }
    let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fields_become_columns_and_the_schema_grows_with_new_ones() {
        let mut rows = JsonRows::default();
        let ada = rows.record("ada", &json!({"name": "Ada", "tags": ["a", 2]}));
        assert_eq!(rows.schema().paths().len(), 2);
        let bo = rows.record("bo", &json!({"title": "Port director", "name": "Bo"}));
        let paths: Vec<&str> = rows.schema().paths().iter().map(|p| &**p).collect();
        assert_eq!(paths, ["name", "tags", "title"]);
        // Each row's cells at the schema's places; Ada had no title yet.
        assert_eq!(bo.get(0), &Cell::text("Bo"));
        assert_eq!(bo.get(1), &Cell::Empty);
        assert_eq!(ada.get(2), &Cell::Empty);
        assert_eq!(
            ada.get(1),
            &Cell::List(Arc::from(vec![Cell::text("a"), Cell::Number(2.0)]))
        );
    }

    #[test]
    fn moments_and_dates_are_times_and_other_text_is_text() {
        assert_eq!(cell_of(&json!("1970-01-01T00:00:01Z")), Cell::Time(1000));
        assert_eq!(cell_of(&json!("1970-01-02")), Cell::Time(86_400_000));
        assert_eq!(cell_of(&json!("energy")), Cell::text("energy"));
        assert_eq!(cell_of(&json!(null)), Cell::Empty);
    }
}
