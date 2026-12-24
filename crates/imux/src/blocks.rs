//! A block's head and the input box, as the panes that show commands in
//! blocks (the iterm, nushell) and the chat put them to i3tui's parts
//! ([`i3tui_tiles::widget::blocks`]), so they look and read alike.

use std::path::Path;
use std::time::{Duration, Instant};

use i3tui_tiles::Theme;
use i3tui_tiles::widget::blocks::{BlockHead, PromptBox, Status};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

/// A block's head: its command, then where it ran and how it went.
pub(crate) struct Head<'a> {
    pub(crate) command: &'a str,
    pub(crate) cwd: Option<&'a Path>,
    pub(crate) status: Status,
    pub(crate) folded: bool,
    /// Walked to.
    pub(crate) picked: bool,
}

impl Head<'_> {
    /// Draws it on `area`'s first row.
    pub(crate) fn draw(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let place = self.cwd.map(crate::iterm::shown_path).unwrap_or_default();
        BlockHead::new(self.command.trim(), self.status)
            .place(&place)
            .folded(self.folded)
            .picked(self.picked)
            .draw(area, buf, theme);
    }
}

/// How long `ms` is, for a [`Status`].
pub(crate) fn took(ms: Option<u64>) -> Option<Duration> {
    ms.map(Duration::from_millis)
}

/// Keeps a running command's time moving on the screen: a frame a second
/// while one was last drawn running, and none else.
#[derive(Debug, Default)]
pub(crate) struct Clock(Option<Instant>);

impl Clock {
    const EVERY: Duration = Duration::from_secs(1);

    /// A frame was drawn, a command `running` in it or not.
    pub(crate) fn drawn(&mut self, running: bool) {
        self.0 = running.then(Instant::now);
    }

    /// Whether the time drawn is old.
    pub(crate) fn stale(&self) -> bool {
        self.0.is_some_and(|at| at.elapsed() >= Self::EVERY)
    }

    /// How long until it is. None once it is: a pane out of sight, not
    /// drawn, never keeps the session awake.
    pub(crate) fn due(&self) -> Option<Duration> {
        let left = Self::EVERY.checked_sub(self.0?.elapsed())?;
        (!left.is_zero()).then_some(left)
    }
}

/// What the box shows after its prompt.
pub(crate) enum Typed<'a> {
    /// The line being typed, in as many rows as it takes.
    Line(&'a i3tui_tiles::LineEdit),
    /// A `:`, the command line's next.
    Colon,
    /// Not shown, and why.
    Hidden(&'a str),
}

/// The input box, `reading` while a program reads what is typed. Where
/// the cursor is, when there is room for it.
pub(crate) fn input(
    typed: &Typed<'_>,
    reading: bool,
    area: Rect,
    buf: &mut Buffer,
    theme: &Theme,
) -> Option<Position> {
    let hint = |hint, col| PromptBox::new([]).hint(hint).cursor(0, col);
    match typed {
        Typed::Colon => hint(":", 1).reading(reading).draw(area, buf, theme),
        Typed::Hidden(why) => hint(why, 0).reading(reading).draw(area, buf, theme),
        Typed::Line(line) => {
            let room = PromptBox::room(area.width);
            let (lines, (row, col)) = crate::iterm::box_lines(line, area.height, room);
            PromptBox::new(lines.iter().map(String::as_str))
                .cursor(row, col)
                .reading(reading)
                .draw(area, buf, theme)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_wakes_only_for_a_running_command_and_once_a_frame() {
        let mut clock = Clock::default();
        assert!(clock.due().is_none() && !clock.stale());
        clock.drawn(true);
        assert!(clock.due().is_some_and(|due| due <= Clock::EVERY));
        // Its second gone and no frame drawn: old, and nothing to wake for.
        clock.0 = Instant::now().checked_sub(Clock::EVERY);
        assert!(clock.due().is_none() && clock.stale());
        clock.drawn(false);
        assert!(clock.due().is_none() && !clock.stale());
    }
}
