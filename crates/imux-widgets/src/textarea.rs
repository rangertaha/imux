//! A text area: lines of text edited with vim's keys, soft-wrapped, a
//! gutter of line numbers, a search.
//!
//! [`TextArea`] is the model: its lines, the cursor (a line and a
//! character in it), a register of lines yanked or deleted, an undo
//! history, and the search. Its edits are calls, as vim names them
//! ([`TextArea::motion`], [`TextArea::insert`], [`TextArea::delete_line`]
//! …), so it is tested without keys. [`TextAreaView`] draws it, long
//! lines wrapped at the width, the search's matches marked, and gives
//! where the cursor is. [`TextAreaWidget`] is a pane part with its keys:
//! NORMAL's motions (`h j k l w b e 0 ^ $ gg G`), edits (`i a I A o O x
//! dd D yy p P u`), `/` a search and `n` / `N` its matches; INSERT types.
//!
//! ```
//! use imux_widgets::textarea::{Motion, TextArea};
//!
//! let mut text = TextArea::new("first line\nsecond");
//! text.motion(Motion::Down, 1);
//! text.motion(Motion::LineEnd, 1);
//! text.insert_after();
//! text.type_str(" line");
//! assert_eq!(text.text(), "first line\nsecond line");
//! text.undo();
//! assert_eq!(text.text(), "first line\nsecond");
//! ```

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use unicode_width::UnicodeWidthChar;

/// How many edits undo goes back at most.
const HISTORY: usize = 200;

/// A cursor motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// `h`.
    Left,
    /// `l`.
    Right,
    /// `j`: the line below.
    Down,
    /// `k`: the line above.
    Up,
    /// `w`: the next word's start.
    WordNext,
    /// `b`: the word's start, or the one before's.
    WordBack,
    /// `e`: the word's end, or the next one's.
    WordEnd,
    /// `0`.
    LineStart,
    /// `^`: the first character not a space.
    FirstChar,
    /// `$`.
    LineEnd,
    /// `gg`.
    Top,
    /// `G`.
    Bottom,
}

/// What a character is, for word motions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Mark,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Mark
    }
}

/// Lines of text, a cursor, a register, undo and a search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextArea {
    lines: Vec<Vec<char>>,
    row: usize,
    col: usize,
    /// Whether typing (INSERT): the cursor may sit past the last
    /// character.
    inserting: bool,
    register: Vec<String>,
    undo: Vec<(Vec<Vec<char>>, usize, usize)>,
    search: Option<String>,
}

impl TextArea {
    /// `text`, its lines split at `\n`, the cursor at its start.
    #[must_use]
    pub fn new(text: &str) -> Self {
        Self {
            lines: text
                .split('\n')
                .map(|line| line.chars().collect())
                .collect(),
            row: 0,
            col: 0,
            inserting: false,
            register: Vec::new(),
            undo: Vec::new(),
            search: None,
        }
    }

    /// Its text, lines joined by `\n`.
    #[must_use]
    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Its lines.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// The cursor: its line and its character in it.
    #[must_use]
    pub const fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// Whether it is typing (INSERT).
    #[must_use]
    pub const fn inserting(&self) -> bool {
        self.inserting
    }

    /// The search, if one is set.
    #[must_use]
    pub fn search(&self) -> Option<&str> {
        self.search.as_deref()
    }

    fn line(&self) -> &[char] {
        &self.lines[self.row]
    }

    /// The last column the cursor may be on: past the end when typing.
    fn last_col(&self) -> usize {
        let len = self.line().len();
        if self.inserting {
            len
        } else {
            len.saturating_sub(1)
        }
    }

    fn clamp(&mut self) {
        self.row = self.row.min(self.lines.len().saturating_sub(1));
        self.col = self.col.min(self.last_col());
    }

    /// Kept, for undo, before an edit.
    fn keep(&mut self) {
        self.undo.push((self.lines.clone(), self.row, self.col));
        if self.undo.len() > HISTORY {
            self.undo.remove(0);
        }
    }

    /// `u`: the last edit undone; whether there was one.
    pub fn undo(&mut self) -> bool {
        let Some((lines, row, col)) = self.undo.pop() else {
            return false;
        };
        self.lines = lines;
        self.row = row;
        self.col = col;
        self.clamp();
        true
    }

