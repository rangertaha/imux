//! A gauge: one reading against its range, coloured by where it stands.
//!
//! [`Gauge`] is the model: a value, its range, and the thresholds past
//! which it is a warning or a danger (rising: a high value is bad, as a
//! disk's use; or falling: a low one is, as a battery's charge).
//! [`GaugeView`] draws it on a line: its label, the bar filled to the
//! eighth of a cell in the colour of its state, and the reading. With
//! three lines or more it draws the reading large above the bar.
//!
//! ```
//! use imux_widgets::gauge::{Gauge, State};
//!
//! let mut disk = Gauge::new("disk", 0.0, 100.0).unit("%").warn_at(80.0).danger_at(95.0);
//! disk.set(42.0);
//! assert_eq!(disk.state(), State::Ok);
//! disk.set(85.0);
//! assert_eq!(disk.state(), State::Warning);
//! disk.set(97.0);
//! assert_eq!(disk.reading(), "97%");
//! ```

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthStr;

use crate::progress::filled;

/// Where a reading stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Within its bounds.
    Ok,
    /// Past its warning threshold.
    Warning,
    /// Past its danger threshold.
    Danger,
}

/// One reading against its range.
#[derive(Debug, Clone, PartialEq)]
pub struct Gauge {
    label: String,
    value: f64,
    low: f64,
    high: f64,
    unit: String,
    warn: Option<f64>,
    danger: Option<f64>,
    /// Whether a low value is the bad one (a battery's charge).
    falling: bool,
}

impl Gauge {
    /// A gauge called `label` over `low` to `high`, reading `low`.
    #[must_use]
    pub fn new(label: &str, low: f64, high: f64) -> Self {
        Self {
            label: label.to_owned(),
            value: low,
            low,
            high,
            unit: String::new(),
            warn: None,
            danger: None,
            falling: false,
        }
    }

    /// Its reading's unit (`%`, ` °C`).
    #[must_use]
    pub fn unit(mut self, unit: &str) -> Self {
        unit.clone_into(&mut self.unit);
        self
    }

    /// A warning past `at`.
    #[must_use]
    pub const fn warn_at(mut self, at: f64) -> Self {
        self.warn = Some(at);
        self
    }

    /// A danger past `at`.
    #[must_use]
    pub const fn danger_at(mut self, at: f64) -> Self {
        self.danger = Some(at);
        self
    }

    /// A low value the bad one: the thresholds are passed going down.
    #[must_use]
    pub const fn falling(mut self) -> Self {
        self.falling = true;
        self
    }

    /// It reading `value`.
    #[must_use]
    pub const fn at(mut self, value: f64) -> Self {
        self.value = value;
        self
    }

    /// Sets its reading.
    pub const fn set(&mut self, value: f64) {
        self.value = value;
    }

    /// Its reading.
    #[must_use]
    pub const fn value(&self) -> f64 {
        self.value
    }

    /// How far along its range it reads, 0 to 1.
    #[must_use]
    pub fn fraction(&self) -> f64 {
        let span = self.high - self.low;
        if span <= 0.0 || !self.value.is_finite() {
            return 0.0;
        }
        ((self.value - self.low) / span).clamp(0.0, 1.0)
    }

    /// Where its reading stands.
    #[must_use]
    pub fn state(&self) -> State {
        let past = |at: Option<f64>| {
            at.is_some_and(|at| {
                if self.falling {
                    self.value <= at
                } else {
                    self.value >= at
                }
            })
        };
        if past(self.danger) {
            State::Danger
        } else if past(self.warn) {
            State::Warning
        } else {
            State::Ok
        }
    }

    /// Its reading as text: whole when whole, else to a tenth, its unit
    /// after.
    #[must_use]
    pub fn reading(&self) -> String {
        if (self.value - self.value.round()).abs() < 1e-9 {
            format!("{:.0}{}", self.value, self.unit)
        } else {
            format!("{:.1}{}", self.value, self.unit)
        }
    }
}

/// Draws a [`Gauge`].
pub struct GaugeView<'a> {
    gauge: &'a Gauge,
    theme: &'a Theme,
}

impl<'a> GaugeView<'a> {
    /// `gauge` in `theme`.
    #[must_use]
    pub const fn new(gauge: &'a Gauge, theme: &'a Theme) -> Self {
        Self { gauge, theme }
    }
}

impl Widget for GaugeView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let theme = self.theme;
        let colour = match self.gauge.state() {
            State::Ok => theme.ok,
            State::Warning => theme.warning,
            State::Danger => theme.danger,
        };
        let fill = Theme::coloured(colour);
        let reading = self.gauge.reading();
        let width = usize::from(area.width);
        // Three lines or more: the label and reading above, the bar under.
        let (line, bar_from, bar_width) = if area.height >= 3 {
            buf.set_stringn(area.x, area.y, &self.gauge.label, width, theme.dim());
            let x = area
                .right()
                .saturating_sub(u16::try_from(reading.width()).unwrap_or(0));
            buf.set_stringn(x.max(area.x), area.y, &reading, width, fill);
            (area.y + 1, area.x, width)
        } else {
            // One line: label, bar, reading.
            let label_width = self.gauge.label.width().min(width / 3);
            buf.set_stringn(area.x, area.y, &self.gauge.label, label_width, theme.dim());
            let reading_width = reading.width() + 1;
            let from =
                area.x + u16::try_from(label_width + usize::from(label_width > 0)).unwrap_or(0);
            let room =
                width.saturating_sub(label_width + usize::from(label_width > 0) + reading_width);
            let x = from + u16::try_from(room + 1).unwrap_or(0);
            if x < area.right() {
                crate::put_in(buf, area, (x, area.y), &reading, reading_width, fill);
            }
            (area.y, from, room)
        };
        for (at, (symbol, style)) in filled(self.gauge.fraction(), bar_width, fill, theme.dim())
            .into_iter()
            .enumerate()
        {
            let x = bar_from + u16::try_from(at).unwrap_or(u16::MAX);
            if x < area.right() {
                buf.set_stringn(x, line, symbol, 1, style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_falling_gauge_warns_low_and_its_fraction_stays_in_range() {
        let battery = Gauge::new("battery", 0.0, 100.0)
            .unit("%")
            .warn_at(20.0)
            .danger_at(5.0)
            .falling();
        assert_eq!(battery.clone().at(50.0).state(), State::Ok);
        assert_eq!(battery.clone().at(12.5).state(), State::Warning);
        assert_eq!(battery.clone().at(3.0).state(), State::Danger);
        assert_eq!(battery.clone().at(12.5).reading(), "12.5%");
        assert!((battery.clone().at(140.0).fraction() - 1.0).abs() < 1e-9);
        assert!(battery.at(-3.0).fraction().abs() < 1e-9);
        assert!(
            Gauge::new("none", 5.0, 5.0).fraction().abs() < 1e-9,
            "no span"
        );
    }

    #[test]
    fn on_a_line_label_bar_reading() {
        let theme = Theme::default();
        let disk = Gauge::new("disk", 0.0, 100.0).unit("%").at(50.0);
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 1));
        GaugeView::new(&disk, &theme).render(buf.area, &mut buf);
        let line: String = (0..20).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(line.starts_with("disk █"), "{line}");
        assert!(line.ends_with(" 50%"), "{line}");
    }
}
