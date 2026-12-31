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

    /// The column of the character after the one at `col` (a wide
    /// character's two halves are one): where `l` goes.
    pub(crate) fn char_after(&self, col: u16) -> u16 {
        let mut next = usize::from(self.char_start(col)) + 1;
        while next < self.width() && self.cell(next).is_empty() {
            next += 1;
        }
        u16::try_from(next).unwrap_or(u16::MAX)
    }

    /// The column of the character before the one at `col`: where `h`
    /// goes.
    pub(crate) fn char_before(&self, col: u16) -> u16 {
        self.char_start(self.char_start(col).saturating_sub(1))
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

    /// The columns the bytes `from` up to `to` (not with) are in: the
    /// first, and how many.
    fn cols_of(&self, from: usize, to: usize) -> (u16, u16) {
        let col = Self::col_of(&self.starts, from);
        let mut end = Self::col_of(&self.starts, to - 1);
        // A wide character's right half (the cell after it) is the
        // match's too.
        if usize::from(i3tui_text::cells::width(self.cell(usize::from(end))).get()) > 1 {
            end += 1;
        }
        (col, end - col + 1)
    }

    /// Where every match of `pattern` starts in the line, and its width
    /// in columns.
    #[cfg(test)]
    pub(crate) fn matches(&self, pattern: &Pattern) -> Vec<(u16, u16)> {
        let marks = marks(std::slice::from_ref(self), pattern);
        marks.iter().map(|mark| (mark.col, mark.width)).collect()
    }
}

/// What of a match is on one row.
struct Mark {
    /// The row, of those looked in.
    row: usize,
    col: u16,
    width: u16,
    /// Whether the match starts here, not on a row above.
    starts: bool,
}

/// Where `pattern` matches in the line `rows` are, wrapped over them: its
/// text without the blanks after its end (`$` is there), or with them
/// where only so it matches (`foo ` typed with its space).
fn marks(rows: &[Line], pattern: &Pattern) -> Vec<Mark> {
    let mut text = String::new();
    let mut begins = Vec::with_capacity(rows.len());
    for row in rows {
        begins.push(text.len());
        text.push_str(&row.text);
    }
    let find = |text: &str| -> Vec<(usize, usize)> {
        let found = pattern.regex.find_iter(text);
        found
            .filter(|found| !found.is_empty())
            .map(|found| (found.start(), found.end()))
            .collect()
    };
    let mut found = find(text.trim_end_matches(' '));
    if found.is_empty() && pattern.text.contains([' ', '\\']) {
        found = find(&text);
    }
    let mut marks = Vec::new();
    for (start, end) in found {
        let mut at = begins.partition_point(|&begin| begin <= start) - 1;
        while at < rows.len() && begins[at] < end {
            let stop = begins.get(at + 1).copied().unwrap_or(text.len()).min(end);
            let from = start.max(begins[at]);
            if from < stop {
                let (col, width) = rows[at].cols_of(from - begins[at], stop - begins[at]);
                marks.push(Mark {
                    row: at,
                    col,
                    width,
                    starts: from == start,
                });
            }
            at += 1;
        }
    }
    marks
}

/// What a search looks for, as nvim's `/`: a regular expression as
/// typed, smart case (a query with a capital matches only that case); a
/// query that is no regular expression (`(`) is the text itself.
#[derive(Debug, Clone)]
pub(crate) struct Pattern {
    text: String,
    regex: regex::Regex,
}

impl Pattern {
    /// The pattern a person typed: none when it is empty.
    pub(crate) fn typed(query: &str) -> Option<Self> {
        Self::made(query, false)
    }

    /// `text` itself, found as it is: its case too.
    #[cfg(test)]
    pub(crate) fn literal(text: &str) -> Option<Self> {
        Self::made(text, true)
    }

    /// A row that is `text` (a line the finder found): from the row's
    /// start, spaces before it aside, in its case; ending where the row
    /// ends when `whole` (the line fits in a row), never `ok` found in
    /// `token`.
    pub(crate) fn row(text: &str, whole: bool) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        let end = if whole { r"\s*$" } else { "" };
        let regex = regex::RegexBuilder::new(&format!(r"^\s*{}{end}", regex::escape(text)))
            .size_limit(1 << 20)
            .build()
            .ok()?;
        Some(Self {
            text: text.to_owned(),
            regex,
        })
    }

    fn made(text: &str, literal: bool) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        // Smart case, as nvim's: a capital typed, never one an escape
        // names (`\S`, `\W`, `\D`, `\B`); text found as it is, its case.
        let fold = !literal && !has_capital(text);
        let build = |source: &str| {
            regex::RegexBuilder::new(source)
                .case_insensitive(fold)
                .size_limit(1 << 20)
                .build()
                .ok()
        };
        let regex =
            if literal { None } else { build(text) }.or_else(|| build(&regex::escape(text)))?;
        Some(Self {
            text: text.to_owned(),
            regex,
        })
    }

    /// What was typed.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Whether `line` holds a match.
    pub(crate) fn finds(&self, line: &str) -> bool {
        self.regex.is_match(line)
    }
}

