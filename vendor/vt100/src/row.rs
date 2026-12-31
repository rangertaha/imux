use crate::term::BufWrite as _;
use alloc::{boxed::Box, string::String, vec::Vec};

#[derive(Clone, Debug)]
pub struct Row {
    cells: Vec<crate::Cell>,
    wrapped: bool,
    /// Every cell from here on is blank (`Cell::new()`): what a reset has
    /// to clear, so that scrolling a short line clears its few cells, not
    /// the row's whole width (imux's patch).
    used: usize,
    /// It wrapped on a screen as wide as this, its cells used then so many
    /// (imux's patch): it still goes on into the next while no more are.
    went_on: Option<WentOn>,
    /// What a narrower screen hides of it, until it is written to (imux's
    /// patch).
    cut: Option<Box<Cut>>,
}

/// Where a row wrapped (imux's patch).
#[derive(Clone, Copy, Debug)]
struct WentOn {
    used: usize,
    cols: u16,
}

/// The end of a row a narrower screen hides: its cells from column `from`
/// on, and where it wrapped if it did (imux's patch).
#[derive(Clone, Debug)]
struct Cut {
    from: usize,
    cells: Vec<crate::Cell>,
    went_on: Option<WentOn>,
    /// The cursor's column and the saved one's, when hidden too.
    cursors: [Option<u16>; 2],
}

impl Row {
    pub fn new(cols: u16) -> Self {
        Self {
            cells: vec![crate::Cell::new(); usize::from(cols)],
            wrapped: false,
            used: 0,
            went_on: None,
            cut: None,
        }
    }

    fn cols(&self) -> u16 {
        self.cells
            .len()
            .try_into()
            // we limit the number of cols to a u16 (see Size)
            .unwrap()
    }

    pub fn clear(&mut self, attrs: crate::attrs::Attrs) {
        self.cut = None;
        for cell in &mut self.cells {
            cell.clear(attrs);
        }
        self.used = self.cells.len();
        self.wrap(false);
    }

    pub fn reset(&mut self) {
        self.cut = None;
        let used = self.used.min(self.cells.len());
        self.cells[..used].fill(crate::Cell::new());
        self.used = 0;
        self.wrap(false);
    }

    fn cells(&self) -> impl Iterator<Item = &crate::Cell> {
        self.cells.iter()
    }

    /// Its cells, left to right, as a slice (imux's patch).
    pub fn cell_slice(&self) -> &[crate::Cell] {
        &self.cells
    }

    pub fn get(&self, col: u16) -> Option<&crate::Cell> {
        self.cells.get(usize::from(col))
    }

    pub fn get_mut(&mut self, col: u16) -> Option<&mut crate::Cell> {
        let col = usize::from(col);
        if col < self.cells.len() {
            self.used = self.used.max(col + 1);
            self.cut = None;
        }
        self.cells.get_mut(col)
    }

    /// Writes `b`, a printable ASCII character, at `col` when nothing about
    /// wide characters is in the way (the cell and the one before it are
    /// neither wide nor half of one): whether it was written. imux's
    /// patch: the common character in one row lookup.
    pub fn set_ascii(&mut self, col: u16, b: u8, attrs: crate::attrs::Attrs) -> bool {
        let col = usize::from(col);
        let Some(cell) = self.cells.get(col) else {
            return false;
        };
        if cell.is_wide() || cell.is_wide_continuation() {
            return false;
        }
        if col > 0 && self.cells[col - 1].is_wide() {
            return false;
        }
        self.used = self.used.max(col + 1);
        if self.cut.is_some() {
            self.cut = None;
        }
        self.cells[col].set_ascii(b, attrs);
        true
    }

