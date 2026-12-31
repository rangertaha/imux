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

use sea_orm::{ColumnTrait as _, EntityTrait as _, QueryFilter as _};

use crate::database::{Database, rows};
use crate::entity::span;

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

/// The spans kept and asked of: their old taken away as every kept
/// table's are (the store's `Retention`), not here.
pub(crate) struct Perf;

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

/// The most spans a `perf.*` call reads: the newest of its window. Six
/// hours of instrumentation are millions of spans; each call is answered
/// from these (`capped` says so), aggregated by the database, never read
/// whole into the store.
const MOST_SPANS: usize = 100_000;

/// The spans of a window a `perf.*` call reads (`w`): those between the
/// first two values bound and (microseconds since the epoch), of the
/// session the next two name if any (null: every session's), the newest
/// of them, as many as the fifth.
const WINDOW: &str = "WITH w AS (
         SELECT id, node, parent_node, took_us FROM span
         WHERE at_us >= ? AND at_us < ? AND (? IS NULL OR session = ?)
         ORDER BY at_us DESC LIMIT ?
     )";

/// The values [`WINDOW`] binds, in its order.
fn window(from: u64, to: u64, session: Option<&str>, most: usize) -> Vec<Value> {
    let of = Value::from(session);
    vec![
        Value::from(from),
        Value::from(to),
        of.clone(),
        of,
        Value::from(most),
    ]
}

/// A number SQLite answered with (an aggregate may be a float), whole.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "microseconds, never negative, far below 2^53"
)]
fn whole(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_f64().map(|f| f.max(0.0).round() as u64))
        .unwrap_or(0)
}

/// Each node's calls and time between `from` and `to` (microseconds since
/// the epoch), by node, of the newest `most` spans; and whether there
/// were more (`true`: capped).
fn nodes(
    db: &Database,
    from: u64,
    to: u64,
    session: Option<&str>,
    most: usize,
) -> Result<(BTreeMap<String, Value>, bool), String> {
    // Aggregated where the spans are: one row a node comes back. Each
    // percentile by nearest rank: the call at rank ceil(p% of the
    // node's calls), its calls in order of their time.
    let (query, values) = (
        format!(
            "{WINDOW}, ranked AS (
                 SELECT node, took_us,
                     ROW_NUMBER() OVER (PARTITION BY node ORDER BY took_us) AS rank,
                     COUNT(*) OVER (PARTITION BY node) AS n
                 FROM w
             )
             SELECT node, COUNT(*) AS calls, SUM(took_us) AS total_us, MAX(took_us) AS max_us,
                 MIN(CASE WHEN rank >= (n * 50 + 99) / 100 THEN took_us END) AS p50_us,
                 MIN(CASE WHEN rank >= (n * 95 + 99) / 100 THEN took_us END) AS p95_us
             FROM ranked GROUP BY node ORDER BY node"
        ),
        window(from, to, session, most),
    );
    let found = db.ask(move |conn| async move { rows(&conn.db, &query, &values).await })?;
    let mut read = 0;
    let nodes = found
        .into_iter()
        .filter_map(|row| {
            let node = row["node"].as_str()?.to_owned();
            let calls = whole(&row["calls"]);
            read += calls;
            let summary = json!({
                "node": node,
                "calls": calls,
                "total_us": whole(&row["total_us"]),
                "p50_us": whole(&row["p50_us"]),
                "p95_us": whole(&row["p95_us"]),
                "max_us": whole(&row["max_us"]),
            });
            Some((node, summary))
        })
        .collect();
    Ok((nodes, read >= most as u64))
}

impl Perf {
    /// Keeps a `perf.spans` message: its spans, the graph's nodes and the
    /// edges they ran along (counted here, one write a batch).
    pub(crate) fn keep(db: &Database, data: &Value) {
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
        if let Err(err) = db.add_spans(session, &spans, &edges) {
            imux_kernel::complain!("imux store: spans: {err}");
        }
    }

