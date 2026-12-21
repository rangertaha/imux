//! A timer in large seven-segment digits: counting down to zero, or up
//! like a stopwatch, in ctm's accent on a clear display, as a countdown
//! clock on the screen of a thriller.
//!
//! [`Timer`] is the model, pure: the time is handed to it. It counts down
//! from a duration (or to a deadline) or up from zero; it starts, pauses,
//! resumes and restarts, and takes time added or taken off. Asked what
//! happened since it was last asked ([`Timer::tick`]), it says: a
//! [`Signal::Zero`] once when a countdown reaches zero, a [`Signal::Mark`]
//! once as it passes each mark set (ten seconds left, say).
//!
//! [`TimerView`] draws it as large as its area allows: each digit's
//! segments built of half blocks (`▀` `▄` `█`), so a stroke is one cell
//! wide and half a cell tall alike; only lit segments drawn, on a clear
//! display; `HH:MM:SS`, with tenths and a caption when asked. With too
//! little room it is plain text. At zero the digits flash in the danger
//! colour for a few seconds.
//!
//! ```
//! use std::time::{Duration, Instant};
//! use imux_widgets::timer::{Signal, Timer};
//!
//! let start = Instant::now();
//! let mut timer = Timer::countdown(Duration::from_secs(30), start);
//! timer.signal_at(Duration::from_secs(10));
//! assert_eq!(timer.shown(start + Duration::from_secs(12)), Duration::from_secs(18));
//! assert_eq!(timer.tick(start + Duration::from_secs(21)), [Signal::Mark(Duration::from_secs(10))]);
//! assert_eq!(timer.tick(start + Duration::from_secs(31)), [Signal::Zero]);
//! assert!(timer.tick(start + Duration::from_secs(40)).is_empty(), "each once");
//! ```

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use crate::progress::filled;
use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::Widget;

/// How long the digits flash once a countdown reaches zero.
pub const FLASH: Duration = Duration::from_secs(4);

/// How often the flash turns the digits on and off.
const BLINK: Duration = Duration::from_millis(250);

/// What a [`Timer`] says happened, each once until it restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// A countdown reached zero.
    Zero,
    /// It passed a mark set with [`Timer::signal_at`]: so much left, on a
    /// countdown; so much gone, counting up.
    Mark(Duration),
}

/// Which way it counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Down from this, to zero.
    Down(Duration),
    /// Up from zero.
    Up,
}

/// A countdown or a stopwatch.
#[derive(Debug, Clone, PartialEq)]
pub struct Timer {
    way: Way,
    /// The time counted before the last start.
    counted: Duration,
    /// When it last started, while it runs.
    since: Option<Instant>,
    /// The marks set, and whether each has been signalled.
    marks: Vec<(Duration, bool)>,
    /// When it reached zero, once it has: the flash counts from it.
    zero_at: Option<Instant>,
}

impl Timer {
    /// A countdown from `from`, running from `now`.
    #[must_use]
    pub const fn countdown(from: Duration, now: Instant) -> Self {
        Self {
            way: Way::Down(from),
            counted: Duration::ZERO,
            since: Some(now),
            marks: Vec::new(),
            zero_at: None,
        }
    }

    /// A countdown to `deadline`, running from `now`: zero already when
    /// it has passed.
    #[must_use]
    pub fn until(deadline: Instant, now: Instant) -> Self {
        Self::countdown(deadline.saturating_duration_since(now), now)
    }

    /// A stopwatch, counting up from zero, running from `now`.
    #[must_use]
    pub const fn stopwatch(now: Instant) -> Self {
        Self {
            way: Way::Up,
            counted: Duration::ZERO,
            since: Some(now),
            marks: Vec::new(),
            zero_at: None,
        }
    }

    /// Signals [`Signal::Mark`] as it passes `at`: so much left counting
    /// down, so much gone counting up. A countdown that starts at or below
    /// `at` never passes it: no signal.
    pub fn signal_at(&mut self, at: Duration) {
        self.marks.push((at, self.starts_past(at)));
    }

