//! A watched pane's output on its way to the archive: the bytes it wrote
//! read as a terminal reads them (the `vte` state machine: every escape
//! sequence, string and UTF-8 character, however a read cuts it), the
//! line being written kept as a terminal keeps it ([`Line`]: a carriage
//! return, a backspace, an erase or a cursor move acts on it, so that a
//! progress bar is archived as it last looked, not as every frame), and
//! when it is written.
//!
//! Nothing here reads a clock: each call is given `now`, so that when a
//! line is written can be tested as it is.

use std::time::{Duration, Instant};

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

/// A pane being archived.
pub(crate) struct Pane {
    pub(crate) title: String,
    parser: vte::Parser,
    text: Text,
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
            parser: vte::Parser::new(),
            text: Text::default(),
            written: now,
            closed: None,
        }
    }

    /// Takes what the pane wrote: its text kept, its escapes not.
    pub(crate) fn feed(&mut self, bytes: &[u8], now: Instant) {
        self.text.now = Some(now);
        self.parser.advance(&mut self.text, bytes);
    }

    /// The pane closed at `now`.
    pub(crate) fn close(&mut self, now: Instant) {
        self.closed.get_or_insert(now);
    }

    /// Whether it can be forgotten: closed a while, all it wrote taken.
    pub(crate) fn done(&self, now: Instant) -> bool {
        self.text.pending.is_empty()
            && self.text.line.len() == 0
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
        let line = text.line.len();
        if text.pending.is_empty() && line == 0 {
            return None;
        }
        let all = flush == Flush::All || self.closed.is_some();
        let due = flush != Flush::Due
            || all
            || text.pending.len() + line >= CHUNK
            || now.saturating_duration_since(self.written) >= FLUSH;
        if !due {
            return None;
        }
        let stale = text
            .line_since
            .is_some_and(|since| now.saturating_duration_since(since) >= UNFINISHED);
        if line > 0 && (all || stale || line >= 4 * CHUNK) {
            text.line.end_into(&mut text.pending);
            text.line_since = None;
        }
        (!text.pending.is_empty()).then_some(text.pending.as_str())
    }

    /// The first `len` bytes of what was due are in the archive: taken
    /// away (none when the write failed, to be tried again a
    /// [`FLUSH`] later).
    pub(crate) fn written(&mut self, len: usize, now: Instant) {
        self.written = now;
        let mut len = len.min(self.text.pending.len());
        while !self.text.pending.is_char_boundary(len) {
            len -= 1;
        }
        self.text.pending.drain(..len);
    }

    /// What is due, taken away as written.
    #[cfg(test)]
    fn take(&mut self, flush: Flush, now: Instant) -> Option<String> {
        let text = self.due(flush, now)?.to_owned();
        self.written(text.len(), now);
        Some(text)
    }
}

/// What the terminal state machine leaves of a pane's output: whole
/// lines, and the line being written; bells and every other sequence
/// let go.
#[derive(Default)]
struct Text {
    /// Lines ended, each with its `\n` (or ended by [`Pane::due`]), not
    /// yet written.
    pending: String,
    /// The line being written.
    line: Line,
    /// When the line being written began; none when there is none.
    line_since: Option<Instant>,
    /// The time of the bytes being read.
    now: Option<Instant>,
    /// SS2 or SS3 (`ESC O A`, a key as some programs echo it): the next
    /// character is the sequence's, not text.
    shifted: bool,
}

impl Text {
    /// `c` written at the cursor.
    fn put(&mut self, c: char) {
        if self.line_since.is_none() {
            self.line_since = self.now;
        }
        self.line.put(c);
    }

    /// The line ended (`\n`): kept as it looks, to be written.
    fn end_line(&mut self) {
        self.line.end_into(&mut self.pending);
        self.pending.push('\n');
        self.line_since = None;
    }
}

