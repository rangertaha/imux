//! A log viewer: lines as they come, by level, filtered by levels and
//! text, following the end, holding up to a million.
//!
//! [`Log`] is the model: its lines (each its level and text, numbered as
//! they came), at most a cap (the oldest dropped), the levels shown and
//! a text filter, and the lines they keep, kept as lines are pushed (a
//! push costs the line, not the log). Following, the cursor stays on the
//! last line; a move up stops it. [`LogView`] draws it: a level's tag in
//! its colour, the filter's matches marked. [`LogWidget`] is a pane part:
//! `j` / `k` and `gg` / `G` (G follows again), `e` `w` `i` `d` `t` show or
//! hide errors, warnings, info, debug, trace, `/` a filter, Esc clears
//! it, `f` follows or not.
//!
//! ```
//! use imux_widgets::logview::{Level, Log};
//!
//! let mut log = Log::new(1_000);
//! log.push_line("ERROR payment refused");
//! log.push_line("INFO order placed");
//! log.toggle(Level::Info);
//! assert_eq!(log.kept(), 1, "errors only");
//! log.set_filter("order");
//! assert_eq!(log.kept(), 0);
//! ```

use std::collections::VecDeque;

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::widgets::Widget;

/// How many lines a log holds at most by default.
pub const MILLION: usize = 1_000_000;

/// A line's level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Something failed.
    Error,
    /// Something to look at.
    Warn,
    /// What happened.
    Info,
    /// For finding why.
    Debug,
    /// Everything.
    Trace,
}

impl Level {
    /// The levels, the most urgent first.
    pub const ALL: [Self; 5] = [
        Self::Error,
        Self::Warn,
        Self::Info,
        Self::Debug,
        Self::Trace,
    ];

    /// Its tag, five wide.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN ",
            Self::Info => "INFO ",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }

    /// The level a line names in its first words (`ERROR`, `[warn]`,
    /// `level=debug`); info when none.
    #[must_use]
    pub fn of_line(line: &str) -> Self {
        let head: String = line.chars().take(40).collect::<String>().to_lowercase();
        let found = head
            .split(|c: char| !c.is_alphanumeric())
            .find_map(|word| match word {
                "err" | "error" | "fatal" => Some(Self::Error),
                "warn" | "warning" => Some(Self::Warn),
                "info" => Some(Self::Info),
                "debug" => Some(Self::Debug),
                "trace" => Some(Self::Trace),
                _ => None,
            });
        found.unwrap_or(Self::Info)
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }

    /// Its colour in `theme`.
    #[must_use]
    pub const fn colour(self, theme: &Theme) -> Color {
        match self {
            Self::Error => theme.danger.colour(),
            Self::Warn => theme.warning.colour(),
            Self::Info => theme.info.colour(),
            Self::Debug | Self::Trace => theme.muted.colour(),
        }
    }
}

/// One line: its number (in the order lines came), level and text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Its number, from 1, in the order lines came.
    pub number: u64,
    /// Its level.
    pub level: Level,
    /// What it says.
    pub text: String,
}

/// The lines, the filter, the lines it keeps, the cursor.
#[derive(Debug, Clone)]
pub struct Log {
    lines: VecDeque<Line>,
    cap: usize,
    /// The levels shown, a bit each.
    levels: u8,
    filter: String,
    /// The kept lines' numbers, in order.
    kept: VecDeque<u64>,
    /// The cursor, among the kept.
    cursor: usize,
    follow: bool,
    next: u64,
}

