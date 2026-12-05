//! Copy mode's reading of a screen: its lines by number, searches through
//! them, word motions, and the text between two places.
//!
//! A line is numbered from the top of the live screen: 0 is its first
//! row, -1 the last line that scrolled off, `-len` the oldest kept.

use std::ops::RangeInclusive;

/// A row's text as its line has it: whole where the line wraps on to
/// the next row (`wrapped`), its trailing blanks taken off where the
/// line ends. The one rule every copy of the screen's text keeps.
pub(crate) fn row_end(text: &str, wrapped: bool) -> &str {
    if wrapped { text } else { text.trim_end() }
}
/// A place in the screen and its scrollback: a line and a column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct At {
    /// The line: 0 the live screen's first row, below 0 the scrollback.
    pub(crate) line: isize,
    /// The column.
    pub(crate) col: u16,
}

/// One line as copy mode reads it: its text in one string and where
/// each column starts in it, not a string a column.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Line {
    /// The columns' text, end to end: a space where nothing is, nothing
    /// where a wide character on the left covers a column.
    text: String,
    /// The byte each column starts at.
    starts: Vec<usize>,
    /// Whether the line runs on into the next (it wrapped, not ended).
    pub(crate) wrapped: bool,
}

impl Line {
    /// A line of `cells`, each column's text in turn.
    pub(crate) fn new<'a>(cells: impl IntoIterator<Item = &'a str>, wrapped: bool) -> Self {
        let mut line = Self {
            wrapped,
            ..Self::default()
        };
        for cell in cells {
            line.starts.push(line.text.len());
            line.text.push_str(cell);
        }
        line
    }

    /// The line as text, with the byte each column starts at.
    pub(crate) fn text(&self) -> (&str, &[usize]) {
        (&self.text, &self.starts)
    }

    /// How many columns it has.
    pub(crate) fn width(&self) -> usize {
        self.starts.len()
    }

    /// Column `col`'s text: a space past the end.
    fn cell(&self, col: usize) -> &str {
        let Some(&start) = self.starts.get(col) else {
            return " ";
        };
        let end = self.starts.get(col + 1).copied().unwrap_or(self.text.len());
        &self.text[start..end]
    }

    /// The columns' texts, in turn.
    fn cells(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator {
        (0..self.width()).map(|col| self.cell(col))
    }

    /// The column a byte of [`Line::text`] is in.
    fn col_of(starts: &[usize], byte: usize) -> u16 {
        let col = starts
            .partition_point(|&start| start <= byte)
            .saturating_sub(1);
        u16::try_from(col).unwrap_or(u16::MAX)
    }

    /// The text of columns `cols`, its trailing blanks taken off.
    pub(crate) fn slice(&self, cols: RangeInclusive<u16>) -> String {
        self.slice_raw(cols).trim_end().to_owned()
    }

    /// The text of columns `cols`, as it is.
    fn slice_raw(&self, cols: RangeInclusive<u16>) -> &str {
        let (start, end) = (usize::from(*cols.start()), usize::from(*cols.end()));
        let width = self.width();
        if start >= width {
            return "";
        }
        let from = self.starts[start];
        let to = self.starts.get(end + 1).copied().unwrap_or(self.text.len());
        &self.text[from..to.max(from)]
    }

    /// The last column with something in it.
    pub(crate) fn last_col(&self) -> u16 {
        let last = self.cells().rposition(|cell| !cell.trim().is_empty());
        u16::try_from(last.unwrap_or(0)).unwrap_or(u16::MAX)
    }

    /// The first column with something in it.
    pub(crate) fn first_col(&self) -> u16 {
        let first = self.cells().position(|cell| !cell.trim().is_empty());
        u16::try_from(first.unwrap_or(0)).unwrap_or(u16::MAX)
    }

    /// The first column of the character at `col`: `col`, or the one a
    /// wide character on its left starts at (its right half is that
    /// character). Every place copy mode moves to is put here.
    pub(crate) fn char_start(&self, col: u16) -> u16 {
        let mut col = usize::from(col);
        while col > 0 && self.cell(col).is_empty() {
            col -= 1;
        }
        u16::try_from(col).unwrap_or(u16::MAX)
    }

    /// What kind of character is at `col`: 0 a blank, 1 a word's, 2 any
    /// other.
    fn class(&self, col: u16) -> u8 {
        // A wide character's right half is that character.
        match self.cell(usize::from(self.char_start(col))).chars().next() {
            None => 1,
            Some(c) if c.is_whitespace() => 0,
            Some(c) if c.is_alphanumeric() || c == '_' => 1,
            Some(_) => 2,
        }
    }

    /// Where every match of `query` starts in the line, and its width
    /// in columns; `fold` matches it in any case.
    pub(crate) fn matches(&self, query: &str, fold: bool) -> Vec<(u16, u16)> {
        if query.is_empty() {
            return Vec::new();
        }
        let (text, starts) = self.text();
        let at = |byte: usize, len: usize| {
            let col = Self::col_of(starts, byte);
            let mut end = Self::col_of(starts, byte + len.saturating_sub(1));
            // A wide character's right half (the cell after it) is the
            // match's too.
            if ctm::text::width(self.cell(usize::from(end))) > 1 {
                end += 1;
            }
            (col, end - col + 1)
        };
        if !fold {
            return text
                .match_indices(query)
                .map(|(byte, found)| at(byte, found.len()))
                .collect();
        }
        // Folded a character at a time, each folded byte knowing the
        // character it came from: a letter folding to more or fewer bytes
        // moves no match.
        let (lower, origin) = folded(text);
        let (query, _) = folded(query);
        lower
            .match_indices(query.as_str())
            .map(|(byte, found)| {
                let start = origin[byte];
                let last = origin[byte + found.len() - 1];
                at(start, last - start + 1)
            })
            .collect()
    }
}