/// The line being written, as a terminal holds it: a cell a character
/// and a cursor, which a carriage return, a backspace, an erase or a
/// cursor move acts on. A character is one cell (a wide one is two on a
/// screen: near enough for an archive).
#[derive(Default)]
struct Line {
    /// A cell a character, none for a blank no character was written to
    /// (passed over, or erased).
    cells: Vec<Option<char>>,
    cursor: usize,
}

impl Line {
    /// How many cells it has.
    const fn len(&self) -> usize {
        self.cells.len()
    }

    /// `c` at the cursor, over what was there; blanks up to it if it is
    /// past the end.
    fn put(&mut self, c: char) {
        if self.cursor < self.cells.len() {
            self.cells[self.cursor] = Some(c);
        } else {
            self.cells.resize(self.cursor, None);
            self.cells.push(Some(c));
        }
        self.cursor += 1;
    }

    /// The cursor to cell `at`, on the line or past its end.
    fn to(&mut self, at: usize) {
        self.cursor = at.min(4 * CHUNK);
    }

    /// `CSI K`: 0 from the cursor to the end, 1 from the start to the
    /// cursor, 2 all of it.
    fn erase(&mut self, how: u16) {
        match how {
            0 => self.cells.truncate(self.cursor),
            1 => {
                let upto = (self.cursor + 1).min(self.cells.len());
                self.cells[..upto].fill(None);
            }
            2 => self.cells.clear(),
            _ => {}
        }
    }

    /// Its text added to `text` (a blank a space, those at its end
    /// dropped), and the line begun again.
    fn end_into(&mut self, text: &mut String) {
        let end = self
            .cells
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |at| at + 1);
        text.extend(self.cells[..end].iter().map(|c| c.unwrap_or(' ')));
        self.cells.clear();
        self.cursor = 0;
    }
}

impl vte::Perform for Text {
    fn print(&mut self, c: char) {
        if std::mem::take(&mut self.shifted) {
            return;
        }
        self.put(c);
    }

