//! `stats`: what the model has learned, in a pane.
//!
//! One line a figure, cut to fit: for each level its steps, its states
//! and how often its first guess was right, the likeliest next states
//! from here, the states gone to most, and the actions taken most. The
//! `stats` command opens it floating; it is a pane like any other.

use std::borrow::Cow;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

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
}

/// A whole percentage.
fn percent(p: f64) -> String {
    format!("{:.0}%", p * 100.0)
}

/// A row of the pane: a level's name, or a figure under it.
enum Row {
    /// A level's name.
    Level(String),
    /// A figure: what it is, when that needs saying, and its values.
    Figure(Option<String>, String),
}

/// A level's figures as rows: its name, what it has counted, then the
/// likeliest next states, the states gone to most and the actions taken
/// most.
fn rows(level: &LevelStats) -> Vec<Row> {
    let guesses = level.accuracy().map_or_else(
        || "no guesses yet".to_owned(),
        |share| format!("{} right of {}", percent(share), level.tried),
    );
    let counted = format!(
        "{} steps · {} states · {guesses}",
        level.steps, level.states
    );
    let mut out = vec![
        Row::Level(level.level.to_uppercase()),
        Row::Figure(None, counted),
    ];
    let mut figure = |key: String, values: Vec<String>| {
        if !values.is_empty() {
            out.push(Row::Figure(Some(key), values.join(" · ")));
        }
    };
    if let Some(from) = &level.from {
        let next = level
            .next
            .iter()
            .map(|(state, p)| format!("{state} {}", percent(*p)));
        figure(format!("next from {from}"), next.collect());
    }
    let most = level
        .most
        .iter()
        .map(|(state, count)| format!("{state} {count}"));
    figure("most".to_owned(), most.collect());
    let actions = level
        .actions
        .iter()
        .map(|(action, count)| format!("{action} {count}"));
    figure("actions".to_owned(), actions.collect());
    out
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
        Self { top, theme }
    }
}

impl<A: App> Component<A> for Stats {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Stats")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let all: Vec<Row> = pane.stats.iter().flat_map(rows).collect();
        self.top = self.top.min(all.len().saturating_sub(1));
        let total = usize::from(area.width);
        let shown = all.iter().skip(self.top).take(usize::from(area.height));
        for (line, row) in shown.enumerate() {
            let y = area.y + cells(line);
            let (key, value) = match row {
                Row::Level(name) => {
                    let style = Theme::coloured(self.theme.focused).add_modifier(Modifier::BOLD);
                    crate::text::put(buf, area.x, y, fit(name, total), total, style);
                    continue;
                }
                Row::Figure(key, value) => (key.as_deref().unwrap_or_default(), value),
            };
            // Indented under its level; the values follow the key, so
            // what is cut is the end of the list, the least of it.
            let room = total.saturating_sub(2);
            let key = fit(key, room);
            crate::text::put(buf, area.x + 2, y, &key, room, self.theme.dim());
            let used = if key.is_empty() { 0 } else { width(&key) + 2 };
            let value = fit(value, room.saturating_sub(used));
            let x = area.x + 2 + cells(used);
            crate::text::put(
                buf,
                x,
                y,
                &value,
                room.saturating_sub(used),
                self.theme.plain(),
            );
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
            ])],
        }
    }

    fn act(&mut self, act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome<A> {
        match act.action.as_str() {
            "down" => self.top = self.top.saturating_add(act.times()),
            "up" => self.top = self.top.saturating_sub(act.times()),
            "top" => self.top = 0,
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn save(&self) -> serde_json::Value {
        serde_json::json!({ "top": self.top })
    }
}
