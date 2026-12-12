//! `stats`: what the model has learned, in a pane, drawn as charts.
//!
//! For each level: a gauge of how often its first guess was right, with
//! its steps and states; then bar charts of the likeliest next states
//! from here, the states gone to most and the actions taken most, each
//! bar scaled to the chart's largest and drawn in eighths of a cell. The
//! `stats` command opens it floating; it is a pane like any other.

use std::borrow::Cow;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use crate::app::App;
use crate::component::{Component, Outcome, PaneCtx, PaneView, STATS};
use crate::keymap::{Act, Bind, Keymaps, ModeMap};
use crate::model::LevelStats;
use crate::text::{cells, fit, width};
use crate::theme::Theme;

/// The stats component: how far it is scrolled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    top: usize,
    theme: Theme,
    /// How many rows it last drew: a page.
    page: usize,
}

/// A whole percentage.
fn percent(p: f64) -> String {
    format!("{:.0}%", p * 100.0)
}

/// What a chart's bars are coloured by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hue {
    /// The guesses' gauge.
    Right,
    /// The likeliest next states.
    Next,
    /// The states gone to most.
    Most,
    /// The actions taken most.
    Actions,
}

/// A row of the pane.
#[derive(Debug, Clone, PartialEq)]
enum Row {
    /// A level's name.
    Level(String),
    /// What a chart under it shows.
    Heading(String),
    /// A line of text, dimmed.
    Note(String),
    /// A bar: its label, its share of the chart's largest (0 to 1), the
    /// value written after it, and its colour.
    Bar(String, f64, String, Hue),
}

/// `values` as a chart's bars, each scaled to the largest.
fn bars<T: Copy>(
    values: &[(String, T)],
    of: impl Fn(T) -> f64,
    said: impl Fn(T) -> String,
    hue: Hue,
) -> Vec<Row> {
    let largest = values
        .iter()
        .map(|(_, value)| of(*value))
        .fold(0.0, f64::max);
    values
        .iter()
        .map(|(label, value)| {
            let share = if largest > 0.0 {
                of(*value) / largest
            } else {
                0.0
            };
            Row::Bar(label.clone(), share, said(*value), hue)
        })
        .collect()
}

/// A level's figures as rows: its name, its guesses' gauge, then a chart
/// each of the likeliest next states, the states gone to most and the
/// actions taken most.
fn rows(level: &LevelStats) -> Vec<Row> {
    let mut out = vec![Row::Level(level.level.to_uppercase())];
    // A level of charts alone guesses nothing: no gauge.
    let guesses = level.steps > 0 || level.tried > 0 || level.charts.is_empty();
    match level.accuracy() {
        _ if !guesses => {}
        Some(share) => out.push(Row::Bar(
            "right".to_owned(),
            share,
            percent(share),
            Hue::Right,
        )),
        None => out.push(Row::Note("no guesses yet".to_owned())),
    }
    if guesses {
        out.push(Row::Note(format!(
            "{} of {} guesses right · {} steps · {} states",
            level.hit, level.tried, level.steps, level.states
        )));
    }
    if let Some(from) = &level.from
        && !level.next.is_empty()
    {
        out.push(Row::Heading(format!("next from {from}")));
        // Probabilities against the whole, not the largest: 50% is half.
        out.extend(
            level
                .next
                .iter()
                .map(|(state, p)| Row::Bar(state.clone(), *p, percent(*p), Hue::Next)),
        );
    }
    if !level.most.is_empty() {
        out.push(Row::Heading("gone to most".to_owned()));
        out.extend(bars(&level.most, f64::from, |n| n.to_string(), Hue::Most));
    }
    if !level.actions.is_empty() {
        out.push(Row::Heading("actions".to_owned()));
        out.extend(bars(
            &level.actions,
            f64::from,
            |n| n.to_string(),
            Hue::Actions,
        ));
    }
    for (heading, values) in &level.charts {
        if !values.is_empty() {
            out.push(Row::Heading(heading.clone()));
            out.extend(bars(values, f64::from, |n| n.to_string(), Hue::Actions));
        }
    }
    out
}