    /// Inserts empty cells without changing the size of the row.
    ///
    /// Cells at the end are dropped.
    pub fn insert(&mut self, i: u16, count: u16, blank: crate::attrs::Attrs) {
        self.cut = None;
        let count = usize::from(count).min(self.cells.len() - usize::from(i));
        if count == 0 {
            // Always "truncate", even when `count` is 0. However, because we
            // didn't actually insert any cells, we don't need to follow the
            // whole truncation procedure in `Self::set_truncated`; we can just
            // clear the `wrapped` flag.
            self.wrap(false);
            return;
        }

        let is_wide_continuation = self.get_mut(i).is_some_and(|cell| {
            let is_wc = cell.is_wide_continuation();
            if is_wc {
                cell.set_wide_continuation(false);
            }
            is_wc
        });

        // What was written moves right by `count`.
        self.used = (self.used + count).min(self.cells.len());
        let slice = &mut self.cells[usize::from(i)..];
        slice.rotate_right(count);
        slice[..count].fill(Self::blank_cell(blank));
        if is_wide_continuation {
            self.get_mut(i).unwrap().set_wide_continuation(true);
        }
        self.set_truncated();
    }

    /// Removes cells without changing the size of the row.
    ///
    /// Empty cells are added to the end.
    pub fn remove(&mut self, range: core::ops::Range<u16>, blank: crate::attrs::Attrs) {
        self.cut = None;
        self.wrap(false);
        if range.start >= range.end {
            return;
        }

        self.clear_wide(range.start);
        let last = range.end - 1;
        if last != range.start {
            self.clear_wide(last);
        }

        let count = usize::from(range.end - range.start);
        let slice = &mut self.cells[usize::from(range.start)..];
        slice[..count].fill(Self::blank_cell(blank));
        slice.rotate_left(count);
        if blank != crate::attrs::Attrs::default() {
            // The blanks at its end are cells now (imux's patch).
            self.used = self.cells.len();
        }
    }

    /// A cell blanked with `attrs` (imux's patch).
    fn blank_cell(attrs: crate::attrs::Attrs) -> crate::Cell {
        let mut cell = crate::Cell::new();
        cell.clear(attrs);
        cell
    }

    pub fn erase(&mut self, i: u16, attrs: crate::attrs::Attrs) {
        self.cut = None;
        let wide = self.cells[usize::from(i)].is_wide();
        self.clear_wide(i);
        if usize::from(i) + if wide { 2 } else { 1 } >= self.used {
            self.went_on = None;
        }
        self.used = self.used.max(usize::from(i) + 1);
        self.cells[usize::from(i)].clear(attrs);
        // `wide` is captured pre-erase on purpose: a 2-wide char occupies the
        // logical last column at cols() - 2. saturating_sub guards the
        // degenerate case of an orphaned wide cell in a one-column row, where
        // cols() - 2 would underflow.
        if i == self.cols().saturating_sub(if wide { 2 } else { 1 }) {
            self.wrap(false);
        }
    }

    pub fn truncate(&mut self, len: u16) {
        self.cells.truncate(usize::from(len));
        self.used = self.used.min(self.cells.len());
        self.set_truncated();
    }

    fn set_truncated(&mut self) {
        self.wrap(false);
        if let Some(last_cell) = self.cells.last_mut() {
            if last_cell.is_wide() {
                last_cell.clear(*last_cell.attrs());
            }
        }
    }

    fn grow_unchecked(&mut self, len: u16, cell: crate::Cell) {
        debug_assert!(self.cells.len() < usize::from(len));
        // Wider, it still goes on into the next (imux's patch).
        self.went_on = self.joined();
        self.wrapped = false;
        if cell != crate::Cell::new() {
            self.used = usize::from(len);
        }
        self.cells.resize(len.into(), cell);
    }

    /// Like [`Self::resize`], but never decreases the size of the row.
    pub fn grow(&mut self, len: u16, cell: crate::Cell) {
        if self.cells.len() < usize::from(len) {
            self.grow_unchecked(len, cell);
        }
    }

    pub fn resize(&mut self, len: u16, cell: crate::Cell) {
        match usize::from(len).cmp(&self.cells.len()) {
            core::cmp::Ordering::Equal => {}
            core::cmp::Ordering::Less => {
                self.truncate(len);
            }
            core::cmp::Ordering::Greater => {
                self.grow_unchecked(len, cell);
            }
        }
    }

