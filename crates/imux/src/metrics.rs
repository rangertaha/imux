//! What the session costs, always counted and cheap: frames and how long
//! each took to draw, how long a key waits for the frame that shows it,
//! bytes read from programs and sent to clients, messages handled, the
//! process's memory and CPU time; each terminal's bytes and parse time.
//! `session.metrics` answers with it; `metrics.sample` publishes it
//! every [`SAMPLE`] for a store to keep.
//!
//! In debug mode ([`Phases`]: a debug build, or `IMUX_PROFILE=1`) each
//! phase of the server's loop and of a frame is timed too, answered
//! under `phases`: where a turn's time goes, to find what to make
//! faster. It is shown on the bar as it runs only when asked for
//! (`IMUX_PROFILE=1`), never just because the build is a debug one.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How often a sample is published.
pub(crate) const SAMPLE: Duration = Duration::from_secs(10);

/// How often the spans recorded are published (`perf.spans`).
pub(crate) const SPANS: Duration = Duration::from_secs(1);

/// The `perf.spans` message: session `session`'s spans, each with its
/// parent, node and path, and how many were let go for want of room.
pub(crate) fn spans_message(
    session: &str,
    spans: &[i3tui_tiles::trace::Record],
    dropped: u64,
) -> Value {
    let spans: Vec<Value> = spans
        .iter()
        .map(|span| {
            json!({
                "sid": span.id,
                "parent": span.parent,
                "node": span.node,
                "parent_node": span.parent_node,
                "path": span.path,
                "detail": span.detail,
                "at_us": span.at_us,
                "took_us": span.took_us,
                "thread": span.thread,
            })
        })
        .collect();
    json!({ "session": session, "spans": spans, "dropped": dropped })
}

/// How many recent values a series keeps for its percentiles.
const KEPT: usize = 512;

/// Recent durations, in microseconds.
#[derive(Debug, Default)]
struct Series(VecDeque<u32>);

impl Series {
    fn add(&mut self, took: Duration) {
        if self.0.len() == KEPT {
            self.0.pop_front();
        }
        self.0
            .push_back(u32::try_from(took.as_micros()).unwrap_or(u32::MAX));
    }

    /// Its median, 95th and 99th percentiles and most, in microseconds.
    fn summary(&self) -> Value {
        if self.0.is_empty() {
            return json!({ "count": 0 });
        }
        let mut sorted: Vec<u32> = self.0.iter().copied().collect();
        sorted.sort_unstable();
        let at = |q: usize| sorted[(sorted.len() - 1) * q / 100];
        json!({
            "count": sorted.len(),
            "p50": at(50),
            "p95": at(95),
            "p99": at(99),
            "max": sorted[sorted.len() - 1],
        })
    }
}

/// A phase begun ([`Phases::start`]): its name, when it began when
/// phases are timed, and its span.
pub(crate) struct Phase {
    name: &'static str,
    began: Option<Instant>,
    span: i3tui_tiles::trace::Span,
}

/// Each phase's recent durations, by name, in debug mode; nothing, and
/// no clock read, otherwise.
#[derive(Debug, Default)]
pub(crate) struct Phases {
    on: bool,
    /// Shown on the bar: asked for by `IMUX_PROFILE`.
    shown: bool,
    series: std::collections::BTreeMap<&'static str, Series>,
    /// Each phase's total since the bar last showed them, to rank them.
    spent: std::collections::BTreeMap<&'static str, Duration>,
    /// Each phase's total and count since the session began.
    total: std::collections::BTreeMap<&'static str, (Duration, u64)>,
}

impl Phases {
    /// On in a debug build, or when `IMUX_PROFILE` is set (not `0`);
    /// shown on the bar only in the second case.
    pub(crate) fn from_env() -> Self {
        let asked = std::env::var_os("IMUX_PROFILE").is_some_and(|value| value != "0");
        // The architecture's spans are recorded as the phases are timed:
        // in a debug build or when asked (`:instrument` changes it later).
        i3tui_tiles::trace::set_on(cfg!(debug_assertions) || asked);
        Self {
            on: cfg!(debug_assertions) || asked,
            shown: asked,
            ..Self::default()
        }
    }

    /// Whether its line is shown on the bar.
    pub(crate) const fn shown(&self) -> bool {
        self.shown
    }

    /// Whether phases are timed.
    pub(crate) const fn on(&self) -> bool {
        self.on
    }

    /// Phase `name` begun: timed when phases are, and a span of the
    /// architecture's graph while instrumentation records (its node is
    /// the phase's name: `imux.draw`).
    pub(crate) fn start(&self, name: &'static str) -> Phase {
        Phase {
            name,
            began: self.on.then(Instant::now),
            span: i3tui_tiles::trace::span(name),
        }
    }