    /// Moves the cursor by `motion`, `times` times.
    pub fn motion(&mut self, motion: Motion, times: usize) {
        for _ in 0..times.max(1) {
            self.step(motion);
        }
        self.clamp();
    }

    fn step(&mut self, motion: Motion) {
        match motion {
            Motion::Left => self.col = self.col.saturating_sub(1),
            Motion::Right => self.col = (self.col + 1).min(self.last_col()),
            Motion::Down => self.row = (self.row + 1).min(self.lines.len() - 1),
            Motion::Up => self.row = self.row.saturating_sub(1),
            Motion::LineStart => self.col = 0,
            Motion::FirstChar => {
                self.col = self
                    .line()
                    .iter()
                    .position(|c| !c.is_whitespace())
                    .unwrap_or(0);
            }
            Motion::LineEnd => self.col = self.line().len().saturating_sub(1),
            Motion::Top => self.row = 0,
            Motion::Bottom => self.row = self.lines.len() - 1,
            Motion::WordNext => self.word_next(),
            Motion::WordBack => self.word_back(),
            Motion::WordEnd => self.word_end(),
        }
    }

    /// The character at (`row`, `col`); a line's end is a space.
    fn at(&self, row: usize, col: usize) -> char {
        self.lines[row].get(col).copied().unwrap_or(' ')
    }

    /// The place after (`row`, `col`), across lines; none at the end.
    fn after(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        if col + 1 < self.lines[row].len() {
            Some((row, col + 1))
        } else if row + 1 < self.lines.len() {
            Some((row + 1, 0))
        } else {
            None
        }
    }

    /// The place before (`row`, `col`), across lines; none at the start.
    fn before(&self, row: usize, col: usize) -> Option<(usize, usize)> {
        if col > 0 {
            Some((row, col - 1))
        } else if row > 0 {
            Some((row - 1, self.lines[row - 1].len().saturating_sub(1)))
        } else {
            None
        }
    }

    fn word_next(&mut self) {
        let (mut row, mut col) = (self.row, self.col);
        let start = class(self.at(row, col));
        // Past this word and the spaces after it (a line's end is one):
        // the next character that is no space, and of another class or
        // after a space.
        let mut spaced = false;
        while let Some(next) = self.after(row, col) {
            spaced |= next.0 != row;
            (row, col) = next;
            if spaced && self.lines[row].is_empty() {
                break;
            }
            let now = class(self.at(row, col));
            if now == Class::Space {
                spaced = true;
            } else if spaced || now != start {
                break;
            }
        }
        (self.row, self.col) = (row, col);
    }

    fn word_back(&mut self) {
        let (mut row, mut col) = (self.row, self.col);
        // Back over spaces, then to the start of the word before.
        while let Some(back) = self.before(row, col) {
            (row, col) = back;
            if class(self.at(row, col)) != Class::Space {
                break;
            }
        }
        let word = class(self.at(row, col));
        while col > 0 && class(self.at(row, col - 1)) == word {
            col -= 1;
        }
        (self.row, self.col) = (row, col);
    }

    fn word_end(&mut self) {
        let (mut row, mut col) = (self.row, self.col);
        if let Some(next) = self.after(row, col) {
            (row, col) = next;
        }
        while class(self.at(row, col)) == Class::Space {
            let Some(next) = self.after(row, col) else {
                break;
            };
            (row, col) = next;
        }
        let word = class(self.at(row, col));
        while col + 1 < self.lines[row].len() && class(self.at(row, col + 1)) == word {
            col += 1;
        }
        (self.row, self.col) = (row, col);
    }

    /// `i`: typing before the cursor.
    pub fn insert(&mut self) {
        self.keep();
        self.inserting = true;
    }

    /// `a`: typing after the cursor.
    pub fn insert_after(&mut self) {
        self.insert();
        if !self.line().is_empty() {
            self.col += 1;
        }
        self.clamp();
    }

    /// `I` / `A`: typing at the line's first character or its end.
    pub fn insert_at(&mut self, end: bool) {
        self.insert();
        self.col = if end {
            self.line().len()
        } else {
            self.line()
                .iter()
                .position(|c| !c.is_whitespace())
                .unwrap_or(0)
        };
    }