/// A bar `share` of `room` cells long, in eighths of a cell.
fn bar_text(share: f64, room: usize) -> String {
    const EIGHTHS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let eighths = (share.clamp(0.0, 1.0) * room as f64 * 8.0).round() as usize;
    let mut text = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        text.push(EIGHTHS[eighths % 8 - 1]);
    }
    // Something there, however small, shows.
    if text.is_empty() && share > 0.0 {
        text.push('▏');
    }
    text
}

impl Stats {
    /// The component, scrolled to where `saved` says.
    #[must_use]
    pub fn new(saved: Option<&serde_json::Value>, theme: Theme) -> Self {
        let top = saved
            .and_then(|saved| saved.get("top"))
            .and_then(serde_json::Value::as_u64)
            .and_then(|top| usize::try_from(top).ok())
            .unwrap_or(0);
        Self {
            top,
            theme,
            page: 1,
        }
    }
}

impl<A: App> Component<A> for Stats {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Stats")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let all: Vec<Row> = pane.stats.iter().flat_map(rows).collect();
        self.top = self.top.min(all.len().saturating_sub(1));
        self.page = usize::from(area.height).max(1);
        let total = usize::from(area.width);
        // The labels' column: as wide as the widest, at most a third.
        let labels = all
            .iter()
            .filter_map(|row| match row {
                Row::Bar(label, ..) => Some(width(label)),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            .min(total / 3);
        // The values' column: as wide as the widest, right-aligned, so
        // every bar starts and can end at the same column.
        let values = all
            .iter()
            .filter_map(|row| match row {
                Row::Bar(_, _, value, _) => Some(width(value)),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let theme = &self.theme;
        let hue = |hue: Hue| -> Color {
            match hue {
                Hue::Right => theme.ok,
                Hue::Next => theme.focused,
                Hue::Most => theme.info,
                Hue::Actions => theme.warning,
            }
        };
        let shown = all.iter().skip(self.top).take(usize::from(area.height));
        for (line, row) in shown.enumerate() {
            let y = area.y + cells(line);
            match row {
                Row::Level(name) => {
                    let style = Theme::coloured(theme.focused).add_modifier(Modifier::BOLD);
                    crate::text::put(buf, area.x, y, fit(name, total), total, style);
                }
                Row::Heading(text) => {
                    let room = total.saturating_sub(2);
                    let style = Theme::coloured(theme.heading).add_modifier(Modifier::BOLD);
                    crate::text::put(buf, area.x + 2, y, fit(text, room), room, style);
                }
                Row::Note(text) => {
                    let room = total.saturating_sub(4);
                    crate::text::put(buf, area.x + 4, y, fit(text, room), room, theme.dim());
                }
                Row::Bar(label, share, value, colour) => {
                    // Label, bar, value: the bar takes what is left.
                    let x0 = area.x + 4;
                    let room = total.saturating_sub(4);
                    let label = fit(label, labels.min(room));
                    crate::text::put(buf, x0, y, &label, room, theme.plain());
                    let bar_room = room.saturating_sub(labels + 1 + values + 1);
                    let bar = bar_text(*share, bar_room);
                    let bar_x = x0 + cells(labels + 1);
                    // The track the bar runs in, faint, then the bar.
                    let track = "·".repeat(bar_room);
                    crate::text::put(buf, bar_x, y, &track, bar_room, theme.dim());
                    crate::text::put(buf, bar_x, y, &bar, bar_room, Theme::coloured(hue(*colour)));
                    let value_x = bar_x + cells(bar_room + 1 + values.saturating_sub(width(value)));
                    // Never past its own edge, onto the pane beside it:
                    // too narrow for the value, its start shown, or none.
                    let left = usize::from(area.right().saturating_sub(value_x));
                    if left > 0 {
                        crate::text::put(
                            buf,
                            value_x,
                            y,
                            fit(value, values.min(left)),
                            values.min(left),
                            theme.plain().add_modifier(Modifier::BOLD),
                        );
                    }
                }
            }
        }
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: STATS.to_owned(),
            modes: vec![ModeMap::new("normal", "NORMAL").counts().binds([
                Bind::motion("j", "down", "scroll down"),
                Bind::motion("Down", "down", "scroll down"),
                Bind::motion("k", "up", "scroll up"),
                Bind::motion("Up", "up", "scroll up"),
                Bind::motion("gg", "top", "back to the top"),
                Bind::motion("G", "bottom", "to the end"),
                Bind::motion("Ctrl+d", "half-down", "half a page down"),
                Bind::motion("Ctrl+u", "half-up", "half a page up"),
                Bind::motion("PageDown", "page-down", "a page down"),
                Bind::motion("PageUp", "page-up", "a page up"),
            ])],
        }
    }

    fn act(&mut self, act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome<A> {
        match act.action.as_str() {
            "down" => self.top = self.top.saturating_add(act.times()),
            "up" => self.top = self.top.saturating_sub(act.times()),
            "top" => self.top = 0,
            // Kept to what there is when drawn.
            "bottom" => self.top = usize::MAX,
            "half-down" => self.top = self.top.saturating_add((self.page / 2).max(1)),
            "half-up" => self.top = self.top.saturating_sub((self.page / 2).max(1)),
            "page-down" => self.top = self.top.saturating_add(self.page),
            "page-up" => self.top = self.top.saturating_sub(self.page),
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    /// The wheel scrolls it as `j` and `k` do.
    fn scroll(&mut self, down: bool, lines: usize, _pane: &mut PaneCtx<'_>) -> Outcome<A> {
        self.top = if down {
            self.top.saturating_add(lines)
        } else {
            self.top.saturating_sub(lines)
        };
        Outcome::Handled
    }

    fn save(&self) -> serde_json::Value {
        serde_json::json!({ "top": self.top })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_drawn_in_eighths_and_something_small_still_shows() {
        assert_eq!(bar_text(1.0, 4), "████");
        assert_eq!(bar_text(0.5, 4), "██");
        assert_eq!(bar_text(0.5625, 4), "██▎", "two and two eighths");
        assert_eq!(bar_text(0.001, 4), "▏");
        assert_eq!(bar_text(0.0, 4), "");
        assert_eq!(bar_text(2.0, 3), "███", "never past its room");
    }

    #[test]
    fn counts_are_scaled_to_the_largest_and_probabilities_to_the_whole() {
        let level = LevelStats {
            level: "nodes".to_owned(),
            steps: 4,
            states: 2,
            tried: 2,
            hit: 1,
            from: Some("a".to_owned()),
            next: vec![("b".to_owned(), 0.25)],
            most: vec![("a".to_owned(), 4), ("b".to_owned(), 2)],
            actions: Vec::new(),
            charts: vec![("slips".to_owned(), vec![("esc".to_owned(), 3)])],
        };
        let all = rows(&level);
        assert!(all.contains(&Row::Bar("b".to_owned(), 0.25, "25%".to_owned(), Hue::Next)));
        assert!(all.contains(&Row::Bar("a".to_owned(), 1.0, "4".to_owned(), Hue::Most)));
        assert!(all.contains(&Row::Bar("b".to_owned(), 0.5, "2".to_owned(), Hue::Most)));
        assert!(
            !all.contains(&Row::Heading("actions".to_owned())),
            "none taken"
        );
        assert!(all.contains(&Row::Heading("slips".to_owned())));
        assert!(all.contains(&Row::Bar(
            "esc".to_owned(),
            1.0,
            "3".to_owned(),
            Hue::Actions
        )));
    }
}