    /// Phase `phase` ended now.
    pub(crate) fn add(&mut self, phase: Phase) {
        let Phase { name, began, span } = phase;
        drop(span);
        if let Some(began) = began {
            let took = began.elapsed();
            self.series.entry(name).or_default().add(took);
            *self.spent.entry(name).or_default() += took;
            let total = self.total.entry(name).or_default();
            total.0 += took;
            total.1 += 1;
        }
    }

    /// Each phase's median, 95th percentile and most of its recent
    /// durations, and its total and count since the session began, in
    /// microseconds.
    fn summary(&self) -> Value {
        self.series
            .iter()
            .map(|(name, series)| {
                let mut summary = series.summary();
                let (total, count) = self.total.get(name).copied().unwrap_or_default();
                summary["total_us"] = u64::try_from(total.as_micros()).unwrap_or(u64::MAX).into();
                summary["times"] = count.into();
                ((*name).to_owned(), summary)
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    /// The bar's line: the phases that took the most time since it last
    /// showed, each with its share of a second, the most first; the
    /// window begun again.
    pub(crate) fn line(&mut self, over: Duration) -> String {
        let mut spent: Vec<(&str, Duration)> =
            std::mem::take(&mut self.spent).into_iter().collect();
        spent.sort_by_key(|(_, took)| std::cmp::Reverse(*took));
        let over = over.as_secs_f64().max(f64::EPSILON);
        let shown: Vec<String> = spent
            .iter()
            .take(3)
            .map(|(name, took)| {
                let name = name.strip_prefix("imux.").unwrap_or(name);
                format!("{name} {:.1}%", took.as_secs_f64() / over * 100.0)
            })
            .collect();
        format!(
            "prof: {}",
            if shown.is_empty() {
                "idle".to_owned()
            } else {
                shown.join(" ")
            }
        )
    }
}

/// The session's counters.
#[derive(Debug)]
pub(crate) struct Metrics {
    began: Instant,
    frames: u64,
    draw: Series,
    /// From a client's input to the end of the frame drawn after it.
    input: Series,
    /// The first input not yet drawn.
    input_at: Option<Instant>,
    sent: u64,
    handled: u64,
    /// When the last sample was published, and the frames then.
    sampled: (Instant, u64),
    /// The frame rate the last published sample found.
    fps: f64,
    /// Each phase's time, in debug mode.
    pub(crate) phases: Phases,
    /// When the spans were last published.
    spans_at: Instant,
}

impl Default for Metrics {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            began: now,
            frames: 0,
            draw: Series::default(),
            input: Series::default(),
            input_at: None,
            sent: 0,
            handled: 0,
            sampled: (now, 0),
            spans_at: now,
            fps: 0.0,
            phases: Phases::from_env(),
        }
    }
}

impl Metrics {
    /// A message was handled.
    pub(crate) const fn handled(&mut self) {
        self.handled += 1;
    }

    /// A client's input arrived.
    pub(crate) fn input(&mut self) {
        self.input_at.get_or_insert_with(Instant::now);
    }

    /// A frame began at `began` and is drawn, `sent` bytes going out.
    pub(crate) fn drawn(&mut self, began: Instant, sent: usize) {
        let now = Instant::now();
        self.frames += 1;
        self.sent += sent as u64;
        self.draw.add(now - began);
        if let Some(at) = self.input_at.take() {
            self.input.add(now - at);
        }
    }

    /// Whether a sample is due.
    /// The spans finished since they were last published, as
    /// `perf.spans` carries them (every [`SPANS`], while instrumentation
    /// records): none when it is not time, or there are none.
    pub(crate) fn spans_due(&mut self, session: &str) -> Option<Value> {
        if !i3tui_tiles::trace::on() || self.spans_at.elapsed() < SPANS {
            return None;
        }
        self.spans_at = Instant::now();
        let (spans, dropped) = i3tui_tiles::trace::drain();
        if spans.is_empty() && dropped == 0 {
            return None;
        }
        Some(spans_message(session, &spans, dropped))
    }

    pub(crate) fn due(&self) -> bool {
        self.sampled.0.elapsed() >= SAMPLE
    }

