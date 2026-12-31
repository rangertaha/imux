use crate::term::BufWrite as _;
use alloc::{string::String, string::ToString as _};
use unicode_width::UnicodeWidthChar as _;

const MODE_APPLICATION_KEYPAD: u8 = 0b0000_0001;
const MODE_APPLICATION_CURSOR: u8 = 0b0000_0010;
const MODE_HIDE_CURSOR: u8 = 0b0000_0100;
const MODE_ALTERNATE_SCREEN: u8 = 0b0000_1000;
const MODE_BRACKETED_PASTE: u8 = 0b0001_0000;
/// Text past the last column stays on it (DECAWM off: imux's patch).
const MODE_NO_WRAP: u8 = 0b0010_0000;
/// Focus reports asked for, `CSI ? 1004 h` (imux's patch).
const MODE_FOCUS: u8 = 0b0100_0000;
// imux's patch: IRM, what is written moving the rest of its row on.
const MODE_INSERT: u8 = 0b1000_0000;

/// How many erases are kept ([`Screen::erased`]; imux's patch).
const ERASES: usize = 16;

/// The character sets a program chose (imux's patch): whether G0 and G1
/// are the line-drawing one, and which of the two is in use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Charsets {
    drawing: [bool; 2],
    shifted: bool,
}

/// What the line-drawing set shows for `` ` `` to `~`, as the VT100.
const DRAWING: [char; 31] = [
    '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─', '⎼',
    '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

/// The xterm mouse handling mode currently in use.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Default)]
pub enum MouseProtocolMode {
    /// Mouse handling is disabled.
    #[default]
    None,

    /// Mouse button events should be reported on button press. Also known as
    /// X10 mouse mode.
    Press,

    /// Mouse button events should be reported on button press and release.
    /// Also known as VT200 mouse mode.
    PressRelease,

    // Highlight,
    /// Mouse button events should be reported on button press and release, as
    /// well as when the mouse moves between cells while a button is held
    /// down.
    ButtonMotion,

    /// Mouse button events should be reported on button press and release,
    /// and mouse motion events should be reported when the mouse moves
    /// between cells regardless of whether a button is held down or not.
    AnyMotion,
    // DecLocator,
}

/// The encoding to use for the enabled [`MouseProtocolMode`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Default)]
pub enum MouseProtocolEncoding {
    /// Default single-printable-byte encoding.
    #[default]
    Default,

    /// UTF-8-based encoding.
    Utf8,

    /// SGR-like encoding.
    Sgr,
    // Urxvt,
}

/// The cursor's visual style.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Default)]
pub enum CursorStyle {
    /// The cursor should match the terminal's default.
    #[default]
    Default,

    /// The cursor should be a blinking block.
    BlinkBlock,

    /// The cursor should be a steady block.
    SteadyBlock,

    /// The cursor should be a blinking underline.
    BlinkUnderline,

    /// The cursor should be a steady underline.
    SteadyUnderline,

    /// The cursor should be a blinking vertical bar.
    BlinkVerticalBar,

    /// The cursor should be a steady vertical bar.
    SteadyVerticalBar,
}

/// The columns a tab stops at, one bit each, as far as any width reaches
/// (imux's patch): set up in a fill of 8 KB, searched a word at a time.
#[derive(Clone)]
struct TabStops(alloc::boxed::Box<[u64]>);

impl TabStops {
    /// As many words as a column numbered by a `u16` needs (65536 / 64).
    const WORDS: usize = 1024;

    /// Every eighth column, past the first.
    fn eighths() -> Self {
        let mut words = vec![0x0101_0101_0101_0101_u64; Self::WORDS].into_boxed_slice();
        words[0] &= !1;
        Self(words)
    }

    /// None.
    fn none() -> Self {
        Self(vec![0; Self::WORDS].into_boxed_slice())
    }

    fn set(&mut self, col: u16, on: bool) {
        let (word, bit) = (usize::from(col / 64), col % 64);
        if on {
            self.0[word] |= 1 << bit;
        } else {
            self.0[word] &= !(1 << bit);
        }
    }

    /// The first stop past `col`.
    fn after(&self, col: u16) -> Option<u16> {
        let from = col.checked_add(1)?;
        let (mut word, bit) = (usize::from(from / 64), from % 64);
        let mut bits = self.0[word] & (u64::MAX << bit);
        loop {
            if bits != 0 {
                let at = u32::try_from(word * 64).ok()? + bits.trailing_zeros();
                return u16::try_from(at).ok();
            }
            word += 1;
            bits = *self.0.get(word)?;
        }
    }

    /// The last stop before `col`.
    fn before(&self, col: u16) -> Option<u16> {
        if col == 0 {
            return None;
        }
        let to = col - 1;
        let (mut word, bit) = (usize::from(to / 64), to % 64);
        let mut bits = self.0[word] & (u64::MAX >> (63 - bit));
        loop {
            if bits != 0 {
                let at = u32::try_from(word * 64).ok()? + 63 - bits.leading_zeros();
                return u16::try_from(at).ok();
            }
            word = word.checked_sub(1)?;
            bits = self.0[word];
        }
    }
}

impl core::fmt::Debug for TabStops {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut stops = f.debug_set();
        let mut col = 0;
        while let Some(stop) = self.after(col) {
            stops.entry(&stop);
            col = stop;
        }
        if self.0[0] & 1 != 0 {
            stops.entry(&0);
        }
        stops.finish()
    }
}

/// Represents the overall terminal state.
#[derive(Clone, Debug)]
pub struct Screen {
    grid: crate::grid::Grid,
    alternate_grid: crate::grid::Grid,

    attrs: crate::attrs::Attrs,

    modes: u8,
    /// The character sets (imux's patch).
    charsets: Charsets,
    mouse_protocol_mode: MouseProtocolMode,
    mouse_protocol_encoding: MouseProtocolEncoding,
    cursor_style: CursorStyle,

    last_char: Option<char>,

    /// How many times the lines were numbered anew (imux's patch).
    epoch: u64,

    /// The erases of the main screen from a row to its end: which it was
    /// (counted from 1), and the row, counted as [`Self::scrolled`] counts.
    /// Only those no later one began above, the last [`ERASES`] of them
    /// (imux's patch).
    erased: alloc::vec::Vec<(u64, u64)>,

    /// The columns a tab stops at, when a program set them (HTS, TBC:
    /// imux's patch); none: every eighth.
    tab_stops: Option<TabStops>,
}

impl Screen {
    pub(crate) fn new(size: crate::grid::Size, scrollback_capacity: usize) -> Self {
        let mut grid = crate::grid::Grid::new(
            size,
            crate::grid::Scrollback::Enabled {
                capacity: scrollback_capacity,
            },
        );
        grid.allocate_rows();
        Self {
            grid,
            alternate_grid: crate::grid::Grid::new(size, crate::grid::Scrollback::Disabled),

            attrs: crate::attrs::Attrs::default(),

            modes: 0,
            charsets: Charsets::default(),
            mouse_protocol_mode: MouseProtocolMode::default(),
            mouse_protocol_encoding: MouseProtocolEncoding::default(),
            cursor_style: CursorStyle::default(),

            last_char: None,

            epoch: 0,
            erased: alloc::vec::Vec::new(),
            tab_stops: None,
        }
    }

    /// Resizes the screen **without calling** the [`on_scroll`] callback.
    ///
    /// This method behaves the same as [`Parser::set_size`] but does not call
    /// the [`on_scroll`] callback. If you want that, use [`Parser::set_size`].
    ///
    /// [`on_scroll`]: crate::Callbacks::on_scroll
    /// [`Parser::set_size`]: crate::Parser::set_size
    pub fn set_size(&mut self, rows: core::num::NonZeroU16, cols: core::num::NonZeroU16) {
        self.grid.set_size(crate::grid::Size { rows, cols }, |_| {});
        self.alternate_grid
            .set_size(crate::grid::Size { rows, cols }, |_| {});
    }

    /// Returns the current size of the terminal.
    ///
    /// The return value will be (rows, cols).
    #[must_use]
    pub fn size(&self) -> (core::num::NonZeroU16, core::num::NonZeroU16) {
        let size = self.grid().size();
        (size.rows, size.cols)
    }

    /// Returns the number of lines in the scrollback.
    #[must_use]
    pub fn scrollback_len(&self) -> usize {
        self.grid().scrollback_len()
    }

