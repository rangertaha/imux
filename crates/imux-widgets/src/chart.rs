//! Charts: series of points as lines or bars, a cursor with each
//! series' value under it, zoomed and panned along x; a histogram.
//!
//! [`Plot`] is the model: its series (each a name and its points, x and
//! y), whether x is time (Unix seconds, shown in a zone), the window of x
//! shown (zoomed and panned, or all of it), the cursor's x and the look
//! (lines or bars). [`PlotView`] draws it on ratatui's `Chart` (lines in
//! Braille dots) or `BarChart` (each series' value at the cursor, or its
//! last), the series in the theme's series colours, its axes labelled;
//! with the cursor, a tooltip of each series' value there.
//! [`histogram`] counts values into buckets for a bar chart.
//! [`PlotWidget`] is a pane part: `h` / `l` the cursor point to point,
//! `+` / `-` zoom around it, `H` / `L` pan, `0` all of it, `b` lines or
//! bars.
//!
//! ```
//! use imux_widgets::chart::{Plot, Series};
//!
//! let mut plot = Plot::new(vec![Series::new("stories", vec![(0.0, 2.0), (1.0, 5.0), (2.0, 3.0)])]);
//! plot.step(1);
//! assert_eq!(plot.cursor(), Some(0.0), "the first step: the first point");
//! plot.step(1);
//! assert_eq!(plot.cursor(), Some(1.0));
//! assert_eq!(plot.values_at_cursor(), [("stories".to_owned(), Some(5.0))]);
//! plot.zoom(true);
//! assert!(plot.window().1 - plot.window().0 < 2.0);
//! ```

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::symbols::Marker;
use ratatui::text::Span;
use ratatui::widgets::{Axis, Bar, BarChart, BarGroup, Chart, Dataset, GraphType, Widget};

/// How much a zoom narrows (or widens) the window.
const ZOOM: f64 = 0.5;

/// A day, in seconds: a window wider than two shows dates.
const DAY: f64 = 86_400.0;

/// How far a pan moves: a part of the window.
const PAN: f64 = 0.25;

/// One series: its name and its points, by x.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    /// Its name, in the legend and the tooltip.
    pub name: String,
    /// Its points, x and y, by x.
    pub points: Vec<(f64, f64)>,
}

impl Series {
    /// `name`'s `points`, put in order of x.
    #[must_use]
    pub fn new(name: &str, mut points: Vec<(f64, f64)>) -> Self {
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self {
            name: name.to_owned(),
            points,
        }
    }

    /// Its y at `x`: its nearest point's (the earlier of two as near);
    /// none with no points.
    #[must_use]
    pub fn at(&self, x: f64) -> Option<f64> {
        self.points
            .iter()
            .min_by(|a, b| (a.0 - x).abs().total_cmp(&(b.0 - x).abs()))
            .map(|(_, y)| *y)
    }
}

/// How a plot is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Look {
    /// Lines through the points.
    #[default]
    Lines,
    /// A bar a series: its value at the cursor, or its last.
    Bars,
}

/// Series plotted: the window of x shown, the cursor, the look.
#[derive(Debug, Clone, PartialEq)]
pub struct Plot {
    series: Vec<Series>,
    /// Whether x is time, in Unix seconds, and the zone's offset from
    /// UTC in seconds.
    time: Option<i64>,
    window: Option<(f64, f64)>,
    cursor: Option<f64>,
    look: Look,
}

impl Plot {
    /// `series` as lines, all of x shown, no cursor.
    #[must_use]
    pub const fn new(series: Vec<Series>) -> Self {
        Self {
            series,
            time: None,
            window: None,
            cursor: None,
            look: Look::Lines,
        }
    }

    /// `values` counted into `buckets` ([`histogram`]), as bars: a
    /// series a bucket.
    #[must_use]
    pub fn of_histogram(values: &[f64], buckets: usize) -> Self {
        let series = histogram(values, buckets)
            .into_iter()
            .map(|(label, count)| {
                #[allow(clippy::cast_precision_loss)]
                let count = count as f64;
                Series::new(&label, vec![(0.0, count)])
            })
            .collect();
        Self {
            look: Look::Bars,
            ..Self::new(series)
        }
    }

