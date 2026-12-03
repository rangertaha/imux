//! Since you were away: a card shown when the last session is restored,
//! a line a workspace of what needs attention on it, counted from each
//! pane's own badge (its new rows, its rules matched), filled in as the
//! panes read. Enter on a line goes to that workspace; Esc dismisses it.

use ratatui::buffer::Buffer;
use ratatui::layout::Position;

use super::list::{self, Row};
use super::{Flow, Overlay, moved, step_of};
use crate::app::App;
use crate::command::{Command, WorkspaceArg};
use crate::keys::{Chord, Key};
use crate::layout::{self, Screen};
use crate::manager::Manager;
use crate::theme::Theme;

/// The card.
#[derive(Default)]
pub(crate) struct Away {
    on: usize,
}

/// Each workspace with something to say, and its panes' badges.
fn lines<A: App>(manager: &Manager<A>) -> Vec<(u16, String)> {
    manager
        .tree()
        .workspaces()
        .filter_map(|(n, _)| {
            let badges = manager.workspace_badges(n);
            (!badges.is_empty()).then(|| (n, badges.join(" · ")))
        })
        .collect()
}

impl<A: App> Overlay<A> for Away {
    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let lines = lines(manager);
        match chord.key {
            Key::Enter => match lines.get(self.on) {
                Some((n, _)) => Flow::Run(Command::Workspace(WorkspaceArg::Number(*n))),
                None => Flow::Close,
            },
            Key::Esc => Flow::Close,
            _ => match step_of(chord) {
                Some(step) => {
                    self.on = moved(self.on, step, lines.len());
                    Flow::Stay
                }
                // Nothing needs the card: any other key puts it away and
                // does what it does.
                None => Flow::Pass,
            },
        }
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        let lines = lines(manager);
        let rows: Vec<Row> = if lines.is_empty() {
            vec![Row::new("nothing new yet", "")]
        } else {
            lines
                .iter()
                .map(|(n, badges)| Row::new(format!("ws {n}  {badges}"), ""))
                .collect()
        };
        self.on = self.on.min(rows.len().saturating_sub(1));
        let height = u16::try_from(rows.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        let area = layout::overlay(screen.tiling, 48, height);
        let inner = list::frame("since you were away — Enter goes · Esc", area, theme, buf);
        list::draw(
            &rows,
            (!lines.is_empty()).then_some(self.on),
            inner,
            theme,
            buf,
        );
        None
    }

    fn chip(&self) -> &'static str {
        "AWAY"
    }
}
