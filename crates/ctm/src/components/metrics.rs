//! `metrics`: the debug metrics book in a pane. A line a series (its
//! last value, median and 95th percentile over the window), then each
//! pane's counters. The `metrics` command opens it floating and starts
//! recording; closing it stops.

use std::borrow::Cow;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use crate::app::App;
use crate::component::{Component, METRICS, Outcome, PaneCtx, PaneView};
use crate::keymap::{Act, Bind, Keymaps, ModeMap};
use crate::text::{cells, fit};
use crate::theme::Theme;

/// The metrics component: how far it is scrolled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    top: usize,
    theme: Theme,
    /// How many rows it last drew: a page.
    page: usize,
}

impl Metrics {
    /// The pane, scrolled as `saved` says.
    #[must_use]
    pub fn new(saved: Option<&serde_json::Value>, theme: Theme) -> Self {
        let top = saved
            .and_then(|saved| saved.get("top")?.as_u64())
            .and_then(|top| usize::try_from(top).ok())
            .unwrap_or(0);
        Self {
            top,
            theme,
            page: 1,
        }
    }
}

/// A line of the pane: a heading, or a line under one.
enum Line {
    Heading(String),
    Value(String),
}

impl<A: App> Component<A> for Metrics {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Metrics")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let mut lines = Vec::new();
        if !pane.metrics.on() {
            lines.push(Line::Value(
                "metrics record in a debug build only".to_owned(),
            ));
        }
        lines.push(Line::Heading(format!(
            "{:<28} {:>9} {:>9} {:>9}",
            "series (ms, MB, count)", "last", "p50", "p95"
        )));
        for summary in pane.metrics.summaries() {
            lines.push(Line::Value(format!(
                "{:<28} {:>9.2} {:>9.2} {:>9.2}",
                fit(&summary.name, 28),
                summary.last,
                summary.p50,
                summary.p95
            )));
        }
        for (name, counters) in pane.metrics.counters() {
            lines.push(Line::Heading(name.clone()));
            for (counter, count) in counters {
                lines.push(Line::Value(format!("  {counter:<26} {count:>9}")));
            }
        }
        self.top = self.top.min(lines.len().saturating_sub(1));
        self.page = usize::from(area.height).max(1);
        let total = usize::from(area.width);
        for (at, line) in lines
            .iter()
            .skip(self.top)
            .take(usize::from(area.height))
            .enumerate()
        {
            let y = area.y + cells(at);
            let (text, style) = match line {
                Line::Heading(text) => (
                    text,
                    Theme::coloured(self.theme.focused).add_modifier(Modifier::BOLD),
                ),
                Line::Value(text) => (text, self.theme.plain()),
            };
            crate::text::put(buf, area.x, y, fit(text, total), total, style);
        }
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: METRICS.to_owned(),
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