impl Log {
    /// No lines yet, at most `cap`, every level shown, following.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            cap: cap.max(1),
            levels: u8::MAX,
            filter: String::new(),
            kept: VecDeque::new(),
            cursor: 0,
            follow: true,
            next: 1,
        }
    }

    /// Whether `line` is kept by the levels shown and the filter (case
    /// ignored).
    fn keeps(&self, line: &Line) -> bool {
        self.levels & line.level.bit() != 0
            && (self.filter.is_empty() || line.text.to_lowercase().contains(&self.filter))
    }

    /// Adds `text` at `level`: dropped the oldest past the cap; kept if
    /// it passes; the cursor on it when following.
    pub fn push(&mut self, level: Level, text: &str) {
        let line = Line {
            number: self.next,
            level,
            text: text.to_owned(),
        };
        self.next += 1;
        if self.keeps(&line) {
            self.kept.push_back(line.number);
        }
        self.lines.push_back(line);
        if self.lines.len() > self.cap
            && let Some(gone) = self.lines.pop_front()
            && self.kept.front() == Some(&gone.number)
        {
            self.kept.pop_front();
            self.cursor = self.cursor.saturating_sub(1);
        }
        if self.follow {
            self.cursor = self.kept.len().saturating_sub(1);
        }
    }

    /// Adds `text`, its level read from its first words.
    pub fn push_line(&mut self, text: &str) {
        self.push(Level::of_line(text), text);
    }

    /// How many lines it holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether it holds none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// How many lines the levels and the filter keep.
    #[must_use]
    pub fn kept(&self) -> usize {
        self.kept.len()
    }

    /// The `at`th kept line.
    #[must_use]
    pub fn kept_line(&self, at: usize) -> Option<&Line> {
        let number = *self.kept.get(at)?;
        let first = self.lines.front()?.number;
        self.lines.get(usize::try_from(number - first).ok()?)
    }

    /// The cursor, among the kept.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Whether it follows the end.
    #[must_use]
    pub const fn following(&self) -> bool {
        self.follow
    }

    /// The filter's text.
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Whether `level` is shown.
    #[must_use]
    pub const fn shows(&self, level: Level) -> bool {
        self.levels & level.bit() != 0
    }

    /// The kept lines made again, the cursor kept on its line or the
    /// nearest before.
    fn refilter(&mut self) {
        let on = self.kept.get(self.cursor).copied();
        self.kept = self
            .lines
            .iter()
            .filter(|line| self.keeps(line))
            .map(|line| line.number)
            .collect();
        self.cursor = if self.follow {
            self.kept.len().saturating_sub(1)
        } else {
            on.map_or(0, |on| {
                self.kept
                    .partition_point(|number| *number <= on)
                    .saturating_sub(1)
            })
        };
    }

    /// Shows `level`, or hides it.
    pub fn toggle(&mut self, level: Level) {
        self.levels ^= level.bit();
        self.refilter();
    }

    /// Keeps the lines that hold `text` (case ignored); empty: all.
    pub fn set_filter(&mut self, text: &str) {
        self.filter = text.to_lowercase();
        self.refilter();
    }

    /// Moves the cursor `by` lines; up stops following.
    pub fn step(&mut self, by: isize) {
        if by < 0 {
            self.follow = false;
        }
        self.cursor = self
            .cursor
            .saturating_add_signed(by)
            .min(self.kept.len().saturating_sub(1));
    }

    /// The first line (not following), or the last (following).
    pub fn to_end(&mut self, last: bool) {
        self.follow = last;
        self.cursor = if last {
            self.kept.len().saturating_sub(1)
        } else {
            0
        };
    }

    /// Follows the end, or not.
    pub fn set_follow(&mut self, follow: bool) {
        self.follow = follow;
        if follow {
            self.cursor = self.kept.len().saturating_sub(1);
        }
    }
}

/// Draws a [`Log`]'s kept lines, the cursor's in sight.
pub struct LogView<'a> {
    log: &'a Log,
    theme: &'a Theme,
    focused: bool,
}

impl<'a> LogView<'a> {
    /// `log` in `theme`.
    #[must_use]
    pub const fn new(log: &'a Log, theme: &'a Theme) -> Self {
        Self {
            log,
            theme,
            focused: false,
        }
    }

    /// Focused: the cursor's line reversed.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

impl Widget for LogView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let rows = usize::from(area.height);
        let log = self.log;
        let top = log.cursor.saturating_sub(rows.saturating_sub(1));
        let width = usize::from(area.width);
        for (y, at) in (area.y..area.bottom()).zip(top..log.kept()) {
            let Some(line) = log.kept_line(at) else {
                break;
            };
            let on = self.focused && at == log.cursor;
            let base = if on {
                self.theme.plain().add_modifier(Modifier::REVERSED)
            } else {
                self.theme.plain()
            };
            if on {
                buf.set_style(Rect::new(area.x, y, area.width, 1), base);
            }
            let tag = Theme::coloured(line.level.colour(self.theme)).add_modifier(Modifier::BOLD);
            buf.set_stringn(
                area.x,
                y,
                line.level.tag(),
                width,
                if on { base } else { tag },
            );
            if width > 6 {
                buf.set_stringn(area.x + 6, y, &line.text, width - 6, base);
            }
            // The filter's first match, marked.
            if !log.filter.is_empty()
                && let Some(found) = find_ignoring_case(&line.text, &log.filter)
            {
                let before = unicode_width::UnicodeWidthStr::width(&line.text[..found]);
                let x = 6 + before;
                if x < width {
                    let wide = unicode_width::UnicodeWidthStr::width(log.filter.as_str());
                    let mark = Rect::new(
                        area.x + u16::try_from(x).unwrap_or(0),
                        y,
                        u16::try_from(wide.min(width - x)).unwrap_or(0),
                        1,
                    );
                    buf.set_style(
                        mark,
                        Theme::coloured(self.theme.warning).add_modifier(Modifier::BOLD),
                    );
                }
            }
        }
    }
}

