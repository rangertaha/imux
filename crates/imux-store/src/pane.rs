//! A watched pane's output on its way to the archive: its text, as
//! [`imux_kernel::plain::Plain`] reads it (escapes let go however a read
//! cuts them, a line kept as it last looked), and when it is written.
//!
//! Nothing here reads a clock: each call is given `now`, so that when a
//! line is written can be tested as it is.

use std::time::{Duration, Instant};

use imux_kernel::plain::Plain;

/// How much archived text one row holds at most, and how often what a
/// pane wrote is written.
pub(crate) const CHUNK: usize = 8 * 1024;
pub(crate) const FLUSH: Duration = Duration::from_secs(2);
/// How long a closed pane is kept for what it wrote still on its way.
pub(crate) const CLOSED_LINGER: Duration = Duration::from_secs(3);
/// How long a line with no end waits before it is written as it is (a
/// prompt, a progress bar: not going to be finished).
pub(crate) const UNFINISHED: Duration = Duration::from_secs(30);

/// When the archive writes what panes wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flush {
    /// What is due: a chunk's worth, or what waited past [`FLUSH`].
    Due,
    /// Every whole line now (before a search): a line still being
    /// written waits, never cut between two rows.
    Lines,
    /// All of it (the session ending).
    All,
}

/// The most of a pane's text held for a database that takes none: twice
/// what one turn may bring.
const HELD: usize = 1024 * CHUNK;

/// A pane being archived.
pub(crate) struct Pane {
    pub(crate) title: String,
    text: Plain,
    /// When it was last written (or began to be watched).
    written: Instant,
    /// When the pane closed: what it wrote is written as it comes, all of
    /// it, and the pane forgotten [`CLOSED_LINGER`] after.
    closed: Option<Instant>,
}

impl Pane {
    pub(crate) fn new(title: &str, now: Instant) -> Self {
        Self {
            title: title.to_owned(),
            text: Plain::default(),
            written: now,
            closed: None,
        }
    }

    /// Takes what the pane wrote: its text kept, its escapes not.
    pub(crate) fn feed(&mut self, bytes: &[u8], now: Instant) {
        self.text.feed_at(bytes, now);
    }

    /// The pane closed at `now`.
    pub(crate) fn close(&mut self, now: Instant) {
        self.closed.get_or_insert(now);
    }

    /// Whether it can be forgotten: closed a while, all it wrote taken.
    pub(crate) fn done(&self, now: Instant) -> bool {
        self.text.ended().is_empty()
            && self.text.unended() == 0
            && self
                .closed
                .is_some_and(|closed| now.saturating_duration_since(closed) >= CLOSED_LINGER)
    }

    /// What is to be written now, if anything: up to its last line's
    /// end, so that a line is never cut between two rows, unless it has
    /// waited [`UNFINISHED`], grown past four chunks, the pane closed or
    /// it is [`Flush::All`].
    ///
    /// Nothing is taken away here: what is due stays until
    /// [`Pane::written`] says it is in the archive, so a write that
    /// fails loses nothing.
    ///
    /// The line being written is kept apart, as cells, till it ends: when
    /// it is to be written unended, it is ended here, as it looks now,
    /// and what comes after it begins a line of its own.
    pub(crate) fn due(&mut self, flush: Flush, now: Instant) -> Option<&str> {
        let text = &mut self.text;
        let line = text.unended();
        if text.ended().is_empty() && line == 0 {
            return None;
        }
        let all = flush == Flush::All || self.closed.is_some();
        let due = flush != Flush::Due
            || all
            || text.ended().len() + line >= CHUNK
            || now.saturating_duration_since(self.written) >= FLUSH;
        if !due {
            return None;
        }
        let stale = text
            .unended_since()
            .is_some_and(|since| now.saturating_duration_since(since) >= UNFINISHED);
        if line > 0 && (all || stale || line >= 4 * CHUNK) {
            text.end_line();
        }
        (!text.ended().is_empty()).then_some(text.ended())
    }

    /// The first `len` bytes of what was due are in the archive: taken
    /// away (none when the write failed, to be tried again a
    /// [`FLUSH`] later). Past [`HELD`] still held, as with a disk that
    /// stays full, the oldest half is let go: how many bytes were.
    pub(crate) fn written(&mut self, len: usize, now: Instant) -> usize {
        self.written = now;
        self.text.take(len);
        let held = self.text.ended();
        if held.len() <= HELD {
            return 0;
        }
        let mut cut = held.len() - HELD / 2;
        while !held.is_char_boundary(cut) {
            cut += 1;
        }
        let cut = held[cut..].find('\n').map_or(cut, |end| cut + end + 1);
        self.text.take(cut);
        cut
    }

    /// What is due, taken away as written.
    #[cfg(test)]
    fn take(&mut self, flush: Flush, now: Instant) -> Option<String> {
        let text = self.due(flush, now)?.to_owned();
        self.written(text.len(), now);
        Some(text)
    }
}

