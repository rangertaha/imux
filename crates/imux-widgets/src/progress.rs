//! Progress bars: how far a piece of work has come.
//!
//! [`Progress`] is the model: what is done, of how many (or of an unknown
//! total), and how fast it is going, smoothed. It is pure: the time is
//! handed to it, so it is tested without a clock. [`ProgressBar`] draws
//! one on a line in ctm's theme; [`ProgressGroup`] draws several, one
//! under another, their bars lined up.
//!
//! A bar shows, as far as there is room, its label, the bar filled to
//! the eighth of a cell, the percent (or, with no total, the count), the
//! count of the total, the rate, and the time left. With too little room
//! it leaves out the time left first, then the rate, then the count, then
//! shortens the label: the bar and its percent are the last to go. With
//! no total, a segment sweeps back and forth along the bar; a pane
//! drawing one says it is animating, so it is drawn again soon.
//!
//! ```
//! use std::time::{Duration, Instant};
//! use i3tui_tiles::Theme;
//! use imux_widgets::progress::{Progress, ProgressBar};
//! use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
//!
//! let start = Instant::now();
//! let mut export = Progress::new("Exporting", Some(40), start);
//! export.set(10, start + Duration::from_secs(2));
//! let theme = Theme::default();
//! let mut buf = Buffer::empty(Rect::new(0, 0, 60, 1));
//! ProgressBar::new(&export, &theme, start).render(buf.area, &mut buf);
//! let line: String = (0..60).map(|x| buf[(x, 0)].symbol()).collect();
//! assert!(line.starts_with("Exporting "), "{line}");
//! assert!(line.contains("25% · 10 of 40 · 5.0/s · 6s left"), "{line}");
//! ```

use std::time::{Duration, Instant};

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthStr;

/// The narrowest a bar is drawn: below it the text gives way.
pub const BAR_MIN: usize = 10;

/// How much of each new rate the smoothed rate takes (an exponentially
/// weighted moving average): low enough that the time left does not jump.
const SMOOTHING: f64 = 0.3;

/// The least time between two samples of the rate: updates closer than
/// this are counted in the next.
const SAMPLE: Duration = Duration::from_millis(250);

/// How many cells a second an indeterminate bar's segment moves.
const SWEEP: f64 = 12.0;

/// A cell filled from the left by an eighth at a time.
const EIGHTHS: [&str; 8] = [" ", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];

/// A full cell, and the track of an empty one.
const FULL: &str = "█";
const TRACK: &str = "░";

/// How far a piece of work has come.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    label: String,
    done: u64,
    total: Option<u64>,
    started: Instant,
    /// The last sample the rate was taken from: when, and how many done.
    sampled: (Instant, u64),
    /// Items a second, smoothed; none until a sample has been taken.
    rate: Option<f64>,
}

impl Progress {
    /// Work called `label`, of `total` items (none: not known), begun at
    /// `now`, nothing done.
    #[must_use]
    pub fn new(label: impl Into<String>, total: Option<u64>, now: Instant) -> Self {
        Self {
            label: label.into(),
            done: 0,
            total,
            started: now,
            sampled: (now, 0),
            rate: None,
        }
    }

    /// `done` items done at `now`: the rate is sampled again when the last
    /// sample is old enough. Fewer done than before starts the rate over.
    pub fn set(&mut self, done: u64, now: Instant) {
        let (at, then) = self.sampled;
        if done < then {
            self.sampled = (now, done);
            self.rate = None;
        } else {
            let gap = now.saturating_duration_since(at);
            if gap >= SAMPLE {
                #[allow(clippy::cast_precision_loss)]
                let new = (done - then) as f64 / gap.as_secs_f64();
                self.rate = Some(
                    self.rate
                        .map_or(new, |rate| rate + SMOOTHING * (new - rate)),
                );
                self.sampled = (now, done);
            }
        }
        self.done = done;
    }

    /// `by` more items done at `now`.
    pub fn advance(&mut self, by: u64, now: Instant) {
        self.set(self.done.saturating_add(by), now);
    }

    /// The total, once known (or no longer).
    pub fn set_total(&mut self, total: Option<u64>) {
        self.total = total;
    }