    /// `o` / `O`: a new line below (or above), typing in it.
    pub fn open_line(&mut self, below: bool) {
        self.insert();
        let at = if below { self.row + 1 } else { self.row };
        self.lines.insert(at, Vec::new());
        self.row = at;
        self.col = 0;
    }

    /// Esc: typing ends, the cursor a character back, as vim's.
    pub fn normal(&mut self) {
        if self.inserting {
            self.inserting = false;
            self.col = self.col.saturating_sub(1);
            self.clamp();
        }
    }

    /// Types `c` at the cursor (a new line at `\n`).
    pub fn type_char(&mut self, c: char) {
        if c == '\n' {
            let rest = self.lines[self.row].split_off(self.col);
            self.lines.insert(self.row + 1, rest);
            self.row += 1;
            self.col = 0;
        } else {
            self.lines[self.row].insert(self.col, c);
            self.col += 1;
        }
    }

    /// Types `text` at the cursor.
    pub fn type_str(&mut self, text: &str) {
        text.chars().for_each(|c| self.type_char(c));
    }

    /// Backspace in INSERT: the character before, or the line joined to
    /// the one above.
    pub fn backspace(&mut self) {
        if self.col > 0 {
            self.col -= 1;
            self.lines[self.row].remove(self.col);
        } else if self.row > 0 {
            let line = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].extend(line);
        }
    }

    /// `x`: the cursor's character deleted, `times` of them.
    pub fn delete_char(&mut self, times: usize) {
        if self.line().is_empty() {
            return;
        }
        self.keep();
        let end = (self.col + times.max(1)).min(self.line().len());
        let gone: String = self.lines[self.row].drain(self.col..end).collect();
        self.register = vec![gone];
        self.clamp();
    }

    /// `D`: from the cursor to the line's end deleted.
    pub fn delete_to_end(&mut self) {
        self.keep();
        let gone: String = self.lines[self.row].drain(self.col..).collect();
        self.register = vec![gone];
        self.clamp();
    }

    /// `dd`: `times` lines deleted into the register.
    pub fn delete_line(&mut self, times: usize) {
        self.keep();
        let end = (self.row + times.max(1)).min(self.lines.len());
        self.register = self
            .lines
            .drain(self.row..end)
            .map(|line| line.into_iter().collect())
            .collect();
        if self.lines.is_empty() {
            self.lines.push(Vec::new());
        }
        self.col = 0;
        self.clamp();
    }

    /// `yy`: `times` lines yanked into the register.
    pub fn yank_line(&mut self, times: usize) {
        let end = (self.row + times.max(1)).min(self.lines.len());
        self.register = self.lines[self.row..end]
            .iter()
            .map(|line| line.iter().collect())
            .collect();
    }

    /// `p` / `P`: the register's lines put below (or above) the cursor's.
    pub fn put(&mut self, below: bool) {
        if self.register.is_empty() {
            return;
        }
        self.keep();
        let at = if below { self.row + 1 } else { self.row };
        for (n, line) in self.register.iter().enumerate() {
            self.lines.insert(at + n, line.chars().collect());
        }
        self.row = at;
        self.col = 0;
    }

    /// `/`: the search set (empty: none); the cursor to its next match.
    /// Whether it matched.
    pub fn set_search(&mut self, pattern: &str) -> bool {
        self.search = (!pattern.is_empty()).then(|| pattern.to_owned());
        self.search.is_some() && self.next_match(true)
    }

    /// `n` / `N`: the cursor to the search's next (or last) match, round
    /// the end. Whether there is one.
    pub fn next_match(&mut self, forward: bool) -> bool {
        let Some(pattern) = self.search.clone() else {
            return false;
        };
        let matches = self.matches(&pattern);
        let here = (self.row, self.col);
        let found = if forward {
            matches
                .iter()
                .find(|at| **at > here)
                .or_else(|| matches.first())
        } else {
            matches
                .iter()
                .rev()
                .find(|at| **at < here)
                .or_else(|| matches.last())
        };
        found.is_some_and(|&(row, col)| {
            (self.row, self.col) = (row, col);
            true
        })
    }

    /// Where `pattern` is found, as (line, character), in order; case
    /// ignored when it is all lower case (vim's smartcase).
    #[must_use]
    pub fn matches(&self, pattern: &str) -> Vec<(usize, usize)> {
        let fold = pattern.chars().all(|c| !c.is_uppercase());
        let wanted: Vec<char> = pattern.chars().collect();
        let same = |a: char, b: char| {
            if fold {
                a.to_lowercase().eq(b.to_lowercase())
            } else {
                a == b
            }
        };
        let mut found = Vec::new();
        for (row, line) in self.lines.iter().enumerate() {
            if wanted.is_empty() || line.len() < wanted.len() {
                continue;
            }
            for col in 0..=line.len() - wanted.len() {
                if line[col..col + wanted.len()]
                    .iter()
                    .zip(&wanted)
                    .all(|(a, b)| same(*a, *b))
                {
                    found.push((row, col));
                }
            }
        }
        found
    }
}

