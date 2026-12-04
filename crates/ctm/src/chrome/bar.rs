//! The bar: the workspaces, the mode, and the path to the focused node,
//! with the host's status at its right end.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use crate::app::App;
use crate::config::DEFAULT_MODE;
use crate::manager::{Manager, Target};
use crate::scope::ScopeStep;
use crate::text::{cells, fit, width};
use crate::theme::Theme;

/// Draws the bar in `area`; gives where each workspace's chip is, for a
/// click to land on.
pub(crate) fn draw<A: App>(
    manager: &Manager<A>,
    area: Rect,
    theme: &Theme,
    buf: &mut Buffer,
) -> Vec<(Rect, Target)> {
    if area.is_empty() {
        return Vec::new();
    }
    buf.set_style(area, theme.on_bar());
    let tree = manager.tree();
    let mut spans: Vec<Span<'_>> = Vec::new();
    let mut chips = Vec::new();
    let mut x = area.x;
    for (n, ws) in tree.workspaces() {
        let name = chip_name(manager, n, &ws.name);
        let style = if n == tree.current() {
            Theme::chip(theme.focused)
        } else {
            theme.on_bar()
        };
        let chip = Rect::new(x, area.y, cells(width(&name)), 1).intersection(area);
        chips.push((chip, Target::Workspace(n)));
        x = x.saturating_add(chip.width);
        spans.push(Span::styled(name, style));
    }
    let chip = manager.chip();
    let chip_style = match chip.as_str() {
        "NORMAL" => theme.on_bar(),
        "COMMAND" | "PREFIX" => Theme::chip(theme.indicator),
        _ => Theme::chip(manager.mode_colour().unwrap_or(theme.mode)),
    };
    spans.push(Span::styled(format!(" -- {chip} -- "), chip_style));
    // The time range set (TIMELINE mode), after the mode is left.
    if let Some((from, until)) = manager.time_range().filter(|_| chip != "TIMELINE") {
        let day = |time: i64| crate::time::date_text(time)[5..].to_owned();
        spans.push(Span::styled(
            format!("⏱ {} → {}  ", day(from), day(until)),
            Theme::coloured(theme.scope).bg(theme.bar),
        ));
    }
    spans.extend(scope_spans(manager, theme));
    let status = manager.status();
    // The focused pane's word first (`✎ WRITE`), then the panes, then the
    // host's status.
    let word = manager
        .focused_bar_word()
        .map(|word| format!("{word}  "))
        .unwrap_or_default();
    let right = format!(
        "{word}panes {}{}{status} ",
        tree.panes().len(),
        if status.is_empty() { "" } else { "  " }
    );
    // The workspace menu's `MENU`, at the right end, after the rest.
    let mark = "MENU ";
    let mark_wide = cells(width(mark)).min(area.width);
    let right = fit(&right, usize::from(area.width.saturating_sub(mark_wide)));
    let room = area
        .width
        .saturating_sub(cells(width(&right)) + mark_wide + 1);
    crate::text::put_line(buf, area.x, area.y, &Line::from(spans), room);
    let mark_at = area.x + area.width - mark_wide;
    let right_at = mark_at.saturating_sub(cells(width(&right)));
    crate::text::put(
        buf,
        right_at,
        area.y,
        &right,
        usize::from(area.width),
        theme.on_bar(),
    );
    crate::text::put(
        buf,
        mark_at,
        area.y,
        mark,
        usize::from(mark_wide),
        theme.on_bar().add_modifier(Modifier::BOLD),
    );
    // Drawn over the chips' end, and so hit before them.
    chips.push((
        Rect::new(right_at, area.y, cells(width(&right)), 1).intersection(area),
        Target::Nothing,
    ));
    chips.push((
        Rect::new(mark_at, area.y, mark_wide, 1).intersection(area),
        Target::WorkspaceMenu,
    ));
    chips
}

/// A workspace's chip: its number and name, and a dot when a pane on
/// it has new rows out of sight.
fn chip_name<A: App>(manager: &Manager<A>, n: u16, name: &str) -> String {
    let dot = if n != manager.tree().current() && manager.workspace_has_new(n) {
        "•"
    } else {
        ""
    };
    if name.is_empty() {
        format!(" {n}{dot} ")
    } else {
        format!(" {n}:{name}{dot} ")
    }
}

/// What the bar's chip says: the binding mode that is on, `PREFIX` while
/// the prefix waits for its key, what the open overlay says, the focused
/// pane's mode when it is not its default (`VISUAL`), or `NORMAL`.
pub(crate) fn chip(
    mode: &str,
    prefix_pending: bool,
    overlay: Option<&'static str>,
    pane: Option<&str>,
) -> String {
    if prefix_pending {
        return "PREFIX".to_owned();
    }
    // A binding mode is under the command mode: `COMMAND › RESIZE`.
    if mode != DEFAULT_MODE {
        return format!("COMMAND › {}", mode.to_uppercase());
    }
    overlay.or(pane).unwrap_or("NORMAL").to_owned()
}

/// The scope line: the path from the workspace to the focused node, it
/// bold; with the scope on the focused pane's items, the item after the
/// pane, it the focused step.
fn scope_spans<A: App>(manager: &Manager<A>, theme: &Theme) -> Vec<Span<'static>> {
    let tree = manager.tree();
    let mut spans = Vec::new();
    // The scope on the focused pane's items: the item after the pane, it
    // the focused step, not the pane.
    let item = manager.scoped_item();
    for (index, part) in tree.scope_line().into_iter().enumerate() {
        let pane_step = matches!(part.step, ScopeStep::Pane(..));
        if index > 0 {
            spans.push(Span::styled(" › ", theme.on_bar()));
        }
        let (text, colour) = match part.step {
            ScopeStep::Workspace(n, label, layout) => (
                format!(
                    "ws {n} {}{}",
                    label.map(|l| format!("{l} ")).unwrap_or_default(),
                    layout.name()
                ),
                theme.scope,
            ),
            ScopeStep::Container(label, layout) => (
                format!(
                    "{}{}",
                    label.map(|l| format!("{l} ")).unwrap_or_default(),
                    layout.name()
                ),
                theme.scope,
            ),
            ScopeStep::Pane(pane, floating) => (
                format!(
                    "{}{}",
                    manager.pane_name(pane),
                    if floating { " (floating)" } else { "" }
                ),
                theme.text,
            ),
        };
        let on = part.on && !(item.is_some() && pane_step);
        let style = if on {
            Theme::coloured(colour)
                .bg(theme.bar)
                .add_modifier(Modifier::BOLD)
        } else {
            theme.on_bar()
        };
        spans.push(Span::styled(text, style));
    }
    if let Some(item) = item {
        spans.push(Span::styled(" › ", theme.on_bar()));
        spans.push(Span::styled(
            item,
            Theme::coloured(theme.text)
                .bg(theme.bar)
                .add_modifier(Modifier::BOLD),
        ));
    }
    spans
}
