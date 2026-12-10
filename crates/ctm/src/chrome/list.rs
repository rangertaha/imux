//! A list of rows, as every overlay shows one: a label on the left, a
//! note on the right, one row selected, each on one line and cut to fit.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Widget};

use crate::text::{cells, fit, width};
use crate::theme::Theme;

/// A row of a list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Row {
    /// What it is.
    pub(crate) label: String,
    /// The characters of the label a query matched, by their place.
    pub(crate) hits: Vec<usize>,
    /// What there is to know about it, shown to the right.
    pub(crate) note: String,
    /// The note's colour.
    pub(crate) tone: crate::component::Tone,
    /// A chip before the label, on the tone's colour; with one, the note
    /// is a status bar.
    pub(crate) chip: String,
}

impl Row {
    /// A row found by `query`: the letters of its label the one matcher
    /// finds coloured, as every finder colours them.
    pub(crate) fn matched(label: impl Into<String>, note: impl Into<String>, query: &str) -> Self {
        let label = label.into();
        let hits =
            super::fuzzy::fuzzy(query.trim(), &label).map_or_else(Vec::new, |found| found.hits);
        Self {
            label,
            hits,
            note: note.into(),
            tone: crate::component::Tone::Plain,
            chip: String::new(),
        }
    }

    /// A row with no characters marked.
    pub(crate) fn new(label: impl Into<String>, note: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            hits: Vec::new(),
            note: note.into(),
            tone: crate::component::Tone::Plain,
            chip: String::new(),
        }
    }
}

/// How a row's note is drawn: in its tone's colour, on the selected
/// row's ground when it is that one; a plain one dim, or as the row.
fn note_style(tone: crate::component::Tone, selected: bool, base: Style, theme: &Theme) -> Style {
    match tone_colour(tone, theme) {
        Some(colour) => base.fg(colour),
        None if selected => base,
        None => theme.dim(),
    }
}

/// The theme's colour for `tone`: none for a plain one.
const fn tone_colour(tone: crate::component::Tone, theme: &Theme) -> Option<ratatui::style::Color> {
    use crate::component::Tone;
    match tone {
        Tone::Plain => None,
        Tone::Ok => Some(theme.ok),
        Tone::Warning => Some(theme.warning),
        Tone::Danger => Some(theme.danger),
    }
}

/// Draws `rows` in `area`, scrolled so the selected one (`on`) shows.
pub(crate) fn draw(rows: &[Row], on: Option<usize>, area: Rect, theme: &Theme, buf: &mut Buffer) {
    draw_chipped(rows, on, area, theme, buf, chip_width(rows));
}

/// How wide the widest chip of `rows` is: every chip is drawn as wide, so
/// the labels after them line up.
pub(crate) fn chip_width(rows: &[Row]) -> usize {
    rows.iter().map(|row| width(&row.chip)).max().unwrap_or(0)
}

/// [`draw`], each chip `chips` cells wide (a list drawn a row at a time
/// gives its own widest).
pub(crate) fn draw_chipped(
    rows: &[Row],
    on: Option<usize>,
    area: Rect,
    theme: &Theme,
    buf: &mut Buffer,
    chips: usize,
) {
    let height = usize::from(area.height);
    let top = on.map_or(0, |on| (on + 1).saturating_sub(height));
    for (line, (index, row)) in rows.iter().enumerate().skip(top).take(height).enumerate() {
        let selected = on == Some(index);
        let base = if selected {
            theme.selected_row()
        } else {
            theme.plain()
        };
        let y = area.y + cells(line);
        buf.set_style(Rect::new(area.x, y, area.width, 1), base);
        let mut inner = usize::from(area.width.saturating_sub(2));
        let mut x = area.x + 1;
        if !row.chip.is_empty() {
            let chip = format!(" {:<chips$} ", fit(&row.chip, inner / 3));
            let colour = tone_colour(row.tone, theme).unwrap_or(theme.muted);
            let style = Style::default()
                .fg(theme.ground)
                .bg(colour)
                .add_modifier(Modifier::BOLD);
            crate::text::put(buf, x, y, &chip, inner, style);
            let used = width(&chip) + 1;
            x += cells(used);
            inner = inner.saturating_sub(used);
        }
        let note = if row.chip.is_empty() {
            fit(&row.note, inner / 2)
        } else {
            // A status bar: its ground the bar's, a cell of room each
            // side, as wide as the title leaves it.
            let room = inner.saturating_sub(width(&row.label).max(8) + 3);
            format!(" {} ", fit(&row.note, room))
        };
        let label_width = inner.saturating_sub(width(&note) + usize::from(!note.is_empty()));
        let label = fit(&row.label, label_width);
        let marked = if selected {
            base.add_modifier(Modifier::UNDERLINED)
        } else {
            Theme::coloured(theme.focused)
        };
        let spans: Vec<Span<'_>> = label
            .chars()
            .enumerate()
            .map(|(at, c)| {
                Span::styled(
                    c.to_string(),
                    if row.hits.contains(&at) { marked } else { base },
                )
            })
            .collect();
        let spans = if row.chip.is_empty() {
            spans
        } else {
            // The title: bold.
            spans
                .into_iter()
                .map(|span| {
                    let style = span.style.add_modifier(Modifier::BOLD);
                    span.style(style)
                })
                .collect()
        };
        crate::text::put_line(buf, x, y, &Line::from(spans), cells(label_width));
        let note_style = if row.chip.is_empty() {
            note_style(row.tone, selected, base, theme)
        } else {
            theme.on_bar()
        };
        let note_x = area.x + area.width.saturating_sub(1 + cells(width(&note)));
        crate::text::put(buf, note_x, y, &note, inner, note_style);
    }
}

