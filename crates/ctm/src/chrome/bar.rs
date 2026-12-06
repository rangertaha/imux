//! The bar: the workspace menu's name (`MENU`) at its left end, then the
//! workspaces and the mode, and the host's status and the time at its
//! right end. Each pane's own status line is `statusline.rs`.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use crate::app::App;
use crate::manager::{Manager, Target};
use crate::text::{cells, width};
use crate::theme::Theme;

/// Draws the bar in `area`; gives where each workspace's chip is, for a
/// click to land on.
/// The notices not seen, before the status (which `right` cells are
/// left for): `⚑3`, in the most urgent one's colour; a click lists them.
/// Its width.
fn notices_chip<A: App>(
    manager: &Manager<A>,
    area: Rect,
    right: u16,
    room: u16,
    theme: &Theme,
    buf: &mut Buffer,
    chips: &mut Vec<(Rect, Target)>,
) -> u16 {
    let (unseen, level) = manager.unseen_notices();
    if unseen == 0 {
        return 0;
    }
    let notices = format!(" ⚑{unseen} ");
    let wide = cells(width(&notices)).min(room);
    if wide == 0 {
        return 0;
    }
    let x = area.x + area.width - right - wide;
    let colour = match level {
        Some(crate::command::Level::Error) => theme.danger,
        Some(crate::command::Level::Warn) => theme.warning,
        _ => theme.info,
    };
    crate::text::put(
        buf,
        x,
        area.y,
        &notices,
        usize::from(wide),
        Theme::chip(colour),
    );
    chips.push((
        Rect::new(x, area.y, wide, 1).intersection(area),
        Target::Notices,
    ));
    wide
}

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
        Target::Menu,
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
    // The notices just left of the time: each drawn in its own cells,
    // where its target is.
    let notices_wide = notices_chip(
        manager,
        area,
        clock_wide,
        area.width.saturating_sub(mark_wide + clock_wide),
        theme,
        buf,
        &mut chips,
    );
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
        area.width
            .saturating_sub(mark_wide + clock_wide + notices_wide),
        1,
    );
    let tree = manager.tree();
    let mut spans: Vec<Span<'_>> = Vec::new();
    let mut x = room.x;
    for (n, ws) in tree.workspaces() {
        let name = chip_name(manager, n, &ws.name);
        // A workspace weighed by danger: its number in the weight's
        // colour, from anywhere.
        let errors = manager.workspace_danger(n);
        let matches = manager.workspace_weight(n, crate::manager::Signal::Matches);
        let weighed = if errors > 0 {
            theme.weighed(errors, crate::manager::FULL)
        } else {
            theme.info
        };
        let style = match (n == tree.current(), errors + matches > 0) {
            (true, false) => Theme::chip(theme.focused),
            (true, true) => Theme::chip(weighed),
            (false, false) => theme.on_bar(),
            (false, true) => theme
                .on_bar()
                .fg(weighed)
                .add_modifier(ratatui::style::Modifier::BOLD),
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

/// The mode's chip ([`Manager::chip`]), in its colour: COMMAND as the
/// focus is, INPUT, the prefix and an overlay as the indicator, any other
/// in its own (`--colour`) or the modes' colour.
fn mode_chip<A: App>(manager: &Manager<A>, theme: &Theme) -> Span<'static> {
    let word = manager.chip();
    let style = mode_style(manager, &word, theme);
    Span::styled(format!(" {word} "), style)
}

/// The chip's style for the mode's `word`, on the bar and on a pane's
/// status line alike: COMMAND in the accent, typing modes and every
/// overlay in the indicator, the rest in their own colour.
pub(crate) fn mode_style<A: App>(
    manager: &Manager<A>,
    word: &str,
    theme: &Theme,
) -> ratatui::style::Style {
    // Any overlay taking the keys, whatever its word (HELP, MENU, a
    // chooser's), as the typing modes are.
    if manager.overlay_open() {
        return Theme::chip(theme.indicator);
    }
    match word {
        "COMMAND" => Theme::chip(theme.focused),
        "INPUT" | "PREFIX" => Theme::chip(theme.indicator),
        _ => Theme::chip(manager.mode_colour().unwrap_or(theme.mode)),
    }
}

/// A workspace's chip: its number and name, a dot when a pane on it
/// has new rows out of sight, its errors (`✗2`) and its matches of the
/// watch not seen (`◆3`), never shown by a colour alone.
fn chip_name<A: App>(manager: &Manager<A>, n: u16, name: &str) -> String {
    let dot = if n != manager.tree().current() && manager.workspace_has_new(n) {
        "•"
    } else {
        ""
    };
    let errors = manager.workspace_errors(n);
    let matches = manager.workspace_weight(n, crate::manager::Signal::Matches);
    let errors = if errors > 0 {
        format!("✗{errors}")
    } else {
        String::new()
    };
    let matches = if matches > 0 {
        format!("◆{matches}")
    } else {
        String::new()
    };
    let notices = if manager.workspace_weight(n, crate::manager::Signal::Notices) > 0 {
        "⚑"
    } else {
        ""
    };
    let progress = manager
        .workspace_progress(n)
        .map_or_else(String::new, |progress| format!("·{}", progress.text()));
    let dot = format!("{dot}{errors}{matches}{notices}{progress}");
    if name.is_empty() {
        format!(" {n}{dot} ")
    } else {
        format!(" {n}:{name}{dot} ")
    }
}

/// What the bar's chip says: `PREFIX` while the prefix waits for its
/// key, what the open overlay says, else the mode that is on (`COMMAND`,
/// `INPUT`, `VISUAL`, a config's own); the focused pane's mode when that
/// is not the pane's first (a field's `INPUT`), under VISUAL for its
/// reading mode: `VISUAL › SCROLL`.
pub(crate) fn chip(
    mode: &str,
    prefix_pending: bool,
    overlay: Option<&'static str>,
    pane: Option<&str>,
) -> String {
    if prefix_pending {
        return "PREFIX".to_owned();
    }
    if let Some(overlay) = overlay {
        return overlay.to_owned();
    }
    let word = crate::config::mode_word(mode);
    match pane {
        // A pane's reading mode, below VISUAL.
        Some(pane) if mode == crate::config::VISUAL_MODE => format!("{word} › {pane}"),
        // A pane in a mode of its own (a field taking text) says that.
        Some(pane) => pane.to_owned(),
        None => word,
    }
}