    /// Whether a countdown starts at or below mark `at`, never passing it.
    fn starts_past(&self, at: Duration) -> bool {
        matches!(self.way, Way::Down(from) if at >= from)
    }

    /// How much it has counted by `now`.
    fn counted(&self, now: Instant) -> Duration {
        self.counted
            + self
                .since
                .map_or(Duration::ZERO, |since| now.saturating_duration_since(since))
    }

    /// What it shows at `now`: the time left counting down (never below
    /// zero), the time gone counting up.
    #[must_use]
    pub fn shown(&self, now: Instant) -> Duration {
        match self.way {
            Way::Down(from) => from.saturating_sub(self.counted(now)),
            Way::Up => self.counted(now),
        }
    }

    /// How much of a countdown's time is left at `now`, from 1 at its
    /// start to 0 at zero; none counting up, which has no end.
    #[must_use]
    pub fn left_fraction(&self, now: Instant) -> Option<f64> {
        let Way::Down(from) = self.way else {
            return None;
        };
        if from.is_zero() {
            return Some(0.0);
        }
        Some(self.shown(now).as_secs_f64() / from.as_secs_f64())
    }

    /// Whether it counts down.
    #[must_use]
    pub const fn counts_down(&self) -> bool {
        matches!(self.way, Way::Down(_))
    }

    /// Whether it is running.
    #[must_use]
    pub const fn running(&self) -> bool {
        self.since.is_some()
    }

    /// Stops it at `now`, keeping what it counted.
    pub fn pause(&mut self, now: Instant) {
        self.counted = self.counted(now);
        self.since = None;
    }

    /// Runs it again from `now`.
    pub fn resume(&mut self, now: Instant) {
        if self.since.is_none() {
            self.since = Some(now);
        }
    }

    /// Pauses it when running, else resumes it.
    pub fn toggle(&mut self, now: Instant) {
        if self.running() {
            self.pause(now);
        } else {
            self.resume(now);
        }
    }

    /// Back to its start, running from `now`, its marks to signal again.
    pub fn restart(&mut self, now: Instant) {
        self.counted = Duration::ZERO;
        self.since = Some(now);
        self.zero_at = None;
        let marks: Vec<bool> = self
            .marks
            .iter()
            .map(|mark| self.starts_past(mark.0))
            .collect();
        for (mark, past) in self.marks.iter_mut().zip(marks) {
            mark.1 = past;
        }
    }

    /// Adds `more` to a countdown's time (or takes it off: `less`), as of
    /// `now`. A countdown given time again after zero counts on, and
    /// signals zero again when it gets there.
    pub fn add(&mut self, more: Duration, now: Instant) {
        if let Way::Down(from) = self.way {
            self.hold_at(from, now);
            self.way = Way::Down(from + more);
            if !self.shown(now).is_zero() {
                self.zero_at = None;
            }
            self.rearm(now);
        }
    }

    /// Takes `less` off a countdown's time, as of `now` (not below zero).
    pub fn take(&mut self, less: Duration, now: Instant) {
        if let Way::Down(from) = self.way {
            let from = from.saturating_sub(less);
            self.hold_at(from, now);
            self.way = Way::Down(from);
        }
    }

    /// What it counted by `now` held to `most`: a countdown past its zero
    /// (or with time taken off past it) is at zero, not some time beyond
    /// it, so time added counts from zero and its length stays its own
    /// (what a restart counts down from).
    fn hold_at(&mut self, most: Duration, now: Instant) {
        if self.counted(now) > most {
            self.counted = most;
            if self.since.is_some() {
                self.since = Some(now);
            }
        }
    }

    /// Marks not yet reached at `now` signal again.
    fn rearm(&mut self, now: Instant) {
        let shown = self.shown(now);
        let down = self.counts_down();
        for mark in &mut self.marks {
            let passed = if down {
                shown <= mark.0
            } else {
                shown >= mark.0
            };
            mark.1 = passed && mark.1;
        }
    }