/// A log as a part of a pane, with its keys.
pub struct LogWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    log: Log,
    theme: Theme,
    typing: Option<String>,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
    /// The rows last drawn: what half a page and a page move.
    page: usize,
}

impl<A: i3tui_tiles::App> LogWidget<A> {
    /// `log`, in `theme`.
    #[must_use]
    pub fn new(log: Log, theme: Theme) -> Self {
        Self {
            log,
            theme,
            typing: None,
            actions: std::rc::Rc::new(Self::actions()),
            page: 1,
        }
    }

    /// Its log.
    #[must_use]
    pub const fn log(&self) -> &Log {
        &self.log
    }

    /// Its log, to push lines to.
    pub const fn log_mut(&mut self) -> &mut Log {
        &mut self.log
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("log")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            // Up stops following; the last line follows the end.
            .bind_all(i3tui_tiles::keymap::row_navigation(), Self::moved)
            .bind(
                Bind::act("f", "follow", "follow the end, or not"),
                Self::moved,
            )
            .bind_all(
                [
                    Bind::act("e", "level-error", "errors shown, or not"),
                    Bind::act("w", "level-warn", "warnings shown, or not"),
                    Bind::act("i", "level-info", "info shown, or not"),
                    Bind::act("d", "level-debug", "debug shown, or not"),
                    Bind::act("t", "level-trace", "trace shown, or not"),
                    Bind::act("/", "filter", "keep the lines holding a text").enters_mode("filter"),
                    Bind::act("Esc", "filter-clear", "every line, no filter"),
                ],
                Self::filtered,
            )
            .mode(i3tui_tiles::ModeMap::new("filter", "FILTER").text())
            .bind_all(
                [
                    Bind::act("Enter", "filter-end", "keep it"),
                    Bind::act("Backspace", "filter-back", "delete a character"),
                ],
                Self::filtered,
            )
            .also(Bind::act("Esc", "filter-clear", "no filter"))
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if let Some(moved) = i3tui_tiles::keymap::Move::of(&act.action, act.count, self.page) {
            match moved {
                i3tui_tiles::keymap::Move::By(by) => self.log.step(by),
                i3tui_tiles::keymap::Move::First => self.log.to_end(false),
                i3tui_tiles::keymap::Move::Last => self.log.to_end(true),
                i3tui_tiles::keymap::Move::Row(n) => {
                    // To row n: the first, then n on.
                    self.log.to_end(false);
                    let by = isize::try_from(n).unwrap_or(isize::MAX);
                    self.log.step(by);
                }
            }
            return i3tui_tiles::Outcome::Handled;
        }
        let follow = !self.log.following();
        self.log.set_follow(follow);
        pane.say(if follow { "following" } else { "held" });
        i3tui_tiles::Outcome::Handled
    }

