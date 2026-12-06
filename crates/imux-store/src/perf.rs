//! The architecture's instrumentation, kept: the spans a session
//! publishes (`perf.spans`, while `:instrument` is on), each with its
//! parent, node and path, and the graph they grow (`perf_node`s joined by
//! `perf_calls` edges). Answers what an agent asks of them:
//!
//! - `perf.graph {since}`: each node's calls and time (total, median,
//!   95th percentile, most) and each edge's, over the last `since`;
//! - `perf.hot {since, limit}`: the slowest spans, each with its path;
//! - `perf.compare {window, before}`: each node's time over the last
//!   `window` against the `window` ending `before` ago, the most changed
//!   first: what a change made faster or slower.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::database::Database;

/// The fields of a span kept, as `perf.spans` carries them: nothing else
/// a publisher sends is written (never a record's `id`).
const FIELDS: [&str; 9] = [
    "sid",
    "parent",
    "node",
    "parent_node",
    "path",
    "detail",
    "at_us",
    "took_us",
    "thread",
];

/// How many batches are kept between takings away of the old spans.
const CUT_EVERY: u32 = 60;

/// The spans kept, and for how long.
pub(crate) struct Perf {
    /// How long spans are kept, in microseconds.
    kept_us: u64,
    /// Batches since the old spans were last taken away.
    since: u32,
}

/// Now, in microseconds since the Unix epoch.
fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
        })
}

/// `text` (`90s`, `10m`, `2h`, `1d`; a number alone is seconds) in
/// microseconds.
fn micros(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let (number, unit) = text
        .find(|c: char| !c.is_ascii_digit())
        .map_or((text, "s"), |at| text.split_at(at));
    let number: u64 = number
        .parse()
        .map_err(|_| format!("{text:?} is no duration: 90s, 10m, 2h, 1d"))?;
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return Err(format!("{text:?} is no duration: 90s, 10m, 2h, 1d")),
    };
    Ok(number.saturating_mul(seconds).saturating_mul(1_000_000))
}

/// Duration parameter `key` of `params` in microseconds, `default` when
/// it is not given.
fn duration(params: &Value, key: &str, default: &str) -> Result<u64, String> {
    micros(&imux_kernel::params::text(params, key)?.unwrap_or_else(|| default.to_owned()))
}

/// The `p`th percentile of `values`, sorted.
fn percentile(sorted: &[u64], p: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    // Nearest rank: the smallest value with `p`% of them at or below it.
    sorted[(sorted.len() * p)
        .div_ceil(100)
        .saturating_sub(1)
        .min(sorted.len() - 1)]
}

/// Each node's calls and time between `from` and `to` (microseconds since
/// the epoch), by node.
fn nodes(
    db: &Database,
    from: u64,
    to: u64,
    session: Option<&str>,
) -> Result<BTreeMap<String, Value>, String> {
    let found = db.query(
        "SELECT node, took_us FROM span WHERE at_us >= $from AND at_us < $to AND (!$of OR session = $of)",
        json!({ "from": from, "to": to, "of": session }),
    )?;
    let mut took: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    for span in found
        .into_iter()
        .next()
        .and_then(|rows| rows.as_array().cloned())
        .unwrap_or_default()
    {
        if let (Some(node), Some(us)) = (span["node"].as_str(), span["took_us"].as_u64()) {
            took.entry(node.to_owned()).or_default().push(us);
        }
    }
    Ok(took
        .into_iter()
        .map(|(node, mut took)| {
            took.sort_unstable();
            let total: u64 = took.iter().sum();
            let summary = json!({
                "node": node,
                "calls": took.len(),
                "total_us": total,
                "p50_us": percentile(&took, 50),
                "p95_us": percentile(&took, 95),
                "max_us": took.last().copied().unwrap_or(0),
            });
            (node, summary)
        })
        .collect())
}

impl Perf {
    /// Spans kept for `hours`.
    pub(crate) fn new(hours: u32) -> Self {
        Self {
            kept_us: u64::from(hours).saturating_mul(3600 * 1_000_000),
            // The first batch of a run takes the old away, as every kept table does.
            since: CUT_EVERY,
        }
    }

