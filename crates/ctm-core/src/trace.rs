//! Instrumentation: spans over the parts of the architecture, each a
//! node of its graph (`imux.loop`, `ctm.render`, `ctm.pane`), timed and
//! linked to the span it ran inside, for a store to keep and an agent to
//! read back (`perf.graph`, `perf.hot`, `perf.compare`).
//!
//! Compiled into every build and switched at run time ([`set_on`]): off
//! until the program turns it on (imux does in a debug build, or with
//! `IMUX_PROFILE=1`, or `:instrument on`). Off, a span costs one load of
//! a flag and nothing else (no clock read, no allocation).
//!
//! ```
//! use ctm_core::trace;
//! trace::set_on(true);
//! {
//!     let _outer = trace::span("demo.outer");
//!     let _inner = trace::span_with("demo.inner", || "pane 3".to_owned());
//! }
//! let (spans, _dropped) = trace::drain();
//! let inner = spans.iter().find(|span| span.node == "demo.inner");
//! assert_eq!(inner.map(|span| span.path.as_str()), Some("demo.outer/demo.inner"));
//! trace::set_on(false);
//! ```

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Whether spans are recorded.
static ON: AtomicBool = AtomicBool::new(false);

/// The next span's number.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The most spans held between drains: past it the oldest are let go,
/// and counted.
pub const HELD: usize = 200_000;

/// A finished span, as a store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Its number, unique in the process.
    pub id: u64,
    /// The span it ran inside, on its thread: none for a root.
    pub parent: Option<u64>,
    /// Its node in the architecture's graph (`ctm.render`).
    pub node: &'static str,
    /// The parent span's node: the graph's edge it ran along.
    pub parent_node: Option<&'static str>,
    /// The nodes from its root to it, by `/` (`imux.draw/ctm.render`).
    pub path: String,
    /// What it was about, when it says (`pane 3`, `key Ctrl+c`).
    pub detail: Option<String>,
    /// When it began, in microseconds since the Unix epoch.
    pub at_us: u64,
    /// How long it took, in microseconds.
    pub took_us: u64,
    /// Its thread's name, or number.
    pub thread: String,
}

/// An open span: recorded when dropped, while recording is on.
#[must_use = "a span measures until it is dropped"]
pub struct Span(Option<Open>);

struct Open {
    id: u64,
    parent: Option<(u64, &'static str)>,
    node: &'static str,
    detail: Option<String>,
    began: Instant,
}

thread_local! {
    /// The spans open on this thread, innermost last: a new one's
    /// parent, and its path.
    static OPEN: RefCell<Vec<(u64, &'static str)>> = const { RefCell::new(Vec::new()) };
}

/// The spans finished and not yet drained, and how many were let go.
fn held() -> &'static Mutex<(std::collections::VecDeque<Record>, u64)> {
    static HELD_SPANS: OnceLock<Mutex<(std::collections::VecDeque<Record>, u64)>> = OnceLock::new();
    HELD_SPANS.get_or_init(Mutex::default)
}

/// Whether spans are recorded.
#[must_use]
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Starts or stops recording; stopping forgets what was held.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
    if !on {
        *held().lock().unwrap_or_else(PoisonError::into_inner) = Default::default();
    }
}

/// A span over node `node` until it is dropped.
pub fn span(node: &'static str) -> Span {
    open(node, None)
}

/// A span over node `node`, saying what it is about: `detail` is called
/// only while recording.
///
/// A detail is published (`perf.spans`), kept by the store for hours and
/// read back by `perf.hot`, so it never carries free text a person typed
/// or sent: no key, no command's arguments, no pane's given name, no
/// line of a script's. Only names fixed in the code (an action's, a
/// component's), numbers and sizes.
pub fn span_with(node: &'static str, detail: impl FnOnce() -> String) -> Span {
    if !on() {
        return Span(None);
    }
    open(node, Some(detail()))
}