    /// x is time (Unix seconds), shown `offset` seconds from UTC.
    #[must_use]
    pub const fn time(mut self, offset: i64) -> Self {
        self.time = Some(offset);
        self
    }

    /// Its series.
    #[must_use]
    pub fn series(&self) -> &[Series] {
        &self.series
    }

    /// Its series replaced (fed live): the window and cursor kept.
    pub fn set_series(&mut self, series: Vec<Series>) {
        self.series = series;
    }

    /// Its look.
    #[must_use]
    pub const fn look(&self) -> Look {
        self.look
    }

    /// Lines, or bars.
    pub const fn toggle_look(&mut self) {
        self.look = match self.look {
            Look::Lines => Look::Bars,
            Look::Bars => Look::Lines,
        };
    }

    /// Every x of every series, in order, once.
    fn xs(&self) -> Vec<f64> {
        let mut xs: Vec<f64> = self
            .series
            .iter()
            .flat_map(|series| series.points.iter().map(|(x, _)| *x))
            .collect();
        xs.sort_by(f64::total_cmp);
        xs.dedup();
        xs
    }

    /// All of x: the first point's to the last's.
    fn bounds(&self) -> (f64, f64) {
        let xs = self.xs();
        match (xs.first(), xs.last()) {
            (Some(first), Some(last)) if last > first => (*first, *last),
            (Some(first), _) => (*first - 1.0, *first + 1.0),
            _ => (0.0, 1.0),
        }
    }

    /// The window of x shown.
    #[must_use]
    pub fn window(&self) -> (f64, f64) {
        self.window.unwrap_or_else(|| self.bounds())
    }

    /// The least and greatest y in the window, a little room around.
    fn y_bounds(&self) -> (f64, f64) {
        let (from, to) = self.window();
        let ys: Vec<f64> = self
            .series
            .iter()
            .flat_map(|series| series.points.iter())
            .filter(|(x, _)| (from..=to).contains(x))
            .map(|(_, y)| *y)
            .collect();
        let low = ys.iter().copied().fold(f64::INFINITY, f64::min).min(0.0);
        let high = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if high.is_finite() && high > low {
            (low, high + (high - low) * 0.05)
        } else {
            (low, low + 1.0)
        }
    }

    /// The cursor's x.
    #[must_use]
    pub const fn cursor(&self) -> Option<f64> {
        self.cursor
    }

    /// The cursor `by` points along x (from the window's first, if none),
    /// the window following it.
    pub fn step(&mut self, by: isize) {
        let xs = self.xs();
        if xs.is_empty() {
            return;
        }
        let to = if let Some(cursor) = self.cursor {
            let at = xs.iter().position(|x| *x >= cursor).unwrap_or(xs.len() - 1);
            at.saturating_add_signed(by).min(xs.len() - 1)
        } else {
            // The first step lands on the window's first point.
            let start = self.window().0;
            xs.iter().position(|x| *x >= start).unwrap_or(0)
        };
        self.cursor = Some(xs[to]);
        let (from, until) = self.window();
        if xs[to] < from || xs[to] > until {
            let half = (until - from) / 2.0;
            self.window = Some((xs[to] - half, xs[to] + half));
        }
    }

    /// Zooms in (or out) around the cursor (the window's middle with
    /// none); out past all of it, all of it.
    pub fn zoom(&mut self, closer: bool) {
        let (from, to) = self.window();
        let centre = self.cursor.unwrap_or(f64::midpoint(from, to));
        let span = (to - from) * if closer { ZOOM } else { 1.0 / ZOOM };
        let (all_from, all_to) = self.bounds();
        if !closer && span >= all_to - all_from {
            self.window = None;
            return;
        }
        let ratio = if to > from {
            (centre - from) / (to - from)
        } else {
            0.5
        };
        self.window = Some((centre - span * ratio, centre + span * (1.0 - ratio)));
    }

    /// Pans the window a quarter of it later (or earlier).
    pub fn pan(&mut self, later: bool) {
        let (from, to) = self.window();
        let by = (to - from) * PAN * if later { 1.0 } else { -1.0 };
        self.window = Some((from + by, to + by));
    }

    /// All of x again, no cursor.
    pub const fn reset(&mut self) {
        self.window = None;
        self.cursor = None;
    }

