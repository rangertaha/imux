//! A pane's output as text: the bytes it wrote read as a terminal reads
//! them (the `vte` state machine: every escape sequence, string and UTF-8
//! character, however a read cuts it), the line being written kept as a
//! terminal keeps it (a carriage return, a backspace, an erase or a
//! cursor move acts on it, so a progress bar is read as it last looked,
//! not as every frame).
//!
//! The one reader of terminal output as text: the store's archive, the
//! watched lines' scan and an agent's transcript all read through
//! [`Plain`], so an escape cut between two reads, a string never ended or
//! a line redrawn is handled one way, here.

use std::time::Instant;

/// `text` safe to print to a terminal: its control characters (a name or
/// an error may carry an escape that writes the clipboard or clears the
/// screen) written as escapes, never sent; tabs and line ends kept.
#[must_use]
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() && c != '\t' && c != '\n' {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// `text`, [`printable`], on standard error: [`complain!`](crate::complain).
///
/// Lost where it cannot be written (a session's log on a full disk):
/// `eprintln!` would panic, and end the session with all it runs.
pub fn complained(text: &std::fmt::Arguments<'_>) {
    use std::io::Write as _;
    let line = printable(&text.to_string()) + "\n";
    let _ = std::io::stderr().write_all(line.as_bytes());
}

/// `eprintln!`, its control characters written out: what it says may hold
/// a peer's words, a service's or a file's.
#[macro_export]
macro_rules! complain {
    ($($said:tt)*) => {
        $crate::plain::complained(&format_args!($($said)*))
    };
}

/// The furthest a cursor is moved past what the line holds: no screen is
/// wider (a pane's size is at most 1000 columns), so a program's `CSI
/// 99999 C` makes no line of blanks longer, and ten bytes of escape never
/// make tens of thousands of spaces.
pub const LINE_MOST: usize = 1000;

/// The most cells the line being written holds: a program that never
/// ends one (a full-screen agent redrawing with cursor moves, which
/// leave the line as it is) has it ended there, as it looks, and goes on
/// in a line of its own, so the line being written is never all it ever
/// wrote. Far past any screen's width: a long line of text is cut only
/// into long pieces.
pub const UNENDED_MOST: usize = 64 * 1024;

/// Bytes read as a terminal reads them, kept as text: the lines ended
/// (each with its `\n`) until taken, and the line being written.
#[derive(Default)]
pub struct Plain {
    parser: vte::Parser,
    /// The first bytes of a character cut at the end of what was read
    /// last, kept for the rest: vte, given it in two, loses an ASCII
    /// character after it that another follows.
    cut: Vec<u8>,
    text: Text,
}

/// How much of `bytes` to read now: all, but the start of a character at
/// its end, the rest of which has not come.
fn whole(bytes: &[u8]) -> usize {
    let len = bytes.len();
    for back in 1..=len.min(3) {
        let from = len - back;
        // A character's later bytes: its first is before.
        if bytes[from] & 0xc0 == 0x80 {
            continue;
        }
        let cut = std::str::from_utf8(&bytes[from..]).is_err_and(|err| err.error_len().is_none());
        return if cut { from } else { len };
    }
    len
}

impl Plain {
    /// Takes `bytes`, the next a program wrote: its text kept, its
    /// escapes not.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut all = std::mem::take(&mut self.cut);
        if all.is_empty() {
            let (now, cut) = bytes.split_at(whole(bytes));
            self.parser.advance(&mut self.text, now);
            self.cut.extend_from_slice(cut);
            return;
        }
        all.extend_from_slice(bytes);
        self.cut = all.split_off(whole(&all));
        self.parser.advance(&mut self.text, &all);
    }

    /// [`Plain::feed`], read at `now`: a line begun in it began then
    /// ([`Plain::unended_since`]).
    pub fn feed_at(&mut self, bytes: &[u8], now: Instant) {
        self.text.now = Some(now);
        self.feed(bytes);
    }

    /// The lines ended and not yet taken, each with its `\n` (or ended
    /// by [`Plain::end_line`], with none).
    #[must_use]
    pub fn ended(&self) -> &str {
        &self.text.ended
    }

    /// Takes away the first `len` bytes of [`Plain::ended`] (to a
    /// character's start at most).
    pub fn take(&mut self, len: usize) {
        let ended = &mut self.text.ended;
        let mut len = len.min(ended.len());
        while !ended.is_char_boundary(len) {
            len -= 1;
        }
        ended.drain(..len);
    }

    /// Keeps the last `most` bytes of [`Plain::ended`] at most, from a
    /// line's start where there is one in them: the oldest let go.
    pub fn keep_last(&mut self, most: usize) {
        let ended = &self.text.ended;
        if ended.len() <= most {
            return;
        }
        let mut cut = ended.len() - most;
        while !ended.is_char_boundary(cut) {
            cut += 1;
        }
        // Already a line's start: kept whole, never the line after it.
        let at_start = cut == 0 || ended.as_bytes()[cut - 1] == b'\n';
        if !at_start && let Some(at) = ended[cut..].find('\n') {
            cut += at + 1;
        }
        self.text.ended.drain(..cut);
    }

    /// How many cells the line being written has (0: none).
    #[must_use]
    pub const fn unended(&self) -> usize {
        self.text.line.cells.len()
    }

    /// When the line being written began, when the bytes were read with
    /// [`Plain::feed_at`]; none when there is no line being written.
    #[must_use]
    pub const fn unended_since(&self) -> Option<Instant> {
        self.text.line_since
    }

    /// Ends the line being written as it looks now, into
    /// [`Plain::ended`] with no `\n`: what comes after begins a line of
    /// its own.
    pub fn end_line(&mut self) {
        self.text.line.end_into(&mut self.text.ended);
        self.text.line_since = None;
    }

    /// All the text: the lines ended, then the line being written as it
    /// looks now; nothing taken.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = self.text.ended.clone();
        text.extend(self.text.line.shown());
        text
    }
}