/// `text` in lower case, a character at a time, and for each of its
/// bytes the byte of `text` where the character it came from starts.
fn folded(text: &str) -> (String, Vec<usize>) {
    let mut lower = String::with_capacity(text.len());
    let mut origin = Vec::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        let before = lower.len();
        lower.extend(c.to_lowercase());
        origin.resize(origin.len() + lower.len() - before, at);
    }
    (lower, origin)
}

/// Reads the lines of `parser`'s screen and scrollback, leaving its view
/// where it was.
pub(crate) struct Lines<'a, C: vt100::Callbacks> {
    parser: &'a mut vt100::Parser<C>,
    offset: usize,
}

impl<'a, C: vt100::Callbacks> Lines<'a, C> {
    pub(crate) fn new(parser: &'a mut vt100::Parser<C>) -> Self {
        let offset = parser.screen().scrollback();
        Self { parser, offset }
    }

    /// The screen's height.
    pub(crate) fn rows(&self) -> isize {
        isize::from(self.parser.screen().size().0.get().cast_signed())
    }

    /// The lines kept above the screen.
    pub(crate) fn kept(&self) -> isize {
        isize::try_from(self.parser.screen().scrollback_len()).unwrap_or(isize::MAX)
    }

    /// The first line there is.
    pub(crate) fn first(&self) -> isize {
        -self.kept()
    }

    /// The last line there is.
    pub(crate) fn last(&self) -> isize {
        self.rows() - 1
    }

    /// Line `line`, empty when there is none.
    pub(crate) fn line(&mut self, line: isize) -> Line {
        if line < self.first() || line > self.last() {
            return Line::default();
        }
        // A view far enough back that the line shows, then its row.
        let back = usize::try_from(-line).unwrap_or(0);
        self.parser.screen_mut().set_scrollback(back);
        let row = u16::try_from(line + isize::try_from(back).unwrap_or(0)).unwrap_or(0);
        let screen = self.parser.screen();
        let cols = screen.size().1.get();
        // The row found once, not again for each of its cells.
        let found = screen
            .visible_cells()
            .nth(usize::from(row))
            .unwrap_or_default();
        let wrapped = screen.row_wrapped(row);
        Line::new(
            (0..usize::from(cols)).map(|col| match found.get(col) {
                Some(cell) if cell.is_wide_continuation() => "",
                Some(cell) if cell.has_contents() => cell.contents(),
                _ => " ",
            }),
            wrapped,
        )
    }

    /// The text from `from` to `to` (either order), both ends in; whole
    /// lines when `lines`.
    pub(crate) fn between(&mut self, from: At, to: At, lines: bool) -> String {
        let (start, end) = if from <= to { (from, to) } else { (to, from) };
        let mut text = String::new();
        for n in start.line..=end.line {
            let line = self.line(n);
            let first = if lines || n != start.line {
                0
            } else {
                start.col
            };
            let last = if lines || n != end.line {
                u16::MAX
            } else {
                end.col
            };
            // A row's blanks are its line's only where it wraps on:
            // taken off at a line's end, or the selection's.
            let joined = n != end.line && !lines && line.wrapped;
            text.push_str(row_end(line.slice_raw(first..=last), joined));
            if n != end.line && !joined {
                text.push('\n');
            }
        }
        if lines {
            text.push('\n');
        }
        text
    }