    /// [`Self::resize`] to `len`, what a narrower screen hides kept for a
    /// wider one (imux's patch).
    ///
    /// `cursors`: the columns of the cursor and of the saved one, each
    /// when it is on this row, moved to where it is now, back past an edge
    /// that hid it.
    pub fn resize_kept(&mut self, len: u16, mut cursors: [Option<&mut u16>; 2]) {
        if let Some(cut) = &self.cut {
            let edge = self.cols();
            for (col, hidden) in cursors.iter_mut().zip(cut.cursors) {
                if let (Some(col), Some(hidden)) = (col.as_deref_mut(), hidden) {
                    if *col + 1 >= edge {
                        *col = hidden;
                    }
                }
            }
        }
        self.whole();
        let went_on = self.joined();
        let width = usize::from(len);
        let hides = self.used > width;
        let hidden = cursors.map(|col| {
            let col = col.filter(|col| **col >= len)?;
            if *col == len && self.used == width {
                // After a line that now just fills the row: about to wrap.
                return None;
            }
            let was = *col;
            *col = len.saturating_sub(1);
            Some(was)
        });
        let cut = (width > 0 && (hides || hidden != [None, None])).then(|| {
            // A wide character the edge splits goes whole.
            let from = if hides {
                width - usize::from(self.cells[width - 1].is_wide())
            } else {
                self.used
            };
            Box::new(Cut {
                from,
                cells: self.cells[from..self.used].to_vec(),
                went_on,
                cursors: hidden,
            })
        });
        self.resize(len, crate::Cell::new());
        // As wide again as where it wrapped, it wraps; else it goes on into
        // the next all the same. It can have ended a cell short, its next
        // character wide.
        let went_on = went_on.filter(|_| !hides);
        self.wrapped = went_on.is_some_and(|at| at.cols == len);
        self.went_on = went_on.filter(|at| at.cols != len);
        self.cut = cut;
    }

    /// Puts back what a narrower screen hid of it (imux's patch).
    pub fn whole(&mut self) {
        if let Some(cut) = self.cut.take() {
            self.cells.truncate(cut.from);
            self.cells.extend(cut.cells);
            self.used = self.cells.len();
            self.wrapped = false;
            self.went_on = cut.went_on;
        }
    }

    /// Its text and whether it wraps, what a narrower screen hides of it
    /// with them (imux's patch): the first `width` columns.
    pub fn whole_text(&self, width: u16) -> (String, bool) {
        let mut contents = String::new();
        if self.cut.is_none() {
            self.write_contents(&mut contents, 0, width, false);
            return (contents, self.joined().is_some());
        }
        let mut row = self.clone();
        row.whole();
        row.write_contents(&mut contents, 0, width, false);
        (contents, row.joined().is_some())
    }

    pub fn wrap(&mut self, wrap: bool) {
        self.wrapped = wrap;
        self.went_on = None;
        // Hiding only a cursor, it is all here: it goes on as it does now.
        let went_on = self.joined();
        if let Some(cut) = self.cut.as_mut().filter(|cut| cut.cells.is_empty()) {
            cut.went_on = went_on;
        }
    }

    /// Where it went on into the next row, if it did and does: at the edge
    /// now, or at one of a screen of another width (imux's patch).
    fn joined(&self) -> Option<WentOn> {
        if self.wrapped {
            return Some(WentOn {
                used: self.used,
                cols: self.cols(),
            });
        }
        self.went_on.filter(|at| at.used == self.used)
    }

    /// Whether its first `cols` columns are all of its text, and it goes on
    /// into the next (imux's patch).
    pub fn joins(&self, cols: u16) -> bool {
        self.joined().is_some_and(|at| at.used <= usize::from(cols))
    }

    pub fn wrapped(&self) -> bool {
        self.wrapped
    }