    /// Returns the maximum capacity of the scrollback.
    #[must_use]
    pub fn scrollback_capacity(&self) -> usize {
        self.grid().scrollback_capacity()
    }

    /// Scrolls to the given position in the scrollback.
    ///
    /// This position indicates the offset from the top of the screen, and
    /// should be `0` to put the normal screen in view.
    ///
    /// This affects the return values of methods called on the screen: for
    /// instance, `screen.cell(0, 0)` will return the top left corner of the
    /// screen after taking the scrollback offset into account.
    ///
    /// The value given will be clamped to the actual size of the scrollback.
    pub fn set_scrollback(&mut self, rows: usize) {
        self.grid_mut().set_scrollback(rows);
    }

    /// Clears the scrollback history for the active screen and returns the
    /// scrollback position to the live viewport.
    ///
    /// This does not erase the visible screen contents, reset terminal
    /// modes, or call the `on_row` callback. To model a terminal action that
    /// clears both the visible display and scrollback history, process both
    /// `CSI 2 J` and `CSI 3 J`.
    pub fn clear_scrollback(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.grid_mut().erase_all_scrollback(|_| {});
    }

    /// How many times the lines were numbered anew, wrapping: the
    /// scrollback cleared (`CSI 3 J`) or the terminal reset (`ESC c`).
    /// Line numbers taken in one epoch mean nothing in another, though
    /// [`Self::scrolled`] may not have changed (imux's patch).
    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The erases of the main screen from a row to its end (`CSI J`, `CSI
    /// 2 J`): which it was, counted from 1, and the row, counted as
    /// [`Self::scrolled`] counts. Only those no later one began above: the
    /// first past a count is the highest row erased since, and what is
    /// there now was written since (imux's patch).
    #[must_use]
    pub fn erased(&self) -> &[(u64, u64)] {
        &self.erased
    }

    /// Returns the current position in the scrollback.
    ///
    /// This position indicates the offset from the top of the screen, and is
    /// `0` when the normal screen is in view.
    #[must_use]
    pub fn scrollback(&self) -> usize {
        self.grid().scrollback()
    }

    /// How many rows have ever scrolled off the screen's top, kept in the
    /// scrollback or not (a small one, or none), wrapping:
    /// the difference between two readings is how far every line moved
    /// up between them, even when a full scrollback let its oldest go and
    /// kept the view's offset where it was (imux's patch). The main
    /// screen's count, whichever screen is shown: the alternate screen
    /// (an editor, a pager) has no scrollback and never moves the main
    /// screen's lines, so its rows are not counted.
    #[must_use]
    pub fn scrolled(&self) -> u64 {
        self.grid.scrolled()
    }

