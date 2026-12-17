//! The bar, lean: the workspace menu's name (`MENU`) at its left end,
//! then the workspaces, the time near its right end (the notices not
//! seen before it while there are any), and, when the screen has no
//! status line of its own to say it, the mode right of the time, in its
//! colour. The focused pane and what is said of it are each
//! pane's own status line's (`statusline.rs`).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use crate::app::App;
use crate::manager::{Manager, Target};
use crate::text::{cells, width};
use crate::theme::Theme;

/// The notices not seen, before the time (which `right` cells are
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

/// A mode's first letter, upper case (C, I, V, R; a config mode's own):
/// the bar's word for it, the colour telling the rest.
fn first_letter(word: &str) -> String {
    word.chars()
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect()
}

/// Draws the bar in `area`; gives where each workspace's chip is, for a
/// click to land on.
pub(crate) fn draw<A: App>(
    manager: &Manager<A>,
    area: Rect,
    status_says_mode: bool,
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
    // The mode, at the right end, in its colour. None while the
    // screen's status line says it.
    let word = manager.chip();
    let mode = if status_says_mode {
        String::new()
    } else {
        format!(" {} ", first_letter(&word))
    };
    let mode_wide = cells(width(&mode)).min(area.width.saturating_sub(mark_wide));
    if mode_wide > 0 {
        crate::text::put(
            buf,
            area.x + area.width - mode_wide,
            area.y,
            &mode,
            usize::from(mode_wide),
            mode_style(manager, &word, theme),
        );
    }
    // The time, left of it; the chips stop short of it.
    let clock = clock_text(manager);
    // Whole or not at all: a time cut to ` 1` reads as a workspace's chip.
    let clock_wide = Some(cells(width(&clock)))
        .filter(|wide| *wide <= area.width.saturating_sub(mark_wide + mode_wide))
        .unwrap_or(0);
    // The notices just left of the time: each drawn in its own cells,
    // where its target is.
    let notices_wide = notices_chip(
        manager,
        area,
        clock_wide + mode_wide,
        area.width
            .saturating_sub(mark_wide + clock_wide + mode_wide),
        theme,
        buf,
        &mut chips,
    );
    if clock_wide > 0 {
        crate::text::put(
            buf,
            area.x + area.width - mode_wide - clock_wide,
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
            .saturating_sub(mark_wide + clock_wide + mode_wide + notices_wide),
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
    crate::text::put_line(buf, room.x, room.y, &Line::from(spans), room.width);
    chips
}

/// The bar's time, and before it how long the focused pane's command
/// has run (no mark: ` 1m05s 12:14 `); empty with neither.
fn clock_text<A: App>(manager: &Manager<A>) -> String {
    let time = manager.clock();
    let running = manager
        .tree()
        .focused()
        .and_then(|id| crate::render::placed_running(manager, id));
    match (running, time.is_empty()) {
        (Some(running), false) => format!(" {running} {time} "),
        (Some(running), true) => format!(" {running} "),
        (None, false) => format!(" {time} "),
        (None, true) => String::new(),
    }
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
