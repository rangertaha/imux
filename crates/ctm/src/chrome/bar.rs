//! The bar: the workspaces, and the workspace menu's `MENU` at its right
//! end. The mode and the host's status are on the status line, at the
//! foot.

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
    // The workspace menu's `MENU`, at the right end, after the rest.
    let mark = "MENU ";
    let mark_wide = cells(width(mark)).min(area.width);
    let room = area.width.saturating_sub(mark_wide + 1);
    crate::text::put_line(buf, area.x, area.y, &Line::from(spans), room);
    let mark_at = area.x + area.width - mark_wide;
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

