//! A task board, a small app on ctm-app: three columns of cards, To do,
//! Doing, Done, a pane each. Its session is kept.
//!
//! A column's cards are items: `$mod+j` / `$mod+k` card to card (past the
//! last, the next pane), `$mod+Shift+j` / `k` move one (a locked card
//! keeps its place, others jump it), `$mod+Shift+x` locks one; `>` / `<`
//! send the card to the next / previous column; `a` adds one. `:q`
//! quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "../support/mod.rs"]
mod support;

use std::borrow::Cow;
use std::cell::RefCell;

use ctm::{Act, Bind, Component, Direction, Keymaps, ModeMap, Outcome, PaneCtx, PaneView};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use support::{Demo, Registry};

/// The columns, in order.
const COLUMNS: [&str; 3] = ["To do", "Doing", "Done"];

/// A card: what it says, and whether it is locked in its place.
#[derive(Clone)]
struct Card {
    title: String,
    locked: bool,
}

thread_local! {
    /// The board every column reads.
    static BOARD: RefCell<[Vec<Card>; 3]> = RefCell::new([
        cards(&["Write the release notes", "Fix the login timeout", "Review the port data", "Plan the Q1 roadmap"]),
        cards(&["Ship the timeline", "Answer the auditors"]),
        cards(&["Move to the new server"]),
    ]);
}

fn cards(titles: &[&str]) -> Vec<Card> {
    titles
        .iter()
        .map(|title| Card {
            title: (*title).to_owned(),
            locked: false,
        })
        .collect()
}

/// One column: its cards, a cursor on one.
struct Column {
    at: usize,
    on: usize,
    added: usize,
}

impl Column {
    const fn new(at: usize) -> Self {
        Self {
            at,
            on: 0,
            added: 0,
        }
    }

    fn len(&self) -> usize {
        BOARD.with(|board| board.borrow()[self.at].len())
    }

    /// The card on the cursor sent to column `to`: whether it went.
    fn send(&mut self, to: usize) -> bool {
        BOARD.with(|board| {
            let mut board = board.borrow_mut();
            if self.on >= board[self.at].len() || board[self.at][self.on].locked {
                return false;
            }
            let card = board[self.at].remove(self.on);
            board[to].push(card);
            self.on = self.on.min(board[self.at].len().saturating_sub(1));
            true
        })
    }
}

impl Component for Column {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(COLUMNS[self.at])
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        BOARD.with(|board| {
            let board = board.borrow();
            let cards = &board[self.at];
            self.on = self.on.min(cards.len().saturating_sub(1));
            for (at, (card, y)) in cards
                .iter()
                .zip((area.y..area.bottom()).step_by(2))
                .enumerate()
            {
                let mark = if card.locked { "🔒 " } else { "▪ " };
                let style = if pane.focused && at == self.on {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                buf.set_stringn(
                    area.x + 1,
                    y,
                    format!("{mark}{}", card.title),
                    usize::from(area.width.saturating_sub(2)),
                    style,
                );
            }
        });
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: "column".to_owned(),
            modes: vec![ModeMap::new("normal", "NORMAL").binds([
                Bind::act(">", "next", "the card to the next column"),
                Bind::act("<", "previous", "the card to the column before"),
                Bind::act("a", "add", "a new card"),
                Bind::motion("j", "down", "the card below"),
                Bind::motion("k", "up", "the card above"),
            ])],
        }
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        match act.action.as_str() {
            "next" | "previous" => {
                let to = if act.action == "next" {
                    (self.at + 1).min(COLUMNS.len() - 1)
                } else {
                    self.at.saturating_sub(1)
                };
                if to == self.at || !self.send(to) {
                    pane.say("it stays: locked, or at the end");
                } else {
                    pane.say(format!("to {}", COLUMNS[to]));
                }
            }
            "add" => {
                self.added += 1;
                let title = format!("A new card {}", self.added);
                BOARD.with(|board| {
                    board.borrow_mut()[self.at].push(Card {
                        title,
                        locked: false,
                    });
                });
                self.on = self.len() - 1;
            }
            "down" => self.on = (self.on + 1).min(self.len().saturating_sub(1)),
            "up" => self.on = self.on.saturating_sub(1),
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn has_items(&self) -> bool {
        self.len() > 0
    }

    fn focus_item(&mut self, direction: Direction) -> bool {
        match direction {
            Direction::Down if self.on + 1 < self.len() => self.on += 1,
            Direction::Up if self.on > 0 => self.on -= 1,
            _ => return false,
        }
        true
    }

    fn enter_items(&mut self, from: Direction) {
        if from == Direction::Down {
            self.on = self.len().saturating_sub(1);
        } else if from == Direction::Up {
            self.on = 0;
        }
    }

    fn move_item(&mut self, direction: Direction) -> bool {
        let later = match direction {
            Direction::Down => true,
            Direction::Up => false,
            _ => return false,
        };
        BOARD.with(|board| {
            let cards = &mut board.borrow_mut()[self.at];
            if cards.get(self.on).is_none_or(|card| card.locked) {
                return false;
            }
            let mut to = self.on;
            loop {
                let next = if later {
                    Some(to + 1).filter(|next| *next < cards.len())
                } else {
                    to.checked_sub(1)
                };
                let Some(next) = next else {
                    return false;
                };
                to = next;
                if !cards[to].locked {
                    break;
                }
            }
            cards.swap(self.on, to);
            self.on = to;
            true
        })
    }

    fn lock_item(&mut self) -> Option<bool> {
        BOARD.with(|board| {
            let mut board = board.borrow_mut();
            let card = board[self.at].get_mut(self.on)?;
            card.locked = !card.locked;
            Some(card.locked)
        })
    }

    fn item_name(&self) -> Option<String> {
        BOARD.with(|board| {
            board.borrow()[self.at]
                .get(self.on)
                .map(|card| card.title.clone())
        })
    }

    fn status(&self) -> Option<String> {
        Some(format!("{} cards", self.len()))
    }

    fn animating(&self) -> bool {
        // Another column's send shows here on the next frame.
        true
    }
}

fn main() {
    let registry = Registry::new(vec![
        ("todo", "To do", |_| Box::new(Column::new(0))),
        ("doing", "Doing", |_| Box::new(Column::new(1))),
        ("done", "Done", |_| Box::new(Column::new(2))),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "board: Alt+j/k cards · Alt+Shift+j/k moves · Alt+Shift+x locks · > < columns · a adds · :q",
    );
    if !demo.with_session("ctm-example-board.json") {
        demo.command("open todo");
        demo.command("open doing");
        demo.command("open done");
        demo.command("focus left");
        demo.command("focus left");
    }
    demo.run();
}