/// `text` in rows of a chunk at most: each cut after its last line's end
/// within a chunk, else at a character's.
pub(crate) fn pieces(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > CHUNK {
        let mut cut = CHUNK;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(end) = rest[..cut].rfind('\n') {
            cut = end + 1;
        }
        let (piece, after) = rest.split_at(cut);
        pieces.push(piece);
        rest = after;
    }
    if !rest.is_empty() {
        pieces.push(rest);
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database that takes nothing never has the store hold more and
    /// more: the oldest whole lines go.
    #[test]
    fn what_cannot_be_written_is_held_up_to_a_bound() {
        let now = Instant::now();
        let mut pane = Pane::new("busy", now);
        let line = format!("{}\n", "x".repeat(99));
        let mut lost = 0;
        for _ in 0..12 {
            pane.feed(line.repeat(10_000).as_bytes(), now);
            assert!(pane.due(Flush::Lines, now).is_some());
            lost += pane.written(0, now);
            assert!(pane.text.ended().len() <= HELD);
        }
        assert!(lost > 0 && lost % 100 == 0, "{lost}");
        assert_eq!(pane.text.ended().len() + lost, 12_000_000);
    }

    #[test]
    fn a_line_is_written_whole_when_it_ends() {
        let now = Instant::now();
        let mut pane = Pane::new("t", now);
        pane.feed(b"one\ntwo\nthr", now);
        // Not due yet: neither a chunk nor FLUSH.
        assert_eq!(pane.take(Flush::Due, now), None);
        let later = now + FLUSH;
        assert_eq!(pane.take(Flush::Due, later).as_deref(), Some("one\ntwo\n"));
        // The line being written waits, before a search too.
        assert_eq!(pane.take(Flush::Lines, later), None);
        pane.feed(b"ee\n", later);
        assert_eq!(pane.take(Flush::Lines, later).as_deref(), Some("three\n"));
        let long = "x".repeat(4 * CHUNK);
        pane.feed(long.as_bytes(), later);
        assert_eq!(pane.take(Flush::Due, later), Some(long));
    }

    #[test]
    fn a_line_unfinished_long_since_it_began_is_written_as_it_is() {
        let start = Instant::now();
        let mut pane = Pane::new("t", start);
        pane.feed(b"$ ", start);
        // Written to since: the line still began at the start.
        let soon = start + UNFINISHED.saturating_sub(Duration::from_secs(1));
        pane.feed(b"ca", soon);
        assert_eq!(pane.take(Flush::Due, soon), None);
        let then = start + UNFINISHED;
        assert_eq!(pane.take(Flush::Due, then).as_deref(), Some("$ ca"));
        // The rest of it begins a line of its own, timed from now.
        pane.feed(b"rgo", then);
        assert_eq!(pane.take(Flush::Due, then + FLUSH), None);
    }

    #[test]
    fn what_a_failed_write_was_to_hold_stays_to_be_written_again() {
        let now = Instant::now();
        let mut pane = Pane::new("t", now);
        pane.feed(b"one\ntwo\n", now);
        assert_eq!(pane.due(Flush::Lines, now), Some("one\ntwo\n"));
        // The write failed: nothing taken, tried again a FLUSH later.
        pane.written(0, now);
        assert_eq!(pane.due(Flush::Due, now), None);
        assert_eq!(pane.due(Flush::Due, now + FLUSH), Some("one\ntwo\n"));
        // Half of it written (its first row): the rest stays.
        pane.written(4, now + FLUSH);
        assert_eq!(pane.due(Flush::Lines, now + FLUSH), Some("two\n"));
    }

    #[test]
    fn a_closed_pane_writes_all_and_is_forgotten_a_while_after() {
        let now = Instant::now();
        let mut pane = Pane::new("t", now);
        pane.feed(b"last words", now);
        pane.close(now);
        assert!(!pane.done(now + CLOSED_LINGER));
        assert_eq!(pane.take(Flush::Due, now).as_deref(), Some("last words"));
        // What was still on its way comes in, and is written.
        pane.feed(b" and more", now + Duration::from_secs(1));
        assert!(!pane.done(now + Duration::from_secs(1)));
        assert_eq!(pane.take(Flush::Due, now).as_deref(), Some(" and more"));
        assert!(!pane.done(now + Duration::from_secs(1)));
        assert!(pane.done(now + CLOSED_LINGER));
    }

    #[test]
    fn no_row_is_over_a_chunk() {
        let lines = "line of text\n".repeat(2 * CHUNK / 13 + 7);
        let cut = pieces(&lines);
        assert!(
            cut.iter()
                .all(|piece| piece.len() <= CHUNK && piece.ends_with('\n'))
        );
        assert_eq!(cut.concat(), lines);
        let wide = "é".repeat(CHUNK);
        let cut = pieces(&wide);
        assert!(cut.iter().all(|piece| piece.len() <= CHUNK));
        assert_eq!(cut.concat(), wide);
        assert_eq!(pieces("short"), ["short"]);
        assert_eq!(pieces(""), Vec::<&str>::new());
    }
}
