//! Toasts: short notices that come and go in a corner.
//!
//! [`Toasts`] is the model: the notices showing, each its level, its
//! text and when it came. It is pure: the time is handed to it. A toast
//! lasts by its level (an error stays until dismissed); the same text
//! again while it shows is counted on it (`×2`) and its time starts
//! over. [`ToastsView`] draws the newest few in an area's top right
//! corner, one under another, each boxed in its level's colour.
//!
//! ```
//! use std::time::{Duration, Instant};
//! use ctm_widgets::toast::{Level, Toasts};
//!
//! let start = Instant::now();
//! let mut toasts = Toasts::default();
//! toasts.push(Level::Ok, "saved", start);
//! toasts.push(Level::Error, "the export failed", start);
//! toasts.tick(start + Duration::from_secs(10));
//! let left: Vec<&str> = toasts.showing().map(|toast| toast.text.as_str()).collect();
//! assert_eq!(left, ["the export failed"], "an error stays");
//! ```

use std::time::{Duration, Instant};

use ctm::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::widgets::{Block, BorderType, Borders, Widget};
use unicode_width::UnicodeWidthStr;

/// How many toasts show at most: older ones wait under them.
pub const SHOWN: usize = 3;

/// The widest a toast is drawn, its box included.
pub const WIDEST: u16 = 48;

/// A toast's level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Something to know.
    Info,
    /// Something done.
    Ok,
    /// Something to look at.
    Warning,
    /// Something failed: it stays until dismissed.
    Error,
}

impl Level {
    /// How long a toast of this level shows; none: until dismissed.
    #[must_use]
    pub const fn lasts(self) -> Option<Duration> {
        match self {
            Self::Info => Some(Duration::from_secs(4)),
            Self::Ok => Some(Duration::from_secs(3)),
            Self::Warning => Some(Duration::from_secs(6)),
            Self::Error => None,
        }
    }

    /// Its mark, and its mark in ASCII.
    #[must_use]
    pub const fn marks(self) -> (&'static str, &'static str) {
        match self {
            Self::Info => ("ℹ", "i"),
            Self::Ok => ("✓", "+"),
            Self::Warning => ("⚠", "!"),
            Self::Error => ("✗", "x"),
        }
    }

    /// Its colour in `theme`.
    #[must_use]
    pub const fn colour(self, theme: &Theme) -> Color {
        match self {
            Self::Info => theme.info,
            Self::Ok => theme.ok,
            Self::Warning => theme.warning,
            Self::Error => theme.danger,
        }
    }
}

/// One toast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    /// Its id, to dismiss it by.
    pub id: u64,
    /// Its level.
    pub level: Level,
    /// What it says.
    pub text: String,
    /// How many times it was said while it showed.
    pub count: u32,
    /// When it was last said.
    pub at: Instant,
}

/// The toasts showing, the oldest first.
#[derive(Debug, Clone, Default)]
pub struct Toasts {
    list: Vec<Toast>,
    next: u64,
}

impl Toasts {
    /// Says `text` at `level` at `now`: a toast, or the same one showing
    /// counted again. Its id.
    pub fn push(&mut self, level: Level, text: &str, now: Instant) -> u64 {
        if let Some(toast) = self
            .list
            .iter_mut()
            .find(|toast| toast.level == level && toast.text == text)
        {
            toast.count += 1;
            toast.at = now;
            return toast.id;
        }
        self.next += 1;
        self.list.push(Toast {
            id: self.next,
            level,
            text: text.to_owned(),
            count: 1,
            at: now,
        });
        self.next
    }

    /// Takes off the toasts whose time is up at `now`: whether any went.
    pub fn tick(&mut self, now: Instant) -> bool {
        let before = self.list.len();
        self.list.retain(|toast| {
            toast
                .level
                .lasts()
                .is_none_or(|lasts| now.saturating_duration_since(toast.at) < lasts)
        });
        self.list.len() != before
    }

