//! What the session costs, always counted and cheap: frames and how long
//! each took to draw, how long a key waits for the frame that shows it,
//! bytes read from programs and sent to clients, messages handled, the
//! process's memory and CPU time; each terminal's bytes and parse time.
//! `session.metrics` answers with it; `metrics.sample` publishes it
//! every [`SAMPLE`] for a store to keep.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How often a sample is published.
pub(crate) const SAMPLE: Duration = Duration::from_secs(10);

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

    /// Its median, 95th percentile and most, in microseconds.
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
            "max": sorted[sorted.len() - 1],
        })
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
            fps: 0.0,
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
        json!({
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
    fn series_sum_up_recent_durations() {
        let mut series = Series::default();
        assert_eq!(series.summary(), json!({ "count": 0 }));
        for us in 1..=100 {
            series.add(Duration::from_micros(us));
        }
        assert_eq!(
            series.summary(),
            json!({ "count": 100, "p50": 50, "p95": 95, "max": 100 })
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