    /// Its label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// How many items are done.
    #[must_use]
    pub const fn done(&self) -> u64 {
        self.done
    }

    /// Of how many, when known.
    #[must_use]
    pub const fn total(&self) -> Option<u64> {
        self.total
    }

    /// How much is done, from 0 to 1; none with no total.
    #[must_use]
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total?;
        if total == 0 {
            return Some(1.0);
        }
        #[allow(clippy::cast_precision_loss)]
        Some((self.done as f64 / total as f64).min(1.0))
    }

    /// Whether all of it is done (never, with no total).
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.total.is_some_and(|total| self.done >= total)
    }

    /// Items a second, smoothed.
    #[must_use]
    pub const fn rate(&self) -> Option<f64> {
        self.rate
    }

    /// The time left at the smoothed rate: none with no total or no rate.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        let left = self.total?.saturating_sub(self.done);
        let rate = self.rate.filter(|rate| *rate > 0.0)?;
        #[allow(clippy::cast_precision_loss)]
        // A rate near nothing leaves more than a Duration holds: none.
        Duration::try_from_secs_f64(left as f64 / rate).ok()
    }

    /// The text after the bar, most needed first: the percent (or the
    /// count, with no total), the count of the total, the rate, the time
    /// left.
    fn parts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        match self.fraction() {
            Some(fraction) => {
                // Floored: 100% only once all is done.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let percent = (fraction * 100.0).floor() as u64;
                parts.push(format!("{percent}%"));
                if let Some(total) = self.total {
                    parts.push(format!("{} of {total}", self.done));
                }
            }
            None => parts.push(format!("{} done", self.done)),
        }
        if !self.is_done() {
            if let Some(rate) = self.rate {
                parts.push(rate_text(rate));
            }
            if let Some(left) = self.remaining() {
                parts.push(format!("{} left", duration_text(left)));
            }
        }
        parts
    }

    /// How it fits in `width` cells, its label at least `label_width`
    /// wide (to line bars up): the label, the bar's width, the text after.
    fn layout(&self, width: usize, label_width: usize) -> Layout {
        let mut parts = self.parts();
        let label = UnicodeWidthStr::width(self.label.as_str()).max(label_width);
        let tail = |parts: &[String]| -> usize {
            if parts.is_empty() {
                0
            } else {
                // " " before, " · " between.
                1 + parts.iter().map(|part| part.width()).sum::<usize>() + 3 * (parts.len() - 1)
            }
        };
        // Leave out from the least needed, keeping the first.
        while parts.len() > 1 && label + 1 + BAR_MIN + tail(&parts) > width {
            parts.pop();
        }
        // Still too wide: the label gives way, then the bar.
        let room = width.saturating_sub(tail(&parts));
        let label = label.min(room.saturating_sub(BAR_MIN + 1));
        let bar = room.saturating_sub(label + usize::from(label > 0));
        Layout {
            label: fit(&self.label, label),
            bar,
            tail: if parts.is_empty() {
                String::new()
            } else {
                format!(" {}", parts.join(" · "))
            },
        }
    }
}

/// A progress bar's line, laid out.
struct Layout {
    label: String,
    bar: usize,
    tail: String,
}

/// `rate` items a second, as shown.
fn rate_text(rate: f64) -> String {
    if rate < 10.0 {
        format!("{rate:.1}/s")
    } else {
        format!("{rate:.0}/s")
    }
}

/// `duration` as shown: `12s`, `4m 05s`, `2h 03m`.
fn duration_text(duration: Duration) -> String {
    let secs = duration.as_secs();
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
    }
}

/// `text` cut to `cells` cells, padded to them.
fn fit(text: &str, cells: usize) -> String {
    let cut = crate::text::fit(text, cells);
    let pad = cells.saturating_sub(cut.width());
    format!("{cut}{}", " ".repeat(pad))
}

/// A cell count as a buffer offset.
fn cells(count: usize) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}

