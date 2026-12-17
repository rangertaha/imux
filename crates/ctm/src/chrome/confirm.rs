//! A yes/no question on the command line's row, asked before closing a
//! pane by hand (`confirm_kill on`): `y` closes it; `n`, Esc and every
//! other key keep it, so a stray key never closes anything.

use ratatui::buffer::Buffer;
use ratatui::layout::Position;
use ratatui::style::{Modifier, Style};

use super::{Flow, Overlay};
use crate::app::App;
use crate::command::Command;
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::text::{cells, width};
use crate::theme::Theme;

/// The question, and what `y` runs.
pub(crate) struct Confirm {
    question: String,
}

impl Confirm {
    /// Asks `question`; `y` closes what the focus is on.
    pub(crate) const fn kill(question: String) -> Self {
        Self { question }
    }
}

/// Whether `chord` is `y` (or `Y`), with no other key held.
fn yes(chord: &Chord) -> bool {
    chord.key == Key::Char('y') && !chord.modifier && !chord.ctrl && !chord.alt
}

impl<A: App> Overlay<A> for Confirm {
    fn kind(&self) -> &'static str {
        "confirm"
    }

    fn chip(&self) -> &'static str {
        "CONFIRM"
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        if yes(&chord) {
            // Asked once: the kill this runs closes without asking again.
            manager.kill_confirmed = true;
            return Flow::Run(Command::Kill);
        }
        manager.say("kept".to_owned());
        Flow::Close
    }

    fn draw(
        &mut self,
        _manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        let line = screen.line.intersection(buf.area);
        if line.is_empty() {
            return None;
        }
        buf.set_style(line, theme.plain());
        for x in line.x..line.x + line.width {
            buf[(x, line.y)].set_symbol(" ");
        }
        let style = Style::default()
            .fg(theme.warning)
            .add_modifier(Modifier::BOLD);
        crate::text::put(
            buf,
            line.x,
            line.y,
            &self.question,
            usize::from(line.width),
            style,
        );
        let end = line.x + cells(width(&self.question)).min(line.width.saturating_sub(1));
        Some(Position::new(end, line.y))
    }
}