    /// Keeps a `perf.spans` message: its spans, the graph's nodes and the
    /// edges they ran along (counted here, one write a batch); the old
    /// spans taken away now and then.
    pub(crate) fn keep(&mut self, db: &Database, data: &Value) {
        let session = data["session"].as_str().unwrap_or_default();
        let spans: Vec<Value> = data["spans"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|span| span["node"].is_string())
            .map(|span| {
                FIELDS
                    .iter()
                    .map(|field| ((*field).to_owned(), span[*field].clone()))
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            })
            .collect();
        if spans.is_empty() {
            return;
        }
        let mut edges: BTreeMap<(&str, &str), (u64, u64)> = BTreeMap::new();
        for span in &spans {
            if let (Some(from), Some(to)) = (span["parent_node"].as_str(), span["node"].as_str()) {
                let edge = edges.entry((from, to)).or_default();
                edge.0 += 1;
                edge.1 += span["took_us"].as_u64().unwrap_or(0);
            }
        }
        let edges: Vec<Value> = edges
            .into_iter()
            .map(|((from, to), (count, took))| json!({ "from": from, "to": to, "count": count, "took_us": took }))
            .collect();
        self.since += 1;
        let cut = (self.since >= CUT_EVERY).then(|| {
            self.since = 0;
            now_us().saturating_sub(self.kept_us)
        });
        if let Err(err) = db.add_spans(session, &spans, &edges, cut) {
            eprintln!("imux-store: spans: {err}");
        }
    }