/// A bar of `width` cells filled to `fraction` (0 to 1) from the left, to
/// the eighth of a cell, in `fill`, the rest a track in `track`: the bar a
/// [`ProgressBar`] draws, for other widgets to draw too (a timer's).
#[must_use]
pub fn filled(
    fraction: f64,
    width: usize,
    fill: Style,
    track: Style,
) -> Vec<(&'static str, Style)> {
    let mut cells = vec![(TRACK, track); width];
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let eighths = (fraction.clamp(0.0, 1.0) * width as f64 * 8.0).round() as usize;
    for cell in cells.iter_mut().take(eighths / 8) {
        *cell = (FULL, fill);
    }
    if !eighths.is_multiple_of(8)
        && let Some(cell) = cells.get_mut(eighths / 8)
    {
        *cell = (EIGHTHS[eighths % 8], fill);
    }
    cells
}

/// A bar of `width` cells filled to `fraction` (0 to 1) from the left, to
/// the eighth of a cell, as text: the rest blank. What a bar in a table's
/// cell is drawn as, in the cell's own colour.
#[must_use]
pub fn bar_text(fraction: f64, width: usize) -> String {
    filled(fraction, width, Style::default(), Style::default())
        .into_iter()
        .map(|(cell, _)| if cell == TRACK { " " } else { cell })
        .collect()
}

/// A [`Progress`] drawn on the first line of its area.
#[derive(Debug, Clone, Copy)]
pub struct ProgressBar<'a> {
    progress: &'a Progress,
    theme: &'a Theme,
    now: Instant,
    label_width: usize,
}

impl<'a> ProgressBar<'a> {
    /// `progress` drawn in `theme`, as it is at `now` (an indeterminate
    /// bar's sweep moves with it).
    #[must_use]
    pub const fn new(progress: &'a Progress, theme: &'a Theme, now: Instant) -> Self {
        Self {
            progress,
            theme,
            now,
            label_width: 0,
        }
    }

    /// Its label padded to at least `cells` cells: bars one under another
    /// line up.
    #[must_use]
    pub const fn label_width(mut self, cells: usize) -> Self {
        self.label_width = cells;
        self
    }

    /// The bar's cells: their text and style, left to right.
    fn bar(&self, width: usize) -> Vec<(&'static str, Style)> {
        let theme = self.theme;
        // ctm's accent while it runs; the theme's ok once all is done.
        let fill = Theme::coloured(if self.progress.is_done() {
            theme.ok
        } else {
            theme.focused
        });
        let track = Theme::coloured(theme.muted);
        let Some(fraction) = self.progress.fraction() else {
            let mut cells = vec![(TRACK, track); width];
            self.sweep(&mut cells, fill);
            return cells;
        };
        filled(fraction, width, fill, track)
    }

    /// With no total: a segment a fifth of the bar, sweeping back and
    /// forth along `cells` with the time since the work began.
    fn sweep(&self, cells: &mut [(&'static str, Style)], fill: Style) {
        let width = cells.len();
        let segment = (width / 5).max(2).min(width);
        let travel = width - segment;
        if travel == 0 {
            cells.fill((FULL, fill));
            return;
        }
        let elapsed = self
            .now
            .saturating_duration_since(self.progress.started)
            .as_secs_f64();
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let step = (elapsed * SWEEP) as usize % (2 * travel);
        let at = if step < travel {
            step
        } else {
            2 * travel - step
        };
        for cell in &mut cells[at..at + segment] {
            *cell = (FULL, fill);
        }
    }
}

impl Widget for ProgressBar<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let width = usize::from(area.width);
        let layout = self.progress.layout(width, self.label_width);
        let mut x = area.x;
        if !layout.label.is_empty() {
            buf.set_stringn(x, area.y, &layout.label, width, self.theme.plain());
            x = x.saturating_add(cells(layout.label.width() + 1));
        }
        for (symbol, style) in self.bar(layout.bar) {
            if x >= area.right() {
                break;
            }
            buf[(x, area.y)].set_symbol(symbol).set_style(style);
            x += 1;
        }
        let room = usize::from(area.right().saturating_sub(x));
        buf.set_stringn(x, area.y, &layout.tail, room, self.theme.dim());
    }
}

/// Several [`Progress`]es, one a line, their labels padded alike so their
/// bars line up (a label at most a third of the width).
#[derive(Debug, Clone, Copy)]
pub struct ProgressGroup<'a> {
    bars: &'a [Progress],
    theme: &'a Theme,
    now: Instant,
}

