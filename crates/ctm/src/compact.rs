//! Panes drawn compact (`compact on`): too small to use, a pane shows
//! what it is and how it is doing, never its program (kept at its last
//! size). The same row lists the panes in progress on the monitor
//! (`monitor`), and under them the host's tasks in progress (a script's,
//! [`Task`]).
//!
//! As small as it gets, a pane is, row by row:
//!
//! - a **mini pane** (two rows or more): its row, and under it the last
//!   lines its program wrote;
//! - a **row**: its name a chip, then its strip: its description (`describe
//!   TEXT`), else its program's title; the strip is its progress bar too,
//!   filled as far as it has got in its state's colour, the percent at
//!   its end;
//! - a **tile** (narrower than [`ROW_W`]): its name a chip and a square
//!   in its state's colour.
//!
//! Its state's colour: its progress's (going, stopped by an error,
//! paused, busy), else its danger's (failures, notices), else the
//! success colour while a command runs, else faint.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::app::App;
use crate::component::Progress;
use crate::manager::Manager;
use crate::theme::Theme;
use crate::tree::PaneId;

/// Narrower than this, a compact pane is a tile: its name and a square.
pub(crate) const ROW_W: u16 = 12;

/// The widest a compact pane's name chip is.
const NAME_MAX: usize = 16;

/// A compact pane's state: its colour, and how far its strip is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct State {
    /// Its square's colour, and its strip's filled part.
    pub(crate) colour: Color,
    /// Its progress, when it reports one.
    pub(crate) progress: Option<Progress>,
}

impl<A: App> Manager<A> {
    /// Pane `id`'s state, as a compact pane and the monitor show it.
    pub(crate) fn compact_state(&self, id: PaneId, theme: &Theme) -> State {
        let progress = self.pane_progress(id);
        let danger = self.pane_danger(id);
        let colour = match progress {
            Some(Progress::Percent(_)) => theme.ok,
            Some(Progress::Error(_)) => theme.danger,
            Some(Progress::Paused(_)) => theme.warning,
            Some(Progress::Busy) => theme.info,
            None if danger > 0 => theme.weighed(danger, crate::manager::FULL),
            None if self.pane_running(id).is_some() => theme.ok,
            None => theme.unfocused,
        };
        State { colour, progress }
    }

    /// What pane `id`'s strip says: its description, else its program's
    /// title.
    pub(crate) fn compact_text(&self, id: PaneId) -> String {
        self.pane_description(id)
            .or_else(|| self.pane_title(id))
            .unwrap_or_default()
    }

    /// Pane `id` drawn compact over `area`: a tile, a row, or a mini
    /// pane, by its size (see the module).
    pub(crate) fn draw_compact(&self, id: PaneId, area: Rect, theme: &Theme, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        crate::text::clear(buf, area);
        buf.set_style(area, theme.plain());
        let name = self.pane_caption(id);
        let state = self.compact_state(id, theme);
        let row = Rect { height: 1, ..area };
        if area.width < ROW_W {
            draw_tile(&name, state, row, theme, buf);
            return;
        }
        draw_row(&name, &self.compact_text(id), state, row, theme, buf);
        // A mini pane: the last lines its program wrote, under its row.
        let under = area.height.saturating_sub(1);
        if under == 0 {
            return;
        }
        let text = self.pane_text(id, 0).unwrap_or_default();
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .collect();
        let shown = lines.len().saturating_sub(usize::from(under));
        for (y, line) in (area.y + 1..).zip(&lines[shown..]) {
            crate::text::put(buf, area.x, y, line, usize::from(area.width), theme.dim());
        }
    }
}

/// The widest the monitor is.
const MONITOR_W: u16 = 56;

/// Something in progress that is no pane (a script's work): a row of the
/// monitor under the panes', drawn as a compact pane's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Its chip: whose it is (a plugin's name).
    pub chip: String,
    /// What it says it is doing.
    pub text: String,
    /// How far it has got: a percent, or busy with no measure.
    pub progress: Progress,
}

impl<A: App> Manager<A> {
    /// The panes in progress, in any workspace, as the monitor lists
    /// them: by workspace, then as they were opened.
    pub(crate) fn in_progress(&self) -> Vec<PaneId> {
        let mut panes: Vec<PaneId> = self
            .all_panes()
            .into_iter()
            .filter(|id| self.pane_progress(*id).is_some())
            .collect();
        panes.sort_by_key(|id| (self.tree().workspace_of(*id), id.get()));
        panes
    }