    /// Answers `perf.*` call `method`; none when it is no such call.
    pub(crate) fn call(
        db: &Database,
        method: &str,
        params: &Value,
        limit: usize,
    ) -> Option<Result<Value, String>> {
        let session = match imux_kernel::params::text(params, "session") {
            Ok(session) => session,
            Err(why) => return Some(Err(why)),
        };
        let session = session.as_deref();
        let now = now_us();
        Some(match method {
            "perf.graph" => (|| {
                let from = now.saturating_sub(duration(params, "since", "10m")?);
                let nodes: Vec<Value> = nodes(db, from, now.saturating_add(1), session)?
                    .into_values()
                    .collect();
                let edges = db.query(
                    "SELECT parent_node, node, count() AS calls, math::sum(took_us) AS total_us FROM span
                     WHERE at_us >= $from AND parent_node AND (!$of OR session = $of)
                     GROUP BY parent_node, node",
                    json!({ "from": from, "of": session }),
                )?;
                let edges: Vec<Value> = edges
                    .into_iter()
                    .next()
                    .and_then(|rows| rows.as_array().cloned())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|edge| json!({ "from": edge["parent_node"], "to": edge["node"], "calls": edge["calls"], "total_us": edge["total_us"] }))
                    .collect();
                Ok(json!({ "nodes": nodes, "edges": edges }))
            })(),
            "perf.hot" => (|| {
                let from = now.saturating_sub(duration(params, "since", "10m")?);
                let found = db.query(
                    "SELECT sid, parent, node, detail, path, took_us, at_us, thread, session FROM span
                     WHERE at_us >= $from AND (!$of OR session = $of)
                     ORDER BY took_us DESC LIMIT $limit",
                    json!({ "from": from, "of": session, "limit": limit }),
                )?;
                Ok(found.into_iter().next().unwrap_or(Value::Null))
            })(),
            "perf.compare" => (|| {
                let window = duration(params, "window", "10m")?;
                let before = duration(params, "before", "1h")?;
                let then_to = now.saturating_sub(before);
                let earlier = nodes(db, then_to.saturating_sub(window), then_to, session)?;
                let later = nodes(
                    db,
                    now.saturating_sub(window),
                    now.saturating_add(1),
                    session,
                )?;
                let mut changed: Vec<(f64, Value)> = earlier
                    .keys()
                    .chain(later.keys())
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .map(|node| {
                        let (was, is) = (earlier.get(node), later.get(node));
                        let p50 =
                            |summary: Option<&Value>| summary.and_then(|s| s["p50_us"].as_u64());
                        #[allow(clippy::cast_precision_loss, reason = "a ratio of microseconds")]
                        let ratio = match (p50(was), p50(is)) {
                            (Some(was), Some(is)) if was > 0 => is as f64 / was as f64,
                            _ => 1.0,
                        };
                        (
                            (ratio.ln()).abs(),
                            json!({ "node": node, "before": was, "after": is, "p50_ratio": ratio }),
                        )
                    })
                    .collect();
                changed.sort_by(|a, b| b.0.total_cmp(&a.0));
                Ok(Value::Array(
                    changed
                        .into_iter()
                        .take(limit)
                        .map(|(_, node)| node)
                        .collect(),
                ))
            })(),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_as_ps_does() {
        assert_eq!(micros("90s"), Ok(90_000_000));
        assert_eq!(micros("10m"), Ok(600_000_000));
        assert_eq!(micros("2h"), Ok(7_200_000_000));
        assert_eq!(micros("5"), Ok(5_000_000));
        assert!(micros("soon").is_err());
        assert!(micros("3w").is_err());
    }

    #[test]
    fn spans_kept_answer_the_graph_the_hottest_and_a_comparison() {
        let dir = std::env::temp_dir().join(format!("imux-store-perf-{}", std::process::id()));
        let db = Database::open(&dir).unwrap_or_else(|err| panic!("open: {err}"));
        let mut perf = Perf::new(6);
        let now = now_us();
        let span = |sid: u64, node: &str, parent: Option<&str>, took: u64, ago: u64| {
            json!({ "sid": sid, "node": node, "parent_node": parent, "path": node,
                    "at_us": now - ago, "took_us": took, "id": "span:taken" })
        };
        let hour = 3_600_000_000;
        perf.keep(
            &db,
            &json!({ "session": "s", "spans": [
                span(1, "imux.draw", None, 900, 1000),
                span(2, "ctm.render", Some("imux.draw"), 800, 900),
                span(3, "ctm.render", Some("imux.draw"), 100, 800),
                // An hour ago, ctm.render took ten times less.
                span(4, "ctm.render", Some("imux.draw"), 10, hour + 1000),
            ]}),
        );
        let call = |method: &str, params: Value| {
            Perf::call(&db, method, &params, 10)
                .unwrap_or_else(|| panic!("{method} is perf's"))
                .unwrap_or_else(|err| panic!("{method}: {err}"))
        };
        let graph = call("perf.graph", json!({ "since": "10m" }));
        let render = graph["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|node| node["node"] == "ctm.render")
            .cloned();
        assert_eq!(
            render.as_ref().map(|node| node["calls"].clone()),
            Some(json!(2)),
            "{graph}"
        );
        assert_eq!(render.map(|node| node["max_us"].clone()), Some(json!(800)));
        assert_eq!(graph["edges"][0]["from"], "imux.draw", "{graph}");
        assert_eq!(graph["edges"][0]["calls"], 2, "{graph}");
        let hot = call("perf.hot", json!({}));
        assert_eq!(hot[0]["node"], "imux.draw", "the slowest first: {hot}");
        let compare = call("perf.compare", json!({ "window": "10m", "before": "1h" }));
        assert_eq!(
            compare[0]["node"], "ctm.render",
            "the most changed first: {compare}"
        );
        // What a publisher sent beyond a span's fields is not written.
        let ids = db
            .query("SELECT VALUE record::id(id) FROM span", Value::Null)
            .unwrap_or_default();
        assert!(
            !ids.iter()
                .flat_map(|rows| rows.as_array().cloned().unwrap_or_default())
                .any(|id| id == "taken"),
            "{ids:?}"
        );
        assert!(Perf::call(&db, "store.events", &json!({}), 10).is_none());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_percentile_is_taken_from_the_sorted() {
        assert_eq!(percentile(&[1, 2, 3, 4, 100], 50), 3);
        assert_eq!(percentile(&[1, 2, 3, 4, 100], 95), 100);
        assert_eq!(percentile(&[100, 800], 95), 800);
        assert_eq!(percentile(&[], 95), 0);
    }
}