/// A line cut into the rows it takes at `width` cells, between words
/// where it can (after a space; a word wider than a row, cut): each
/// row's first character.
fn rows_of(line: &[char], width: usize) -> Vec<usize> {
    let width = width.max(1);
    let cells = |chars: &[char]| -> usize { chars.iter().map(|c| c.width().unwrap_or(0)).sum() };
    let mut starts = vec![0];
    let mut used = 0;
    for (at, c) in line.iter().enumerate() {
        let wide = c.width().unwrap_or(0);
        let start = starts.last().copied().unwrap_or(0);
        // A row's first character wider than a row (a wide one in a row
        // of one cell): on that row alone, never a second start there.
        if used + wide > width && at > start {
            // After the row's last space, when the row has one past its
            // start: the word moves down whole.
            let next = line[start..at]
                .iter()
                .rposition(|c| *c == ' ')
                .map(|space| start + space + 1)
                .filter(|next| *next > start && !c.is_whitespace())
                .unwrap_or(at);
            starts.push(next);
            used = cells(&line[next..at]);
        }
        used += wide;
    }
    starts
}

/// Draws a [`TextArea`]: a gutter of line numbers, its lines wrapped,
/// the search's matches marked, the cursor's line kept in sight from
/// `top` (a screen row, updated as it draws).
pub struct TextAreaView<'a> {
    text: &'a TextArea,
    theme: &'a Theme,
    top: &'a mut usize,
    focused: bool,
    gutter: bool,
}

impl<'a> TextAreaView<'a> {
    /// `text` in `theme`, its first row shown at `top`.
    #[must_use]
    pub const fn new(text: &'a TextArea, theme: &'a Theme, top: &'a mut usize) -> Self {
        Self {
            text,
            theme,
            top,
            focused: false,
            gutter: true,
        }
    }

    /// Without the gutter of line numbers (a field of a form): its lines
    /// from the area's left edge.
    #[must_use]
    pub const fn gutter(mut self, gutter: bool) -> Self {
        self.gutter = gutter;
        self
    }

