//! The status line, the screen's last, under the command line: the mode
//! the focused pane is in, where it runs (`⌂ ~/src`, `⇄ web1`), the keys
//! most used in that mode, and the host's status at the right end.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use crate::app::App;
use crate::manager::Manager;
use crate::text::{cells, fit, width};
use crate::theme::Theme;

/// Draws the status line in `area`.
pub(crate) fn draw<A: App>(manager: &Manager<A>, area: Rect, theme: &Theme, buf: &mut Buffer) {
    if area.is_empty() {
        return;
    }
    buf.set_style(area, theme.on_bar());
    let chip = manager.chip();
    // A terminal's first mode, where it takes every key, is TERM.
    let word = if chip == "NORMAL" && manager.focused_takes_raw() {
        "TERM".to_owned()
    } else {
        chip
    };
    let chip_style = match word.as_str() {
        "NORMAL" | "TERM" => Theme::chip(theme.focused),
        "COMMAND" | "PREFIX" => Theme::chip(theme.indicator),
        _ => Theme::chip(manager.mode_colour().unwrap_or(theme.mode)),
    };
    let mut spans: Vec<Span<'_>> = vec![Span::styled(format!(" {word} "), chip_style)];
    if let Some(place) = manager.focused_place() {
        spans.push(Span::styled(
            format!(" {place} "),
            Theme::coloured(theme.scope)
                .bg(theme.bar)
                .add_modifier(Modifier::BOLD),
        ));
    }
    // The time range set (TIMELINE mode), after the mode is left.
    if let Some((from, until)) = manager.time_range().filter(|_| word != "TIMELINE") {
        let day = |time: i64| crate::time::date_text(time)[5..].to_owned();
        spans.push(Span::styled(
            format!(" ⏱ {} → {} ", day(from), day(until)),
            Theme::coloured(theme.scope).bg(theme.bar),
        ));
    }
    let keys = manager.status_keys();
    if !keys.is_empty() {
        spans.push(Span::styled(format!(" {keys}"), theme.on_bar()));
    }
    // At the right end: the focused pane's word (`✎ WRITE`) and the
    // host's status (the clock).
    let word = manager
        .focused_bar_word()
        .map(|word| format!("{word}  "))
        .unwrap_or_default();
    let right = fit(
        &format!(" {word}{} ", manager.status()),
        usize::from(area.width),
    );
    let right_wide = cells(width(&right));
    let room = area.width.saturating_sub(right_wide);
    crate::text::put_line(buf, area.x, area.y, &Line::from(spans), room);
    crate::text::put(
        buf,
        area.x + area.width - right_wide,
        area.y,
        &right,
        usize::from(right_wide),
        theme.on_bar(),
    );
}