    pub fn clear_wide(&mut self, col: u16) {
        let col_idx = usize::from(col);
        let cell = &self.cells[col_idx];
        let other = if cell.is_wide() {
            let next = col_idx + 1;
            if next >= self.cells.len() {
                // Wide char at the last column with no continuation
                // (e.g. a shrinking resize that split the pair).
                // Clear the cell in place instead of indexing past
                // the end.
                let attrs = *self.cells[col_idx].attrs();
                self.cells[col_idx].clear(attrs);
                return;
            }
            &mut self.cells[next]
        } else if cell.is_wide_continuation() {
            &mut self.cells[usize::from(col - 1)]
        } else {
            return;
        };
        other.clear(*other.attrs());
    }

    pub fn write_contents(&self, contents: &mut String, start: u16, width: u16, wrapping: bool) {
        let mut prev_was_wide = false;

        let mut prev_col = start;
        for (col, cell) in self
            .cells()
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            if cell.has_contents() {
                for _ in 0..(col - prev_col) {
                    contents.push(' ');
                }
                prev_col += col - prev_col;

                contents.push_str(cell.contents());
                prev_col += if cell.is_wide() { 2 } else { 1 };
            }
        }
        if prev_col == start && wrapping {
            contents.push('\n');
        }
    }

    pub fn write_contents_formatted(
        &self,
        contents: &mut String,
        start: u16,
        width: u16,
        row: u16,
        wrapping: bool,
        prev_pos: Option<crate::grid::Pos>,
        prev_attrs: Option<crate::attrs::Attrs>,
    ) -> (crate::grid::Pos, crate::attrs::Attrs) {
        let mut prev_was_wide = false;

        let mut prev_pos = prev_pos.unwrap_or_else(|| {
            if wrapping {
                crate::grid::Pos {
                    row: row - 1,
                    col: self.cols(),
                }
            } else {
                crate::grid::Pos { row, col: start }
            }
        });
        let mut prev_attrs = prev_attrs.unwrap_or_default();

        let first_cell = &self.cells[usize::from(start)];
        if wrapping && first_cell == &crate::cell::Cell::DEFAULT {
            let default_attrs = crate::cell::Cell::DEFAULT.attrs();
            if prev_attrs != *default_attrs {
                default_attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *default_attrs;
            }
            contents.push(' ');
            crate::term::Backspace.write_buf(contents);
            crate::term::EraseChar::new(1).write_buf(contents);
            prev_pos = crate::grid::Pos { row, col: 0 };
        }

        let mut erase: Option<(u16, &crate::attrs::Attrs)> = None;
        for (col, cell) in self
            .cells()
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            let pos = crate::grid::Pos { row, col };

            if let Some((prev_col, attrs)) = erase {
                if cell.has_contents() || cell.attrs() != attrs {
                    let new_pos = crate::grid::Pos { row, col: prev_col };
                    if wrapping && prev_pos.row + 1 == new_pos.row && prev_pos.col >= self.cols() {
                        if new_pos.col > 0 {
                            contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                        } else {
                            contents.push(' ');
                            crate::term::Backspace.write_buf(contents);
                        }
                    } else {
                        crate::term::MoveFromTo::new(prev_pos, new_pos).write_buf(contents);
                    }
                    prev_pos = new_pos;
                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }
                    crate::term::EraseChar::new(pos.col - prev_col).write_buf(contents);
                    erase = None;
                }
            }

            if *cell != crate::cell::Cell::DEFAULT {
                let attrs = cell.attrs();
                if cell.has_contents() {
                    if pos != prev_pos {
                        if !wrapping
                            || prev_pos.row + 1 != pos.row
                            || prev_pos.col < self.cols() - u16::from(cell.is_wide())
                            || pos.col != 0
                        {
                            crate::term::MoveFromTo::new(prev_pos, pos).write_buf(contents);
                        }
                        prev_pos = pos;
                    }

                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }

                    prev_pos.col += if cell.is_wide() { 2 } else { 1 };
                    let cell_contents = cell.contents();
                    contents.push_str(cell_contents);
                } else if erase.is_none() {
                    erase = Some((pos.col, attrs));
                }
            }
        }
        if let Some((prev_col, attrs)) = erase {
            let new_pos = crate::grid::Pos { row, col: prev_col };
            if wrapping && prev_pos.row + 1 == new_pos.row && prev_pos.col >= self.cols() {
                if new_pos.col > 0 {
                    contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                } else {
                    contents.push(' ');
                    crate::term::Backspace.write_buf(contents);
                }
            } else {
                crate::term::MoveFromTo::new(prev_pos, new_pos).write_buf(contents);
            }
            prev_pos = new_pos;
            if &prev_attrs != attrs {
                attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *attrs;
            }
            crate::term::ClearRowForward.write_buf(contents);
        }

        (prev_pos, prev_attrs)
    }

    pub fn write_contents_formatted_basic(
        &self,
        writer: &mut impl alloc::fmt::Write,
        current_attrs: &mut crate::attrs::Attrs,
    ) -> alloc::fmt::Result {
        let mut prev_was_wide = false;
        let mut num_empty = 0;

        for cell in self.cells() {
            if core::mem::take(&mut prev_was_wide) {
                continue;
            }
            prev_was_wide = cell.is_wide();

            if *cell == crate::cell::Cell::DEFAULT {
                num_empty += 1;
                continue;
            }

            for _ in 0..core::mem::take(&mut num_empty) {
                writer.write_char(' ')?;
            }

            let new_attrs = *cell.attrs();
            new_attrs.write_escape_code_diff_fmt(writer, current_attrs)?;
            *current_attrs = new_attrs;
            if cell.has_contents() {
                writer.write_str(cell.contents())?;
            } else {
                writer.write_char(' ')?;
            }
        }
        Ok(())
    }

    // while it's true that most of the logic in this is identical to
    // write_contents_formatted, i can't figure out how to break out the
    // common parts without making things noticeably slower.
    pub fn write_contents_diff(
        &self,
        contents: &mut String,
        prev: &Self,
        start: u16,
        width: u16,
        row: u16,
        wrapping: bool,
        prev_wrapping: bool,
        mut prev_pos: crate::grid::Pos,
        mut prev_attrs: crate::attrs::Attrs,
    ) -> (crate::grid::Pos, crate::attrs::Attrs) {
        let mut prev_was_wide = false;

        let first_cell = &self.cells[usize::from(start)];
        let prev_first_cell = &prev.cells[usize::from(start)];
        if wrapping
            && !prev_wrapping
            && first_cell == prev_first_cell
            && prev_pos.row + 1 == row
            && prev_pos.col >= self.cols() - u16::from(prev_first_cell.is_wide())
        {
            let first_cell_attrs = first_cell.attrs();
            if &prev_attrs != first_cell_attrs {
                first_cell_attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *first_cell_attrs;
            }
            let mut cell_contents = prev_first_cell.contents();
            let need_erase = if cell_contents.is_empty() {
                cell_contents = " ";
                true
            } else {
                false
            };
            contents.push_str(cell_contents);
            crate::term::Backspace.write_buf(contents);
            if prev_first_cell.is_wide() {
                crate::term::Backspace.write_buf(contents);
            }
            if need_erase {
                crate::term::EraseChar::new(1).write_buf(contents);
            }
            prev_pos = crate::grid::Pos { row, col: 0 };
        }

        let mut erase: Option<(u16, &crate::attrs::Attrs)> = None;
        for (col, (cell, prev_cell)) in self
            .cells()
            .zip(prev.cells())
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            let pos = crate::grid::Pos { row, col };

            if let Some((prev_col, attrs)) = erase {
                if cell.has_contents() || cell.attrs() != attrs {
                    let new_pos = crate::grid::Pos { row, col: prev_col };
                    if wrapping && prev_pos.row + 1 == new_pos.row && prev_pos.col >= self.cols() {
                        if new_pos.col > 0 {
                            contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                        } else {
                            contents.push(' ');
                            crate::term::Backspace.write_buf(contents);
                        }
                    } else {
                        crate::term::MoveFromTo::new(prev_pos, new_pos).write_buf(contents);
                    }
                    prev_pos = new_pos;
                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }
                    crate::term::EraseChar::new(pos.col - prev_col).write_buf(contents);
                    erase = None;
                }
            }

            if cell != prev_cell {
                let attrs = cell.attrs();
                if cell.has_contents() {
                    if pos != prev_pos {
                        if !wrapping
                            || prev_pos.row + 1 != pos.row
                            || prev_pos.col < self.cols() - u16::from(cell.is_wide())
                            || pos.col != 0
                        {
                            crate::term::MoveFromTo::new(prev_pos, pos).write_buf(contents);
                        }
                        prev_pos = pos;
                    }

                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }

                    prev_pos.col += if cell.is_wide() { 2 } else { 1 };
                    contents.push_str(cell.contents());
                } else if erase.is_none() {
                    erase = Some((pos.col, attrs));
                }
            }
        }
        if let Some((prev_col, attrs)) = erase {
            let new_pos = crate::grid::Pos { row, col: prev_col };
            if wrapping && prev_pos.row + 1 == new_pos.row && prev_pos.col >= self.cols() {
                if new_pos.col > 0 {
                    contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                } else {
                    contents.push(' ');
                    crate::term::Backspace.write_buf(contents);
                }
            } else {
                crate::term::MoveFromTo::new(prev_pos, new_pos).write_buf(contents);
            }
            prev_pos = new_pos;
            if &prev_attrs != attrs {
                attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *attrs;
            }
            crate::term::ClearRowForward.write_buf(contents);
        }

        // if this row is going from wrapped to not wrapped, we need to erase
        // and redraw the last character to break wrapping. if this row is
        // wrapped, we need to redraw the last character without erasing it to
        // position the cursor after the end of the line correctly so that
        // drawing the next line can just start writing and be wrapped.
        if (!self.wrapped && prev.wrapped) || (!prev.wrapped && self.wrapped) {
            let end_pos = if self.cells[usize::from(self.cols() - 1)].is_wide_continuation() {
                crate::grid::Pos {
                    row,
                    col: self.cols() - 2,
                }
            } else {
                crate::grid::Pos {
                    row,
                    col: self.cols() - 1,
                }
            };
            crate::term::MoveFromTo::new(prev_pos, end_pos).write_buf(contents);
            prev_pos = end_pos;
            if !self.wrapped {
                crate::term::EraseChar::new(1).write_buf(contents);
            }
            let end_cell = &self.cells[usize::from(end_pos.col)];
            if end_cell.has_contents() {
                let attrs = end_cell.attrs();
                if &prev_attrs != attrs {
                    attrs.write_escape_code_diff(contents, &prev_attrs);
                    prev_attrs = *attrs;
                }
                contents.push_str(end_cell.contents());
                prev_pos.col += if end_cell.is_wide() { 2 } else { 1 };
            }
        }

        (prev_pos, prev_attrs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_narrower_screen_hides_comes_back_until_written_to() {
        let attrs = crate::attrs::Attrs::default();
        let text = |row: &Row| {
            let mut out = String::new();
            row.write_contents(&mut out, 0, row.cols(), false);
            out
        };
        let mut row = Row::new(10);
        for (col, b) in (0..).zip(*b"abcdefgh") {
            assert!(row.set_ascii(col, b, attrs));
        }
        row.resize_kept(5, [None, None]);
        assert_eq!(text(&row), "abcde");
        row.resize_kept(3, [None, None]);
        row.resize_kept(6, [None, None]);
        assert_eq!(text(&row), "abcdef");
        row.resize_kept(12, [None, None]);
        assert_eq!((text(&row).as_str(), row.cols()), ("abcdefgh", 12));
        // The cursor after them goes back where it was.
        let mut col = 8;
        for (len, at) in [(5, 4), (3, 2), (6, 5), (12, 8)] {
            row.resize_kept(len, [Some(&mut col), None]);
            col = col.min(len - 1);
            assert_eq!(col, at);
        }
        row.resize_kept(4, [None, None]);
        assert!(row.set_ascii(0, b'x', attrs));
        row.resize_kept(12, [None, None]);
        assert_eq!(text(&row), "xbcd");
    }

    /// A line that ended a cell short, its next character wide, still
    /// goes on into the next once the screen is as wide again.
    #[test]
    fn a_line_ended_short_by_a_wide_character_stays_joined() {
        let attrs = crate::attrs::Attrs::default();
        let mut row = Row::new(6);
        for col in 0..5 {
            assert!(row.set_ascii(col, b'a', attrs));
        }
        row.wrap(true);
        row.resize_kept(3, [None, None]);
        assert_eq!(row.whole_text(u16::MAX), (String::from("aaaaa"), true));
        assert_eq!(row.whole_text(2).0, "aa");
        row.resize_kept(6, [None, None]);
        assert!(row.wrapped());
        row.resize_kept(9, [None, None]);
        assert!(!row.wrapped(), "not at this edge");
        assert!(row.joins(9), "joined all the same");
        assert!(!row.joins(4), "its end out of view");
        // A cell narrower, all of its text still shown.
        for cols in [5, 6, 3, 9, 6] {
            row.resize_kept(cols, [None, None]);
            assert_eq!(row.whole_text(u16::MAX).1, true, "at {cols}");
        }
        assert!(row.wrapped());
    }

    /// A line kept above a wider screen is one still, until written on.
    #[test]
    fn a_wider_line_goes_on_until_it_is_written_to() {
        let attrs = crate::attrs::Attrs::default();
        let made = || {
            let mut row = Row::new(4);
            for col in 0..4 {
                assert!(row.set_ascii(col, b'a', attrs));
            }
            row.wrap(true);
            row.grow(8, crate::Cell::new());
            assert!(row.joins(8) && !row.wrapped());
            row
        };
        let mut row = made();
        assert!(row.set_ascii(4, b'b', attrs));
        assert!(!row.joins(8), "more written after it");
        let mut row = made();
        row.erase(3, attrs);
        assert!(!row.joins(8), "its end erased");
        let mut row = made();
        row.reset();
        assert!(!row.joins(8));
    }

    // An orphaned wide cell (wide flag set, no continuation) in a
    // one-column row must not make Row::erase underflow when it derives the
    // logical last column as cols() - 2. Covers the Copilot review note on
    // the clear_wide OOB fix: clear_wide itself was hardened, but its caller
    // erase computed cols() - 2 == 1 - 2 from the captured `wide` value.
    #[test]
    fn a_reset_clears_every_cell_written_and_no_more_need_be() {
        let mut row = Row::new(10);
        row.get_mut(3)
            .unwrap()
            .set('x', crate::attrs::Attrs::default());
        row.insert(0, 2, crate::attrs::Attrs::default());
        assert_eq!(row.used, 6);
        row.erase(8, crate::attrs::Attrs::default());
        assert_eq!(row.used, 9);
        row.reset();
        assert_eq!(row.used, 0);
        assert!(row.cells.iter().all(|cell| *cell == crate::Cell::new()));
        row.clear(crate::attrs::Attrs::default());
        assert_eq!(row.used, 10);
        row.truncate(4);
        assert_eq!(row.used, 4);
    }

    #[test]
    fn erase_wide_cell_in_one_column_row_does_not_underflow() {
        let attrs = crate::attrs::Attrs::default();
        let mut row = Row::new(1);
        // A 2-wide char in the only column: a wide cell with no room for a
        // continuation cell.
        row.get_mut(0).unwrap().set('中', attrs);
        assert!(row.get(0).unwrap().is_wide());

        row.erase(0, attrs);

        let cell = row.get(0).unwrap();
        assert!(!cell.is_wide(), "erased cell must no longer be wide");
        assert!(!cell.has_contents(), "erased cell must be empty");
    }
}