impl<'a> ProgressGroup<'a> {
    /// `bars` drawn in `theme`, as they are at `now`.
    #[must_use]
    pub const fn new(bars: &'a [Progress], theme: &'a Theme, now: Instant) -> Self {
        Self { bars, theme, now }
    }

    /// The lines it takes: one a bar.
    #[must_use]
    pub fn height(&self) -> u16 {
        cells(self.bars.len())
    }
}

impl Widget for ProgressGroup<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let widest = self
            .bars
            .iter()
            .map(|bar| bar.label().width())
            .max()
            .unwrap_or(0)
            .min(usize::from(area.width) / 3);
        for (line, bar) in self.bars.iter().enumerate().take(usize::from(area.height)) {
            let row = Rect::new(area.x, area.y + cells(line), area.width, 1);
            ProgressBar::new(bar, self.theme, self.now)
                .label_width(widest)
                .render(row, buf);
        }
    }
}

/// Progress bars as a ctm widget: a [`ProgressGroup`] that is a part of a
/// pane, a line a bar, drawn again while a bar with no total sweeps.
#[derive(Debug, Clone)]
pub struct Bars {
    bars: Vec<Progress>,
    theme: Theme,
}

impl Bars {
    /// `bars`, drawn in `theme`.
    #[must_use]
    pub const fn new(bars: Vec<Progress>, theme: Theme) -> Self {
        Self { bars, theme }
    }

    /// Its bars, to move on.
    pub fn bars_mut(&mut self) -> &mut Vec<Progress> {
        &mut self.bars
    }

    /// Its bars.
    #[must_use]
    pub fn bars(&self) -> &[Progress] {
        &self.bars
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for Bars {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &i3tui_tiles::PaneView<'_>) {
        ProgressGroup::new(&self.bars, &self.theme, Instant::now()).render(area, buf);
    }

    fn height(&self, _width: u16) -> Option<u16> {
        Some(cells(self.bars.len()))
    }

    fn animating(&self) -> bool {
        self.bars.iter().any(|bar| bar.total().is_none())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bar_as_text_is_filled_to_the_eighth_and_blank_after() {
        assert_eq!(bar_text(0.5, 4), "██  ");
        assert_eq!(bar_text(1.0, 2), "██");
        assert_eq!(bar_text(0.0, 3), "   ");
        assert_eq!(bar_text(0.5625, 2), "█▏");
    }

    use super::*;

    fn line(progress: &Progress, width: u16, now: Instant) -> String {
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, width, 1));
        ProgressBar::new(progress, &theme, now).render(buf.area, &mut buf);
        (0..width).map(|x| buf[(x, 0)].symbol()).collect::<String>()
    }

    #[test]
    fn a_stalled_rate_leaves_no_time_left_and_no_panic() {
        let now = Instant::now();
        let mut work = Progress::new("a", Some(u64::MAX), now);
        work.set(1, now + SAMPLE);
        // Stalled: the smoothed rate falls toward nothing.
        for step in 2..4000u32 {
            work.set(1, now + SAMPLE * step);
        }
        let _ = work.remaining();
        work.rate = Some(f64::MIN_POSITIVE);
        assert_eq!(work.remaining(), None);
    }

    #[test]
    fn bars_as_a_widget_take_a_line_each_and_animate_while_one_sweeps() {
        use i3tui_tiles::widget::Widget;
        let now = Instant::now();
        let mut bars = Bars::new(vec![Progress::new("a", Some(2), now)], Theme::default());
        assert_eq!(Widget::<i3tui_tiles::NoApp>::height(&bars, 40), Some(1));
        assert!(!Widget::<i3tui_tiles::NoApp>::animating(&bars));
        bars.bars_mut().push(Progress::new("b", None, now));
        assert_eq!(Widget::<i3tui_tiles::NoApp>::height(&bars, 40), Some(2));
        assert!(Widget::<i3tui_tiles::NoApp>::animating(&bars), "one sweeps");
    }