/// Whether `query` holds a capital letter of its own: the letter after a
/// `\` is an escape's, not one typed.
fn has_capital(query: &str) -> bool {
    let mut chars = query.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c.is_uppercase() {
            return true;
        }
    }
    false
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
        // A wrapped row's cells never written at its end are no text: the
        // room a wide character left going on to the next row, or a screen
        // since wider (a space written there has contents). As `text_of`
        // reads it.
        let end = if wrapped {
            found
                .iter()
                .rposition(|cell| cell.has_contents() || cell.is_wide_continuation())
                .map_or(0, |at| at + 1)
        } else {
            usize::from(cols)
        };
        Line::new(
            (0..usize::from(cols)).map(|col| match found.get(col) {
                Some(cell) if cell.is_wide_continuation() => "",
                Some(cell) if cell.has_contents() => cell.contents(),
                _ if col >= end => "",
                _ => " ",
            }),
            wrapped,
        )
    }

    /// The text from `from` to `to` (either order), both ends in; whole
    /// lines when `lines`.
    pub(crate) fn between(&mut self, from: At, to: At, lines: bool) -> String {
        let (mut start, mut end) = if from <= to { (from, to) } else { (to, from) };
        // Whole lines are logical ones: the rows a wrapped line runs over,
        // all of it, joined as any copy joins them.
        if lines {
            while start.line > self.first() && self.line(start.line - 1).wrapped {
                start.line -= 1;
            }
            while end.line < self.last() && self.line(end.line).wrapped {
                end.line += 1;
            }
        }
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
            let joined = n != end.line && line.wrapped;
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

    /// The rows from `low` to `high` of the line row `n` is of (wrapped,
    /// it runs over several): the first, and each.
    fn whole(&mut self, n: isize, low: isize, high: isize) -> (isize, Vec<Line>) {
        let mut first = n;
        while first > low.max(self.first()) && self.line(first - 1).wrapped {
            first -= 1;
        }
        let mut rows = vec![self.line(first)];
        let mut last = first;
        while last < high.min(self.last()) && rows.last().is_some_and(|row| row.wrapped) {
            last += 1;
            rows.push(self.line(last));
        }
        (first, rows)
    }

    /// What `pattern` matches on the `height` rows from `top`: the row of
    /// them, the column and how many. A line wrapped far past them is
    /// looked in only near them.
    pub(crate) fn matched(
        &mut self,
        pattern: &Pattern,
        top: isize,
        height: u16,
    ) -> Vec<(u16, u16, u16)> {
        const NEAR: isize = 64;
        let end = top + isize::from(height.cast_signed());
        let mut out = Vec::new();
        let mut n = top;
        while n < end {
            let (first, rows) = self.whole(n, top - NEAR, end + NEAR);
            for mark in marks(&rows, pattern) {
                let row = first + mark.row.cast_signed() - top;
                if let Some(row) = u16::try_from(row).ok().filter(|&row| row < height) {
                    out.push((row, mark.col, mark.width));
                }
            }
            n = first + rows.len().cast_signed();
        }
        out
    }

    /// The next match of `pattern` after `from` (before it when
    /// `backward`), wrapping round the ends.
    pub(crate) fn search(&mut self, pattern: &Pattern, from: At, backward: bool) -> Option<At> {
        let span = self.last() - self.first() + 1;
        // The line looked in last: its rows, and the matches in it.
        let mut line = (0..0, Vec::new());
        for step in 0..=span {
            let n = if backward {
                from.line - step
            } else {
                from.line + step
            };
            let n = (n - self.first()).rem_euclid(span) + self.first();
            if !line.0.contains(&n) {
                let (first, rows) = self.whole(n, isize::MIN, isize::MAX);
                let end = first + rows.len().cast_signed();
                line = (first..end, marks(&rows, pattern));
            }
            let row = (n - line.0.start).cast_unsigned();
            let mut found = line
                .1
                .iter()
                .filter(|mark| mark.starts && mark.row == row)
                .map(|mark| mark.col);
            let col = if backward {
                found.rfind(|&col| step > 0 || col < from.col)
            } else {
                found.find(|&col| step > 0 || col > from.col)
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
            // start (end) of the word reached. A wide character's end is
            // its right half.
            if !back {
                here.col = line.char_after(here.col).saturating_sub(1);
            }
            if !step(&mut here, &mut line, self) {
                return here;
            }
            while line.class(here.col) == 0 {
                if !step(&mut here, &mut line, self) {
                    return here;
                }
            }
            let class = line.class(here.col);
            // To the word's end, over the rows its line wrapped to: a row
            // is read only at the edge of the one before.
            loop {
                let next = if back {
                    here.col.checked_sub(1)
                } else {
                    Some(here.col + 1).filter(|&col| col < width(&line))
                };
                if let Some(col) = next {
                    if line.class(col) != class {
                        return here;
                    }
                    here.col = col;
                    continue;
                }
                let row = if back {
                    here.line.checked_sub(1).filter(|&row| row >= self.first())
                } else {
                    Some(here.line + 1).filter(|&row| line.wrapped && row <= self.last())
                };
                let Some(row) = row else { return here };
                let other = self.line(row);
                let col = if back {
                    width(&other).saturating_sub(1)
                } else {
                    0
                };
                if back && !other.wrapped || width(&other) == 0 || other.class(col) != class {
                    return here;
                }
                here = At { line: row, col };
                line = other;
            }
        }
        // Forward: past this word, then past the blanks after it.
        let class = line.class(here.col);
        while class != 0 && line.class(here.col) == class {
            let (was, wrapped) = (here.line, line.wrapped);
            if !step(&mut here, &mut line, self) {
                return here;
            }
            if here.line != was && !wrapped {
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

    #[test]
    fn a_line_the_finder_found_is_found_as_that_line_not_inside_another() {
        let Some(ok) = Pattern::row("ok", true) else {
            panic!("a pattern");
        };
        for other in ["OK token", "token", "booking", "ok then"] {
            assert!(!ok.finds(other), "{other}");
        }
        assert!(ok.finds("ok") && ok.finds("  ok  "));
        // Cut at the row's end: what follows on the next row is the line's.
        assert!(Pattern::row("ok", false).is_some_and(|head| head.finds("ok then")));
    }

    #[test]
    fn smart_case_is_folded_past_an_escape_s_capital() {
        let Some(escaped) = Pattern::typed(r"err\S+") else {
            panic!("a pattern");
        };
        assert!(escaped.finds("ERROR: x"), "no capital typed: case folded");
        assert!(Pattern::typed("Err").is_some_and(|typed| !typed.finds("err")));
    }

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
        // `e`, on it already: on to the next word's end, never held there.
        assert_eq!(lines.word(start, false, true), At { line: 0, col: 4 });
    }

    #[test]
    fn a_search_is_a_regular_expression_smart_case_else_the_text() {
        let typed = |text: &str| Pattern::typed(text).unwrap_or_else(|| panic!("{text}"));
        // K (Kelvin) folds to k: each match at its own columns.
        let line = Line::new(["\u{212a}", "a", "b", " ", "A", "B", "1", "2"], false);
        assert_eq!(line.matches(&typed("ab")), [(1, 2), (4, 2)]);
        assert_eq!(line.matches(&typed("k")), [(0, 1)]);
        assert_eq!(line.matches(&typed("AB")), [(4, 2)], "a capital: its case");
        assert_eq!(line.matches(&typed("[0-9]+")), [(6, 2)], "a regex");
        assert_eq!(
            line.matches(&typed("^")),
            [],
            "an empty match marks nothing"
        );
        // No regex: the text itself.
        let line = Line::new(["f", "(", "x"], false);
        assert_eq!(line.matches(&typed("f(")), [(0, 2)]);
        // The finder's line is found as it is, `.` and all.
        let line = Line::new(["a", "b", "c", "."], false);
        assert_eq!(
            line.matches(&Pattern::literal(".").unwrap_or_else(|| panic!("."))),
            [(3, 1)]
        );
        assert!(Pattern::typed("").is_none());
    }

    #[test]
    fn a_match_ending_in_a_wide_character_takes_both_its_columns() {
        let line = Line::new(["😀", "", "a", "中", "", "b"], false);
        let typed = |text: &str| Pattern::typed(text).unwrap_or_else(|| panic!("{text}"));
        assert_eq!(line.matches(&typed("😀")), [(0, 2)]);
        assert_eq!(line.matches(&typed("a中")), [(2, 3)]);
        assert_eq!(line.matches(&typed("b")), [(5, 1)], "a narrow one, one");
    }

    #[test]
    fn a_search_finds_the_next_match_and_wraps_round() {
        let mut parser = parser(3, 20, "an apple\r\nno fruit\r\nApple pie");
        let mut lines = Lines::new(&mut parser);
        let from = At { line: 0, col: 0 };
        let typed = |text: &str| Pattern::typed(text).unwrap_or_else(|| panic!("{text}"));
        let apple = typed("apple");
        assert_eq!(
            lines.search(&apple, from, false),
            Some(At { line: 0, col: 3 })
        );
        let at = At { line: 0, col: 3 };
        assert_eq!(
            lines.search(&apple, at, false),
            Some(At { line: 2, col: 0 })
        );
        // Past the end it comes round to the top.
        assert_eq!(
            lines.search(&apple, At { line: 2, col: 0 }, false),
            Some(at)
        );
        assert_eq!(lines.search(&apple, at, true), Some(At { line: 2, col: 0 }));
        // A capital matches only its case.
        assert_eq!(
            lines.search(&typed("Apple"), from, false),
            Some(At { line: 2, col: 0 })
        );
        assert_eq!(lines.search(&typed("pear"), from, false), None);
    }

    #[test]
    fn a_search_ends_where_the_line_does_and_goes_over_its_wraps() {
        let mut parser = parser(4, 8, "error on\r\nerror one\r\n17");
        let mut lines = Lines::new(&mut parser);
        let typed = |text: &str| Pattern::typed(text).unwrap_or_else(|| panic!("{text}"));
        let from = At { line: 0, col: 0 };
        let found = |lines: &mut Lines<'_, _>, text: &str| lines.search(&typed(text), from, false);
        assert_eq!(found(&mut lines, "one"), Some(At { line: 1, col: 6 }));
        assert_eq!(found(&mut lines, "one$"), Some(At { line: 1, col: 6 }));
        assert_eq!(found(&mut lines, "^17$"), Some(At { line: 3, col: 0 }));
        assert_eq!(found(&mut lines, "17 "), Some(At { line: 3, col: 0 }));
        assert_eq!(found(&mut lines, "^e$"), None, "no line begins at a wrap");
        // Both its rows marked, or the one shown.
        let one = typed("one");
        assert_eq!(lines.matched(&one, 0, 4), [(1, 6, 2), (2, 0, 1)]);
        assert_eq!(lines.matched(&one, 2, 2), [(0, 0, 1)]);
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
    fn a_word_goes_on_where_its_line_wrapped() {
        let mut parser = parser(5, 5, "a 0123456789 b\r\nccccc\r\nd");
        let mut lines = Lines::new(&mut parser);
        let at = |line, col| At { line, col };
        assert_eq!(lines.word(at(0, 0), false, false), at(0, 2));
        assert_eq!(lines.word(at(0, 2), false, false), at(2, 3), "past it all");
        assert_eq!(lines.word(at(0, 2), false, true), at(2, 1), "its end");
        assert_eq!(lines.word(at(2, 3), true, false), at(0, 2), "its start");
        // A row ended, not wrapped, ends its word though the next begins
        // with another.
        assert_eq!(lines.word(at(3, 0), false, false), at(4, 0));
        assert_eq!(lines.word(at(4, 0), true, false), at(3, 0));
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
    fn whole_lines_are_logical_lines_however_they_wrap() {
        // A line-wise copy split a wrapped line and lost its space.
        let mut parser = parser(3, 5, "abcd efgh\r\nij");
        let mut lines = Lines::new(&mut parser);
        let row = |line| At { line, col: 0 };
        assert_eq!(lines.between(row(0), row(1), true), "abcd efgh\n");
        // From its second row alone: the line whole.
        assert_eq!(lines.between(row(1), row(1), true), "abcd efgh\n");
        assert_eq!(lines.between(row(1), row(2), true), "abcd efgh\nij\n");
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

    #[test]
    fn a_wide_character_wrapped_early_leaves_no_space_in_a_copy() {
        let mut wide = parser(3, 10, "123456789漢字x");
        let mut lines = Lines::new(&mut wide);
        assert_eq!(
            lines.between(At { line: 0, col: 0 }, At { line: 1, col: 9 }, false),
            "123456789漢字x"
        );
        assert_eq!(
            lines.between(At { line: 0, col: 0 }, At { line: 0, col: 0 }, true),
            "123456789漢字x\n"
        );
    }
}