/// `bytes` as text, as [`Plain`] reads them, the last line as it ends.
#[must_use]
pub fn plain(bytes: &[u8]) -> String {
    let mut plain = Plain::default();
    plain.feed(bytes);
    plain.end_line();
    plain.text.ended
}

/// What the terminal state machine leaves of the output: whole lines,
/// and the line being written; bells and every other sequence let go.
#[derive(Default)]
struct Text {
    /// Lines ended, each with its `\n`, not yet taken.
    ended: String,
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
        if self.line.cells.len() >= UNENDED_MOST {
            self.line.end_into(&mut self.ended);
            self.line_since = None;
        }
    }

    /// The line ended (`\n`): kept as it looks.
    fn end_line(&mut self) {
        self.line.end_into(&mut self.ended);
        self.ended.push('\n');
        self.line_since = None;
    }
}

/// The line being written, as a terminal holds it: a cell a character
/// and a cursor, which a carriage return, a backspace, an erase or a
/// cursor move acts on. A character is one cell (a wide one is two on a
/// screen: near enough for text).
#[derive(Default)]
struct Line {
    /// A cell a character, none for a blank no character was written to
    /// (passed over, or erased).
    cells: Vec<Option<char>>,
    cursor: usize,
}

impl Line {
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
        // Within what was written (a long line's own characters), or no
        // further than a screen is wide.
        self.cursor = at.min(self.cells.len().max(LINE_MOST));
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

    /// `CSI P`: `n` characters from the cursor deleted, the rest moved
    /// left.
    fn delete(&mut self, n: usize) {
        if self.cursor < self.cells.len() {
            let end = self.cursor.saturating_add(n).min(self.cells.len());
            self.cells.drain(self.cursor..end);
        }
    }

    /// `CSI @`: `n` blanks put in at the cursor, the rest moved right;
    /// what goes past the line's width (as wide as a screen, or as it
    /// was) is let go, as a terminal lets it go.
    fn insert(&mut self, n: usize) {
        if self.cursor < self.cells.len() {
            let width = self.cells.len().max(LINE_MOST);
            let n = n.min(width - self.cursor);
            self.cells
                .splice(self.cursor..self.cursor, std::iter::repeat_n(None, n));
            self.cells.truncate(width);
        }
    }

