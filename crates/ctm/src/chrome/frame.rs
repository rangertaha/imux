//! What is drawn around a pane's content, the component's own drawing:
//! its status bar (what it says about itself, the keys likely next, and
//! the `MENU` that opens its menu from the bar). One place draws it for
//! every pane, so a component draws its content and nothing else.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::text::{cells, fit, width};
use crate::theme::Theme;

/// Which panes' lines show (`:set borders`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Outline {
    /// What the focus is on alone: its outline heavy in the accent, every
    /// other line faint, the titles kept.
    #[default]
    Focus,
    /// Every pane's, as each pane's mode draws them.
    All,
}

impl Outline {
    /// The setting named `name` (`focus`, `all`).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "focus" => Some(Self::Focus),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// When panes show their status bars (`statusbars`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Bars {
    /// Every pane.
    All,
    /// The focused pane, and any pinned on.
    #[default]
    Focused,
    /// None, but those pinned on.
    Off,
}

impl Bars {
    /// The setting named `name` (`all`, `focused`, `off`).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "all" => Some(Self::All),
            "focused" => Some(Self::Focused),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// Whether a pane shows its bar: pinned on or off (`zS`) as pinned,
    /// else as the setting says of a pane `focused` or not.
    #[must_use]
    pub const fn shows(self, pinned: Option<bool>, focused: bool) -> bool {
        match pinned {
            Some(shown) => shown,
            None => match self {
                Self::All => true,
                Self::Focused => focused,
                Self::Off => false,
            },
        }
    }
}

/// A key as a status bar shows it: short (`⏎`, `Del`).
#[must_use]
pub(crate) fn key_text(keys: &str) -> String {
    keys.replace("Return", "⏎")
        .replace("Delete", "Del")
        .replace("Escape", "Esc")
        .replace("Backspace", "⌫")
}

/// Draws a status bar on `line`: `said` on the left, the `hints` (key,
/// title) on the right; hints that do not fit are left out, the last
/// first.
pub(crate) fn draw_status(
    buf: &mut Buffer,
    line: Rect,
    said: &str,
    hints: &[(String, String)],
    theme: &Theme,
) {
    let line = line.intersection(buf.area);
    if line.is_empty() {
        return;
    }
    let band = Style::default().fg(theme.muted).bg(theme.tabs);
    buf.set_style(line, band);
    let total = usize::from(line.width);
    // The hints that fit beside what is said, kept from the first.
    let said_width = width(said) + 2;
    let mut shown: Vec<(String, &str)> = Vec::new();
    let mut used = 0;
    for (keys, title) in hints {
        let keys = key_text(keys);
        let wide = width(&keys) + 1 + width(title) + 2;
        if said_width + used + wide > total {
            break;
        }
        used += wide;
        shown.push((keys, title.as_str()));
    }
    let said_room = total.saturating_sub(used + 1);
    crate::text::put(
        buf,
        line.x,
        line.y,
        fit(&format!(" {said}"), said_room),
        said_room,
        band,
    );
    let mut x = line.x + cells(total.saturating_sub(used));
    for (keys, title) in shown {
        let keys_style = band.fg(theme.focused).add_modifier(Modifier::BOLD);
        buf.set_string(x, line.y, &keys, keys_style);
        x += cells(width(&keys) + 1);
        buf.set_string(x, line.y, title, band);
        x += cells(width(title) + 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_shows_by_its_pin_else_by_the_setting() {
        assert!(Bars::Focused.shows(None, true));
        assert!(!Bars::Focused.shows(None, false));
        assert!(Bars::All.shows(None, false));
        assert!(Bars::Off.shows(Some(true), false), "pinned on");
        assert!(!Bars::All.shows(Some(false), true), "pinned off");
        assert_eq!(key_text("Return"), "⏎");
    }

    #[test]
    fn hints_that_do_not_fit_are_left_out() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 30, 1));
        let hints = vec![
            ("Return".to_owned(), "open".to_owned()),
            ("T".to_owned(), "target".to_owned()),
            ("/".to_owned(), "find a long way".to_owned()),
        ];
        let theme = Theme::default();
        draw_status(&mut buf, Rect::new(0, 0, 30, 1), "3 rows", &hints, &theme);
        let text: String = (0..30).map(|x| buf[(x, 0)].symbol().to_owned()).collect();
        assert!(
            text.contains("⏎ open") && text.contains("T target"),
            "{text}"
        );
        assert!(!text.contains("find"), "left out: {text}");
        assert!(!text.contains("MENU"), "no menu on it: {text}");
    }
}