    /// Each series' value at the cursor: its nearest point's.
    #[must_use]
    pub fn values_at_cursor(&self) -> Vec<(String, Option<f64>)> {
        let Some(x) = self.cursor else {
            return Vec::new();
        };
        self.series
            .iter()
            .map(|series| (series.name.clone(), series.at(x)))
            .collect()
    }

    /// `x` as an axis says it: a time in the zone, else a number.
    #[must_use]
    pub fn x_text(&self, x: f64) -> String {
        match self.time {
            Some(offset) => {
                #[allow(clippy::cast_possible_truncation)]
                let at = x.round() as i64 + offset;
                let (from, to) = self.window();
                if to - from > 2.0 * DAY {
                    i3tui_tiles::time::date_text(at)
                } else {
                    i3tui_tiles::time::clock_text(at)
                }
            }
            None => number_text(x),
        }
    }
}

/// A number, as short as it reads: whole when whole, else to two places.
fn number_text(value: f64) -> String {
    if (value - value.round()).abs() < 1e-9 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

/// `values` counted into `buckets` equal ranges from their least to their
/// greatest: each range's label (its start) and count.
#[must_use]
pub fn histogram(values: &[f64], buckets: usize) -> Vec<(String, u64)> {
    let buckets = buckets.max(1);
    let low = values.iter().copied().fold(f64::INFINITY, f64::min);
    let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !low.is_finite() {
        return Vec::new();
    }
    #[allow(clippy::cast_precision_loss)]
    let width = ((high - low) / buckets as f64).max(f64::MIN_POSITIVE);
    let mut counts = vec![0_u64; buckets];
    for value in values {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let at = (((value - low) / width) as usize).min(buckets - 1);
        counts[at] += 1;
    }
    counts
        .into_iter()
        .enumerate()
        .map(|(at, count)| {
            #[allow(clippy::cast_precision_loss)]
            let start = low + width * at as f64;
            (number_text(start), count)
        })
        .collect()
}

/// Draws a [`Plot`]: its lines or bars, axes, a legend; the cursor's
/// tooltip.
pub struct PlotView<'a> {
    plot: &'a Plot,
    theme: &'a Theme,
}

impl<'a> PlotView<'a> {
    /// `plot` in `theme`.
    #[must_use]
    pub const fn new(plot: &'a Plot, theme: &'a Theme) -> Self {
        Self { plot, theme }
    }