    /// Focused: the cursor's line number in the accent.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Draws it in `area`, and gives where the cursor is drawn.
    pub fn draw(self, area: Rect, buf: &mut Buffer) -> Option<Position> {
        let text = self.text;
        let digits = text.lines.len().to_string().len();
        let gutter = if self.gutter { digits + 1 } else { 0 };
        let width = usize::from(area.width).saturating_sub(gutter);
        if width == 0 || area.height == 0 {
            return None;
        }
        // Every screen row: its line, and its first character.
        let rows: Vec<(usize, usize)> = text
            .lines
            .iter()
            .enumerate()
            .flat_map(|(row, line)| {
                rows_of(line, width)
                    .into_iter()
                    .map(move |start| (row, start))
            })
            .collect();
        let (cursor_row, cursor_col) = text.cursor();
        let at = rows
            .iter()
            .rposition(|(row, start)| *row == cursor_row && *start <= cursor_col)
            .unwrap_or(0);
        let height = usize::from(area.height);
        if at < *self.top {
            *self.top = at;
        } else if at >= *self.top + height {
            *self.top = at + 1 - height;
        }
        let matches = text
            .search
            .as_deref()
            .map(|pattern| (text.matches(pattern), pattern.chars().count()))
            .unwrap_or_default();
        let marked = |row: usize, col: usize| {
            matches
                .0
                .iter()
                .any(|(r, c)| *r == row && (*c..*c + matches.1).contains(&col))
        };
        let mut cursor = None;
        for (y, (n, &(row, start))) in
            (area.y..area.bottom()).zip(rows.iter().enumerate().skip(*self.top))
        {
            let first = start == 0;
            let number_style = if row == cursor_row && self.focused {
                Theme::coloured(self.theme.focused)
            } else {
                self.theme.dim()
            };
            if first && self.gutter {
                buf.set_stringn(
                    area.x,
                    y,
                    format!("{:>digits$}", row + 1),
                    digits,
                    number_style,
                );
            }
            let line = &text.lines[row];
            let end = rows
                .get(n + 1)
                .filter(|(r, _)| *r == row)
                .map_or(line.len(), |(_, s)| *s);
            let mut x = area.x + u16::try_from(gutter).unwrap_or(0);
            let mut before: Option<Position> = None;
            for (col, &c) in line.iter().enumerate().take(end).skip(start) {
                let style = if marked(row, col) {
                    Theme::coloured(self.theme.warning).add_modifier(Modifier::REVERSED)
                } else {
                    self.theme.plain()
                };
                if row == cursor_row && col == cursor_col {
                    cursor = Some(Position::new(x, y));
                }
                let wide = c.width().unwrap_or(0);
                if wide == 0 {
                    // A combining mark: joined to the character before,
                    // as drawn alone it would vanish.
                    if let Some(cell) = before.and_then(|at| buf.cell_mut(at)) {
                        let joined = format!("{}{c}", cell.symbol());
                        cell.set_symbol(&joined);
                    }
                    continue;
                }
                // Inside the area: a wide character with one cell left
                // is not drawn half outside it.
                crate::put_in(buf, area, (x, y), &c.to_string(), 2, style);
                before = (x < area.right()).then_some(Position::new(x, y));
                x += u16::try_from(wide).unwrap_or(0);
            }
            if row == cursor_row && cursor_col >= end && (end == line.len()) {
                cursor.get_or_insert(Position::new(x.min(area.right().saturating_sub(1)), y));
            }
        }
        cursor
    }
}