fn open(node: &'static str, detail: Option<String>) -> Span {
    if !on() {
        return Span(None);
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let parent = OPEN.with(|open| {
        let mut open = open.borrow_mut();
        let parent = open.last().copied();
        open.push((id, node));
        parent
    });
    Span(Some(Open {
        id,
        parent,
        node,
        detail,
        began: Instant::now(),
    }))
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(open) = self.0.take() else {
            return;
        };
        let took = open.began.elapsed();
        let path = OPEN.with(|stack| {
            let mut stack = stack.borrow_mut();
            let path = stack
                .iter()
                .take_while(|(id, _)| *id != open.id)
                .map(|(_, node)| *node)
                .chain(std::iter::once(open.node))
                .collect::<Vec<_>>()
                .join("/");
            // Its own entry gone, and any left open inside it (a span
            // moved out of its scope) with it.
            if let Some(at) = stack.iter().position(|(id, _)| *id == open.id) {
                stack.truncate(at);
            }
            path
        });
        if !on() {
            return;
        }
        // The wall clock read now, less how long it took: an `Instant`
        // counted from the process's start stops while the machine
        // sleeps, and would put every span after a sleep in the past.
        let now_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
            });
        let at_us = now_us.saturating_sub(u64::try_from(took.as_micros()).unwrap_or(u64::MAX));
        let thread = std::thread::current();
        let record = Record {
            id: open.id,
            parent: open.parent.map(|(id, _)| id),
            node: open.node,
            parent_node: open.parent.map(|(_, node)| node),
            path,
            detail: open.detail,
            at_us,
            took_us: u64::try_from(took.as_micros()).unwrap_or(u64::MAX),
            thread: thread
                .name()
                .map_or_else(|| format!("{:?}", thread.id()), str::to_owned),
        };
        let mut held = held().lock().unwrap_or_else(PoisonError::into_inner);
        if held.0.len() >= HELD {
            held.0.pop_front();
            held.1 += 1;
        }
        held.0.push_back(record);
    }
}

/// Takes the spans finished since the last drain, and how many were let
/// go for want of room.
#[must_use]
pub fn drain() -> (Vec<Record>, u64) {
    let (spans, dropped) =
        std::mem::take(&mut *held().lock().unwrap_or_else(PoisonError::into_inner));
    (spans.into(), dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recording is one switch for the process: the tests that turn it
    /// take turns.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    #[test]
    fn spans_nest_by_thread_and_say_their_path() {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        set_on(true);
        {
            let _loop = span("t.loop");
            {
                let _draw = span_with("t.draw", || "pane 1".to_owned());
            }
            let _key = span("t.key");
        }
        let (spans, dropped) = drain();
        set_on(false);
        assert_eq!(dropped, 0);
        let by = |node: &str| spans.iter().find(|span| span.node == node).cloned();
        let (Some(outer), Some(draw), Some(key)) = (by("t.loop"), by("t.draw"), by("t.key")) else {
            panic!("three spans: {spans:?}");
        };
        assert_eq!(outer.parent, None);
        assert_eq!(draw.parent, Some(outer.id));
        assert_eq!(draw.parent_node, Some("t.loop"));
        assert_eq!(draw.path, "t.loop/t.draw");
        assert_eq!(draw.detail.as_deref(), Some("pane 1"));
        assert_eq!(key.path, "t.loop/t.key", "a sibling, not inside draw");
        assert!(outer.took_us >= draw.took_us);
    }

    #[test]
    fn a_span_is_timed_by_the_wall_clock_as_it_ends() {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        set_on(true);
        {
            let _span = span("t.wall");
        }
        let (spans, _) = drain();
        set_on(false);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
            });
        let at = spans.first().map_or(0, |span| span.at_us);
        assert!(now >= at && now - at < 1_000_000, "{at} by {now}");
    }

    #[test]
    fn off_records_nothing_and_asks_no_detail() {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        set_on(false);
        {
            let _span = span_with("t.off", || panic!("asked while off"));
        }
        assert_eq!(drain().0, []);
    }
}