    fn lines(&self, area: Rect, buf: &mut Buffer) {
        let plot = self.plot;
        let theme = self.theme;
        let (from, to) = plot.window();
        let (low, high) = plot.y_bounds();
        let shown: Vec<Vec<(f64, f64)>> = plot
            .series
            .iter()
            .map(|series| {
                series
                    .points
                    .iter()
                    .copied()
                    .filter(|(x, _)| (from..=to).contains(x))
                    .collect()
            })
            .collect();
        let cursor_line: Vec<(f64, f64)> = plot
            .cursor
            .map(|x| vec![(x, low), (x, high)])
            .unwrap_or_default();
        let mut sets: Vec<Dataset<'_>> = plot
            .series
            .iter()
            .zip(&shown)
            .enumerate()
            .map(|(at, (series, points))| {
                Dataset::default()
                    .name(series.name.clone())
                    .marker(Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(Theme::coloured(theme.series[at % theme.series.len()]))
                    .data(points)
            })
            .collect();
        if !cursor_line.is_empty() {
            sets.push(
                Dataset::default()
                    .marker(Marker::Dot)
                    .graph_type(GraphType::Line)
                    .style(theme.dim())
                    .data(&cursor_line),
            );
        }
        let x_labels = vec![
            Span::styled(plot.x_text(from), theme.dim()),
            Span::styled(plot.x_text(f64::midpoint(from, to)), theme.dim()),
            Span::styled(plot.x_text(to), theme.dim()),
        ];
        let y_labels = vec![
            Span::styled(number_text(low), theme.dim()),
            Span::styled(number_text(high), theme.dim()),
        ];
        Chart::new(sets)
            .x_axis(
                Axis::default()
                    .bounds([from, to])
                    .labels(x_labels)
                    .style(theme.dim()),
            )
            .y_axis(
                Axis::default()
                    .bounds([low, high])
                    .labels(y_labels)
                    .style(theme.dim()),
            )
            .render(area, buf);
    }

    fn bars(&self, area: Rect, buf: &mut Buffer) {
        let plot = self.plot;
        let theme = self.theme;
        let bars: Vec<Bar<'_>> = plot
            .series
            .iter()
            .enumerate()
            .map(|(at, series)| {
                let value = plot
                    .cursor
                    .and_then(|x| series.at(x))
                    .or_else(|| series.points.last().map(|(_, y)| *y))
                    .unwrap_or(0.0);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let height = value.max(0.0).round() as u64;
                let colour = theme.series[at % theme.series.len()];
                Bar::default()
                    .value(height)
                    .label(ratatui::text::Line::from(series.name.clone()))
                    .text_value(number_text(value))
                    .style(Theme::coloured(colour))
                    .value_style(Theme::chip(colour))
            })
            .collect();
        let wide = u16::try_from(usize::from(area.width) / plot.series.len().max(1))
            .unwrap_or(1)
            .saturating_sub(1)
            .clamp(1, 12);
        BarChart::default()
            .data(BarGroup::default().bars(&bars))
            .bar_width(wide)
            .bar_gap(1)
            .render(area, buf);
    }

    /// The cursor's values, at the top right: its x, a series a line.
    fn tooltip(&self, area: Rect, buf: &mut Buffer) {
        let plot = self.plot;
        let Some(x) = plot.cursor else {
            return;
        };
        let mut lines = vec![(plot.x_text(x), theme_heading(self.theme))];
        for (at, (name, value)) in plot.values_at_cursor().into_iter().enumerate() {
            let shown = value.map_or_else(|| "—".to_owned(), number_text);
            let colour = self.theme.series[at % self.theme.series.len()];
            lines.push((format!("{name} {shown}"), Theme::coloured(colour)));
        }
        let wide = lines
            .iter()
            .map(|(text, _)| unicode_width::UnicodeWidthStr::width(text.as_str()))
            .max()
            .unwrap_or(0)
            + 2;
        let wide = u16::try_from(wide).unwrap_or(u16::MAX).min(area.width);
        let x = area.right().saturating_sub(wide);
        for (y, (text, style)) in (area.y..area.bottom()).zip(lines) {
            buf.set_stringn(
                x,
                y,
                " ".repeat(usize::from(wide)),
                usize::from(wide),
                self.theme.on_bar(),
            );
            buf.set_stringn(
                x + 1,
                y,
                text,
                usize::from(wide.saturating_sub(1)),
                style
                    .patch(self.theme.on_bar())
                    .fg(style.fg.unwrap_or_default()),
            );
        }
    }
}

fn theme_heading(theme: &Theme) -> ratatui::style::Style {
    Theme::coloured(theme.heading.colour()).add_modifier(Modifier::BOLD)
}

impl Widget for PlotView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width < 10 || area.height < 4 {
            return;
        }
        if self.plot.series.is_empty() {
            buf.set_stringn(
                area.x,
                area.y,
                "no series",
                usize::from(area.width),
                self.theme.dim(),
            );
            return;
        }
        match self.plot.look {
            Look::Lines => self.lines(area, buf),
            Look::Bars => self.bars(area, buf),
        }
        self.tooltip(area, buf);
    }
}