    /// The counters now, with the session's `panes` (each one's number and
    /// counters) and `clients`; the frame rate since the last published
    /// sample (that one's, under a second after it). A sample to publish
    /// (`publish`) begins the next rate's window; one asked for does not.
    pub(crate) fn sample(
        &mut self,
        panes: Vec<(u32, Vec<(String, u64)>)>,
        clients: usize,
        publish: bool,
    ) -> Value {
        let now = Instant::now();
        let secs = (now - self.sampled.0).as_secs_f64();
        #[expect(clippy::cast_precision_loss, reason = "a rate")]
        let fps = if secs >= 1.0 {
            (self.frames - self.sampled.1) as f64 / secs
        } else {
            self.fps
        };
        if publish {
            self.sampled = (now, self.frames);
            self.fps = fps;
        }
        let bytes_in: u64 = panes
            .iter()
            .flat_map(|(_, counters)| counters.iter())
            .filter(|(name, _)| name == "bytes_in")
            .map(|(_, n)| n)
            .sum();
        let (rss_kb, cpu_ms) = process();
        let phases = self.phases.on().then(|| self.phases.summary());
        json!({
            "phases": phases,
            "uptime_s": self.began.elapsed().as_secs(),
            "frames": self.frames,
            "fps": (fps * 10.0).round() / 10.0,
            "draw_us": self.draw.summary(),
            "input_to_frame_us": self.input.summary(),
            "bytes_in": bytes_in,
            "bytes_out": self.sent,
            "messages": self.handled,
            "clients": clients,
            "rss_kb": rss_kb,
            "cpu_ms": cpu_ms,
            "panes": panes.into_iter().map(|(pane, counters)| {
                let mut pane = json!({ "pane": pane });
                for (name, n) in counters {
                    pane[name] = n.into();
                }
                pane
            }).collect::<Vec<_>>(),
        })
    }
}

/// The process's resident memory (KB) and CPU time (ms), where the system
/// tells (Linux's `/proc`).
fn process() -> (Option<u64>, Option<u64>) {
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("VmRSS:"))
                .and_then(|kb| kb.trim().trim_end_matches("kB").trim().parse().ok())
        });
    // utime and stime, the 14th and 15th fields, in ticks of 1/100 s.
    let cpu = std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|stat| {
            let after = stat.rsplit_once(')')?.1;
            let fields: Vec<&str> = after.split_whitespace().collect();
            let ticks =
                fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
            Some(ticks * 10)
        });
    (rss, cpu)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_are_timed_only_in_debug_mode() {
        let mut off = Phases::default();
        let phase = off.start("imux.draw");
        assert!(phase.began.is_none(), "no clock read");
        off.add(phase);
        assert_eq!(off.summary(), json!({}));
        let mut on = Phases {
            on: true,
            ..Phases::default()
        };
        let mut phase = on.start("imux.draw");
        phase.began = Instant::now().checked_sub(Duration::from_millis(5));
        on.add(phase);
        assert_eq!(on.summary()["imux.draw"]["count"], 1);
        // The bar names it without its crate.
        assert!(on.line(Duration::from_secs(1)).starts_with("prof: draw "));
        assert_eq!(on.line(Duration::from_secs(1)), "prof: idle");
    }

    #[test]
    fn spans_are_published_with_their_parents_and_paths() {
        let span = i3tui_tiles::trace::Record {
            id: 7,
            parent: Some(3),
            node: "i3tui.render",
            parent_node: Some("imux.draw"),
            path: "imux.draw/i3tui.render".to_owned(),
            detail: None,
            at_us: 1,
            took_us: 40,
            thread: "main".to_owned(),
        };
        let message = spans_message("s", &[span], 2);
        assert_eq!(message["session"], "s");
        assert_eq!(message["dropped"], 2);
        assert_eq!(
            message["spans"][0]["sid"], 7,
            "a span's number, never a record's id"
        );
        assert_eq!(message["spans"][0]["parent_node"], "imux.draw");
        assert_eq!(message["spans"][0]["path"], "imux.draw/i3tui.render");
    }

    #[test]
    fn series_sum_up_recent_durations() {
        let mut series = Series::default();
        assert_eq!(series.summary(), json!({ "count": 0 }));
        for us in 1..=100 {
            series.add(Duration::from_micros(us));
        }
        assert_eq!(
            series.summary(),
            json!({ "count": 100, "p50": 50, "p95": 95, "p99": 99, "max": 100 })
        );
        for _ in 0..KEPT {
            series.add(Duration::from_micros(7));
        }
        assert_eq!(series.summary()["max"], 7, "only the recent are kept");
    }

    #[test]
    fn a_sample_counts_frames_input_and_panes() {
        let mut metrics = Metrics::default();
        metrics.input();
        metrics.drawn(Instant::now(), 100);
        metrics.drawn(Instant::now(), 50);
        metrics.handled();
        let sample = metrics.sample(
            vec![
                (1, vec![("bytes_in".to_owned(), 10)]),
                (2, vec![("bytes_in".to_owned(), 5)]),
            ],
            1,
            false,
        );
        assert_eq!(sample["frames"], 2);
        assert_eq!(sample["bytes_out"], 150);
        assert_eq!(sample["bytes_in"], 15);
        assert_eq!(sample["messages"], 1);
        assert_eq!(
            sample["input_to_frame_us"]["count"], 1,
            "one wait, drawn once"
        );
        assert_eq!(sample["panes"][1], json!({ "pane": 2, "bytes_in": 5 }));
        if cfg!(target_os = "linux") {
            assert!(sample["rss_kb"].as_u64().is_some_and(|kb| kb > 0));
        }
    }
}
