//! TIMELINE mode: a time range set live. A strip under the bar shows a
//! time axis, a cell a step (an hour, a day, a week, a month), the range
//! lit and its ends written; each key moves the range and every pane is
//! told at once ([`crate::Component::time_range`]), so what has a time
//! narrows as the range moves. Esc leaves it, the range kept (the bar
//! says it); `x` clears it.
//!
//! Its keys: `h` / `l` the range a step earlier, later; `H` / `L` its end
//! alone a step earlier, later; `<` / `>` a step shorter, longer at its
//! start; `+` / `-` a finer, coarser step; `n` its end at now; `x` none;
//! Esc out.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};

use super::{Flow, Overlay};
use crate::app::App;
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::theme::Theme;
use crate::time::{Step, clock_text, date_text};

/// The overlay: it keeps nothing; the range is the manager's.
pub(crate) struct TimeMode;

/// Now, in Unix seconds.
fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(0))
}

/// `range`, its ends on `step`'s buckets, a step long at the least.
fn snapped(range: (i64, i64), step: Step) -> (i64, i64) {
    let from = step.floor(range.0);
    let until = step.floor(range.1).max(step.next(from));
    (from, until)
}

/// `time` as the strip writes it: a date, and the time at an hour's step.
fn written(time: i64, step: Step) -> String {
    if step == Step::Hour {
        format!("{} {}", date_text(time), clock_text(time))
    } else {
        date_text(time)
    }
}

impl TimeMode {
    /// Opens it: the range set kept, or a week by the day up to now.
    pub(crate) fn open<A: App>(manager: &mut Manager<A>) -> Self {
        if manager.range.is_none() {
            let step = manager.range_step;
            let until = step.next(step.floor(now()));
            let mut from = until;
            for _ in 0..7 {
                from = step.previous(from);
            }
            manager.set_time_range(Some((from, until)));
        }
        Self
    }
}

impl<A: App> Overlay<A> for TimeMode {
    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let step = manager.range_step;
        let Some((from, until)) = manager.range else {
            return Flow::Close;
        };
        let range = match chord.key {
            Key::Esc => return Flow::Close,
            // H / L (a capital comes as Shift and its letter): the end.
            Key::Char('H') => Some((from, step.previous(until).max(step.next(from)))),
            Key::Char('h') if chord.shift => {
                Some((from, step.previous(until).max(step.next(from))))
            }
            Key::Char('L') => Some((from, step.next(until))),
            Key::Char('l') if chord.shift => Some((from, step.next(until))),
            Key::Char('h') => Some((step.previous(from), step.previous(until))),
            Key::Char('l') => Some((step.next(from), step.next(until))),
            Key::Char('<') => Some((step.next(from).min(step.previous(until)), until)),
            Key::Char('>') => Some((step.previous(from), until)),
            Key::Char('+' | '-') => {
                let finer = chord.key == Key::Char('+');
                if let Some(next) = step.zoomed(finer) {
                    manager.range_step = next;
                    Some(snapped((from, until), next))
                } else {
                    None
                }
            }
            Key::Char('n') => {
                let length = until - from;
                let end = step.next(step.floor(now()));
                Some(snapped((end - length, end), step))
            }
            Key::Char('x') => {
                manager.set_time_range(None);
                return Flow::Close;
            }
            _ => None,
        };
        if let Some(range) = range {
            manager.set_time_range(Some(range));
        }
        Flow::Stay
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        let tiling = screen.tiling;
        if tiling.is_empty() {
            return None;
        }
        let line = Rect::new(tiling.x, tiling.y, tiling.width, 1);
        let band = Style::default().fg(theme.muted).bg(theme.tabs);
        buf.set_style(line, band);
        let step = manager.range_step;
        let (from, until) = manager.range?;
        let words = format!(
            " {} → {} · by the {} ",
            written(from, step),
            written(until, step),
            step.name()
        );
        let chip = Theme::chip(theme.mode).add_modifier(Modifier::BOLD);
        let (end, _) = buf.set_stringn(line.x, line.y, " TIMELINE ", usize::from(line.width), chip);
        let room = usize::from(line.right().saturating_sub(end));
        let (end, _) = buf.set_stringn(end, line.y, &words, room, band.fg(theme.text));
        // The axis: a cell a step, the range lit, centred on it.
        let cells = usize::from(line.right().saturating_sub(end + 1));
        let mut steps = 0usize;
        let mut at = from;
        while at < until && steps < cells {
            at = step.next(at);
            steps += 1;
        }
        let mut start = from;
        for _ in 0..cells.saturating_sub(steps) / 2 {
            start = step.previous(start);
        }
        let lit = Theme::coloured(theme.scope).bg(theme.tabs);
        let mut bucket = start;
        for x in end..end + u16::try_from(cells).unwrap_or(0) {
            let inside = bucket >= from && bucket < until;
            let glyph = if inside { "█" } else { "·" };
            buf.set_string(x, line.y, glyph, if inside { lit } else { band });
            bucket = step.next(bucket);
        }
        None
    }

    fn chip(&self) -> &'static str {
        "TIMELINE"
    }

    fn line_keys(&self) -> Option<&'static str> {
        Some("h/l move · H/L its end · < > length · + - step · n now · x clear · Esc")
    }

    /// A click anywhere leaves it, the range kept.
    fn click(&mut self, _at: Position, _manager: &mut Manager<A>) -> Flow {
        Flow::Close
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::DAY;

    #[test]
    fn a_range_snaps_to_its_step_and_is_a_step_at_the_least() {
        assert_eq!(snapped((DAY + 5, DAY + 7), Step::Day), (DAY, 2 * DAY));
        assert_eq!(
            snapped((3 * DAY + 1, 5 * DAY + 2), Step::Day),
            (3 * DAY, 5 * DAY)
        );
    }
}