/// A plot as a part of a pane, with its keys.
pub struct PlotWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    plot: Plot,
    theme: Theme,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> PlotWidget<A> {
    /// `plot` in `theme`.
    #[must_use]
    pub fn new(plot: Plot, theme: Theme) -> Self {
        Self {
            plot,
            theme,
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// Its plot, to feed.
    pub const fn plot_mut(&mut self) -> &mut Plot {
        &mut self.plot
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("chart")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(
                [
                    Bind::act("h", "point-back", "the cursor to the point before"),
                    Bind::act("l", "point-next", "the cursor to the next point"),
                    Bind::act("+", "zoom-in", "zoom in around the cursor"),
                    Bind::act("-", "zoom-out", "zoom out"),
                    Bind::act("H", "pan-back", "earlier"),
                    Bind::act("L", "pan-next", "later"),
                    Bind::act("0", "reset", "all of it, no cursor"),
                    Bind::act("b", "look", "lines or bars"),
                ],
                Self::moved,
            )
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let times = isize::try_from(act.count.unwrap_or(1)).unwrap_or(1);
        let plot = &mut self.plot;
        match act.action.as_str() {
            "point-back" => plot.step(-times),
            "point-next" => plot.step(times),
            "zoom-in" => plot.zoom(true),
            "zoom-out" => plot.zoom(false),
            "pan-back" => plot.pan(false),
            "pan-next" => plot.pan(true),
            "reset" => plot.reset(),
            _ => plot.toggle_look(),
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for PlotWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &i3tui_tiles::PaneView<'_>) {
        PlotView::new(&self.plot, &self.theme).render(area, buf);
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

    fn status(&self) -> Option<String> {
        let (from, to) = self.plot.window();
        Some(format!(
            "{} → {}",
            self.plot.x_text(from),
            self.plot.x_text(to)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plot() -> Plot {
        Plot::new(vec![
            Series::new(
                "a",
                (0..10).map(|x| (f64::from(x), f64::from(x * 2))).collect(),
            ),
            Series::new("b", vec![(0.0, 1.0), (5.0, 4.0)]),
        ])
    }

    #[test]
    fn the_cursor_steps_point_to_point_and_reads_each_series() {
        let mut plot = plot();
        plot.step(1);
        assert_eq!(
            plot.cursor(),
            Some(0.0),
            "the first step: the window's first point"
        );
        plot.step(5);
        assert_eq!(plot.cursor(), Some(5.0));
        assert_eq!(
            plot.values_at_cursor(),
            [("a".to_owned(), Some(10.0)), ("b".to_owned(), Some(4.0))]
        );
        plot.step(-1);
        assert_eq!(
            plot.values_at_cursor()[1],
            ("b".to_owned(), Some(4.0)),
            "b's nearest point to 4: 5's"
        );
    }

    #[test]
    fn zoom_keeps_the_cursor_in_place_and_out_past_all_is_all() {
        let mut plot = plot();
        plot.step(1);
        plot.step(3);
        plot.zoom(true);
        let (from, to) = plot.window();
        assert!((to - from - 4.5).abs() < 1e-9, "{from} {to}");
        assert!((from..=to).contains(&3.0));
        plot.pan(true);
        assert!(plot.window().0 > from, "later");
        plot.zoom(false);
        plot.zoom(false);
        assert_eq!(plot.window(), (0.0, 9.0), "all of it again");
    }

    #[test]
    fn a_histogram_counts_values_into_equal_buckets() {
        let counted = histogram(&[1.0, 2.0, 2.5, 9.0, 10.0], 3);
        assert_eq!(
            counted,
            [
                ("1".to_owned(), 3),
                ("4".to_owned(), 0),
                ("7".to_owned(), 2)
            ]
        );
        assert_eq!(histogram(&[], 4), Vec::new());
    }

    #[test]
    fn time_reads_as_a_clock_or_a_date_by_the_window() {
        let day = 86_400.0;
        let plot = Plot::new(vec![Series::new("x", vec![(0.0, 1.0), (day * 5.0, 2.0)])]).time(0);
        assert_eq!(plot.x_text(day), "1970-01-02", "a window of days: dates");
        let short = Plot::new(vec![Series::new("x", vec![(0.0, 1.0), (3_600.0, 2.0)])]).time(3_600);
        assert_eq!(
            short.x_text(1_800.0),
            "01:30",
            "an hour: a clock, in the zone"
        );
    }

    #[test]
    fn it_draws_its_lines_and_the_cursor_s_tooltip() {
        let theme = Theme::default();
        let mut plot = plot();
        plot.step(1);
        plot.step(5);
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 12));
        PlotView::new(&plot, &theme).render(buf.area, &mut buf);
        let screen: String = (0..12)
            .map(|y| (0..40).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        assert!(
            screen.contains("a 10") && screen.contains("b 4"),
            "{screen}"
        );
        assert!(
            screen
                .chars()
                .any(|c| ('\u{2800}'..='\u{28ff}').contains(&c)),
            "Braille: {screen}"
        );
        plot.toggle_look();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 12));
        PlotView::new(&plot, &theme).render(buf.area, &mut buf);
        let bars: String = (0..12)
            .map(|y| (0..40).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        assert!(bars.contains('█'), "{bars}");
    }

    #[test]
    fn every_key_does_something() {
        let actions = PlotWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
