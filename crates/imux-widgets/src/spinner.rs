//! A spinner: work going on, of no known length, in a cell.
//!
//! [`Spinner`] is the model: a set of frames and when it began; the
//! frame shown is a function of the time handed to it, so it is tested
//! without a clock. [`SpinnerView`] draws it, a label after it, in the
//! theme's accent. A pane drawing one says it is animating.
//!
//! ```
//! use std::time::{Duration, Instant};
//! use imux_widgets::spinner::{Spinner, Style};
//!
//! let start = Instant::now();
//! let spinner = Spinner::new(Style::Line, start);
//! assert_eq!(spinner.frame(start), "|");
//! assert_eq!(spinner.frame(start + Duration::from_millis(100)), "/");
//! ```

use std::time::{Duration, Instant};

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;

/// A spinner's look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Braille dots going round (`⠋⠙⠹…`).
    Dots,
    /// A line turning (`| / - \`): ASCII.
    Line,
    /// A quarter circle going round (`◐◓◑◒`).
    Circle,
}

impl Style {
    /// Its frames, in order.
    #[must_use]
    pub const fn frames(self) -> &'static [&'static str] {
        match self {
            Self::Dots => &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"],
            Self::Line => &["|", "/", "-", "\\"],
            Self::Circle => &["◐", "◓", "◑", "◒"],
        }
    }

    /// How long a frame shows.
    #[must_use]
    pub const fn pace(self) -> Duration {
        match self {
            Self::Dots => Duration::from_millis(80),
            Self::Line => Duration::from_millis(100),
            Self::Circle => Duration::from_millis(120),
        }
    }
}

/// A spinner: its look, and when it began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spinner {
    style: Style,
    began: Instant,
}

impl Spinner {
    /// A spinner of `style`, begun at `now`.
    #[must_use]
    pub const fn new(style: Style, now: Instant) -> Self {
        Self { style, began: now }
    }

    /// Its frame at `now`.
    #[must_use]
    pub fn frame(&self, now: Instant) -> &'static str {
        let frames = self.style.frames();
        let pace = self.style.pace().as_millis().max(1);
        let gone = now.saturating_duration_since(self.began).as_millis();
        let at = usize::try_from(gone / pace).unwrap_or(0) % frames.len();
        frames[at]
    }
}

/// Draws a [`Spinner`] at a time, a label after it.
pub struct SpinnerView<'a> {
    spinner: &'a Spinner,
    theme: &'a Theme,
    now: Instant,
    label: &'a str,
}

impl<'a> SpinnerView<'a> {
    /// `spinner` as it is at `now`, in `theme`.
    #[must_use]
    pub const fn new(spinner: &'a Spinner, theme: &'a Theme, now: Instant) -> Self {
        Self {
            spinner,
            theme,
            now,
            label: "",
        }
    }

    /// With `label` after it.
    #[must_use]
    pub const fn label(mut self, label: &'a str) -> Self {
        self.label = label;
        self
    }
}

impl Widget for SpinnerView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        // An ASCII theme turns a line, whatever the style asked.
        let frame = if self.theme.glyphs.cursor.is_ascii() {
            Spinner::new(Style::Line, self.spinner.began).frame(self.now)
        } else {
            self.spinner.frame(self.now)
        };
        let accent = Theme::coloured(self.theme.focused);
        buf.set_stringn(area.x, area.y, frame, 1, accent);
        if !self.label.is_empty() && area.width > 2 {
            buf.set_stringn(
                area.x + 2,
                area.y,
                self.label,
                usize::from(area.width - 2),
                self.theme.plain(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_a_pace_round_and_round() {
        let start = Instant::now();
        let spinner = Spinner::new(Style::Circle, start);
        let at = |ms: u64| spinner.frame(start + Duration::from_millis(ms));
        assert_eq!(
            [at(0), at(120), at(240), at(360), at(480)],
            ["◐", "◓", "◑", "◒", "◐"]
        );
        assert_eq!(at(119), "◐", "a frame holds its pace");
    }

    #[test]
    fn it_draws_its_frame_and_label_in_its_room() {
        let start = Instant::now();
        let spinner = Spinner::new(Style::Dots, start);
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 1));
        SpinnerView::new(&spinner, &theme, start)
            .label("Reading the feed")
            .render(buf.area, &mut buf);
        let line: String = (0..10).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(line, "⠋ Reading ");
    }
}
