//! Debug metrics: what drawing and the components cost, to find what to
//! make faster. A [`Book`] keeps named series of numbers (a frame's
//! layout, each pane's render, a host's flush and key-to-frame times,
//! memory) over the last [`WINDOW`], and each pane's counters as its
//! component last reported them ([`crate::Component::metrics`]).
//!
//! Recorded only in debug builds and only while on (`metrics`): a
//! release build and a closed book cost nothing.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

/// How far back a series' summary reaches.
pub const WINDOW: Duration = Duration::from_secs(10);

/// A series summed up over [`WINDOW`].
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    /// Its name: `frame.layout`, `pane.people 1`, `memory.mb`.
    pub name: String,
    /// The last value.
    pub last: f64,
    /// The median.
    pub p50: f64,
    /// The 95th percentile.
    pub p95: f64,
    /// How many values it holds.
    pub count: usize,
}

/// The metrics book.
#[derive(Debug, Default)]
pub struct Book {
    on: bool,
    series: BTreeMap<String, VecDeque<(Instant, f64)>>,
    counters: Vec<(String, Vec<(String, u64)>)>,
}

impl Book {
    /// Whether it records: on, in a debug build.
    #[must_use]
    pub const fn on(&self) -> bool {
        self.on && cfg!(debug_assertions)
    }

    /// Starts or stops recording; stopping forgets what it held.
    pub fn set_on(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.series.clear();
            self.counters.clear();
        }
    }

    /// Adds `value` to series `name` at `now`, when it records.
    pub fn record(&mut self, name: &str, value: f64, now: Instant) {
        if !self.on() {
            return;
        }
        let series = self.series.entry(name.to_owned()).or_default();
        series.push_back((now, value));
        while series
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > WINDOW)
        {
            series.pop_front();
        }
    }

    /// Adds `took` to series `name`, in milliseconds.
    pub fn time(&mut self, name: &str, took: Duration, now: Instant) {
        self.record(name, took.as_secs_f64() * 1000.0, now);
    }

    /// Puts every pane's counters, as reported this frame.
    pub fn set_counters(&mut self, counters: Vec<(String, Vec<(String, u64)>)>) {
        if self.on() {
            self.counters = counters;
        }
    }

    /// Each pane's counters.
    #[must_use]
    pub fn counters(&self) -> &[(String, Vec<(String, u64)>)] {
        &self.counters
    }

    /// Every series summed up, by name.
    #[must_use]
    pub fn summaries(&self) -> Vec<Summary> {
        self.series
            .iter()
            .filter(|(_, values)| !values.is_empty())
            .map(|(name, values)| {
                let mut sorted: Vec<f64> = values.iter().map(|(_, value)| *value).collect();
                sorted.sort_by(f64::total_cmp);
                let at = |share: f64| {
                    // A share of the count, as an index: within it.
                    #[allow(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        clippy::cast_precision_loss
                    )]
                    let index = ((sorted.len() - 1) as f64 * share).round() as usize;
                    sorted[index.min(sorted.len() - 1)]
                };
                Summary {
                    name: name.clone(),
                    last: values.back().map_or(0.0, |(_, value)| *value),
                    p50: at(0.5),
                    p95: at(0.95),
                    count: values.len(),
                }
            })
            .collect()
    }

    /// Everything it holds, as JSON: what `metrics dump` writes.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        let series: serde_json::Map<String, serde_json::Value> = self
            .summaries()
            .into_iter()
            .map(|summary| {
                (
                    summary.name,
                    serde_json::json!({
                        "last": summary.last, "p50": summary.p50,
                        "p95": summary.p95, "count": summary.count,
                    }),
                )
            })
            .collect();
        let counters: serde_json::Map<String, serde_json::Value> = self
            .counters
            .iter()
            .map(|(pane, counters)| {
                let counters: serde_json::Map<String, serde_json::Value> = counters
                    .iter()
                    .map(|(name, count)| (name.clone(), serde_json::json!(count)))
                    .collect();
                (pane.clone(), serde_json::Value::Object(counters))
            })
            .collect();
        serde_json::json!({"window_s": WINDOW.as_secs(), "series": series, "panes": counters})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_sums_up_its_window_and_a_closed_book_records_nothing() {
        let mut book = Book::default();
        let now = Instant::now();
        book.record("frame", 1.0, now);
        assert!(book.summaries().is_empty(), "off");
        book.set_on(true);
        for value in 1..=100 {
            book.record("frame", f64::from(value), now);
        }
        let summary = &book.summaries()[0];
        assert_eq!(
            (summary.last, summary.p50, summary.p95, summary.count),
            (100.0, 51.0, 95.0, 100)
        );
        // Past the window, the old values go.
        book.record("frame", 7.0, now + WINDOW + Duration::from_secs(1));
        assert_eq!(book.summaries()[0].count, 1);
        assert_eq!(book.to_json()["series"]["frame"]["last"], 7.0);
        book.set_on(false);
        assert!(book.summaries().is_empty(), "forgotten");
    }
}