    /// Answers `perf.*` call `method`; none when it is no such call.
    pub(crate) fn call(
        db: &Database,
        method: &str,
        params: &Value,
        limit: usize,
    ) -> Option<Result<Value, String>> {
        Self::answer(db, method, params, limit, MOST_SPANS)
    }

    /// [`Perf::call`], each window read to its newest `most` spans.
    fn answer(
        db: &Database,
        method: &str,
        params: &Value,
        limit: usize,
        most: usize,
    ) -> Option<Result<Value, String>> {
        let session = match imux_kernel::params::text(params, "session") {
            Ok(session) => session,
            Err(why) => return Some(Err(why)),
        };
        let session = session.as_deref();
        let now = now_us();
        let to = now.saturating_add(1);
        Some(match method {
            "perf.graph" => (|| {
                let from = now.saturating_sub(duration(params, "since", "10m")?);
                let (nodes, capped) = nodes(db, from, to, session, most)?;
                let (query, values) = (
                    format!(
                        "{WINDOW} SELECT parent_node, node, COUNT(*) AS calls, SUM(took_us) AS total_us
                         FROM w WHERE parent_node IS NOT NULL
                         GROUP BY parent_node, node ORDER BY parent_node, node"
                    ),
                    window(from, to, session, most),
                );
                let edges =
                    db.ask(move |conn| async move { rows(&conn.db, &query, &values).await })?;
                let edges: Vec<Value> = edges
                    .into_iter()
                    .map(|edge| json!({ "from": edge["parent_node"], "to": edge["node"], "calls": whole(&edge["calls"]), "total_us": whole(&edge["total_us"]) }))
                    .collect();
                let nodes: Vec<Value> = nodes.into_values().collect();
                Ok(json!({ "nodes": nodes, "edges": edges, "capped": capped }))
            })(),
            "perf.hot" => (|| {
                let from = now.saturating_sub(duration(params, "since", "10m")?);
                // The window's slowest by their ids, then only those read whole.
                let mut values = window(from, to, session, most);
                values.push(Value::from(limit));
                let query = format!("{WINDOW} SELECT id FROM w ORDER BY took_us DESC LIMIT ?");
                let spans = db.ask(move |conn| async move {
                    let ids: Vec<i64> = rows(&conn.db, &query, &values)
                        .await?
                        .iter()
                        .filter_map(|row| row["id"].as_i64())
                        .collect();
                    span::Entity::find()
                        .filter(span::Column::Id.is_in(ids))
                        .all(&conn.db)
                        .await
                })?;
                let mut spans = spans;
                spans.sort_by(|a, b| b.took_us.cmp(&a.took_us).then(b.at_us.cmp(&a.at_us)));
                Ok(spans
                    .into_iter()
                    .map(|span| {
                        json!({
                            "sid": span.sid, "parent": span.parent, "node": span.node,
                            "detail": span.detail, "path": span.path, "took_us": span.took_us,
                            "at_us": span.at_us, "thread": span.thread, "session": span.session,
                        })
                    })
                    .collect())
            })(),
            "perf.compare" => (|| {
                let window = duration(params, "window", "10m")?;
                let before = duration(params, "before", "1h")?;
                let then_to = now.saturating_sub(before);
                let (earlier, _) =
                    nodes(db, then_to.saturating_sub(window), then_to, session, most)?;
                let (later, _) = nodes(db, now.saturating_sub(window), to, session, most)?;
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
        let scratch = crate::scratch::Scratch::new("perf");
        let db = Database::open(scratch.path()).unwrap_or_else(|err| panic!("open: {err}"));
        let now = now_us();
        let span = |sid: u64, node: &str, parent: Option<&str>, took: u64, ago: u64| {
            json!({ "sid": sid, "node": node, "parent_node": parent, "path": node,
                    "at_us": now - ago, "took_us": took, "id": "span:taken" })
        };
        let hour = 3_600_000_000;
        Perf::keep(
            &db,
            &json!({ "session": "s", "spans": [
                span(1, "imux.draw", None, 900, 1000),
                span(2, "i3tui.render", Some("imux.draw"), 800, 900),
                span(3, "i3tui.render", Some("imux.draw"), 100, 800),
                // An hour ago, i3tui.render took ten times less.
                span(4, "i3tui.render", Some("imux.draw"), 10, hour + 1000),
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
            .find(|node| node["node"] == "i3tui.render")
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
            compare[0]["node"], "i3tui.render",
            "the most changed first: {compare}"
        );
        // What a publisher sent beyond a span's fields is not written:
        // a row's id is the table's own.
        let ids = db
            .query("SELECT id FROM span", &[])
            .unwrap_or_else(|err| panic!("{err}"));
        assert!(
            !ids.is_empty() && ids.iter().all(|row| row["id"].is_i64()),
            "{ids:?}"
        );
        assert!(Perf::call(&db, "store.events", &json!({}), 10).is_none());
        drop(db);
    }

    #[test]
    fn a_window_of_many_spans_is_read_to_its_newest_and_answered_aggregated() {
        let scratch = crate::scratch::Scratch::new("perf-many");
        let db = Database::open(scratch.path()).unwrap_or_else(|err| panic!("open: {err}"));
        let now = now_us();
        // 3000 spans of two nodes, a millisecond apart: the newest 1000 read.
        let spans: Vec<Value> = (0..3000u64)
            .map(|n| {
                json!({ "sid": n, "node": if n % 2 == 0 { "a" } else { "b" },
                        "parent_node": "root", "path": "root/a", "at_us": now - (3000 - n) * 1000,
                        "took_us": if n >= 2000 { 7 } else { 1_000_000 } })
            })
            .collect();
        Perf::keep(&db, &json!({ "session": "s", "spans": spans }));
        let call = |method: &str, params: Value| {
            Perf::answer(&db, method, &params, 10, 1000)
                .unwrap_or_else(|| panic!("{method} is perf's"))
                .unwrap_or_else(|err| panic!("{method}: {err}"))
        };
        let graph = call("perf.graph", json!({ "since": "1h" }));
        assert_eq!(graph["capped"], true, "{graph}");
        // One row a node, of the newest thousand only (each took 7µs).
        assert_eq!(graph["nodes"].as_array().map(Vec::len), Some(2), "{graph}");
        for node in graph["nodes"].as_array().into_iter().flatten() {
            assert_eq!(node["calls"], 500, "{graph}");
            assert_eq!(node["total_us"], 3500, "{graph}");
            assert_eq!(node["p50_us"], 7, "{graph}");
            assert_eq!(node["p95_us"], 7, "{graph}");
            assert_eq!(node["max_us"], 7, "{graph}");
        }
        assert_eq!(graph["edges"].as_array().map(Vec::len), Some(2), "{graph}");
        assert_eq!(graph["edges"][0]["calls"], 500, "{graph}");
        let hot = call("perf.hot", json!({ "since": "1h" }));
        assert_eq!(hot.as_array().map(Vec::len), Some(10), "{hot}");
        assert_eq!(hot[0]["took_us"], 7, "the window's newest only: {hot}");
        assert_eq!(hot[0]["path"], "root/a", "{hot}");
        // A percentile by nearest rank, of every call (none dropped as a
        // repeat).
        let few = crate::scratch::Scratch::new("perf-rank");
        let ranked = Database::open(few.path()).unwrap_or_else(|err| panic!("open: {err}"));
        let spans: Vec<Value> = [1, 1, 1, 2, 3]
            .iter()
            .enumerate()
            .map(|(n, took)| json!({ "sid": n, "node": "x", "at_us": now - 10, "took_us": took }))
            .collect();
        Perf::keep(&ranked, &json!({ "session": "s", "spans": spans }));
        let graph = Perf::call(&ranked, "perf.graph", &json!({}), 10)
            .and_then(Result::ok)
            .unwrap_or_default();
        assert_eq!(graph["nodes"][0]["p50_us"], 1, "{graph}");
        assert_eq!(graph["nodes"][0]["p95_us"], 3, "{graph}");
        assert_eq!(graph["capped"], false, "{graph}");
        drop((db, ranked));
    }
}