    /// The main screen's rows, oldest first: its scrollback's, then those
    /// it shows, whichever screen is shown and wherever the view is
    /// scrolled to (imux's patch). Each the text of its first `width`
    /// columns, those a narrower screen hides too, and whether it wraps
    /// onto the next. The first is the one [`Self::scrolled`] less
    /// [`Self::main_scrollback_len`] counts.
    pub fn main_rows(&self, width: u16) -> impl DoubleEndedIterator<Item = (String, bool)> + '_ {
        self.grid.all_rows().map(move |row| row.whole_text(width))
    }

    /// Row `n` of [`Self::main_rows`], found without reading the others
    /// (imux's patch).
    #[must_use]
    pub fn main_row(&self, n: usize, width: u16) -> Option<(String, bool)> {
        self.grid.nth_row(n).map(|row| row.whole_text(width))
    }

    /// The lines the main screen's scrollback keeps, whichever screen is
    /// shown (imux's patch).
    #[must_use]
    pub fn main_scrollback_len(&self) -> usize {
        self.grid.scrollback_len()
    }

    /// Where the main screen's cursor is, whichever screen is shown
    /// (imux's patch): (row, col), as [`Self::cursor_position`].
    #[must_use]
    pub fn main_cursor_position(&self) -> (u16, u16) {
        let pos = self.grid.pos();
        (pos.row, pos.col)
    }

    /// Returns the text contents of the terminal.
    ///
    /// This will not include any formatting information, and will be in plain
    /// text format.
    #[must_use]
    pub fn contents(&self) -> String {
        let mut contents = String::new();
        self.write_contents(&mut contents);
        contents
    }

    fn write_contents(&self, contents: &mut String) {
        self.grid().write_contents(contents);
    }

    /// Returns the text contents of the terminal by row, restricted to the
    /// given subset of columns.
    ///
    /// This will not include any formatting information, and will be in plain
    /// text format.
    ///
    /// Newlines will not be included.
    pub fn rows(&self, start: u16, width: u16) -> impl Iterator<Item = String> + '_ {
        self.grid().visible_rows().map(move |row| {
            let mut contents = String::new();
            row.write_contents(&mut contents, start, width, false);
            contents
        })
    }

    /// Returns the text contents of the terminal logically between two cells.
    /// This will include the remainder of the starting row after `start_col`,
    /// followed by the entire contents of the rows between `start_row` and
    /// `end_row`, followed by the beginning of the `end_row` up until
    /// `end_col`. This is useful for things like determining the contents of
    /// a clipboard selection.
    #[must_use]
    pub fn contents_between(
        &self,
        start_row: u16,
        start_col: u16,
        end_row: u16,
        end_col: u16,
    ) -> String {
        match start_row.cmp(&end_row) {
            core::cmp::Ordering::Less => {
                let (_, cols) = self.size();
                let cols = cols.get();
                let mut contents = String::new();
                for (i, row) in self
                    .grid()
                    .visible_rows()
                    .enumerate()
                    .skip(usize::from(start_row))
                    .take(usize::from(end_row) - usize::from(start_row) + 1)
                {
                    if i == usize::from(start_row) {
                        row.write_contents(&mut contents, start_col, cols - start_col, false);
                        if !row.wrapped() {
                            contents.push('\n');
                        }
                    } else if i == usize::from(end_row) {
                        row.write_contents(&mut contents, 0, end_col, false);
                    } else {
                        row.write_contents(&mut contents, 0, cols, false);
                        if !row.wrapped() {
                            contents.push('\n');
                        }
                    }
                }
                contents
            }
            core::cmp::Ordering::Equal => {
                if start_col < end_col {
                    self.rows(start_col, end_col - start_col)
                        .nth(usize::from(start_row))
                        .unwrap_or_default()
                } else {
                    String::new()
                }
            }
            core::cmp::Ordering::Greater => String::new(),
        }
    }

    /// Return escape codes sufficient to reproduce the entire contents of the
    /// current terminal state. This is a convenience wrapper around
    /// [`contents_formatted`](Self::contents_formatted) and
    /// [`input_mode_formatted`](Self::input_mode_formatted).
    #[must_use]
    pub fn state_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_contents_formatted(&mut contents);
        self.write_input_mode_formatted(&mut contents);
        contents
    }

    /// Return escape codes sufficient to turn the terminal state of the
    /// screen `prev` into the current terminal state. This is a convenience
    /// wrapper around [`contents_diff`](Self::contents_diff) and
    /// [`input_mode_diff`](Self::input_mode_diff).
    #[must_use]
    pub fn state_diff(&self, prev: &Self) -> String {
        let mut contents = String::new();
        self.write_contents_diff(&mut contents, prev);
        self.write_input_mode_diff(&mut contents, prev);
        contents
    }

    /// Returns the formatted visible contents of the terminal.
    ///
    /// Formatting information will be included inline as terminal escape
    /// codes. The result will be suitable for feeding directly to a raw
    /// terminal parser, and will result in the same visual output.
    #[must_use]
    pub fn contents_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_contents_formatted(&mut contents);
        contents
    }

    fn write_contents_formatted(&self, contents: &mut String) {
        crate::term::HideCursor::new(self.hide_cursor()).write_buf(contents);
        let prev_attrs = self.grid().write_contents_formatted(contents);
        self.attrs.write_escape_code_diff(contents, &prev_attrs);
    }

    /// Returns the formatted visible contents of the terminal in a "basic"
    /// format.
    ///
    /// The contents will contain no escape sequences except SGR sequences,
    /// and no control characters except `'\n'`.
    ///
    /// A newline will be inserted after each row that does not wrap onto the
    /// next line, except the last. Trailing whitespace will not be trimmed
    /// from the string; a blank terminal *n* rows tall will result in a string
    /// with *n* - 1 newlines.
    ///
    /// Terminal attributes should be reset before and after displaying the
    /// returned string; it will not begin or end with a reset sequence.
    #[must_use]
    pub fn contents_formatted_basic(&self) -> String {
        let mut contents = String::new();
        // Writing to a `String` cannot fail.
        #[allow(clippy::missing_panics_doc)]
        self.write_contents_formatted_basic(
            &mut contents,
            crate::capture::BasicFormattedCaptureRange::Visible,
        )
        .unwrap();
        contents
    }

    /// Like [`Self::contents_formatted_basic`] but writes into the provided
    /// writer.
    ///
    /// For the `range` parameter, if you used the callback to write terminal
    /// data into this writer in a streaming fashion, pass
    /// [`BasicFormattedCaptureRange::Full`][full] with your existing
    /// [`BasicFormattedCaptureState`][state]. Otherwise, if you want the same
    /// result as [`Self::contents_formatted_basic`], pass
    /// [`BasicFormattedCaptureRange::Visible`][visible].
    ///
    /// [`on_scroll`]: crate::Callbacks::on_scroll
    /// [full]: crate::capture::BasicFormattedCaptureRange::Full
    /// [state]: crate::capture::BasicFormattedCaptureState
    /// [visible]: crate::capture::BasicFormattedCaptureRange::Visible
    ///
    /// # Errors
    ///
    /// If the writer returns an error, this method will forward that error.
    /// Otherwise, this method will not return any errors of its own.
    pub fn write_contents_formatted_basic(
        &self,
        writer: &mut impl alloc::fmt::Write,
        range: crate::capture::BasicFormattedCaptureRange<'_>,
    ) -> alloc::fmt::Result {
        self.grid().write_contents_formatted_basic(writer, range)
    }

    /// Returns the formatted visible contents of the terminal by row,
    /// restricted to the given subset of columns.
    ///
    /// Formatting information will be included inline as terminal escape
    /// codes. The result will be suitable for feeding directly to a raw
    /// terminal parser, and will result in the same visual output.
    ///
    /// You are responsible for positioning the cursor before printing each
    /// row, and the final cursor position after displaying each row is
    /// unspecified.
    // the unwraps in this method shouldn't be reachable
    #[allow(clippy::missing_panics_doc)]
    pub fn rows_formatted(&self, start: u16, width: u16) -> impl Iterator<Item = String> + '_ {
        let mut wrapping = false;
        self.grid().visible_rows().enumerate().map(move |(i, row)| {
            // number of rows in a grid is stored in a u16 (see Size), so
            // visible_rows can never return enough rows to overflow here
            let i = i.try_into().unwrap();
            let mut contents = String::new();
            row.write_contents_formatted(&mut contents, start, width, i, wrapping, None, None);
            if start == 0 && width == self.grid.size().cols() {
                wrapping = row.wrapped();
            }
            contents
        })
    }

    /// Returns a string containing escape sequences sufficient to turn the
    /// visible contents of the screen described by `prev` into the visible
    /// contents of the screen described by `self`.
    ///
    /// The result of rendering `prev.contents_formatted()` followed by
    /// `self.contents_diff(prev)` should be equivalent to the result of
    /// rendering `self.contents_formatted()`. This is primarily useful when
    /// you already have a terminal parser whose state is described by `prev`,
    /// since the diff will likely require less memory and cause less
    /// flickering than redrawing the entire screen contents.
    #[must_use]
    pub fn contents_diff(&self, prev: &Self) -> String {
        let mut contents = String::new();
        self.write_contents_diff(&mut contents, prev);
        contents
    }

    fn write_contents_diff(&self, contents: &mut String, prev: &Self) {
        if self.hide_cursor() != prev.hide_cursor() {
            crate::term::HideCursor::new(self.hide_cursor()).write_buf(contents);
        }
        let prev_attrs = self
            .grid()
            .write_contents_diff(contents, prev.grid(), prev.attrs);
        self.attrs.write_escape_code_diff(contents, &prev_attrs);
    }

    /// Returns a sequence of strings containing escape sequences sufficient to
    /// turn the visible contents of the subset of each row from `prev` (as
    /// described by `start` and `width`) into the visible contents of the
    /// corresponding row subset in `self`.
    ///
    /// You are responsible for positioning the cursor before printing each
    /// row, and the final cursor position after displaying each row is
    /// unspecified.
    // the unwraps in this method shouldn't be reachable
    #[allow(clippy::missing_panics_doc)]
    pub fn rows_diff<'a>(
        &'a self,
        prev: &'a Self,
        start: u16,
        width: u16,
    ) -> impl Iterator<Item = String> + 'a {
        self.grid()
            .visible_rows()
            .zip(prev.grid().visible_rows())
            .enumerate()
            .map(move |(i, (row, prev_row))| {
                // number of rows in a grid is stored in a u16 (see Size), so
                // visible_rows can never return enough rows to overflow here
                let i = i.try_into().unwrap();
                let mut contents = String::new();
                row.write_contents_diff(
                    &mut contents,
                    prev_row,
                    start,
                    width,
                    i,
                    false,
                    false,
                    crate::grid::Pos { row: i, col: start },
                    crate::attrs::Attrs::default(),
                );
                contents
            })
    }

    /// Returns terminal escape sequences sufficient to set the current
    /// terminal's input modes.
    ///
    /// Supported modes are:
    /// * application keypad
    /// * application cursor
    /// * bracketed paste
    /// * xterm mouse support
    #[must_use]
    pub fn input_mode_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_input_mode_formatted(&mut contents);
        contents
    }

    fn write_input_mode_formatted(&self, contents: &mut String) {
        crate::term::ApplicationKeypad::new(self.mode(MODE_APPLICATION_KEYPAD)).write_buf(contents);
        crate::term::ApplicationCursor::new(self.mode(MODE_APPLICATION_CURSOR)).write_buf(contents);
        crate::term::BracketedPaste::new(self.mode(MODE_BRACKETED_PASTE)).write_buf(contents);
        crate::term::MouseProtocolMode::new(self.mouse_protocol_mode, MouseProtocolMode::None)
            .write_buf(contents);
        crate::term::MouseProtocolEncoding::new(
            self.mouse_protocol_encoding,
            MouseProtocolEncoding::Default,
        )
        .write_buf(contents);
        crate::term::CursorStyle::new(self.cursor_style, CursorStyle::Default).write_buf(contents);
    }

    /// Returns terminal escape sequences sufficient to change the previous
    /// terminal's input modes to the input modes enabled in the current
    /// terminal.
    #[must_use]
    pub fn input_mode_diff(&self, prev: &Self) -> String {
        let mut contents = String::new();
        self.write_input_mode_diff(&mut contents, prev);
        contents
    }

    fn write_input_mode_diff(&self, contents: &mut String, prev: &Self) {
        if self.mode(MODE_APPLICATION_KEYPAD) != prev.mode(MODE_APPLICATION_KEYPAD) {
            crate::term::ApplicationKeypad::new(self.mode(MODE_APPLICATION_KEYPAD))
                .write_buf(contents);
        }
        if self.mode(MODE_APPLICATION_CURSOR) != prev.mode(MODE_APPLICATION_CURSOR) {
            crate::term::ApplicationCursor::new(self.mode(MODE_APPLICATION_CURSOR))
                .write_buf(contents);
        }
        if self.mode(MODE_BRACKETED_PASTE) != prev.mode(MODE_BRACKETED_PASTE) {
            crate::term::BracketedPaste::new(self.mode(MODE_BRACKETED_PASTE)).write_buf(contents);
        }
        crate::term::MouseProtocolMode::new(self.mouse_protocol_mode, prev.mouse_protocol_mode)
            .write_buf(contents);
        crate::term::MouseProtocolEncoding::new(
            self.mouse_protocol_encoding,
            prev.mouse_protocol_encoding,
        )
        .write_buf(contents);
        crate::term::CursorStyle::new(self.cursor_style, prev.cursor_style).write_buf(contents);
    }

    /// Returns terminal escape sequences sufficient to set the current
    /// terminal's drawing attributes.
    ///
    /// Supported drawing attributes are:
    /// * fgcolor
    /// * bgcolor
    /// * bold
    /// * dim
    /// * italic
    /// * underline
    /// * inverse
    ///
    /// This is not typically necessary, since
    /// [`contents_formatted`](Self::contents_formatted) will leave
    /// the current active drawing attributes in the correct state, but this
    /// can be useful in the case of drawing additional things on top of a
    /// terminal output, since you will need to restore the terminal state
    /// without the terminal contents necessarily being the same.
    #[must_use]
    pub fn attributes_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_attributes_formatted(&mut contents);
        contents
    }

    fn write_attributes_formatted(&self, contents: &mut String) {
        crate::term::ClearAttrs.write_buf(contents);
        self.attrs
            .write_escape_code_diff(contents, &crate::attrs::Attrs::default());
    }

    /// Returns the current cursor position of the terminal.
    ///
    /// The return value will be (row, col).
    #[must_use]
    pub fn cursor_position(&self) -> (u16, u16) {
        let pos = self.grid().pos();
        (pos.row, pos.col)
    }

    /// imux's patch: the cursor's place (row, col) as a cursor position
    /// report gives it: from the scroll region's top in origin mode, and
    /// never past the last column.
    #[must_use]
    pub fn cursor_reported(&self) -> (u16, u16) {
        let pos = self.grid().reported_pos();
        (pos.row, pos.col)
    }

    /// Returns terminal escape sequences sufficient to set the current
    /// cursor state of the terminal.
    ///
    /// This is not typically necessary, since
    /// [`contents_formatted`](Self::contents_formatted) will leave
    /// the cursor in the correct state, but this can be useful in the case of
    /// drawing additional things on top of a terminal output, since you will
    /// need to restore the terminal state without the terminal contents
    /// necessarily being the same.
    ///
    /// Note that the string returned by this function may alter the active
    /// drawing attributes, because it may require redrawing existing cells in
    /// order to position the cursor correctly (for instance, in the case
    /// where the cursor is past the end of a row). Therefore, you should
    /// ensure to reset the active drawing attributes if necessary after
    /// processing this data, for instance by using
    /// [`attributes_formatted`](Self::attributes_formatted).
    #[must_use]
    pub fn cursor_state_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_cursor_state_formatted(&mut contents);
        contents
    }

    fn write_cursor_state_formatted(&self, contents: &mut String) {
        crate::term::HideCursor::new(self.hide_cursor()).write_buf(contents);
        self.grid()
            .write_cursor_position_formatted(contents, None, None);

        // we don't just call write_attributes_formatted here, because that
        // would still be confusing - consider the case where the user sets
        // their own unrelated drawing attributes (on a different parser
        // instance) and then calls cursor_state_formatted. just documenting
        // it and letting the user handle it on their own is more
        // straightforward.
    }

    /// Returns the [`Cell`](crate::Cell) object at the given location in the
    /// terminal, if it exists.
    #[must_use]
    pub fn cell(&self, row: u16, col: u16) -> Option<&crate::Cell> {
        self.grid().visible_cell(crate::grid::Pos { row, col })
    }

    /// The visible rows' cells, top to bottom, each row left to right:
    /// a whole screen walked once, not found again for each cell as
    /// `cell` does (imux's patch).
    pub fn visible_cells(&self) -> impl Iterator<Item = &[crate::Cell]> {
        self.grid().visible_rows().map(crate::row::Row::cell_slice)
    }

    /// Returns whether the text in row `row` should wrap to the next line:
    /// so on a screen wider than where it wrapped too, never when this one
    /// hides its end (imux's patch).
    #[must_use]
    pub fn row_wrapped(&self, row: u16) -> bool {
        self.grid()
            .visible_row(row)
            .is_some_and(|row| row.joins(self.grid().size().cols()))
    }

    /// Returns whether the alternate screen is currently in use.
    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.mode(MODE_ALTERNATE_SCREEN)
    }

    /// Returns whether the terminal should be in application keypad mode.
    #[must_use]
    pub fn application_keypad(&self) -> bool {
        self.mode(MODE_APPLICATION_KEYPAD)
    }

    /// Returns whether the terminal should be in application cursor mode.
    #[must_use]
    pub fn application_cursor(&self) -> bool {
        self.mode(MODE_APPLICATION_CURSOR)
    }

    /// Returns whether the terminal should be in hide cursor mode.
    #[must_use]
    pub fn hide_cursor(&self) -> bool {
        self.mode(MODE_HIDE_CURSOR)
    }

    /// Returns whether the terminal should be in bracketed paste mode.
    #[must_use]
    pub fn bracketed_paste(&self) -> bool {
        self.mode(MODE_BRACKETED_PASTE)
    }

    /// Whether the program asked to hear when its terminal gains or loses
    /// the focus (imux's patch).
    #[must_use]
    pub fn focus_reports(&self) -> bool {
        self.mode(MODE_FOCUS)
    }

    /// Returns the currently active [`MouseProtocolMode`].
    #[must_use]
    pub fn mouse_protocol_mode(&self) -> MouseProtocolMode {
        self.mouse_protocol_mode
    }

    /// Returns the currently active [`MouseProtocolEncoding`].
    #[must_use]
    pub fn mouse_protocol_encoding(&self) -> MouseProtocolEncoding {
        self.mouse_protocol_encoding
    }

    /// Returns the currently active [`CursorStyle`].
    #[must_use]
    pub fn cursor_style(&self) -> CursorStyle {
        self.cursor_style
    }

    /// Returns the currently active foreground color.
    #[must_use]
    pub fn fgcolor(&self) -> crate::Color {
        self.attrs.fgcolor
    }

    /// Returns the currently active background color.
    #[must_use]
    pub fn bgcolor(&self) -> crate::Color {
        self.attrs.bgcolor
    }

    /// Returns whether newly drawn text should be rendered with the bold text
    /// attribute.
    #[must_use]
    pub fn bold(&self) -> bool {
        self.attrs.bold()
    }

    /// Returns whether newly drawn text should be rendered with the dim text
    /// attribute.
    #[must_use]
    pub fn dim(&self) -> bool {
        self.attrs.dim()
    }

    /// Returns whether newly drawn text should be rendered with the italic
    /// text attribute.
    #[must_use]
    pub fn italic(&self) -> bool {
        self.attrs.italic()
    }

    /// Returns whether newly drawn text should be rendered with the
    /// underlined text attribute.
    #[must_use]
    pub fn underline(&self) -> bool {
        self.attrs.underline()
    }

    /// Returns whether newly drawn text should be rendered with the inverse
    /// text attribute.
    #[must_use]
    pub fn inverse(&self) -> bool {
        self.attrs.inverse()
    }

    pub(crate) fn grid(&self) -> &crate::grid::Grid {
        if self.mode(MODE_ALTERNATE_SCREEN) {
            &self.alternate_grid
        } else {
            &self.grid
        }
    }

    fn grid_mut(&mut self) -> &mut crate::grid::Grid {
        // Every change goes through here: a cell it blanks takes the
        // background in use (imux's patch).
        let attrs = self.attrs.erased();
        let grid = if self.mode(MODE_ALTERNATE_SCREEN) {
            &mut self.alternate_grid
        } else {
            &mut self.grid
        };
        grid.set_blank(attrs);
        grid
    }

    fn enter_alternate_grid(&mut self) {
        self.grid_mut().set_scrollback(0);
        self.set_mode(MODE_ALTERNATE_SCREEN);
        self.alternate_grid.allocate_rows();
    }

    fn exit_alternate_grid(&mut self) {
        self.clear_mode(MODE_ALTERNATE_SCREEN);
    }

    // imux's patch: the attributes are saved with the cursor, in the grid
    // in use (each screen its own, as xterm keeps them): `ESC 7` on the
    // alternate screen leaves what entering it saved.
    fn save_cursor(&mut self) {
        let (attrs, charsets) = (self.attrs, self.charsets);
        self.grid_mut().save_cursor(attrs, charsets);
    }

    fn restore_cursor(&mut self) {
        (self.attrs, self.charsets) = self.grid_mut().restore_cursor();
    }

    /// `c` as the character set in use shows it (imux's patch).
    pub(crate) fn in_charset(&self, c: char) -> char {
        if !self.charsets.drawing[usize::from(self.charsets.shifted)] {
            return c;
        }
        u32::from(c)
            .checked_sub(0x60)
            .and_then(|at| DRAWING.get(usize::try_from(at).ok()?))
            .copied()
            .unwrap_or(c)
    }

    /// G0 or G1 (`set`) made the line-drawing set or not (imux's patch).
    pub(crate) fn designate(&mut self, set: usize, drawing: bool) {
        if let Some(chosen) = self.charsets.drawing.get_mut(set) {
            *chosen = drawing;
        }
    }

    /// G0 or G1 (`set`) in use (imux's patch).
    pub(crate) fn shift(&mut self, set: usize) {
        self.charsets.shifted = set == 1;
    }

    fn set_mode(&mut self, mode: u8) {
        self.modes |= mode;
    }

    fn clear_mode(&mut self, mode: u8) {
        self.modes &= !mode;
    }

    fn mode(&self, mode: u8) -> bool {
        self.modes & mode != 0
    }

    fn set_mouse_mode(&mut self, mode: MouseProtocolMode) {
        self.mouse_protocol_mode = mode;
    }

    fn clear_mouse_mode(&mut self, mode: MouseProtocolMode) {
        if self.mouse_protocol_mode == mode {
            self.mouse_protocol_mode = MouseProtocolMode::default();
        }
    }

    fn set_mouse_encoding(&mut self, encoding: MouseProtocolEncoding) {
        self.mouse_protocol_encoding = encoding;
    }

    fn clear_mouse_encoding(&mut self, encoding: MouseProtocolEncoding) {
        if self.mouse_protocol_encoding == encoding {
            self.mouse_protocol_encoding = MouseProtocolEncoding::default();
        }
    }

    fn set_cursor_style(&mut self, style: CursorStyle) {
        self.cursor_style = style;
    }

    // determine the width of the character we're about to draw, and whether
    // it makes sense to even attempt to draw a character of that width.
    fn calculate_width(&self, c: char) -> Option<u16> {
        let pos = self.grid().pos();
        let size = self.grid().size();

        // imux's patch: a soft hyphen takes a column, as wcwidth has it.
        let width = if c == '\u{ad}' { Some(1) } else { c.width() };
        if width.is_none() && (u32::from(c)) < 256 {
            // don't even try to draw control characters
            return None;
        }
        let width = u16::try_from(width.unwrap_or(1))
            // char::width() can only return 0, 1, 2, or 3
            .unwrap();
        // TODO: this is invalid for U+17D8 which has a width of 3 for some
        // reason, but adding triple width characters is going to be a
        // massive pain just for this one character
        let width = width.min(2);

        // if the character is wider than the screen, we can't draw it, so
        // just ignore it
        if width > size.cols() {
            return None;
        }

        // a continuation character without a base character before it is
        // meaningless
        if width == 0 && pos.col == 0 {
            return None;
        }

        Some(width)
    }

    // if this is the initial codepoint in a new cell, we need to determine
    // whether wrapping that character to the next row should set the row's
    // wrapping flag
    fn new_character_should_wrap(&self, width: u16) -> bool {
        let pos = self.grid().pos();
        let size = self.grid().size();

        // it doesn't make any sense to wrap if the last column in a row
        // didn't already have contents. don't try to handle the case
        // where a character wraps because there was only one column left
        // in the previous row - literally everything handles this case
        // differently, and this is tmux behavior (and also the
        // simplest). i'm open to reconsidering this behavior, but only
        // with a really good reason (xterm handles this by introducing
        // the concept of triple width cells, which i really don't want
        // to do).
        let mut wrap = false;
        if pos.col + width > size.cols() {
            let last_cell = self
                .grid()
                .drawing_cell(crate::grid::Pos {
                    row: pos.row,
                    col: size.cols() - 1,
                })
                // pos.row is valid, since it comes directly from
                // self.grid().pos() which we assume to always have a
                // valid row value. size.cols - 1 is also always a valid
                // column.
                .unwrap();
            if last_cell.has_contents() || last_cell.is_wide_continuation() {
                wrap = true;
            }
            // imux's patch: a wide character that text flowed up to the
            // last column with (the one before it written) wraps there
            // too, its row joined to the next as any wrapped row is; the
            // last column stays blank. One logical line reads as one.
            if pos.col == size.cols() - 1
                && pos.col > 0
                && self
                    .grid()
                    .drawing_cell(crate::grid::Pos {
                        row: pos.row,
                        col: pos.col - 1,
                    })
                    .is_some_and(|cell| cell.has_contents() || cell.is_wide_continuation())
            {
                wrap = true;
            }
        }

        wrap
    }

    // if we already have a character in a cell, but adding a continuation
    // character widened the cell off the end of the row, we need to move the
    // base character to the beginning of the next row
    fn wrap_widened_cell(&mut self, old_pos: crate::grid::Pos, new_pos: crate::grid::Pos) {
        if new_pos.col == 0 {
            let attrs = self.attrs;
            let contents = self
                .grid()
                .drawing_cell(old_pos)
                .unwrap()
                .contents()
                .to_string();
            self.grid_mut()
                .drawing_cell_mut(new_pos)
                .unwrap()
                .set_contents(&contents, attrs);
            self.grid_mut()
                .drawing_cell_mut(old_pos)
                .unwrap()
                .clear(attrs);
            self.grid_mut().col_inc(2);
        } else {
            self.grid_mut().col_inc(1);
        }
    }

    // once we have drawn a character, clean up the wide character state of
    // nearby cells that may have been disrupted.
    fn text_cleanup(
        &mut self,
        base_pos: crate::grid::Pos,
        cell_was_wide: bool,
        cell_is_wide: bool,
    ) {
        let size = self.grid().size();
        let attrs = self.attrs;

        if base_pos.col > 0 {
            let prev_cell = self
                .grid_mut()
                .drawing_cell_mut(crate::grid::Pos {
                    row: base_pos.row,
                    col: base_pos.col - 1,
                })
                // pos.row is assumed valid, and pos.col was just
                // checked to be greater than 0.
                .unwrap();
            if prev_cell.is_wide() {
                prev_cell.clear(*prev_cell.attrs());
            }
        }

        // imux's patch: a wide cell need not have a cell after it (one
        // made wide in the last column, by U+FE0F): then there is none to
        // clean up, not a panic.
        if cell_was_wide && !cell_is_wide {
            if let Some(next_cell) = self.grid_mut().drawing_cell_mut(crate::grid::Pos {
                row: base_pos.row,
                col: base_pos.col + 1,
            }) {
                next_cell.set(' ', attrs);
            }
        }

        if !cell_was_wide && cell_is_wide {
            let Some(next_cell) = self.grid_mut().drawing_cell_mut(crate::grid::Pos {
                row: base_pos.row,
                col: base_pos.col + 1,
            }) else {
                return;
            };
            let next_cell_was_wide = next_cell.is_wide();
            next_cell.clear(crate::attrs::Attrs::default());
            next_cell.set_wide_continuation(true);
            if next_cell_was_wide {
                if let Some(next_next_cell) = self.grid_mut().drawing_cell_mut(crate::grid::Pos {
                    row: base_pos.row,
                    col: base_pos.col + 2,
                }) {
                    next_next_cell.clear(attrs);
                }
                if base_pos.col + 2 == size.cols() - 1 {
                    if let Some(row) = self.grid_mut().drawing_row_mut(base_pos.row) {
                        row.wrap(false);
                    }
                }
            }
        }
    }
}