    fn execute(&mut self, byte: u8) {
        self.shifted = false;
        match byte {
            // LF, VT, FF: a line ended, as a terminal moves down a line.
            b'\n' | 0x0b | 0x0c => self.end_line(),
            b'\r' => self.line.to(0),
            0x08 => self.line.to(self.line.cursor.saturating_sub(1)),
            b'\t' => self.put('\t'),
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        self.shifted = intermediates.is_empty() && matches!(byte, b'N' | b'O');
    }

    // Any other sequence ends a single shift too: the flag is the next
    // character's only when the next thing is a character.
    // What moves along the line, or erases it, acts on it; any other
    // sequence (colours, the screen's other lines) leaves it be.
    fn csi_dispatch(&mut self, params: &vte::Params, intermediates: &[u8], _: bool, action: char) {
        self.shifted = false;
        if !intermediates.is_empty() {
            return;
        }
        let first = params
            .iter()
            .next()
            .and_then(|param| param.first().copied())
            .unwrap_or(0);
        let count = usize::from(first.max(1));
        let line = &mut self.line;
        match action {
            'K' => line.erase(first),
            'C' => line.to(line.cursor.saturating_add(count)),
            'D' => line.to(line.cursor.saturating_sub(count)),
            'G' => line.to(count - 1),
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, _: &[&[u8]], _: bool) {
        self.shifted = false;
    }

    fn hook(&mut self, _: &vte::Params, _: &[u8], _: bool, _: char) {
        self.shifted = false;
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

    /// What `bytes` leave as text, fed whole and fed cut at every place:
    /// the same each way, or the test fails.
    fn plain(bytes: &[u8]) -> String {
        let now = Instant::now();
        let whole = {
            let mut pane = Pane::new("t", now);
            pane.feed(bytes, now);
            pane.take(Flush::All, now).unwrap_or_default()
        };
        for cut in 1..bytes.len() {
            let mut pane = Pane::new("t", now);
            pane.feed(&bytes[..cut], now);
            pane.feed(&bytes[cut..], now);
            let text = pane.take(Flush::All, now).unwrap_or_default();
            assert_eq!(text, whole, "cut at {cut} of {bytes:?}");
        }
        whole
    }

    #[test]
    fn escapes_are_let_go_however_a_read_cuts_them() {
        assert_eq!(plain(b"\x1b[1;31mFAIL\x1b[0m test\r\n"), "FAIL test\n");
        assert_eq!(plain(b"\x1b]0;title\x07after"), "after");
        assert_eq!(plain(b"\x1b]8;;https://x\x1b\\link"), "link");
        assert_eq!(plain(b"\x1b(B\x1b[mhello\n"), "hello\n");
        assert_eq!(plain(b"\x1b#8x"), "x");
        assert_eq!(plain(b"a\tb\x08\x07c"), "a\tc");
    }

    #[test]
    fn strings_are_let_go_to_their_end_or_the_next_escape() {
        // APC (kitty's graphics), DCS (sixel).
        assert_eq!(plain(b"\x1b_Ga=T;AAAA\x1b\\ok"), "ok");
        assert_eq!(plain(b"\x1bPq#0;2;0;0;0\x1b\\ok"), "ok");
        // Never ended: up to the next sequence, or CAN.
        assert_eq!(plain(b"a\x1b]0;broken\x1b[1mb\x1b[0m"), "ab");
        assert_eq!(plain(b"a\x1b]0;t\x18b"), "ab");
        // An inline image, long: none of it text.
        let mut image = b"text \x1b]1337;File=:".to_vec();
        image.extend(std::iter::repeat_n(b'A', 20_000));
        image.extend(b"\x07after");
        let now = Instant::now();
        let mut pane = Pane::new("t", now);
        for part in image.chunks(4096) {
            pane.feed(part, now);
        }
        assert_eq!(pane.take(Flush::All, now).as_deref(), Some("text after"));
    }

    #[test]
    fn single_shifts_and_doubled_escapes_leave_no_text() {
        assert_eq!(plain(b"key \x1bOA up \x1bNx"), "key  up ");
        assert_eq!(plain(b"a\x1b\x1b[31mb"), "ab");
        // A stray single shift, then a string: the next character is text.
        assert_eq!(plain(b"\x1bO\x1b]0;t\x07x"), "x");
        assert_eq!(plain(b"\x1bO\x1bPq\x1b\\x"), "x");
    }

    #[test]
    fn the_line_is_kept_as_it_last_looked() {
        // A progress bar, redrawn by carriage returns: its last frame.
        assert_eq!(plain(b" 10%\r 50%\r100% done\n"), "100% done\n");
        // Shorter over longer: the rest erased, or left as it was.
        assert_eq!(plain(b"downloading\r\x1b[Kok\n"), "ok\n");
        assert_eq!(plain(b"downloading\rok\n"), "okwnloading\n");
        // Typed and erased, as a shell echoes it (a space over the
        // letter: written, so kept).
        assert_eq!(plain(b"$ lss\x08 \x08\n"), "$ ls \n");
        assert_eq!(plain(b"$ lss\x08\x1b[K\n"), "$ ls\n");
        // Moved along: back, forward, to a column; erased before.
        assert_eq!(plain(b"abcdef\x1b[3Dx\n"), "abcxef\n");
        assert_eq!(plain(b"ab\x1b[2Cx\n"), "ab  x\n");
        assert_eq!(plain(b"abcdef\x1b[2Gx\n"), "axcdef\n");
        assert_eq!(plain(b"abcdef\x1b[3D\x1b[1K\n"), "    ef\n");
        assert_eq!(plain(b"abc\x1b[2Kx\n"), "   x\n");
        // VT and FF end a line, as LF does.
        assert_eq!(plain(b"a\x0bb\x0cc"), "a\nb\nc");
    }

    #[test]
    fn utf8_is_whole_however_a_read_cuts_it_and_bad_bytes_are_marked() {
        assert_eq!(plain("née ✓".as_bytes()), "née ✓");
        assert_eq!(plain(b"\xffa"), "\u{FFFD}a");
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