    /// What happened by `now` since it was last asked: each mark passed,
    /// then zero, each said once.
    pub fn tick(&mut self, now: Instant) -> Vec<Signal> {
        let shown = self.shown(now);
        let down = self.counts_down();
        let mut said = Vec::new();
        for mark in &mut self.marks {
            let passed = if down {
                shown <= mark.0
            } else {
                shown >= mark.0
            };
            if passed && !mark.1 && !(down && mark.0.is_zero()) {
                mark.1 = true;
                said.push(Signal::Mark(mark.0));
            }
        }
        if down && shown.is_zero() && self.zero_at.is_none() {
            // When it got there, not when it was asked: the flash is its.
            let over = self.counted(now).saturating_sub(match self.way {
                Way::Down(from) => from,
                Way::Up => Duration::ZERO,
            });
            self.zero_at = Some(now.checked_sub(over).unwrap_or(now));
            said.push(Signal::Zero);
        }
        said
    }

    /// Whether, at `now`, its digits are flashing (a countdown just at
    /// zero), and whether they are lit in this beat of the flash.
    #[must_use]
    pub fn flashing(&self, now: Instant) -> Option<bool> {
        let since = now.saturating_duration_since(self.zero_at?);
        (since < FLASH).then(|| (since.as_millis() / BLINK.as_millis()).is_multiple_of(2))
    }
}

/// The segments of a digit, a bit each: a top, b top right, c bottom
/// right, d bottom, e bottom left, f top left, g middle.
const SEGMENTS: [u8; 10] = [
    0b011_1111, // 0: a b c d e f
    0b000_0110, // 1: b c
    0b101_1011, // 2: a b d e g
    0b100_1111, // 3: a b c d g
    0b110_0110, // 4: b c f g
    0b110_1101, // 5: a c d f g
    0b111_1101, // 6: a c d e f g
    0b000_0111, // 7: a b c
    0b111_1111, // 8: all
    0b110_1111, // 9: a b c d f g
];

/// The display's half-cell dots, lit or not, a column of rows: drawn two
/// rows a cell. Only lit segments are drawn: the background stays clear.
struct Display {
    dots: Vec<Vec<bool>>,
}

impl Display {
    /// A dark display, `width` cells by `height` half cells.
    fn new(width: usize, height: usize) -> Self {
        Self {
            dots: vec![vec![false; width]; height],
        }
    }

    /// Lights the dot at `x`, `y`.
    fn light(&mut self, x: usize, y: usize) {
        if let Some(dot) = self.dots.get_mut(y).and_then(|row| row.get_mut(x)) {
            *dot = true;
        }
    }

    /// Draws digit `digit` at `x`, its segments `size` dots long.
    fn digit(&mut self, x: usize, digit: u8, size: usize) {
        let lit = SEGMENTS.get(usize::from(digit)).copied().unwrap_or(0);
        let on = |segment: u8| lit & (1 << segment) != 0;
        let middle = size + 1;
        let bottom = 2 * size + 2;
        for i in 1..=size {
            let dots = [
                (on(0), x + i, 0),                 // a
                (on(1), x + size + 1, i),          // b
                (on(2), x + size + 1, middle + i), // c
                (on(3), x + i, bottom),            // d
                (on(4), x, middle + i),            // e
                (on(5), x, i),                     // f
                (on(6), x + i, middle),            // g
            ];
            for (lit, dx, dy) in dots {
                if lit {
                    self.light(dx, dy);
                }
            }
        }
    }

    /// Draws a colon at `x`: a dot a third and two thirds of the way down.
    fn colon(&mut self, x: usize, size: usize) {
        let height = 2 * size + 3;
        self.light(x, height / 3);
        self.light(x, height - 1 - height / 3);
    }

    /// Draws a point at `x`, on the bottom line.
    fn point(&mut self, x: usize, size: usize) {
        self.light(x, 2 * size + 2);
    }