    #[test]
    fn the_bar_fills_to_the_eighth_of_a_cell() {
        let now = Instant::now();
        let theme = Theme::default();
        let mut work = Progress::new("", Some(80), now);
        // 15 of 80 over a 10-cell bar: 1.875 cells, a full one and 7/8.
        work.set(15, now);
        let progress = ProgressBar::new(&work, &theme, now);
        let bar: String = progress.bar(10).iter().map(|(symbol, _)| *symbol).collect();
        assert_eq!(bar, "█▉░░░░░░░░");
        work.set(80, now);
        let progress = ProgressBar::new(&work, &theme, now);
        let bar: String = progress.bar(10).iter().map(|(symbol, _)| *symbol).collect();
        assert_eq!(bar, "█".repeat(10));
    }

    #[test]
    fn the_rate_is_smoothed_and_gives_the_time_left() {
        let start = Instant::now();
        let mut work = Progress::new("Export", Some(100), start);
        work.set(10, start + Duration::from_secs(1));
        assert_eq!(work.rate(), Some(10.0));
        assert_eq!(work.remaining(), Some(Duration::from_secs(9)));
        // A burst moves the rate a part of the way, not all of it.
        work.set(40, start + Duration::from_secs(2));
        let rate = work.rate().unwrap_or_default();
        assert!((rate - 16.0).abs() < 1e-9, "{rate}");
        // Updates closer than a sample count in the next one.
        work.set(41, start + Duration::from_millis(2_100));
        assert!((work.rate().unwrap_or_default() - 16.0).abs() < 1e-9);
        // Starting over starts the rate over.
        work.set(0, start + Duration::from_secs(3));
        assert_eq!(work.rate(), None);
    }

    #[test]
    fn with_little_room_the_least_needed_text_goes_first() {
        let start = Instant::now();
        let mut work = Progress::new("Exporting stories", Some(40), start);
        work.set(10, start + Duration::from_secs(2));
        let wide = line(&work, 80, start);
        assert!(wide.contains("25% · 10 of 40 · 5.0/s · 6s left"), "{wide}");
        let narrower = line(&work, 50, start);
        assert!(
            narrower.contains("25% · 10 of 40") && !narrower.contains("left"),
            "{narrower}"
        );
        let narrow = line(&work, 30, start);
        assert!(narrow.trim_end().ends_with("25%"), "{narrow}");
        assert!(
            narrow.contains("Exporting"),
            "the label still shown: {narrow}"
        );
        // Barely room for the bar and its percent: the label gives way.
        let tight = line(&work, 14, start);
        assert!(
            tight.contains('█') && tight.trim_end().ends_with("25%"),
            "{tight:?}"
        );
    }

    #[test]
    fn with_no_total_a_segment_sweeps_back_and_forth() {
        let start = Instant::now();
        let work = Progress::new("Reading", None, start);
        let at = |secs: f64| {
            let now = start + Duration::from_secs_f64(secs);
            let bar: String = ProgressBar::new(&work, &Theme::default(), now)
                .bar(20)
                .iter()
                .map(|(symbol, _)| *symbol)
                .collect();
            bar.find('█').unwrap_or(usize::MAX) / FULL.len()
        };
        // A 20-cell bar, a 4-cell segment: 16 cells of travel, 12 a second.
        assert_eq!(at(0.0), 0);
        assert_eq!(at(1.0), 12);
        assert_eq!(at(2.0), 8, "past the end, back");
        assert!(line(&work, 40, start).contains("0 done"));
    }

    #[test]
    fn a_group_lines_its_bars_up_and_shows_them_done() {
        let now = Instant::now();
        let mut short = Progress::new("Topics", Some(4), now);
        short.set(4, now);
        let long = Progress::new("Stories by source", Some(10), now);
        let bars = [short, long];
        let theme = Theme::default();
        let group = ProgressGroup::new(&bars, &theme, now);
        assert_eq!(group.height(), 2);
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 2));
        group.render(buf.area, &mut buf);
        let row = |y: u16| (0..60).map(|x| buf[(x, y)].symbol()).collect::<String>();
        let (first, second) = (row(0), row(1));
        assert_eq!(first.find('█'), second.find('░'), "{first}\n{second}");
        assert!(
            first.contains("100% · 4 of 4") && !first.contains("left"),
            "{first}"
        );
        assert_eq!(buf[(18, 0)].fg, theme.ok.colour(), "done: in the ok colour");
    }
}