    /// The next match of `query` after `from` (before it when
    /// `backward`), wrapping round the ends; smart case: a query with a
    /// capital matches only that case.
    pub(crate) fn search(&mut self, query: &str, from: At, backward: bool) -> Option<At> {
        let fold = !query.chars().any(char::is_uppercase);
        let span = self.last() - self.first() + 1;
        for step in 0..=span {
            let n = if backward {
                from.line - step
            } else {
                from.line + step
            };
            let n = (n - self.first()).rem_euclid(span) + self.first();
            let found = self.line(n).matches(query, fold);
            let col = if backward {
                found
                    .iter()
                    .rev()
                    .map(|&(col, _)| col)
                    .find(|&col| step > 0 || col < from.col)
            } else {
                found
                    .iter()
                    .map(|&(col, _)| col)
                    .find(|&col| step > 0 || col > from.col)
            };
            if let Some(col) = col {
                return Some(At { line: n, col });
            }
            // Back where it began: the matches before `from` on its line.
            if step == span {
                break;
            }
        }
        None
    }

    /// Where the next word starts after `at` (`end`: where the word at or
    /// after it ends), or the previous one starts when `back`.
    pub(crate) fn word(&mut self, at: At, back: bool, end: bool) -> At {
        let mut line = self.line(at.line);
        let mut here = at;
        let width = |line: &Line| u16::try_from(line.width()).unwrap_or(0);
        // One column on, onto the next line at the end of this one.
        let step = |here: &mut At, line: &mut Line, this: &mut Self| -> bool {
            if back {
                if here.col > 0 {
                    here.col -= 1;
                } else if here.line > this.first() {
                    here.line -= 1;
                    *line = this.line(here.line);
                    here.col = width(line).saturating_sub(1);
                } else {
                    return false;
                }
            } else if here.col + 1 < width(line) {
                here.col += 1;
            } else if here.line < this.last() {
                here.line += 1;
                *line = this.line(here.line);
                here.col = 0;
            } else {
                return false;
            }
            true
        };
        if back || end {
            // Off the start (end) of this word, over blanks, then to the
            // start (end) of the word reached.
            if !step(&mut here, &mut line, self) {
                return here;
            }
            while line.class(here.col) == 0 {
                if !step(&mut here, &mut line, self) {
                    return here;
                }
            }
            let class = line.class(here.col);
            // To the word's end on this line: no line is read, or
            // copied, to look one column on.
            loop {
                let next = if back {
                    here.col.checked_sub(1)
                } else {
                    Some(here.col + 1).filter(|&col| col < width(&line))
                };
                match next {
                    Some(col) if line.class(col) == class => here.col = col,
                    _ => return here,
                }
            }
        }
        // Forward: past this word, then past the blanks after it.
        let class = line.class(here.col);
        while class != 0 && line.class(here.col) == class {
            let was = here.line;
            if !step(&mut here, &mut line, self) {
                return here;
            }
            if here.line != was {
                break;
            }
        }
        while line.class(here.col) == 0 {
            if !step(&mut here, &mut line, self) {
                return here;
            }
        }
        here
    }
}