    /// Puts its lit dots in `buf` from `x`, `y`, in `colour`: two dots a
    /// cell, a half block (`▀` `▄`) or a full one; a dark cell is left as
    /// it is.
    fn draw(&self, buf: &mut Buffer, x: u16, y: u16, colour: Color) {
        let style = Style::new().fg(colour);
        for (row, pair) in self.dots.chunks(2).enumerate() {
            let top = &pair[0];
            let dark = vec![false; top.len()];
            let bottom = pair.get(1).unwrap_or(&dark);
            for (column, (&up, &down)) in top.iter().zip(bottom).enumerate() {
                let symbol = match (up, down) {
                    (true, true) => "█",
                    (true, false) => "▀",
                    (false, true) => "▄",
                    (false, false) => continue,
                };
                let (Ok(dx), Ok(dy)) = (u16::try_from(column), u16::try_from(row)) else {
                    continue;
                };
                buf[(x + dx, y + dy)].set_symbol(symbol).set_style(style);
            }
        }
    }
}

/// The characters a time is shown in: digits, `:` and `.`.
fn characters(shown: Duration, tenths: bool) -> String {
    let secs = shown.as_secs();
    let mut text = format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
    if tenths {
        let _ = write!(text, ".{}", shown.subsec_millis() / 100);
    }
    text
}

/// The width in cells of `text` drawn with segments `size` dots long: a
/// digit `size + 2` and a cell between digits, a colon or point one with
/// a cell either side.
fn width_of(text: &str, size: usize) -> usize {
    let mut width = 0;
    let mut first = true;
    for c in text.chars() {
        if !first {
            width += 1;
        }
        first = false;
        width += if c.is_ascii_digit() { size + 2 } else { 1 };
    }
    width
}

/// A [`Timer`] drawn in large seven-segment digits, centred in its area.
#[derive(Debug, Clone, Copy)]
pub struct TimerView<'a> {
    timer: &'a Timer,
    theme: &'a Theme,
    now: Instant,
    tenths: bool,
    label: Option<&'a str>,
    bar: bool,
    colour: Option<Color>,
}

impl<'a> TimerView<'a> {
    /// `timer` drawn in `theme` as it is at `now`, in the theme's accent
    /// (`focused`), as the rest of ctm draws its accents.
    #[must_use]
    pub const fn new(timer: &'a Timer, theme: &'a Theme, now: Instant) -> Self {
        Self {
            timer,
            theme,
            now,
            tenths: false,
            label: None,
            bar: false,
            colour: None,
        }
    }

    /// Shows tenths of a second after the seconds.
    #[must_use]
    pub const fn tenths(mut self, shown: bool) -> Self {
        self.tenths = shown;
        self
    }

    /// A progress bar under the digits, as wide as them, of a
    /// countdown's time left: full at its start, empty at zero, in the
    /// digits' colour. None for a stopwatch.
    #[must_use]
    pub const fn progress(mut self, shown: bool) -> Self {
        self.bar = shown;
        self
    }

    /// A caption under the digits.
    #[must_use]
    pub const fn label(mut self, label: &'a str) -> Self {
        self.label = Some(label);
        self
    }

    /// Its digits in `colour` rather than the theme's accent.
    #[must_use]
    pub const fn colour(mut self, colour: Color) -> Self {
        self.colour = Some(colour);
        self
    }

    /// The largest segment length that fits `width` by `height` cells,
    /// for `text`: none when even the smallest does not.
    fn size_for(text: &str, width: usize, height: usize) -> Option<usize> {
        (1..=12)
            .rev()
            .find(|size| width_of(text, *size) <= width && (2 * size + 3).div_ceil(2) <= height)
    }
}

