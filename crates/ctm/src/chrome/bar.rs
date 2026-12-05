//! The bar: the workspace menu's name (`MENU`) at its left end, then the
//! workspaces and the mode, and the host's status and the time at its
//! right end. There is no status line.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use crate::app::App;
use crate::config::DEFAULT_MODE;
use crate::manager::{Manager, Target};
use crate::text::{cells, width};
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
    // The workspace menu's name (`MENU`, the host's own), at the left
    // end, before the workspaces.
    let mark = format!("{} ", manager.menu_name());
    let mark_wide = cells(width(&mark)).min(area.width);
    crate::text::put(
        buf,
        area.x,
        area.y,
        &mark,
        usize::from(mark_wide),
        theme.on_bar().add_modifier(Modifier::BOLD),
    );
    let mut chips = vec![(
        Rect::new(area.x, area.y, mark_wide, 1).intersection(area),
        Target::WorkspaceMenu,
    )];
    // The host's status (its extensions' segments) and the time, at the
    // right end; the chips stop short of them.
    let right: Vec<&str> = [manager.status(), manager.clock()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect();
    let clock = if right.is_empty() {
        String::new()
    } else {
        format!(" {} ", right.join(" · "))
    };
    let clock_wide = cells(width(&clock)).min(area.width.saturating_sub(mark_wide));
    if clock_wide > 0 {
        crate::text::put(
            buf,
            area.x + area.width - clock_wide,
            area.y,
            &clock,
            usize::from(clock_wide),
            theme.on_bar(),
        );
    }
    let room = Rect::new(
        area.x + mark_wide,
        area.y,
        area.width.saturating_sub(mark_wide + clock_wide),
        1,
    );
    let tree = manager.tree();
    let mut spans: Vec<Span<'_>> = Vec::new();
    let mut x = room.x;
    for (n, ws) in tree.workspaces() {
        let name = chip_name(manager, n, &ws.name);
        let style = if n == tree.current() {
            Theme::chip(theme.focused)
        } else {
            theme.on_bar()
        };
        let wide = cells(width(&name));
        let chip = Rect::new(x, area.y, wide, 1).intersection(room);
        chips.push((chip, Target::Workspace(n)));
        x = x.saturating_add(wide);
        spans.push(Span::styled(name, style));
    }
    // The mode the focused pane is in, after the workspaces.
    spans.push(Span::raw(" "));
    spans.push(mode_chip(manager, theme));
    // Where the focus is: its node's id, the digits COMMAND goes to it
    // by (`1234`), and the focused pane's session number, the one the
    // command line and `imux -p` take: the titles show only a node's
    // place in its container.
    if let Some(at) = whereabouts(manager) {
        spans.push(Span::styled(format!("  {at}"), theme.on_bar()));
    }
    crate::text::put_line(buf, room.x, room.y, &Line::from(spans), room.width);
    chips
}

/// The focus's node id and pane number, for the bar: `1234 · pane 7`
/// (a focused container's id alone; a floating pane's number alone).
fn whereabouts<A: App>(manager: &Manager<A>) -> Option<String> {
    let tree = manager.tree();
    let pane = tree.focused()?;
    let path = tree.scope_node().and_then(|node| tree.path_of(node));
    let container = tree.scoped_container().is_some();
    Some(match (path, container) {
        (Some(path), true) => path.to_string(),
        (Some(path), false) => format!("{path} · pane {}", pane.get()),
        (None, _) => format!("pane {}", pane.get()),
    })
}

/// The mode's chip: the focused pane's mode as the bar names it (a
/// terminal's first, where it takes every key, TERM), or the binding
/// mode or overlay on, in its colour.
fn mode_chip<A: App>(manager: &Manager<A>, theme: &Theme) -> Span<'static> {
    let chip = manager.chip();
    let word = if chip == "NORMAL" && manager.focused_takes_raw() {
        "TERM".to_owned()
    } else {
        chip
    };
    let style = match word.as_str() {
        "NORMAL" | "TERM" => Theme::chip(theme.focused),
        "COMMAND" | "PREFIX" => Theme::chip(theme.indicator),
        _ => Theme::chip(manager.mode_colour().unwrap_or(theme.mode)),
    };
    Span::styled(format!(" {word} "), style)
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
    // COMMAND itself; a binding mode is under it: `COMMAND › RESIZE`.
    if mode == crate::config::COMMAND_MODE {
        return "COMMAND".to_owned();
    }
    if mode != DEFAULT_MODE {
        return format!("COMMAND › {}", mode.to_uppercase());
    }
    overlay.or(pane).unwrap_or("NORMAL").to_owned()
}