/// A text area as a part of a pane, with vim's keys.
pub struct TextAreaWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    text: TextArea,
    theme: Theme,
    top: usize,
    /// Where the cursor was last drawn.
    at: Option<Position>,
    /// A search being typed.
    typing: Option<String>,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> TextAreaWidget<A> {
    /// `text`, in `theme`.
    #[must_use]
    pub fn new(text: TextArea, theme: Theme) -> Self {
        Self {
            text,
            theme,
            top: 0,
            at: None,
            typing: None,
            actions: std::rc::Rc::new(Self::actions(true)),
        }
    }

    /// `text`, read-only: its motions and search, no edits.
    #[must_use]
    pub fn read_only(text: TextArea, theme: Theme) -> Self {
        Self {
            actions: std::rc::Rc::new(Self::actions(false)),
            ..Self::new(text, theme)
        }
    }

    /// Its text replaced by `text`, the cursor kept where it can be.
    pub fn set_text(&mut self, text: &str) {
        let (row, col) = self.text.cursor();
        let search = self.text.search().map(str::to_owned);
        self.text = TextArea::new(text);
        // A motion moves once at least: none asked for none.
        if row > 0 {
            self.text.motion(Motion::Down, row);
        }
        if col > 0 {
            self.text.motion(Motion::Right, col);
        }
        if let Some(search) = search {
            self.text.search = Some(search);
        }
    }

    /// Its text.
    #[must_use]
    pub const fn text(&self) -> &TextArea {
        &self.text
    }

    /// Its keys: read-only, the motions and the search; else its edits,
    /// INSERT's, too.
    fn actions(editable: bool) -> i3tui_tiles::actions::Actions<Self, A> {
        let read = Self::reading();
        if !editable {
            return read
                .mode(i3tui_tiles::ModeMap::new("search", "SEARCH").text())
                .bind_all(Self::search_keys(), Self::searched);
        }
        Self::editing(read)
            .mode(i3tui_tiles::ModeMap::new("search", "SEARCH").text())
            .bind_all(Self::search_keys(), Self::searched)
    }

    /// SEARCH's keys.
    fn search_keys() -> [i3tui_tiles::Bind; 3] {
        use i3tui_tiles::Bind;
        [
            Bind::act("Enter", "search-end", "search for it"),
            Bind::act("Esc", "search-cancel", "no search"),
            Bind::act("Backspace", "search-back", "delete a character"),
        ]
    }

    /// NORMAL's motions and its search, the keys of reading.
    fn reading() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("text")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(
                [
                    Bind::act("n", "match-next", "the search's next match"),
                    Bind::act("N", "match-back", "the search's match before"),
                    Bind::act("/", "search", "search").enters_mode("search"),
                ],
                Self::edited,
            )
            .bind_all(
                [
                    Bind::motion("h", "left", "a character left"),
                    Bind::motion("l", "right", "a character right"),
                    Bind::motion("j", "down", "the line below"),
                    Bind::motion("k", "up", "the line above"),
                    Bind::motion("w", "word-next", "the next word"),
                    Bind::motion("b", "word-back", "the word before"),
                    Bind::motion("e", "word-end", "the word's end"),
                    Bind::motion("0", "line-start", "the line's start"),
                    Bind::motion("^", "first-char", "the line's first character"),
                    Bind::motion("$", "line-end", "the line's end"),
                    Bind::motion("gg", "top", "the first line"),
                    Bind::motion("G", "bottom", "the last line"),
                ],
                Self::moved,
            )
    }

    /// `read`, and NORMAL's edits and INSERT's keys.
    fn editing(
        read: i3tui_tiles::actions::Actions<Self, A>,
    ) -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        read.bind_all(
            [
                Bind::act("i", "insert", "type before the cursor").enters_mode("insert"),
                Bind::act("a", "append", "type after the cursor").enters_mode("insert"),
                Bind::act("I", "insert-start", "type at the line's start").enters_mode("insert"),
                Bind::act("A", "append-end", "type at the line's end").enters_mode("insert"),
                Bind::act("o", "open-below", "a new line below").enters_mode("insert"),
                Bind::act("O", "open-above", "a new line above").enters_mode("insert"),
                Bind::act("x", "delete-char", "delete the character"),
                Bind::act("D", "delete-end", "delete to the line's end"),
                Bind::act("dd", "delete-line", "delete the line"),
                Bind::act("yy", "yank-line", "yank the line"),
                Bind::act("p", "put-below", "put the yanked lines below"),
                Bind::act("P", "put-above", "put the yanked lines above"),
                Bind::act("u", "undo", "undo the last edit"),
            ],
            Self::edited,
        )
        .mode(i3tui_tiles::ModeMap::new("insert", "INSERT").text())
        .bind_all(
            [
                Bind::act("Esc", "insert-end", "back to NORMAL"),
                Bind::act("Enter", "newline", "a new line"),
                Bind::act("Backspace", "backspace", "delete before the cursor"),
            ],
            Self::typed,
        )
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let motion = match act.action.as_str() {
            "left" => Motion::Left,
            "right" => Motion::Right,
            "down" => Motion::Down,
            "up" => Motion::Up,
            "word-next" => Motion::WordNext,
            "word-back" => Motion::WordBack,
            "word-end" => Motion::WordEnd,
            "line-start" => Motion::LineStart,
            "first-char" => Motion::FirstChar,
            "line-end" => Motion::LineEnd,
            "top" => Motion::Top,
            _ => Motion::Bottom,
        };
        self.text.motion(motion, act.count.unwrap_or(1));
        i3tui_tiles::Outcome::Handled
    }

    fn edited(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let times = act.count.unwrap_or(1);
        let text = &mut self.text;
        match act.action.as_str() {
            "insert" => text.insert(),
            "append" => text.insert_after(),
            "insert-start" => text.insert_at(false),
            "append-end" => text.insert_at(true),
            "open-below" => text.open_line(true),
            "open-above" => text.open_line(false),
            "delete-char" => text.delete_char(times),
            "delete-end" => text.delete_to_end(),
            "delete-line" => text.delete_line(times),
            "yank-line" => {
                text.yank_line(times);
                pane.say(format!(
                    "{times} line{} yanked",
                    if times == 1 { "" } else { "s" }
                ));
            }
            "put-below" => text.put(true),
            "put-above" => text.put(false),
            "undo" => {
                if !text.undo() {
                    pane.say("nothing to undo");
                }
            }
            "match-next" | "match-back" => {
                if !text.next_match(act.action == "match-next") {
                    pane.say("no match");
                }
            }
            _ => self.typing = Some(String::new()),
        }
        i3tui_tiles::Outcome::Handled
    }

    fn typed(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match act.action.as_str() {
            "type" => {
                if let Some(c) = act.text {
                    self.text.type_char(c);
                }
            }
            "newline" => self.text.type_char('\n'),
            "backspace" => self.text.backspace(),
            _ => {
                self.text.normal();
                pane.set_mode("normal");
            }
        }
        i3tui_tiles::Outcome::Handled
    }

    fn searched(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match act.action.as_str() {
            "type" => {
                if let (Some(line), Some(c)) = (self.typing.as_mut(), act.text) {
                    line.push(c);
                }
            }
            "search-back" => {
                if let Some(line) = self.typing.as_mut() {
                    line.pop();
                }
            }
            "search-end" => {
                let pattern = self.typing.take().unwrap_or_default();
                if !self.text.set_search(&pattern) && !pattern.is_empty() {
                    pane.say(format!("not found: {pattern}"));
                }
                pane.set_mode("normal");
            }
            _ => {
                self.typing = None;
                self.text.set_search("");
                pane.set_mode("normal");
            }
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for TextAreaWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        // A search being typed takes the last row.
        let (body, line) = match &self.typing {
            Some(_) if area.height > 1 => (
                Rect {
                    height: area.height - 1,
                    ..area
                },
                Some(area.bottom() - 1),
            ),
            _ => (area, None),
        };
        self.at = TextAreaView::new(&self.text, &self.theme, &mut self.top)
            .focused(view.focused)
            .draw(body, buf);
        if let (Some(y), Some(typed)) = (line, &self.typing) {
            // Its end in sight, the cursor after it, counted in cells (a
            // wide glyph two) and kept in the line as a form's is.
            let typed = format!("/{typed}");
            let room = usize::from(area.width).saturating_sub(1);
            let (shown, x) = crate::in_sight(&typed, typed.chars().count(), room);
            buf.set_stringn(
                area.x,
                y,
                &shown,
                usize::from(area.width),
                self.theme.plain(),
            );
            self.at = Some(Position::new(area.x + u16::try_from(x).unwrap_or(0), y));
        }
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if act.action == "type" {
            return if self.typing.is_some() {
                self.searched(act, pane)
            } else {
                self.typed(act, pane)
            };
        }
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn cursor(&self) -> Option<Position> {
        self.at
    }

    fn status(&self) -> Option<String> {
        let (row, col) = self.text.cursor();
        Some(format!(
            "{}:{} of {}",
            row + 1,
            col + 1,
            self.text.line_count()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_set_keeps_a_cursor_at_its_start_there() {
        let mut widget =
            TextAreaWidget::<i3tui_tiles::NoApp>::new(TextArea::new("ab\ncd"), Theme::default());
        widget.set_text("xy\nzw");
        assert_eq!(widget.text().cursor(), (0, 0));
    }

    #[test]
    fn words_are_runs_of_letters_or_of_marks_across_lines() {
        let mut text = TextArea::new("let x = a.b;\n  next");
        let mut seen = Vec::new();
        for _ in 0..7 {
            text.motion(Motion::WordNext, 1);
            seen.push(text.cursor());
        }
        assert_eq!(
            seen,
            [(0, 4), (0, 6), (0, 8), (0, 9), (0, 10), (0, 11), (1, 2)]
        );
        text.motion(Motion::WordBack, 2);
        assert_eq!(text.cursor(), (0, 10));
        text.motion(Motion::LineStart, 1);
        text.motion(Motion::WordEnd, 1);
        assert_eq!(text.cursor(), (0, 2), "the end of `let`");
    }

    #[test]
    fn lines_are_deleted_put_and_undone() {
        let mut text = TextArea::new("a\nb\nc");
        text.delete_line(2);
        assert_eq!(text.text(), "c");
        text.put(true);
        assert_eq!(text.text(), "c\na\nb");
        assert!(text.undo());
        assert!(text.undo());
        assert_eq!(text.text(), "a\nb\nc");
        assert!(!text.undo());
    }

    #[test]
    fn typing_splits_and_joins_lines_and_esc_steps_back() {
        let mut text = TextArea::new("ab");
        text.motion(Motion::Right, 1);
        text.insert();
        text.type_char('\n');
        assert_eq!(text.text(), "a\nb");
        text.backspace();
        assert_eq!(text.text(), "ab");
        text.motion(Motion::LineEnd, 1);
        text.insert_at(true);
        text.type_str("c");
        text.normal();
        assert_eq!(text.cursor(), (0, 2), "on the c typed");
    }

    #[test]
    fn a_search_finds_case_smartly_and_goes_round() {
        let mut text = TextArea::new("Port one\nport two\nPORT");
        assert!(text.set_search("port"));
        assert_eq!(text.cursor(), (1, 0), "after the cursor first");
        assert!(text.next_match(true));
        assert_eq!(text.cursor(), (2, 0));
        assert!(text.next_match(true));
        assert_eq!(text.cursor(), (0, 0), "round to the first");
        assert_eq!(text.matches("Port"), [(0, 0)], "a capital: case kept");
    }

    #[test]
    fn long_lines_wrap_under_a_gutter_and_the_cursor_is_found() {
        let theme = Theme::default();
        let mut text = TextArea::new("abcdefgh\nij");
        text.motion(Motion::LineEnd, 1);
        let mut top = 0;
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 4));
        let cursor = TextAreaView::new(&text, &theme, &mut top).draw(buf.area, &mut buf);
        let row = |y: u16| -> String { (0..6).map(|x| buf[(x, y)].symbol()).collect() };
        assert_eq!(
            [row(0), row(1), row(2)],
            [
                "1 abcd".to_owned(),
                "  efgh".to_owned(),
                "2 ij  ".to_owned()
            ]
        );
        assert_eq!(cursor, Some(Position::new(5, 1)), "on the h");
    }

    #[test]
    fn a_combining_mark_is_drawn_with_its_letter() {
        let theme = Theme::default();
        let text = TextArea::new("e\u{301}x");
        let mut top = 0;
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 1));
        let _ = TextAreaView::new(&text, &theme, &mut top).draw(buf.area, &mut buf);
        assert_eq!(buf[(2, 0)].symbol(), "e\u{301}");
        assert_eq!(buf[(3, 0)].symbol(), "x");
    }

    #[test]
    fn a_wide_character_wider_than_its_row_takes_a_row_and_stays_inside() {
        let line: Vec<char> = "日本".chars().collect();
        assert_eq!(rows_of(&line, 1), [0, 1], "one start a character");
        let theme = Theme::default();
        let text = TextArea::new("日本");
        let mut top = 0;
        let mut buf = Buffer::empty(Rect::new(0, 0, 5, 3));
        let _ = TextAreaView::new(&text, &theme, &mut top).draw(Rect::new(0, 0, 3, 3), &mut buf);
        for y in 0..3 {
            for x in 3..5 {
                assert_eq!(buf[(x, y)].symbol(), " ", "({x}, {y})");
            }
        }
    }

    #[test]
    fn rows_break_between_words_and_cut_a_word_too_long() {
        let line: Vec<char> = "to end by December 5. Ships".chars().collect();
        let starts = rows_of(&line, 12);
        let rows: Vec<String> = starts
            .iter()
            .zip(starts.iter().skip(1).chain([&line.len()]))
            .map(|(a, b)| line[*a..*b].iter().collect())
            .collect();
        assert_eq!(rows, ["to end by ", "December 5. ", "Ships"]);
        let long: Vec<char> = "abcdefghij".chars().collect();
        assert_eq!(rows_of(&long, 4), [0, 4, 8]);
    }

    #[test]
    fn every_key_does_something() {
        for editable in [true, false] {
            let actions = TextAreaWidget::<i3tui_tiles::NoApp>::actions(editable);
            assert_eq!(actions.unhandled(), Vec::<String>::new());
        }
        let read = TextAreaWidget::<i3tui_tiles::NoApp>::actions(false).keymaps();
        assert!(
            !read.modes.iter().any(|mode| mode.name == "insert"),
            "read-only: no INSERT"
        );
    }
}