impl<C: vt100::Callbacks> Drop for Lines<'_, C> {
    fn drop(&mut self) {
        self.parser.screen_mut().set_scrollback(self.offset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser(rows: u16, cols: u16, text: &str) -> vt100::Parser {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut parser = vt100::Parser::new(size(rows), size(cols), 100);
        parser.process(text.as_bytes());
        parser
    }

    #[test]
    fn lines_are_numbered_from_the_screen_up_into_the_scrollback() {
        let mut parser = parser(2, 10, "one\r\ntwo\r\nthree\r\nfour");
        let mut lines = Lines::new(&mut parser);
        assert_eq!((lines.first(), lines.last()), (-2, 1));
        assert_eq!(lines.line(-2).slice(0..=9), "one");
        assert_eq!(lines.line(1).slice(0..=9), "four");
        assert_eq!(
            lines.between(At { line: -1, col: 1 }, At { line: 0, col: 2 }, false),
            "wo\nthr"
        );
        assert_eq!(
            lines.between(At { line: 0, col: 3 }, At { line: -2, col: 0 }, true),
            "one\ntwo\nthree\n"
        );
    }

    #[test]
    fn a_word_motion_steps_over_a_wide_character_whole() {
        let mut parser = parser(2, 20, "\u{1F600} hi");
        let mut lines = Lines::new(&mut parser);
        let start = At { line: 0, col: 0 };
        assert_eq!(lines.word(start, false, false), At { line: 0, col: 3 });
        assert_eq!(
            lines.word(At { line: 0, col: 3 }, true, false),
            start,
            "back to the character, not its right half"
        );
    }

    #[test]
    fn a_folded_match_is_where_it_lies_however_letters_fold() {
        // İ lowers to two characters (3 bytes from 2), K (Kelvin) to one
        // byte from 3: the line's length is near the same, its letters
        // moved; each match is still at its own columns.
        let line = Line::new(["İ", "K", "a", "b", " ", "A", "B"], false);
        assert_eq!(line.matches("ab", true), [(2, 2), (5, 2)]);
        assert_eq!(line.matches("k", true), [(1, 1)]);
        assert_eq!(line.matches("i̇k", true), [(0, 2)]);
        assert_eq!(line.matches("ab", false), [(2, 2)]);
    }

    #[test]
    fn a_match_ending_in_a_wide_character_takes_both_its_columns() {
        let line = Line::new(["😀", "", "a", "中", "", "b"], false);
        assert_eq!(line.matches("😀", false), [(0, 2)]);
        assert_eq!(line.matches("a中", false), [(2, 3)]);
        assert_eq!(line.matches("b", false), [(5, 1)], "a narrow one, one");
    }

    #[test]
    fn a_search_finds_the_next_match_and_wraps_round() {
        let mut parser = parser(3, 20, "an apple\r\nno fruit\r\nApple pie");
        let mut lines = Lines::new(&mut parser);
        let from = At { line: 0, col: 0 };
        assert_eq!(
            lines.search("apple", from, false),
            Some(At { line: 0, col: 3 })
        );
        let at = At { line: 0, col: 3 };
        assert_eq!(
            lines.search("apple", at, false),
            Some(At { line: 2, col: 0 })
        );
        // Past the end it comes round to the top.
        assert_eq!(
            lines.search("apple", At { line: 2, col: 0 }, false),
            Some(at)
        );
        assert_eq!(
            lines.search("apple", at, true),
            Some(At { line: 2, col: 0 })
        );
        // A capital matches only its case.
        assert_eq!(
            lines.search("Apple", from, false),
            Some(At { line: 2, col: 0 })
        );
        assert_eq!(lines.search("pear", from, false), None);
    }

    #[test]
    fn word_motions_go_by_words_and_punctuation() {
        let mut parser = parser(2, 20, "foo.bar baz\r\nqux");
        let mut lines = Lines::new(&mut parser);
        let at = |col| At { line: 0, col };
        assert_eq!(lines.word(at(0), false, false), at(3));
        assert_eq!(lines.word(at(3), false, false), at(4));
        assert_eq!(lines.word(at(4), false, false), at(8));
        assert_eq!(lines.word(at(8), false, false), At { line: 1, col: 0 });
        assert_eq!(lines.word(at(8), true, false), at(4));
        assert_eq!(lines.word(at(0), false, true), at(2));
        assert_eq!(lines.word(at(4), false, true), at(6));
    }

    #[test]
    fn a_wrapped_line_copies_as_one() {
        let mut parser = parser(3, 5, "abcdefgh\r\nij");
        let mut lines = Lines::new(&mut parser);
        assert_eq!(
            lines.between(At { line: 0, col: 0 }, At { line: 2, col: 4 }, false),
            "abcdefgh\nij"
        );
    }

    #[test]
    fn no_place_is_a_wide_characters_right_half() {
        let line = Line::new(["a", "😀", "", "b"], false);
        assert_eq!(line.char_start(2), 1, "its right half is the character");
        assert_eq!(line.char_start(1), 1);
        assert_eq!(line.char_start(3), 3);
    }

    #[test]
    fn a_row_wrapped_after_a_space_keeps_it() {
        // The space is the line's, not the row's end.
        let mut spaced = parser(3, 5, "abcd efg");
        let mut lines = Lines::new(&mut spaced);
        assert_eq!(
            lines.between(At { line: 0, col: 0 }, At { line: 1, col: 4 }, false),
            "abcd efg"
        );
    }
}