impl Widget for TimerView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let text = characters(self.timer.shown(self.now), self.tenths);
        let flash = self.timer.flashing(self.now);
        // The digits' colour; none in the flash's off beat (not drawn).
        let lit = match flash {
            Some(true) => Some(self.theme.danger.colour()),
            Some(false) => None,
            None => Some(self.colour.unwrap_or(self.theme.focused.colour())),
        };
        let fraction = self.timer.left_fraction(self.now).filter(|_| self.bar);
        let caption = usize::from(self.label.is_some());
        // Under the digits: the bar, then the caption.
        let under = caption + usize::from(fraction.is_some());
        let room = usize::from(area.height).saturating_sub(under);
        let width = usize::from(area.width);
        let centre =
            |cells: usize| area.x + u16::try_from(width.saturating_sub(cells) / 2).unwrap_or(0);
        let Some(size) = Self::size_for(&text, width, room) else {
            // No room for segments: the time as text, in the same colour.
            if let Some(lit) = lit {
                buf.set_stringn(
                    centre(text.len()),
                    area.y,
                    &text,
                    width,
                    Style::new().fg(lit),
                );
            }
            return;
        };
        let wide = width_of(&text, size);
        let mut display = Display::new(wide, 2 * size + 3);
        let mut x = 0;
        for c in text.chars() {
            match c {
                ':' => display.colon(x, size),
                '.' => display.point(x, size),
                digit => {
                    let value = digit.to_digit(10).and_then(|d| u8::try_from(d).ok());
                    display.digit(x, value.unwrap_or(0), size);
                }
            }
            x += if c.is_ascii_digit() { size + 2 } else { 1 } + 1;
        }
        let tall = u16::try_from((2 * size + 3).div_ceil(2)).unwrap_or(0);
        let under = u16::try_from(under).unwrap_or(0);
        let top = area.y + (area.height.saturating_sub(tall + under)) / 2;
        if let Some(lit) = lit {
            display.draw(buf, centre(wide), top, lit);
        }
        let mut below = top + tall;
        if let Some(fraction) = fraction {
            let fill = Style::new().fg(lit.unwrap_or(self.theme.muted.colour()));
            let track = Style::new().fg(self.theme.muted.colour());
            let left = centre(wide);
            for (at, (symbol, style)) in filled(fraction, wide, fill, track).into_iter().enumerate()
            {
                let x = left + u16::try_from(at).unwrap_or(0);
                if x < area.right() {
                    buf[(x, below)].set_symbol(symbol).set_style(style);
                }
            }
            below += 1;
        }
        if let Some(label) = self.label {
            // Centred by its cells, a wide character two: kept inside.
            let cut = crate::text::fit(label, width);
            crate::put_in(
                buf,
                area,
                (centre(crate::text::width(&cut)), below),
                &cut,
                width,
                self.theme.dim(),
            );
        }
    }
}