    /// Takes off toast `id`.
    pub fn dismiss(&mut self, id: u64) {
        self.list.retain(|toast| toast.id != id);
    }

    /// Takes off the newest toast (Esc on toasts): whether there was one.
    pub fn dismiss_newest(&mut self) -> bool {
        self.list.pop().is_some()
    }

    /// The toasts showing, the oldest first.
    pub fn showing(&self) -> impl Iterator<Item = &Toast> {
        self.list.iter()
    }

    /// Whether none shows.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// Draws the newest [`SHOWN`] toasts in an area's top right corner, the
/// newest at the top.
pub struct ToastsView<'a> {
    toasts: &'a Toasts,
    theme: &'a Theme,
}

impl<'a> ToastsView<'a> {
    /// `toasts` in `theme`.
    #[must_use]
    pub const fn new(toasts: &'a Toasts, theme: &'a Theme) -> Self {
        Self { toasts, theme }
    }
}

impl Widget for ToastsView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let ascii = self.theme.glyphs.cursor.is_ascii();
        let mut y = area.y;
        for toast in self.toasts.list.iter().rev().take(SHOWN) {
            if y + 3 > area.bottom() {
                break;
            }
            let (mark, plain) = toast.level.marks();
            let mark = if ascii { plain } else { mark };
            let text = if toast.count > 1 {
                format!("{mark} {} ×{}", toast.text, toast.count)
            } else {
                format!("{mark} {}", toast.text)
            };
            let wanted = u16::try_from(text.width() + 4).unwrap_or(u16::MAX);
            let width = wanted.min(WIDEST).min(area.width);
            if width < 5 {
                break;
            }
            let at = Rect::new(area.right() - width, y, width, 3);
            let style = Theme::coloured(toast.level.colour(self.theme));
            ratatui::widgets::Clear.render(at, buf);
            Block::default()
                .borders(Borders::ALL)
                .border_type(if ascii {
                    BorderType::Plain
                } else {
                    BorderType::Rounded
                })
                .border_style(style)
                .render(at, buf);
            let room = usize::from(width - 4);
            let shown = if text.width() > room {
                let mut cut: String = String::new();
                for c in text.chars() {
                    if cut.width() + 2 > room {
                        break;
                    }
                    cut.push(c);
                }
                cut + "…"
            } else {
                text
            };
            buf.set_stringn(at.x + 2, y + 1, shown, room, self.theme.plain());
            buf.set_stringn(at.x + 2, y + 1, mark, 1, style);
            y += 3;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_text_is_counted_and_its_time_starts_over() {
        let start = Instant::now();
        let mut toasts = Toasts::default();
        let first = toasts.push(Level::Info, "copied", start);
        let again = toasts.push(Level::Info, "copied", start + Duration::from_secs(3));
        assert_eq!(first, again);
        assert!(
            !toasts.tick(start + Duration::from_secs(6)),
            "4 s from the second"
        );
        assert_eq!(toasts.showing().next().map(|toast| toast.count), Some(2));
        assert!(toasts.tick(start + Duration::from_secs(8)));
        assert!(toasts.is_empty());
    }

    #[test]
    fn the_newest_shows_on_top_boxed_in_the_corner() {
        let start = Instant::now();
        let mut toasts = Toasts::default();
        toasts.push(Level::Ok, "saved", start);
        toasts.push(Level::Warning, "slow", start);
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 8));
        ToastsView::new(&toasts, &theme).render(buf.area, &mut buf);
        let row = |y: u16| -> String { (0..30).map(|x| buf[(x, y)].symbol()).collect() };
        assert!(row(1).ends_with("│ ⚠ slow │"), "{:?}", row(1));
        assert!(row(4).ends_with("│ ✓ saved │"), "{:?}", row(4));
        assert!(toasts.dismiss_newest());
        assert_eq!(toasts.showing().count(), 1);
    }
}