    /// The monitor (`monitor`) over `tiling`'s top right: a title line,
    /// then a row for each pane in progress, as a compact pane's (its
    /// workspace and name a chip, its strip its description filled as
    /// far as it has got); a click on one brings its pane into view.
    /// Under them, a row for each of the host's tasks ([`Task`]).
    pub(crate) fn draw_monitor(&mut self, tiling: Rect, theme: &Theme, buf: &mut Buffer) {
        if !self.monitor {
            return;
        }
        let panes = self.in_progress();
        let count = panes.len() + self.tasks.len();
        let rows = u16::try_from(count.max(1)).unwrap_or(u16::MAX);
        let width = MONITOR_W.min(tiling.width);
        let height = rows.saturating_add(1).min(tiling.height);
        let area = Rect::new(tiling.right() - width, tiling.y, width, height);
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        crate::text::clear(buf, area);
        buf.set_style(area, theme.plain());
        // The box over the panes, then its rows over it.
        self.hits.put(area, crate::manager::Target::Monitor);
        let title = format!(" Monitor · {count} in progress");
        crate::text::put(buf, area.x, area.y, &title, usize::from(width), theme.dim());
        if count == 0 {
            let row = Rect::new(area.x, area.y + 1, width, 1).intersection(area);
            crate::text::put(
                buf,
                row.x,
                row.y,
                " nothing in progress",
                usize::from(width),
                theme.dim(),
            );
            return;
        }
        let mut ys = area.y + 1..area.bottom();
        // The panes first in the zip: none left takes no row from `ys`.
        for (id, y) in panes.into_iter().zip(ys.by_ref()) {
            let row = Rect::new(area.x, y, width, 1);
            let name = match self.tree().workspace_of(id) {
                Some(n) => format!("{n}:{}", self.pane_caption(id)),
                None => self.pane_caption(id),
            };
            let state = self.compact_state(id, theme);
            draw_row(&name, &self.compact_text(id), state, row, theme, buf);
            self.hits.put(row, crate::manager::Target::Reach(id));
        }
        // Read where they are, never copied: as many as rows are left.
        for (y, task) in ys.zip(&self.tasks) {
            let row = Rect::new(area.x, y, width, 1);
            let colour = match task.progress {
                Progress::Busy => theme.info,
                Progress::Error(_) => theme.danger,
                Progress::Paused(_) => theme.warning,
                Progress::Percent(_) => theme.ok,
            };
            let state = State {
                colour,
                progress: Some(task.progress),
            };
            draw_row(&task.chip, &task.text, state, row, theme, buf);
        }
    }
}

/// `name` as a chip, at most [`NAME_MAX`] cells and `room`: ` name `.
fn chip_text(name: &str, room: u16) -> String {
    let most = NAME_MAX.min(usize::from(room).saturating_sub(2)).max(1);
    format!(" {} ", crate::text::fit(name, most))
}

/// A tile: `name`'s chip, then a square (two cells) in its state's
/// colour at the right end.
fn draw_tile(name: &str, state: State, row: Rect, theme: &Theme, buf: &mut Buffer) {
    let square = 2.min(row.width);
    let room = row.width - square;
    if room > 0 {
        let chip = chip_text(name, room);
        crate::text::put(
            buf,
            row.x,
            row.y,
            &chip,
            usize::from(room),
            chip_style(theme),
        );
    }
    let at = Rect::new(row.x + room, row.y, square, 1);
    buf.set_style(at, Style::default().bg(state.colour));
}

/// A row: `name`'s chip, then the strip: `text`, its progress filled
/// behind it in its state's colour, the percent at its end.
pub(crate) fn draw_row(
    name: &str,
    text: &str,
    state: State,
    row: Rect,
    theme: &Theme,
    buf: &mut Buffer,
) {
    let chip = chip_text(name, row.width / 2);
    let chip_w = u16::try_from(crate::text::width(&chip))
        .unwrap_or(row.width)
        .min(row.width);
    crate::text::put(
        buf,
        row.x,
        row.y,
        &chip,
        usize::from(chip_w),
        chip_style(theme),
    );
    let strip = Rect::new(row.x + chip_w, row.y, row.width - chip_w, 1);
    if strip.width < 2 {
        return;
    }
    let percent = state.progress.map(Progress::text);
    let tail = percent
        .as_deref()
        .map_or(0, |text| crate::text::width(text) + 1);
    let room = usize::from(strip.width - 1).saturating_sub(tail);
    let mut said = format!(" {}", crate::text::fit(text, room));
    if let Some(percent) = &percent {
        let pad = usize::from(strip.width).saturating_sub(crate::text::width(&said) + tail);
        said.push_str(&" ".repeat(pad + 1));
        said.push_str(percent);
    }
    let plain = Style::default().fg(theme.text);
    crate::text::put(
        buf,
        strip.x,
        strip.y,
        &said,
        usize::from(strip.width),
        plain,
    );
    // Its progress: the strip filled as far as it has got, the letters
    // on it in the colour that reads there.
    let filled = match state.progress {
        Some(Progress::Percent(p) | Progress::Error(p) | Progress::Paused(p)) => p.min(100),
        Some(Progress::Busy) => 100,
        None => 0,
    };
    let filled = u16::try_from(u32::from(strip.width) * u32::from(filled) / 100).unwrap_or(0);
    buf.set_style(
        Rect::new(strip.x, strip.y, filled, 1),
        Theme::chip(state.colour).remove_modifier(Modifier::BOLD),
    );
}

/// A compact pane's name chip: the faint lines' colour.
fn chip_style(theme: &Theme) -> Style {
    Theme::chip(theme.unfocused)
}