pub struct WrappedScreen<CB: crate::Callbacks> {
    pub screen: Screen,
    pub callbacks: CB,
}

impl<CB: crate::Callbacks> WrappedScreen<CB> {
    /// Gets the `on_row` callback for methods like
    /// [`crate::grid::Grid::scroll_up`].
    fn on_row<'cb>(screen: &Screen, callbacks: &'cb mut CB) -> impl FnMut(&crate::row::Row) + 'cb {
        let is_alternate = screen.mode(MODE_ALTERNATE_SCREEN);
        move |row| {
            callbacks.on_scroll(crate::capture::RowContents(row), is_alternate);
        }
    }

    /// Resizes the screen, calling [`on_scroll`] for each row that is pushed
    /// off the top of the screen's scrollback.
    ///
    /// [`on_scroll`]: crate::Callbacks::on_scroll
    pub fn set_size_with_cb(&mut self, rows: core::num::NonZeroU16, cols: core::num::NonZeroU16) {
        let callbacks = &mut self.callbacks;
        self.screen
            .grid
            .set_size(crate::grid::Size { rows, cols }, |row| {
                callbacks.on_scroll(crate::capture::RowContents(row), false);
            });
        self.screen
            .alternate_grid
            .set_size(crate::grid::Size { rows, cols }, |row| {
                callbacks.on_scroll(crate::capture::RowContents(row), true);
            });
    }

    pub fn text(&mut self, c: char) {
        let screen = &mut self.screen;
        let pos = screen.grid().pos();
        let attrs = screen.attrs;

        // imux's patch: printable ASCII short of the last column, nothing
        // wide in the way, is written in one row lookup; the rest (a wrap,
        // a wide or combining character) as below.
        if (c.is_ascii_graphic() || c == ' ')
            && pos.col + 1 < screen.grid().size().cols()
            && !screen.mode(MODE_INSERT)
        {
            let byte = u8::try_from(c).unwrap_or(b' ');
            let written = screen
                .grid_mut()
                .drawing_row_mut(pos.row)
                .is_some_and(|row| row.set_ascii(pos.col, byte, attrs));
            if written {
                screen.last_char = Some(c);
                screen.grid_mut().col_inc(1);
                return;
            }
        }

        let Some(width) = screen.calculate_width(c) else {
            return;
        };

        // base_pos will always be set to a valid cell, so
        // .drawing_cell(base_pos).unwrap() will always be valid
        let mut base_pos;
        let cell_was_wide;

        let cols = screen.grid().size().cols();
        let no_wrap = screen.mode(MODE_NO_WRAP) && width <= cols;
        if width > 0 {
            // imux's patch: no wrap, the last column written over.
            if no_wrap && pos.col > cols - width {
                screen.grid_mut().col_set(cols - width);
            }
            let wrap = screen.new_character_should_wrap(width);
            let on_row = Self::on_row(screen, &mut self.callbacks);
            let _ = screen.grid_mut().col_wrap(width, wrap, on_row);
            // col_wrap always sets self.grid().pos() to a valid cell
            base_pos = screen.grid().pos();
            if screen.mode(MODE_INSERT) {
                screen.grid_mut().insert_cells(width);
            }
            cell_was_wide = screen.grid().drawing_cell(base_pos).unwrap().is_wide();

            screen
                .grid_mut()
                .drawing_cell_mut(base_pos)
                .unwrap()
                .set(c, attrs);
            screen.last_char = Some(c);
            screen.grid_mut().col_inc(width);
        } else {
            // pos.row is valid, since it comes directly from
            // self.grid().pos() which we assume to always have a
            // valid row value. pos.col - 1 is valid because we just
            // returned early if pos.col == 0.
            // imux's patch: the cell before the cursor, the last when
            // the cursor is past it (a wrap pending, or a cell widened
            // and moved on); none (a cursor somewhere no cell is) leaves
            // the character out, never a panic.
            base_pos = crate::grid::Pos {
                row: pos.row,
                col: (pos.col - 1).min(screen.grid().size().cols() - 1),
            };
            let Some(base) = screen.grid().drawing_cell(base_pos) else {
                return;
            };
            if base.is_wide_continuation() && base_pos.col > 0 {
                // pos.row is valid, since it comes directly from
                // self.grid().pos() which we assume to always have a
                // valid row value. we know pos.col - 2 is valid
                // because the cell at pos.col - 1 is a wide
                // continuation character, which means there must be
                // the first half of the wide character before it.
                base_pos = crate::grid::Pos {
                    row: pos.row,
                    col: base_pos.col - 1,
                };
            }
            cell_was_wide = screen.grid().drawing_cell(base_pos).unwrap().is_wide();

            screen
                .grid_mut()
                .drawing_cell_mut(base_pos)
                .unwrap()
                .append(c);
            let cell_is_wide = screen.grid().drawing_cell(base_pos).unwrap().is_wide();
            if !cell_was_wide && cell_is_wide && !(no_wrap && pos.col >= cols) {
                let on_row = Self::on_row(screen, &mut self.callbacks);
                let scrolled = screen.grid_mut().col_wrap(1, false, on_row);
                // imux's patch: wrapped from the bottom row, the screen
                // scrolled and the character moved up with it; it is
                // looked for there, not on the row now under it.
                base_pos.row = base_pos.row.saturating_sub(scrolled);
                // col_wrap always leaves self.grid().pos() on a valid cell,
                // so .drawing_cell(new_pos).unwrap() will always be valid.
                let new_pos = screen.grid().pos();
                screen.wrap_widened_cell(base_pos, new_pos);
                if new_pos.col == 0 {
                    base_pos = new_pos;
                }
            }
        }

        let cell_is_wide = screen.grid().drawing_cell(base_pos).unwrap().is_wide();

        screen.text_cleanup(base_pos, cell_was_wide, cell_is_wide);
    }

    // control codes

    pub fn bs(&mut self) {
        self.cub(1);
    }

    pub fn tab(&mut self) {
        self.cht(1);
    }

    /// The column a tab from `col` goes to: the next stop, else the last
    /// column (imux's patch).
    fn next_stop(&self, col: u16) -> u16 {
        let last = self.screen.grid().size().cols() - 1;
        let to = self.screen.tab_stops.as_ref().map_or_else(
            || Some((col / 8).saturating_add(1).saturating_mul(8)),
            |stops| stops.after(col),
        );
        to.unwrap_or(last).min(last)
    }

    /// The column a back tab from `col` goes to: the stop before, else
    /// the first column (imux's patch).
    fn previous_stop(&self, col: u16) -> u16 {
        self.screen.tab_stops.as_ref().map_or_else(
            || col.saturating_sub(1) / 8 * 8,
            |stops| stops.before(col).unwrap_or(0),
        )
    }

    /// The column the cursor is in for HTS, TBC and CBT: the last while
    /// a write there waits to wrap (the cursor is kept one past it).
    fn cursor_col(&self) -> u16 {
        let cols = self.screen.grid().size().cols();
        self.screen.grid().pos().col.min(cols - 1)
    }

    /// The stops a program first sets or clears from (imux's patch):
    /// every eighth column as far as any screen reaches, so the screen
    /// made wider later still has them.
    fn default_stops() -> TabStops {
        TabStops::eighths()
    }

    // ESC H (HTS: a tab stop where the cursor is; imux's patch)
    pub(crate) fn hts(&mut self) {
        let col = self.cursor_col();
        self.screen
            .tab_stops
            .get_or_insert_with(Self::default_stops)
            .set(col, true);
    }

    // CSI g (TBC: 0 the stop where the cursor is, 3 every stop; imux's
    // patch)
    pub(crate) fn tbc(&mut self, mode: u16) {
        let col = self.cursor_col();
        match mode {
            0 => {
                self.screen
                    .tab_stops
                    .get_or_insert_with(Self::default_stops)
                    .set(col, false);
            }
            3 => self.screen.tab_stops = Some(TabStops::none()),
            _ => {}
        }
    }

    // CSI I (CHT: forward `count` tab stops; imux's patch)
    pub(crate) fn cht(&mut self, count: u16) {
        let mut col = self.screen.grid().pos().col;
        // imux's patch: with a wrap pending (the cursor kept one past the
        // last column) a tab leaves it there, and what comes next goes on
        // the next row, as xterm and tmux; going to the last stop would
        // write over the last column.
        if col >= self.screen.grid().size().cols() {
            return;
        }
        for _ in 0..count {
            let to = self.next_stop(col);
            if to == col {
                break;
            }
            col = to;
        }
        self.screen.grid_mut().col_set(col);
    }

    // CSI Z (CBT: back `count` tab stops; imux's patch)
    pub(crate) fn cbt(&mut self, count: u16) {
        let mut col = self.cursor_col();
        for _ in 0..count {
            if col == 0 {
                break;
            }
            col = self.previous_stop(col);
        }
        self.screen.grid_mut().col_set(col);
    }

    pub fn lf(&mut self) {
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        self.screen.grid_mut().row_inc_scroll(1, on_row);
    }

    pub fn vt(&mut self) {
        self.lf();
    }

    pub fn ff(&mut self) {
        self.lf();
    }

    pub fn cr(&mut self) {
        self.screen.grid_mut().col_set(0);
    }

    // escape codes

    // ESC 7
    pub fn decsc(&mut self) {
        self.screen.save_cursor();
    }

    // ESC 8
    pub fn decrc(&mut self) {
        self.screen.restore_cursor();
    }

    // ESC =
    pub fn deckpam(&mut self) {
        self.screen.set_mode(MODE_APPLICATION_KEYPAD);
    }

    // ESC >
    pub fn deckpnm(&mut self) {
        self.screen.clear_mode(MODE_APPLICATION_KEYPAD);
    }

    // ESC M
    pub fn ri(&mut self) {
        self.screen.grid_mut().row_dec_scroll(1);
    }

    // ESC c
    pub fn ris(&mut self) {
        // A new screen, numbered anew: its epoch past the old one's.
        let epoch = self.screen.epoch.wrapping_add(1);
        // And the count of rows scrolled goes on (imux's patch): a reader
        // holding a row's number before it (where a command's output
        // began) finds the screen's rows after its own, not before.
        let scrolled = self.screen.grid.scrolled();
        let erased = core::mem::take(&mut self.screen.erased);
        self.screen = Screen::new(
            self.screen.grid.size(),
            self.screen.grid.scrollback_capacity(),
        );
        self.screen.epoch = epoch;
        self.screen.erased = erased;
        self.screen.grid.set_scrolled(scrolled);
    }

    // csi codes

    // CSI SP
    pub(crate) fn decscusr(&mut self, cursor_style: u16, mut unhandled: impl FnMut(&mut Self)) {
        match cursor_style {
            0 => self.screen.set_cursor_style(CursorStyle::Default),
            1 => self.screen.set_cursor_style(CursorStyle::BlinkBlock),
            2 => self.screen.set_cursor_style(CursorStyle::SteadyBlock),
            3 => self.screen.set_cursor_style(CursorStyle::BlinkUnderline),
            4 => self.screen.set_cursor_style(CursorStyle::SteadyUnderline),
            5 => self.screen.set_cursor_style(CursorStyle::BlinkVerticalBar),
            6 => self.screen.set_cursor_style(CursorStyle::SteadyVerticalBar),
            _ => unhandled(self),
        }
    }

    // CSI @
    pub fn ich(&mut self, count: u16) {
        self.screen.grid_mut().insert_cells(count);
    }

    // CSI A
    pub fn cuu(&mut self, offset: u16) {
        self.screen.grid_mut().row_dec_clamp(offset);
    }

    // CSI B
    pub fn cud(&mut self, offset: u16) {
        self.screen.grid_mut().row_inc_clamp(offset);
    }

    // CSI C
    pub fn cuf(&mut self, offset: u16) {
        self.screen.grid_mut().col_inc_clamp(offset);
    }

    // CSI D
    pub fn cub(&mut self, offset: u16) {
        // imux's patch: with no wrap to come, a character written in the
        // last column leaves the cursor on it, not past it.
        let past = self.screen.mode(MODE_NO_WRAP)
            && self.screen.grid().pos().col >= self.screen.grid().size().cols();
        let offset = offset.saturating_add(u16::from(past));
        self.screen.grid_mut().col_dec(offset);
    }

    // CSI E
    pub fn cnl(&mut self, offset: u16) {
        self.screen.grid_mut().col_set(0);
        self.screen.grid_mut().row_inc_clamp(offset);
    }

    // CSI F
    pub fn cpl(&mut self, offset: u16) {
        self.screen.grid_mut().col_set(0);
        self.screen.grid_mut().row_dec_clamp(offset);
    }

    // CSI G
    pub fn cha(&mut self, col: u16) {
        self.screen.grid_mut().col_set(col - 1);
    }

    // CSI `  (HPA - Horizontal Position Absolute, equivalent to CHA)
    pub(crate) fn hpa(&mut self, col: u16) {
        self.cha(col);
    }

    // CSI b (REP - Repeat last printed character)
    pub(crate) fn rep(&mut self, count: u16) {
        if let Some(c) = self.screen.last_char {
            // imux's patch: no further than the line's end, as tmux
            // repeats (a program repeats a run within a line): each
            // repeat costs at most a row, so a few bytes asking 65535
            // again and again cannot hold the parser.
            let cols = self.screen.grid().size().cols();
            let left = cols.saturating_sub(self.screen.grid().pos().col);
            let width = u16::try_from(c.width().unwrap_or(1).clamp(1, 2)).unwrap_or(1);
            for _ in 0..count.min(left.div_ceil(width)) {
                self.text(c);
            }
        }
    }

    // CSI H
    pub fn cup(&mut self, (row, col): (u16, u16)) {
        self.screen.grid_mut().set_pos(crate::grid::Pos {
            row: row - 1,
            col: col - 1,
        });
    }

    // CSI J
    pub fn ed(&mut self, mode: u16, mut unhandled: impl FnMut(&mut Self)) {
        // imux's patch: the background alone, as xterm erases.
        let attrs = self.screen.attrs.erased();
        if matches!(mode, 0 | 2) && !self.screen.mode(MODE_ALTERNATE_SCREEN) {
            // From the cursor, the rest of its row is not the whole row.
            let pos = self.screen.grid.pos();
            let row = if mode == 2 {
                0
            } else {
                u64::from(pos.row) + u64::from(pos.col > 0)
            };
            let row = self.screen.grid.scrolled().wrapping_add(row);
            let erased = &mut self.screen.erased;
            let which = erased.last().map_or(0, |(which, _)| *which) + 1;
            while erased.last().is_some_and(|(_, before)| *before >= row) {
                erased.pop();
            }
            if erased.len() == ERASES {
                erased.remove(0);
            }
            erased.push((which, row));
        }
        match mode {
            0 => self.screen.grid_mut().erase_all_forward(attrs),
            1 => self.screen.grid_mut().erase_all_backward(attrs),
            2 => self.screen.grid_mut().erase_all(attrs),
            3 => {
                self.screen.epoch = self.screen.epoch.wrapping_add(1);
                let on_row = Self::on_row(&self.screen, &mut self.callbacks);
                self.screen.grid_mut().erase_all_scrollback(on_row);
            }
            _ => unhandled(self),
        }
    }

    // CSI ? J
    pub fn decsed(&mut self, mode: u16, unhandled: impl FnMut(&mut Self)) {
        self.ed(mode, unhandled);
    }

    // CSI K
    pub fn el(&mut self, mode: u16, mut unhandled: impl FnMut(&mut Self)) {
        // imux's patch: the background alone, as xterm erases.
        let attrs = self.screen.attrs.erased();
        match mode {
            0 => self.screen.grid_mut().erase_row_forward(attrs),
            1 => self.screen.grid_mut().erase_row_backward(attrs),
            2 => self.screen.grid_mut().erase_row(attrs),
            _ => unhandled(self),
        }
    }

    // CSI ? K
    pub fn decsel(&mut self, mode: u16, unhandled: impl FnMut(&mut Self)) {
        self.el(mode, unhandled);
    }

    // CSI L
    pub fn il(&mut self, count: u16) {
        self.screen.grid_mut().insert_lines(count);
    }

    // CSI M
    pub fn dl(&mut self, count: u16) {
        self.screen.grid_mut().delete_lines(count);
    }

    // CSI P
    pub fn dch(&mut self, count: u16) {
        self.screen.grid_mut().delete_cells(count);
    }

    // CSI S
    pub fn su(&mut self, count: u16) {
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        self.screen.grid_mut().scroll_up(count, on_row);
    }

    // CSI T
    pub fn sd(&mut self, count: u16) {
        self.screen.grid_mut().scroll_down(count);
    }

    // CSI X
    pub fn ech(&mut self, count: u16) {
        // imux's patch: the background alone, as xterm erases.
        let attrs = self.screen.attrs.erased();
        self.screen.grid_mut().erase_cells(count, attrs);
    }

    // CSI d
    pub fn vpa(&mut self, row: u16) {
        self.screen.grid_mut().row_set(row - 1);
    }

    // CSI h and CSI l (imux's patch): of the ANSI modes, IRM alone.
    pub fn ansi_mode(
        &mut self,
        params: &vte::Params,
        on: bool,
        mut unhandled: impl FnMut(&mut Self),
    ) {
        for param in params {
            match (param, on) {
                ([4], true) => self.screen.set_mode(MODE_INSERT),
                ([4], false) => self.screen.clear_mode(MODE_INSERT),
                _ => unhandled(self),
            }
        }
    }

    // CSI ? h
    pub fn decset(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            let screen = &mut self.screen;
            match param {
                [1] => screen.set_mode(MODE_APPLICATION_CURSOR),
                [6] => screen.grid_mut().set_origin_mode(true),
                // imux's patch: DECAWM. On again, what comes next is
                // written on the last column, no wrap being due.
                [7] => {
                    if screen.mode(MODE_NO_WRAP) {
                        screen.clear_mode(MODE_NO_WRAP);
                        let last = screen.grid().size().cols() - 1;
                        if screen.grid().pos().col > last {
                            screen.grid_mut().col_set(last);
                        }
                    }
                }
                [9] => screen.set_mouse_mode(MouseProtocolMode::Press),
                [25] => screen.clear_mode(MODE_HIDE_CURSOR),
                // imux's patch: 1047 as 47, 1048 as DECSC (as xterm).
                [47 | 1047] => screen.enter_alternate_grid(),
                [1048] => self.decsc(),
                [1000] => {
                    screen.set_mouse_mode(MouseProtocolMode::PressRelease);
                }
                [1002] => {
                    screen.set_mouse_mode(MouseProtocolMode::ButtonMotion);
                }
                [1003] => screen.set_mouse_mode(MouseProtocolMode::AnyMotion),
                [1005] => {
                    screen.set_mouse_encoding(MouseProtocolEncoding::Utf8);
                }
                [1006] => {
                    screen.set_mouse_encoding(MouseProtocolEncoding::Sgr);
                }
                [1049] => {
                    self.decsc();
                    // imux's patch: the cursor stays where it is (as
                    // xterm), not at the cleared screen's top.
                    let pos = self.screen.grid().pos();
                    self.screen.alternate_grid.clear();
                    self.screen.enter_alternate_grid();
                    self.screen.alternate_grid.set_pos(pos);
                }
                [1004] => screen.set_mode(MODE_FOCUS),
                [2004] => screen.set_mode(MODE_BRACKETED_PASTE),
                _ => unhandled(self),
            }
        }
    }

    // CSI ? l
    pub fn decrst(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            let screen = &mut self.screen;
            match param {
                [1] => screen.clear_mode(MODE_APPLICATION_CURSOR),
                [6] => screen.grid_mut().set_origin_mode(false),
                [7] => screen.set_mode(MODE_NO_WRAP),
                [9] => screen.clear_mouse_mode(MouseProtocolMode::Press),
                [25] => screen.set_mode(MODE_HIDE_CURSOR),
                [47] => {
                    screen.exit_alternate_grid();
                }
                // imux's patch: 1047 leaves the alternate screen cleared
                // (as xterm), 1048 is DECRC.
                [1047] => {
                    if screen.mode(MODE_ALTERNATE_SCREEN) {
                        screen
                            .alternate_grid
                            .erase_all(crate::attrs::Attrs::default());
                    }
                    screen.exit_alternate_grid();
                }
                [1048] => self.decrc(),
                [1000] => {
                    screen.clear_mouse_mode(MouseProtocolMode::PressRelease);
                }
                [1002] => {
                    screen.clear_mouse_mode(MouseProtocolMode::ButtonMotion);
                }
                [1003] => {
                    screen.clear_mouse_mode(MouseProtocolMode::AnyMotion);
                }
                [1005] => {
                    screen.clear_mouse_encoding(MouseProtocolEncoding::Utf8);
                }
                [1006] => {
                    screen.clear_mouse_encoding(MouseProtocolEncoding::Sgr);
                }
                [1049] => {
                    screen.exit_alternate_grid();
                    self.decrc();
                }
                [1004] => screen.clear_mode(MODE_FOCUS),
                [2004] => screen.clear_mode(MODE_BRACKETED_PASTE),
                _ => unhandled(self),
            }
        }
    }

    // CSI m
    pub fn sgr(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        // XXX really i want to just be able to pass in a default Params
        // instance with a 0 in it, but vte doesn't allow creating new Params
        // instances
        if params.is_empty() {
            self.screen.attrs = crate::attrs::Attrs::default();
            return;
        }

        let mut iter = params.iter();

        macro_rules! next_param {
            () => {
                match iter.next() {
                    Some(n) => n,
                    _ => return,
                }
            };
        }

        macro_rules! to_u8 {
            ($n:expr) => {
                if let Some(n) = u16_to_u8($n) {
                    n
                } else {
                    return;
                }
            };
        }

        macro_rules! next_param_u8 {
            () => {
                if let &[n] = next_param!() {
                    to_u8!(n)
                } else {
                    return;
                }
            };
        }

        loop {
            let screen = &mut self.screen;
            match next_param!() {
                [0] => screen.attrs = crate::attrs::Attrs::default(),
                [1] => screen.attrs.set_bold(),
                [2] => screen.attrs.set_dim(),
                [3] => screen.attrs.set_italic(true),
                // imux's patch: a style of underline (curly, `4:3`) is one,
                // `4:0` none; 9 and 29 strike out.
                [4 | 21] => screen.attrs.set_underline(true),
                [4, style] => screen.attrs.set_underline(*style != 0),
                [9] => screen.attrs.set_strike(true),
                [29] => screen.attrs.set_strike(false),
                [7] => screen.attrs.set_inverse(true),
                [22] => screen.attrs.set_normal_intensity(),
                [23] => screen.attrs.set_italic(false),
                [24] => screen.attrs.set_underline(false),
                [27] => screen.attrs.set_inverse(false),
                [n] if (30..=37).contains(n) => {
                    screen.attrs.fgcolor = crate::Color::Idx(to_u8!(*n) - 30);
                }
                [38, 2, r, g, b] | [38, 2, _, r, g, b, ..] => {
                    screen.attrs.fgcolor = crate::Color::Rgb(to_u8!(*r), to_u8!(*g), to_u8!(*b));
                }
                [38, 5, i] => {
                    screen.attrs.fgcolor = crate::Color::Idx(to_u8!(*i));
                }
                [38] => match next_param!() {
                    [2] => {
                        let r = next_param_u8!();
                        let g = next_param_u8!();
                        let b = next_param_u8!();
                        screen.attrs.fgcolor = crate::Color::Rgb(r, g, b);
                    }
                    [5] => {
                        screen.attrs.fgcolor = crate::Color::Idx(next_param_u8!());
                    }
                    _ => {
                        unhandled(self);
                        return;
                    }
                },
                [39] => {
                    screen.attrs.fgcolor = crate::Color::Default;
                }
                [n] if (40..=47).contains(n) => {
                    screen.attrs.bgcolor = crate::Color::Idx(to_u8!(*n) - 40);
                }
                [48, 2, r, g, b] | [48, 2, _, r, g, b, ..] => {
                    screen.attrs.bgcolor = crate::Color::Rgb(to_u8!(*r), to_u8!(*g), to_u8!(*b));
                }
                [48, 5, i] => {
                    screen.attrs.bgcolor = crate::Color::Idx(to_u8!(*i));
                }
                [48] => match next_param!() {
                    [2] => {
                        let r = next_param_u8!();
                        let g = next_param_u8!();
                        let b = next_param_u8!();
                        screen.attrs.bgcolor = crate::Color::Rgb(r, g, b);
                    }
                    [5] => {
                        screen.attrs.bgcolor = crate::Color::Idx(next_param_u8!());
                    }
                    _ => {
                        unhandled(self);
                        return;
                    }
                },
                [49] => {
                    screen.attrs.bgcolor = crate::Color::Default;
                }
                // imux's patch: the underline's own colour, not shown: its
                // numbers are passed over, never read as attributes.
                [58] => match next_param!() {
                    [2] => {
                        let _ = (next_param!(), next_param!(), next_param!());
                    }
                    [5] => {
                        let _ = next_param!();
                    }
                    _ => {
                        unhandled(self);
                        return;
                    }
                },
                [58, ..] | [59] => {}
                [n] if (90..=97).contains(n) => {
                    screen.attrs.fgcolor = crate::Color::Idx(to_u8!(*n) - 82);
                }
                [n] if (100..=107).contains(n) => {
                    screen.attrs.bgcolor = crate::Color::Idx(to_u8!(*n) - 92);
                }
                _ => unhandled(self),
            }
        }
    }

    // CSI r
    pub fn decstbm(&mut self, (top, bottom): (u16, u16)) {
        self.screen
            .grid_mut()
            .set_scroll_region(top - 1, bottom - 1);
    }
}

fn u16_to_u8(i: u16) -> Option<u8> {
    if i > u16::from(u8::MAX) {
        None
    } else {
        // safe because we just ensured that the value fits in a u8
        Some(i.try_into().unwrap())
    }
}
