//! The cards: every pane as a card in a carousel over the whole screen,
//! the one on in the middle, the others stacked behind it at its left
//! and right, smaller and fainter the farther they are. ← → (or h l)
//! turn it, Enter goes to the pane on, Esc leaves.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Widget as _};

use super::{Flow, Overlay};
use crate::app::App;
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::text::cells;
use crate::theme::Theme;
use crate::tree::PaneId;

/// How many cards show at each side of the one on.
const SIDE: usize = 2;

/// The carousel of every pane.
pub(crate) struct Cards {
    panes: Vec<PaneId>,
    on: usize,
    /// Where each card was drawn, the one on last: what a click hits.
    drawn: Vec<(Rect, usize)>,
}

impl Cards {
    /// The carousel of `manager`'s panes, on the focused one.
    pub(crate) fn open<A: App>(manager: &Manager<A>) -> Self {
        let panes = manager.all_panes();
        let on = manager
            .tree()
            .focused()
            .and_then(|focused| panes.iter().position(|pane| *pane == focused))
            .unwrap_or(0);
        Self {
            panes,
            on,
            drawn: Vec::new(),
        }
    }

    /// The card `by` from the one on, round the carousel.
    fn at(&self, by: isize) -> usize {
        let len = isize::try_from(self.panes.len()).unwrap_or(1).max(1);
        let on = isize::try_from(self.on).unwrap_or(0);
        usize::try_from((on + by).rem_euclid(len)).unwrap_or(0)
    }

    /// Draws card `index` in `area`: its pane's name on its top line, its
    /// last lines inside.
    fn card<A: App>(
        &self,
        manager: &Manager<A>,
        index: usize,
        area: Rect,
        front: bool,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let pane = self.panes[index];
        crate::text::clear(buf, area);
        let border = if front {
            Theme::coloured(theme.focused).add_modifier(Modifier::BOLD)
        } else {
            Theme::coloured(theme.unfocused)
        };
        let title = format!(" {} ", manager.pane_caption(pane));
        let block = Block::bordered()
            .border_type(if front {
                BorderType::Thick
            } else {
                BorderType::Rounded
            })
            .border_style(border)
            .title(Span::styled(title, border))
            .style(theme.plain());
        let inner = block.inner(area);
        block.render(area, buf);
        let text = manager.pane_text(pane, 0).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        // The screen's last lines with something on them, as many as fit.
        let used = lines
            .iter()
            .rposition(|line| !line.trim().is_empty())
            .map_or(0, |last| last + 1);
        let from = used.saturating_sub(usize::from(inner.height));
        let style = if front { theme.plain() } else { theme.dim() };
        for (row, line) in lines[from..used].iter().enumerate() {
            crate::text::put(
                buf,
                inner.x,
                inner.y + cells(row),
                line,
                usize::from(inner.width),
                style,
            );
        }
    }
}

impl<A: App> Overlay<A> for Cards {
    fn key(&mut self, chord: Chord, _: &mut Manager<A>) -> Flow {
        if self.panes.is_empty() {
            return Flow::Close;
        }
        match chord.key {
            Key::Esc | Key::Char('q') => Flow::Close,
            Key::Left | Key::Char('h' | 'k') => {
                self.on = self.at(-1);
                Flow::Stay
            }
            Key::Right | Key::Char('l' | 'j') | Key::Tab => {
                self.on = self.at(1);
                Flow::Stay
            }
            Key::Enter | Key::Char(' ') => Flow::Focus(self.panes[self.on]),
            _ => Flow::Stay,
        }
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        let whole = screen.whole();
        crate::text::clear(buf, whole);
        buf.set_style(whole, theme.plain());
        self.drawn.clear();
        if self.panes.is_empty() {
            return None;
        }
        // The card on: three fifths of the screen wide, four fifths high,
        // in the middle; each one behind it a step out and a row shorter
        // at each end.
        let width = (whole.width * 3 / 5).max(whole.width.min(30));
        let height = (whole.height * 4 / 5).max(whole.height.min(8));
        let x = whole.x + (whole.width - width) / 2;
        let y = whole.y + (whole.height.saturating_sub(height + 1)) / 2;
        let step = ((whole.width - width) / 2 / u16::try_from(SIDE + 1).unwrap_or(3)).max(2);
        let count = self.panes.len();
        let side = SIDE.min((count - 1) / 2 + usize::from(count.is_multiple_of(2) && count > 1));
        // The farthest first, the nearest over them.
        for depth in (1..=side).rev() {
            let shrink = cells(depth);
            let behind_h = height.saturating_sub(shrink * 2);
            let offset = step * cells(depth);
            let top = y + shrink;
            let left = self.at(-isize::try_from(depth).unwrap_or(0));
            let right = self.at(isize::try_from(depth).unwrap_or(0));
            if left != self.on {
                let area =
                    Rect::new(x.saturating_sub(offset), top, width, behind_h).intersection(whole);
                self.card(manager, left, area, false, theme, buf);
                self.drawn.push((area, left));
            }
            if right != self.on && right != left {
                let area = Rect::new(x + offset, top, width, behind_h).intersection(whole);
                self.card(manager, right, area, false, theme, buf);
                self.drawn.push((area, right));
            }
        }
        let front = Rect::new(x, y, width, height).intersection(whole);
        self.card(manager, self.on, front, true, theme, buf);
        self.drawn.push((front, self.on));
        // Below: where it is among them, and its keys.
        let dots: String = (0..count)
            .map(|index| if index == self.on { '●' } else { '○' })
            .collect();
        let hint = format!(
            "{dots}   {} / {count}   ← h  l →  Enter goes · Esc",
            self.on + 1
        );
        let hint_y = (y + height + 1).min(whole.y + whole.height.saturating_sub(1));
        let hint_x = whole.x + whole.width.saturating_sub(cells(crate::text::width(&hint))) / 2;
        crate::text::put(
            buf,
            hint_x,
            hint_y,
            &hint,
            usize::from(whole.width),
            Style::default().fg(theme.focused),
        );
        None
    }

    fn chip(&self) -> &'static str {
        "CARDS"
    }

    /// A click on the card on goes to it; on one behind, turns to it.
    fn click(&mut self, at: Position, _: &mut Manager<A>) -> Flow {
        let Some(&(_, index)) = self.drawn.iter().rev().find(|(area, _)| area.contains(at)) else {
            return Flow::Close;
        };
        if index == self.on {
            Flow::Focus(self.panes[index])
        } else {
            self.on = index;
            Flow::Stay
        }
    }
}