/// A timer as a ctm widget: [`TimerView`] as a part of a pane, with its
/// keys: Space pauses and resumes, `r` restarts, `+` and `-` add or take
/// off a minute, `.` shows tenths, `p` the progress bar. The signals that
/// come due as it is drawn are kept for the application to take
/// ([`Clock::take_signals`]).
pub struct Clock<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    timer: Timer,
    theme: Theme,
    tenths: bool,
    bar: bool,
    label: Option<String>,
    signals: Vec<Signal>,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> Clock<A> {
    /// `timer`, drawn in `theme`.
    #[must_use]
    pub fn new(timer: Timer, theme: Theme) -> Self {
        Self {
            timer,
            theme,
            tenths: false,
            bar: false,
            label: None,
            signals: Vec::new(),
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// With the progress bar under the digits.
    #[must_use]
    pub const fn with_bar(mut self, shown: bool) -> Self {
        self.bar = shown;
        self
    }

    /// With a caption under the digits.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Its timer.
    #[must_use]
    pub const fn timer(&self) -> &Timer {
        &self.timer
    }

    /// The signals come due since they were last taken.
    pub fn take_signals(&mut self) -> Vec<Signal> {
        std::mem::take(&mut self.signals)
    }

    /// Its keys and what each does.
    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("clock")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL"))
            .bind(Bind::act("Space", "pause", "pause or go on"), Self::pause)
            .bind(Bind::act("r", "restart", "start again"), Self::restart)
            .bind(Bind::act("+", "more", "a minute more"), Self::change)
            .bind(Bind::act("-", "less", "a minute less"), Self::change)
            .bind(Bind::act(".", "tenths", "tenths of a second"), Self::shown)
            .bind(Bind::act("p", "bar", "the progress bar"), Self::shown)
    }

    /// Space: pauses it, or runs it on.
    fn pause(
        &mut self,
        _act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        self.timer.toggle(Instant::now());
        i3tui_tiles::Outcome::Handled
    }

    /// `r`: starts it again.
    fn restart(
        &mut self,
        _act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        self.timer.restart(Instant::now());
        i3tui_tiles::Outcome::Handled
    }

    /// `+` a minute more, `-` a minute less.
    fn change(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let minute = Duration::from_secs(60);
        if act.action == "more" {
            self.timer.add(minute, Instant::now());
        } else {
            self.timer.take(minute, Instant::now());
        }
        i3tui_tiles::Outcome::Handled
    }

    /// `.` tenths, `p` the progress bar: shown or not.
    fn shown(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if act.action == "tenths" {
            self.tenths = !self.tenths;
        } else {
            self.bar = !self.bar;
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for Clock<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &i3tui_tiles::PaneView<'_>) {
        let now = Instant::now();
        self.signals.extend(self.timer.tick(now));
        let mut view = TimerView::new(&self.timer, &self.theme, now)
            .tenths(self.tenths)
            .progress(self.bar);
        if let Some(label) = &self.label {
            view = view.label(label);
        }
        view.render(area, buf);
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    /// Running, or flashing at zero: its digits change.
    fn animating(&self) -> bool {
        self.timer.running() || self.timer.flashing(Instant::now()).is_some()
    }

    fn status(&self) -> Option<String> {
        Some(
            if self.timer.running() {
                "running"
            } else {
                "paused"
            }
            .to_owned(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn screen(timer: &Timer, now: Instant, width: u16, height: u16) -> Vec<String> {
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        TimerView::new(timer, &theme, now).render(buf.area, &mut buf);
        (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn a_caption_of_wide_characters_stays_inside_its_area() {
        let theme = Theme::default();
        let now = Instant::now();
        let timer = Timer::countdown(secs(60), now);
        // Drawn in the left 30 columns of 40: nothing past column 30.
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 6));
        TimerView::new(&timer, &theme, now)
            .label(&"漢".repeat(15))
            .render(Rect::new(0, 0, 30, 6), &mut buf);
        for y in 0..6 {
            for x in 30..40 {
                assert_eq!(buf[(x, y)].symbol(), " ", "({x}, {y})");
            }
        }
    }

    #[test]
    fn the_clock_widget_s_keys_all_do_something_and_its_signals_are_kept() {
        use i3tui_tiles::widget::Widget;
        let start = Instant::now();
        let mut clock: Clock =
            Clock::new(Timer::countdown(Duration::ZERO, start), Theme::default());
        let actions = Clock::<i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
        let keys: Vec<String> = actions.keymaps().modes[0]
            .binds
            .iter()
            .map(i3tui_tiles::Bind::keys_text)
            .collect();
        assert_eq!(keys, ["Space", "r", "+", "-", ".", "p"]);
        // A countdown from nothing: zero comes due as it is drawn, kept
        // for the application to take, once.
        let book = i3tui_tiles::metrics::Book::default();
        let model = i3tui_tiles::Table::default();
        let view = i3tui_tiles::PaneView {
            id: i3tui_tiles::Tree::new().new_pane(),
            name: "clock 1",
            focused: true,
            model: &model,
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 5));
        clock.render(buf.area, &mut buf, &view);
        assert_eq!(clock.take_signals(), [Signal::Zero]);
        assert_eq!(clock.take_signals(), Vec::<Signal>::new());
        assert_eq!(
            Widget::<i3tui_tiles::NoApp>::status(&clock).as_deref(),
            Some("running")
        );
    }

    #[test]
    fn a_countdown_pauses_resumes_and_takes_time_added() {
        let start = Instant::now();
        let mut timer = Timer::countdown(secs(60), start);
        timer.pause(start + secs(10));
        assert_eq!(timer.shown(start + secs(30)), secs(50), "paused");
        timer.resume(start + secs(30));
        assert_eq!(timer.shown(start + secs(40)), secs(40));
        timer.add(secs(60), start + secs(40));
        assert_eq!(timer.shown(start + secs(40)), secs(100));
        timer.take(secs(200), start + secs(40));
        assert_eq!(
            timer.shown(start + secs(40)),
            Duration::ZERO,
            "never below zero"
        );
        timer.restart(start + secs(50));
        assert_eq!(timer.shown(start + secs(50)), timer.shown(start + secs(50)));
        assert!(timer.running());
    }

    #[test]
    fn time_added_or_taken_past_zero_counts_from_zero_and_keeps_its_length() {
        let start = Instant::now();
        // Seventy seconds past zero, a minute added: a minute left.
        let mut timer = Timer::countdown(secs(60), start);
        timer.add(secs(60), start + secs(130));
        assert_eq!(timer.shown(start + secs(130)), secs(60));
        assert_eq!(timer.shown(start + secs(150)), secs(40));
        // Past zero, ten seconds taken: a restart counts down from fifty.
        let mut timer = Timer::countdown(secs(60), start);
        timer.take(secs(10), start + secs(100));
        assert_eq!(timer.shown(start + secs(100)), Duration::ZERO);
        timer.restart(start + secs(100));
        assert_eq!(timer.shown(start + secs(100)), secs(50));
    }

    #[test]
    fn zero_and_each_mark_are_signalled_once_and_again_after_a_restart() {
        let start = Instant::now();
        let mut timer = Timer::countdown(secs(20), start);
        timer.signal_at(secs(10));
        timer.signal_at(secs(5));
        assert_eq!(timer.tick(start + secs(9)), [] as [Signal; 0]);
        // Both marks passed in one gap: both said, then zero.
        assert_eq!(
            timer.tick(start + secs(21)),
            [Signal::Mark(secs(10)), Signal::Mark(secs(5)), Signal::Zero]
        );
        assert_eq!(timer.tick(start + secs(22)), [] as [Signal; 0]);
        timer.restart(start + secs(30));
        assert_eq!(timer.tick(start + secs(41)), [Signal::Mark(secs(10))]);
        // Time added after zero: zero again when it gets there.
        let mut timer = Timer::countdown(secs(5), start);
        assert_eq!(timer.tick(start + secs(6)), [Signal::Zero]);
        timer.add(secs(5), start + secs(6));
        assert_eq!(timer.tick(start + secs(11)), [Signal::Zero]);
    }

    #[test]
    fn a_mark_a_countdown_starts_below_is_never_signalled() {
        let start = Instant::now();
        let mut timer = Timer::countdown(secs(3), start);
        timer.signal_at(secs(10));
        assert_eq!(
            timer.tick(start + secs(4)),
            [Signal::Zero],
            "no mark it never passed"
        );
        timer.restart(start + secs(5));
        assert_eq!(timer.tick(start + secs(9)), [Signal::Zero]);
    }

    #[test]
    fn a_stopwatch_counts_up_and_signals_its_marks() {
        let start = Instant::now();
        let mut timer = Timer::stopwatch(start);
        timer.signal_at(secs(90));
        assert_eq!(timer.shown(start + secs(75)), secs(75));
        assert_eq!(timer.tick(start + secs(91)), [Signal::Mark(secs(90))]);
        assert!(
            timer.tick(start + secs(10_000)).is_empty(),
            "no zero counting up"
        );
    }

    #[test]
    fn zero_flashes_from_when_it_was_reached() {
        let start = Instant::now();
        let mut timer = Timer::countdown(secs(10), start);
        assert_eq!(timer.flashing(start + secs(10)), None, "not until said");
        // Asked late: the flash counts from zero, not from the asking.
        timer.tick(start + secs(12));
        assert_eq!(timer.flashing(start + secs(12)), Some(true));
        assert_eq!(
            timer.flashing(start + Duration::from_millis(12_300)),
            Some(false)
        );
        assert_eq!(
            timer.flashing(start + secs(15)),
            None,
            "over after four seconds"
        );
    }

    #[test]
    fn a_digit_is_its_lit_segments_alone_in_half_blocks() {
        let mut display = Display::new(3, 5);
        display.digit(0, 1, 1);
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 3));
        display.draw(&mut buf, 0, 0, Color::Yellow);
        let rows: Vec<String> = (0..3)
            .map(|y| (0..3).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        // A 1: b and c alone; nothing where the dark segments are.
        assert_eq!(rows, ["  ▄", "  ▄", "   "]);
        assert_eq!(buf[(2, 0)].fg, Color::Yellow);
        assert_eq!(buf[(1, 0)].fg, Color::Reset, "a, dark: not drawn");
        let mut display = Display::new(3, 5);
        display.digit(0, 8, 1);
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 3));
        display.draw(&mut buf, 0, 0, Color::Yellow);
        let rows: Vec<String> = (0..3)
            .map(|y| (0..3).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        assert_eq!(rows, ["▄▀▄", "▄▀▄", " ▀ "], "an 8: every segment");
        assert!(
            (0..3).all(|y| (0..3).all(|x| buf[(x, y)].bg == Color::Reset)),
            "no background anywhere"
        );
    }

    #[test]
    fn the_bar_under_the_digits_shows_the_time_left() {
        let start = Instant::now();
        let timer = Timer::countdown(secs(100), start);
        let theme = Theme::default();
        let half = start + secs(50);
        assert_eq!(timer.left_fraction(half), Some(0.5));
        // Digits at size 1: 3 rows, 27 wide; the bar on the 4th row.
        let mut buf = Buffer::empty(Rect::new(0, 0, 27, 5));
        TimerView::new(&timer, &theme, half)
            .progress(true)
            .label("left")
            .render(buf.area, &mut buf);
        let row = |y: u16| (0..27).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert_eq!(row(3).matches('█').count(), 13, "{:?}", row(3));
        assert!(row(3).contains('▌'), "half a cell: {:?}", row(3));
        assert_eq!(
            buf[(0, 3)].fg,
            theme.focused.colour(),
            "in the digits' colour, ctm's accent"
        );
        assert_eq!(row(4).trim(), "left", "the caption under the bar");
        // A stopwatch has no bar: its rows go to the digits.
        let watch = Timer::stopwatch(start);
        assert_eq!(watch.left_fraction(half), None);
        let mut buf = Buffer::empty(Rect::new(0, 0, 27, 3));
        TimerView::new(&watch, &theme, half)
            .progress(true)
            .render(buf.area, &mut buf);
        assert!(
            (0..27).any(|x| buf[(x, 0)].symbol() != " "),
            "digits, not text"
        );
    }

    #[test]
    fn the_flash_s_off_beat_draws_no_digits() {
        let start = Instant::now();
        let mut timer = Timer::countdown(secs(1), start);
        timer.tick(start + secs(1));
        let off = start + Duration::from_millis(1_300);
        assert_eq!(timer.flashing(off), Some(false));
        let lines = screen(&timer, off, 40, 5);
        assert!(lines.iter().all(|line| line.trim().is_empty()), "{lines:?}");
    }

    #[test]
    fn digits_are_as_large_as_fit_and_text_when_none_do() {
        let start = Instant::now();
        let timer = Timer::countdown(secs(3600 + 23 * 60 + 45), start);
        // Six digits, two colons, a cell between each: 27 cells at size 1.
        assert_eq!(width_of("01:23:45", 1), 27);
        assert_eq!(TimerView::size_for("01:23:45", 27, 3), Some(1));
        assert_eq!(
            TimerView::size_for("01:23:45", 80, 24),
            Some(9),
            "the width binds"
        );
        assert_eq!(
            TimerView::size_for("01:23:45", 200, 6),
            Some(4),
            "the height binds"
        );
        let lines = screen(&timer, start, 27, 3);
        assert!(
            lines.iter().all(|line| !line.contains('0')),
            "segments, not text"
        );
        // No room for segments: the time as text, centred.
        let tiny = screen(&timer, start, 30, 2);
        assert_eq!(tiny[0].trim(), "01:23:45");
        // With tenths and a caption.
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 4));
        TimerView::new(&timer, &theme, start)
            .tenths(true)
            .label("until launch")
            .render(buf.area, &mut buf);
        let last: String = (0..40).map(|x| buf[(x, 3)].symbol()).collect();
        assert!(last.contains("until launch"), "{last}");
    }
}