    /// `CSI X`: `n` characters from the cursor blanked, none moved.
    fn blank(&mut self, n: usize) {
        if self.cursor < self.cells.len() {
            let end = self.cursor.saturating_add(n).min(self.cells.len());
            self.cells[self.cursor..end].fill(None);
        }
    }

    /// Its characters as they look (a blank a space, those at its end
    /// dropped).
    fn shown(&self) -> impl Iterator<Item = char> + '_ {
        let end = self
            .cells
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |at| at + 1);
        self.cells[..end].iter().map(|c| c.unwrap_or(' '))
    }

    /// Its text added to `text`, and the line begun again.
    fn end_into(&mut self, text: &mut String) {
        text.extend(self.shown());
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
            // Deleted, put in, blanked: a shell's line edited in its
            // middle reads as the line shows it.
            'P' => line.delete(count),
            '@' => line.insert(count),
            'X' => line.blank(count),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// What `bytes` leave as text, fed whole and fed cut at every place:
    /// the same each way, or the test fails.
    fn text(bytes: &[u8]) -> String {
        let whole = plain(bytes);
        for cut in 1..bytes.len() {
            let mut parts = Plain::default();
            parts.feed(&bytes[..cut]);
            parts.feed(&bytes[cut..]);
            parts.end_line();
            assert_eq!(parts.ended(), whole, "cut at {cut} of {bytes:?}");
        }
        whole
    }

    #[test]
    fn a_character_cut_between_two_reads_loses_nothing_after_it() {
        let text = "я да é1漢";
        for at in 0..=text.len() {
            let mut plain = Plain::default();
            plain.feed(&text.as_bytes()[..at]);
            plain.feed(&text.as_bytes()[at..]);
            assert_eq!(plain.text(), text, "{at}");
        }
    }

    #[test]
    fn a_screen_redrawn_by_cursor_moves_alone_keeps_what_it_holds_bounded() {
        let mut plain = Plain::default();
        let frame = b"\x1b[1;1Hworking...\x1b[2;1H> status line here\x1b[3;1Hspinner |";
        for _ in 0..20_000 {
            plain.feed(frame);
            plain.keep_last(256 * 1024);
        }
        assert!(plain.unended() < UNENDED_MOST, "{}", plain.unended());
        assert!(
            plain.text().len() <= 256 * 1024 + 4 * UNENDED_MOST,
            "{}",
            plain.text().len()
        );
    }

    #[test]
    fn a_cursor_moved_far_pads_no_more_than_a_screen_is_wide() {
        let mut plain = Plain::default();
        let bytes = b"\x1b[32767Cx\n".repeat(1000);
        plain.feed(&bytes);
        // A thousand lines, each at most a screen's width of blanks.
        assert!(
            plain.ended().len() <= 1000 * (LINE_MOST + 2),
            "{}",
            plain.ended().len()
        );
        // A long line's own characters are still reached.
        let mut long = Plain::default();
        long.feed(format!("{}\r\x1b[1500Cx\n", "a".repeat(2000)).as_bytes());
        assert_eq!(long.ended().find('x'), Some(1500));
    }

    #[test]
    fn escapes_are_let_go_however_a_read_cuts_them() {
        assert_eq!(text(b"\x1b[1;31mFAIL\x1b[0m test\r\n"), "FAIL test\n");
        assert_eq!(text(b"\x1b]0;title\x07after"), "after");
        assert_eq!(text(b"\x1b]8;;https://x\x1b\\link"), "link");
        assert_eq!(text(b"\x1b(B\x1b[mhello\n"), "hello\n");
        assert_eq!(text(b"\x1b#8x"), "x");
        assert_eq!(text(b"a\tb\x08\x07c"), "a\tc");
    }

    #[test]
    fn strings_are_let_go_to_their_end_or_the_next_escape() {
        // APC (kitty's graphics), DCS (sixel).
        assert_eq!(text(b"\x1b_Ga=T;AAAA\x1b\\ok"), "ok");
        assert_eq!(text(b"\x1bPq#0;2;0;0;0\x1b\\ok"), "ok");
        // Never ended: up to the next sequence, or CAN.
        assert_eq!(text(b"a\x1b]0;broken\x1b[1mb\x1b[0m"), "ab");
        assert_eq!(text(b"a\x1b]0;t\x18b"), "ab");
        // An inline image, long: none of it text.
        let mut image = b"text \x1b]1337;File=:".to_vec();
        image.extend(std::iter::repeat_n(b'A', 20_000));
        image.extend(b"\x07after");
        let mut plain = Plain::default();
        for part in image.chunks(4096) {
            plain.feed(part);
        }
        assert_eq!(plain.text(), "text after");
    }

    #[test]
    fn single_shifts_and_doubled_escapes_leave_no_text() {
        assert_eq!(text(b"key \x1bOA up \x1bNx"), "key  up ");
        assert_eq!(text(b"a\x1b\x1b[31mb"), "ab");
        // A stray single shift, then a string: the next character is text.
        assert_eq!(text(b"\x1bO\x1b]0;t\x07x"), "x");
        assert_eq!(text(b"\x1bO\x1bPq\x1b\\x"), "x");
    }

    #[test]
    fn the_line_is_kept_as_it_last_looked() {
        // A progress bar, redrawn by carriage returns: its last frame.
        assert_eq!(text(b" 10%\r 50%\r100% done\n"), "100% done\n");
        // Shorter over longer: the rest erased, or left as it was.
        assert_eq!(text(b"downloading\r\x1b[Kok\n"), "ok\n");
        assert_eq!(text(b"downloading\rok\n"), "okwnloading\n");
        // Typed and erased, as a shell echoes it (a space over the
        // letter: written, so kept).
        assert_eq!(text(b"$ lss\x08 \x08\n"), "$ ls \n");
        assert_eq!(text(b"$ lss\x08\x1b[K\n"), "$ ls\n");
        // Moved along: back, forward, to a column; erased before.
        assert_eq!(text(b"abcdef\x1b[3Dx\n"), "abcxef\n");
        assert_eq!(text(b"ab\x1b[2Cx\n"), "ab  x\n");
        assert_eq!(text(b"abcdef\x1b[2Gx\n"), "axcdef\n");
        assert_eq!(text(b"abcdef\x1b[3D\x1b[1K\n"), "    ef\n");
        assert_eq!(text(b"abc\x1b[2Kx\n"), "   x\n");
        // VT and FF end a line, as LF does.
        assert_eq!(text(b"a\x0bb\x0cc"), "a\nb\nc");
        // Edited in its middle: deleted, put in, blanked.
        assert_eq!(text(b"abcdef\x1b[3D\x1b[P\n"), "abcef\n");
        assert_eq!(text(b"abcdef\x1b[3D\x1b[1@X\n"), "abcXdef\n");
        assert_eq!(text(b"abcdef\x1b[3D\x1b[2X\n"), "abc  f\n");
        // As bash echoes a letter put in, then the first deleted.
        assert_eq!(
            text(b"$ echo helo world\x1b[7D\x1b[1@l\r\x1b[2C\x1b[1P\n"),
            "$ cho hello world\n"
        );
        // Huge counts: no further than the line.
        assert_eq!(text(b"ab\x08\x1b[65535@\x1b[65535P\n"), "a\n");
    }

    #[test]
    fn utf8_is_whole_however_a_read_cuts_it_and_bad_bytes_are_marked() {
        assert_eq!(text("née ✓".as_bytes()), "née ✓");
        assert_eq!(text(b"\xffa"), "\u{FFFD}a");
    }

    #[test]
    fn what_is_kept_is_the_newest_from_a_lines_start() {
        let mut plain = Plain::default();
        plain.feed("one\ntwo\nthrée\nfour".as_bytes());
        assert_eq!(plain.text(), "one\ntwo\nthrée\nfour");
        plain.keep_last(9);
        // Cut back to the start of a line within the last 9 bytes.
        assert_eq!(plain.ended(), "thrée\n");
        assert_eq!(plain.text(), "thrée\nfour");
        plain.take(3);
        assert_eq!(plain.ended(), "ée\n");
        assert_eq!(plain.unended(), 4);
        // The cut on a line's start: that line kept whole.
        let mut plain = Plain::default();
        plain.feed(b"aaaa\nbbbb\ncccc\n");
        plain.keep_last(10);
        assert_eq!(plain.ended(), "bbbb\ncccc\n");
    }
}