    fn filtered(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let level = match act.action.as_str() {
            "level-error" => Some(Level::Error),
            "level-warn" => Some(Level::Warn),
            "level-info" => Some(Level::Info),
            "level-debug" => Some(Level::Debug),
            "level-trace" => Some(Level::Trace),
            _ => None,
        };
        if let Some(level) = level {
            self.log.toggle(level);
            let shown = if self.log.shows(level) {
                "shown"
            } else {
                "hidden"
            };
            pane.say(format!("{} {shown}", level.tag().trim()));
            return i3tui_tiles::Outcome::Handled;
        }
        match act.action.as_str() {
            "filter" => self.typing = Some(String::new()),
            "type" => {
                if let (Some(line), Some(c)) = (self.typing.as_mut(), act.text) {
                    line.push(c);
                    let line = line.clone();
                    self.log.set_filter(&line);
                }
            }
            "filter-back" => {
                if let Some(line) = self.typing.as_mut() {
                    line.pop();
                    let line = line.clone();
                    self.log.set_filter(&line);
                }
            }
            "filter-end" => {
                self.typing = None;
                pane.set_mode("normal");
            }
            _ => {
                self.typing = None;
                self.log.set_filter("");
                pane.set_mode("normal");
            }
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for LogWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        self.page = usize::from(area.height);
        // A filter being typed: on the last line.
        let body = match &self.typing {
            Some(typed) if area.height > 1 => {
                let y = area.bottom() - 1;
                buf.set_stringn(
                    area.x,
                    y,
                    format!("/{typed}"),
                    usize::from(area.width),
                    self.theme.plain(),
                );
                Rect {
                    height: area.height - 1,
                    ..area
                }
            }
            _ => area,
        };
        LogView::new(&self.log, &self.theme)
            .focused(view.focused)
            .render(body, buf);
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
            return self.filtered(act, pane);
        }
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn status(&self) -> Option<String> {
        let shown: Vec<&str> = Level::ALL
            .iter()
            .filter(|level| self.log.shows(**level))
            .map(|level| level.tag().trim())
            .collect();
        Some(format!(
            "{} of {} · {} · {}",
            self.log.kept(),
            self.log.len(),
            shown.join(" "),
            if self.log.following() {
                "following"
            } else {
                "held"
            }
        ))
    }
}

/// Where `lower` (lower case) first matches in `text` ignoring case: a
/// place in `text` itself, on a character's boundary, since lowering can
/// change a string's length (the Kelvin sign is three bytes, `k` one).
/// The line is lowered once, each lowered byte knowing the character it
/// came from: linear, as it runs for every line drawn.
fn find_ignoring_case(text: &str, lower: &str) -> Option<usize> {
    let lowered = text.to_lowercase();
    if text.is_ascii() {
        // Each character lowered in place: the same places in both.
        return lowered.find(lower);
    }
    let mut from = Vec::with_capacity(lowered.len());
    for (at, c) in text.char_indices() {
        let wide: usize = c.to_lowercase().map(char::len_utf8).sum();
        from.extend(std::iter::repeat_n(at, wide));
    }
    let found = lowered.find(lower)?;
    from.get(found).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_match_after_a_kelvin_sign_is_found_where_it_is() {
        assert_eq!(
            find_ignoring_case("\u{212A}\u{212A} error", "error"),
            Some(7)
        );
        assert_eq!(find_ignoring_case("an ERROR here", "error"), Some(3));
        assert_eq!(find_ignoring_case("none", "error"), None);
    }

    #[test]
    fn levels_are_read_from_a_line_s_first_words() {
        assert_eq!(Level::of_line("2026-12-02 ERROR db lost"), Level::Error);
        assert_eq!(Level::of_line("[warn] slow"), Level::Warn);
        assert_eq!(Level::of_line("level=debug msg=x"), Level::Debug);
        assert_eq!(Level::of_line("nothing said"), Level::Info);
    }

    #[test]
    fn a_full_log_drops_its_oldest_and_keeps_its_filter_in_step() {
        let mut log = Log::new(3);
        for n in 0..5 {
            log.push(
                if n % 2 == 0 {
                    Level::Error
                } else {
                    Level::Info
                },
                &format!("line {n}"),
            );
        }
        assert_eq!(log.len(), 3, "the cap");
        log.toggle(Level::Info);
        assert_eq!(log.kept(), 2, "lines 2 and 4, errors");
        assert_eq!(log.kept_line(0).map(|line| line.number), Some(3));
        log.push(Level::Error, "line 5");
        log.push(Level::Info, "line 6");
        assert_eq!(log.kept(), 2, "line 2 dropped with its line; 4 and 5");
        assert_eq!(log.cursor(), 1, "following: on the last kept");
    }

    #[test]
    fn up_stops_following_and_a_filter_keeps_the_cursor_on_its_line() {
        let mut log = Log::new(MILLION);
        for n in 0..10 {
            log.push(Level::Info, &format!("order {n}"));
        }
        log.step(-3);
        assert!(!log.following());
        assert_eq!(log.cursor(), 6);
        log.push(Level::Info, "order 10");
        assert_eq!(log.cursor(), 6, "held: new lines do not move it");
        log.set_filter("ORDER 1");
        assert_eq!(log.kept(), 2, "1 and 10");
        log.to_end(true);
        assert!(log.following());
    }

    #[test]
    fn a_line_is_drawn_its_tag_in_its_colour_its_match_marked() {
        let theme = Theme::default();
        let mut log = Log::new(10);
        log.push(Level::Warn, "cache nearly full");
        log.set_filter("full");
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 1));
        LogView::new(&log, &theme).render(buf.area, &mut buf);
        let row: String = (0..30).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(row.trim_end(), "WARN  cache nearly full");
        assert_eq!(buf[(0, 0)].fg, theme.warning.colour());
        assert!(buf[(19, 0)].modifier.contains(Modifier::BOLD), "the match");
    }

    #[test]
    fn every_key_does_something() {
        let actions = LogWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