/// Draws `rows` in `area` as two columns, as a command line's menu
/// shows them: each label, then its note where the widest label ends,
/// so the notes read down one edge; scrolled so `on` shows.
pub(crate) fn draw_columns(
    rows: &[Row],
    on: Option<usize>,
    area: Rect,
    theme: &Theme,
    buf: &mut Buffer,
) {
    let height = usize::from(area.height);
    let top = on.map_or(0, |on| (on + 1).saturating_sub(height));
    let inner = usize::from(area.width.saturating_sub(2));
    let labels = rows.iter().map(|row| width(&row.label)).max().unwrap_or(0);
    let label_width = labels.min(inner);
    let note_room = inner.saturating_sub(label_width + 2);
    for (line, (index, row)) in rows.iter().enumerate().skip(top).take(height).enumerate() {
        let selected = on == Some(index);
        let base = if selected {
            theme.selected_row()
        } else {
            theme.plain()
        };
        let y = area.y + cells(line);
        buf.set_style(Rect::new(area.x, y, area.width, 1), base);
        let label = fit(&row.label, label_width);
        let marked = if selected {
            base.add_modifier(Modifier::UNDERLINED)
        } else {
            Theme::coloured(theme.focused)
        };
        let spans: Vec<Span<'_>> = label
            .chars()
            .enumerate()
            .map(|(at, c)| {
                Span::styled(
                    c.to_string(),
                    if row.hits.contains(&at) { marked } else { base },
                )
            })
            .collect();
        crate::text::put_line(buf, area.x + 1, y, &Line::from(spans), cells(label_width));
        if note_room > 0 {
            let note_style = note_style(row.tone, selected, base, theme);
            let note_x = area.x + 1 + cells(label_width + 2);
            crate::text::put(
                buf,
                note_x,
                y,
                fit(&row.note, note_room),
                note_room,
                note_style,
            );
        }
    }
}

/// Clears `area` and draws a bordered box titled `title` there; gives
/// the inside.
pub(crate) fn frame(title: &str, area: Rect, theme: &Theme, buf: &mut Buffer) -> Rect {
    crate::text::clear(buf, area);
    let block = Block::bordered()
        .border_set(theme.lines())
        .border_style(Theme::coloured(theme.focused))
        .title(Span::styled(
            format!(" {title} "),
            Theme::coloured(theme.focused).add_modifier(Modifier::BOLD),
        ))
        .style(theme.plain());
    let inner = block.inner(area);
    block.render(area, buf);
    inner
}

/// Draws one line of text in `area`'s first row, cut to fit.
pub(crate) fn line(text: &str, area: Rect, style: Style, buf: &mut Buffer) {
    if area.is_empty() {
        return;
    }
    crate::text::put(
        buf,
        area.x,
        area.y,
        fit(text, usize::from(area.width)),
        usize::from(area.width),
        style,
    );
}

/// Draws a line of text being typed in `area`'s first row, behind
/// `prompt`, or `placeholder` when nothing is typed; gives where the
/// cursor is.
pub(crate) fn input(
    prompt: &str,
    typed: &super::Input,
    placeholder: &str,
    area: Rect,
    theme: &Theme,
    buf: &mut Buffer,
) -> ratatui::layout::Position {
    let room = usize::from(area.width).saturating_sub(width(prompt));
    line(prompt, area, Theme::coloured(theme.focused), buf);
    let x = area.x + cells(width(prompt));
    if typed.is_empty() {
        crate::text::put(buf, x, area.y, fit(placeholder, room), room, theme.dim());
        return ratatui::layout::Position::new(x, area.y);
    }
    let (shown, at) = crate::text::shown(typed, room);
    crate::text::put(buf, x, area.y, &shown, room, theme.plain());
    ratatui::layout::Position::new(x + cells(at), area.y)
}
