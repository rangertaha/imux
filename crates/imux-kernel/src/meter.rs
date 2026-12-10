//! What each service does, measured where every message passes: the
//! kernel. Messages it was sent and sent, the events it heard, what it
//! published, the calls it made and served (how long each took to answer,
//! how many failed or were never answered), when it was last heard from,
//! and the bytes on its connection (a service in another process: its
//! link counts them). No service measures itself: every one is measured
//! alike, imux's own and any other.

use std::time::{Duration, Instant};

use serde::Serialize;

use crate::{FromKernel, ToKernel};

/// A service's measurements, as [`crate::Kernel::services`] tells them.
/// Sent and received are the service's: what it sent the kernel, what
/// the kernel sent it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Meter {
    /// Messages the kernel sent it.
    pub received: u64,
    /// Messages it sent the kernel.
    pub sent: u64,
    /// Bytes the kernel sent it, on its connection (none for a service
    /// in the session's process).
    pub bytes_received: u64,
    /// Bytes it sent the kernel, on its connection.
    pub bytes_sent: u64,
    /// Events it heard.
    pub events: u64,
    /// Events it published.
    pub published: u64,
    /// Calls it made.
    pub calls_made: u64,
    /// Calls it answered.
    pub calls_served: u64,
    /// Of those, answered with an error.
    pub call_errors: u64,
    /// Calls to it never answered by their deadline.
    pub call_timeouts: u64,
    /// Messages it sent that were dropped: answers to answers too deep
    /// (services answering each other's events for ever).
    pub dropped: u64,
    /// How long its answers took, on average, in microseconds.
    pub latency_avg_us: u64,
    /// The longest, in microseconds.
    pub latency_max_us: u64,
    /// The last, in microseconds.
    pub latency_last_us: u64,
    /// Messages either way in about the last minute.
    pub per_minute: u64,
    /// Milliseconds since it last sent anything; none if it never has.
    pub idle_ms: Option<u64>,
}

/// What the kernel keeps to make a [`Meter`] from.
#[derive(Debug, Clone)]
pub(crate) struct Metering {
    meter: Meter,
    /// The total of its answers' times, for the average.
    latency_total: Duration,
    /// When it last sent anything.
    last_sent: Option<Instant>,
    /// Messages this minute and the one before, and when this began.
    this_minute: u64,
    last_minute: u64,
    minute: Instant,
}

impl Default for Metering {
    fn default() -> Self {
        Self {
            meter: Meter::default(),
            latency_total: Duration::ZERO,
            last_sent: None,
            this_minute: 0,
            last_minute: 0,
            minute: Instant::now(),
        }
    }
}

/// A minute: what [`Meter::per_minute`] counts over.
const MINUTE: Duration = Duration::from_mins(1);

impl Metering {
    /// One message either way, counted in its minute.
    fn count(&mut self, now: Instant) {
        self.roll(now);
        self.this_minute += 1;
    }

    /// Moves to the minute `now` is in.
    fn roll(&mut self, now: Instant) {
        let gone = now.saturating_duration_since(self.minute);
        if gone >= MINUTE * 2 {
            self.last_minute = 0;
            self.this_minute = 0;
            self.minute = now;
        } else if gone >= MINUTE {
            self.last_minute = self.this_minute;
            self.this_minute = 0;
            self.minute += MINUTE;
        }
    }

    /// The kernel sent it `message`.
    pub(crate) fn received(&mut self, message: &FromKernel) {
        self.meter.received += 1;
        if matches!(message, FromKernel::Event { .. }) {
            self.meter.events += 1;
        }
        self.count(Instant::now());
    }

    /// It sent the kernel `message`.
    pub(crate) fn sent(&mut self, message: &ToKernel) {
        let now = Instant::now();
        self.meter.sent += 1;
        match message {
            ToKernel::Publish { .. } => self.meter.published += 1,
            ToKernel::Call { .. } => self.meter.calls_made += 1,
            _ => {}
        }
        self.last_sent = Some(now);
        self.count(now);
    }

    /// It answered a call `took` after it was sent it, with an error or
    /// not.
    pub(crate) fn served(&mut self, took: Duration, failed: bool) {
        let meter = &mut self.meter;
        meter.calls_served += 1;
        meter.call_errors += u64::from(failed);
        self.latency_total += took;
        let us = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        meter.latency_last_us = us(took);
        meter.latency_max_us = meter.latency_max_us.max(us(took));
        let served = u32::try_from(meter.calls_served).unwrap_or(u32::MAX);
        meter.latency_avg_us = us(self.latency_total / served.max(1));
    }

    /// A message it sent was dropped (too deep a chain of answers).
    pub(crate) fn dropped(&mut self) {
        self.meter.dropped += 1;
    }

    /// A call to it went unanswered past its deadline.
    pub(crate) fn timed_out(&mut self) {
        self.meter.call_timeouts += 1;
    }

    /// Its measurements now, `bytes` its link's (received, sent).
    pub(crate) fn now(&self, bytes: Option<(u64, u64)>) -> Meter {
        let now = Instant::now();
        let mut this = self.clone();
        this.roll(now);
        // The minute before, as much of it as the minute now has not yet
        // replaced, and this one so far.
        let into = now.saturating_duration_since(this.minute).as_secs_f64() / 60.0;
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let before = (this.last_minute as f64 * (1.0 - into.min(1.0))).round() as u64;
        let (bytes_received, bytes_sent) = bytes.unwrap_or_default();
        Meter {
            per_minute: before + this.this_minute,
            idle_ms: self.last_sent.map(|at| {
                u64::try_from(now.saturating_duration_since(at).as_millis()).unwrap_or(u64::MAX)
            }),
            bytes_received,
            bytes_sent,
            ..this.meter
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn what_it_sends_hears_and_answers_is_counted() {
        let mut metering = Metering::default();
        metering.received(&FromKernel::Event {
            topic: "pane.opened".to_owned(),
            data: Value::Null,
        });
        metering.sent(&ToKernel::Publish {
            topic: "x.y".to_owned(),
            data: Value::Null,
        });
        metering.sent(&ToKernel::Call {
            id: 1,
            method: "pane.list".to_owned(),
            params: Value::Null,
            role: None,
        });
        metering.served(Duration::from_millis(2), false);
        metering.served(Duration::from_millis(4), true);
        metering.timed_out();
        let meter = metering.now(Some((100, 200)));
        assert_eq!((meter.received, meter.sent, meter.events), (1, 2, 1));
        assert_eq!((meter.published, meter.calls_made), (1, 1));
        assert_eq!(
            (meter.calls_served, meter.call_errors, meter.call_timeouts),
            (2, 1, 1)
        );
        assert_eq!(
            (
                meter.latency_avg_us,
                meter.latency_max_us,
                meter.latency_last_us
            ),
            (3000, 4000, 4000)
        );
        assert_eq!((meter.bytes_received, meter.bytes_sent), (100, 200));
        assert_eq!(meter.per_minute, 3);
        assert!(meter.idle_ms.is_some());
    }

    #[test]
    fn a_minute_gone_is_forgotten() {
        let mut metering = Metering::default();
        let start = metering.minute;
        metering.count(start);
        metering.count(start);
        metering.roll(start + MINUTE * 3);
        assert_eq!((metering.this_minute, metering.last_minute), (0, 0));
    }
}
