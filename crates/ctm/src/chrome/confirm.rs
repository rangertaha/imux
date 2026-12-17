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
use crate::tree::PaneId;

/// The question, and what `y` runs.
pub(crate) struct Confirm {
    question: String,
    /// The command asked about, run whole on `y`.
    command: Command,
    /// The pane focused as it was asked (none): `y` runs it only while
    /// the focus is still there (a pane that ended, or a popup that took
    /// the focus, never has another pane closed in its place).
    pane: Option<PaneId>,
    /// The pane whose own command it is (`define`), run for that pane
    /// on `y` as it would have run unasked.
    owner: Option<PaneId>,
}

impl Confirm {
    /// Asks `question` about `command`, with `pane` focused, one of
    /// `owner`'s own commands if it says so.
    pub(crate) const fn kill(
        question: String,
        command: Command,
        pane: Option<PaneId>,
        owner: Option<PaneId>,
    ) -> Self {
        Self {
            question,
            command,
            pane,
            owner,
        }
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
            if manager.tree().focused() != self.pane {
                manager.say("the focus moved: kept".to_owned());
                return Flow::Close;
            }
            // Asked once: the kills this runs close without asking again.
            manager.kill_confirmed = true;
            manager.kill_owner = self.owner;
            return Flow::Run(self.command.clone());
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
