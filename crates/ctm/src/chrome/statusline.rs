//! A pane's status line, as lualine draws nvim's: the mode in its colour
//! at the left end, the git branch and the directory after it; the
//! program, its host and the cursor's place at the right end, the place
//! in the mode's colour again. The config names the segments and their
//! order (`statusline mode git path status | keys program host position`).
//!
//! The focused pane draws it whole; every other pane that keeps the row
//! draws it faint, its directory or title alone. It is the command line
//! too: `:` types over it, a message shows on it, Esc gives it back.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use crate::config::{Segment, StatusLine};
use crate::text::{cells, fit, width};
use crate::theme::Theme;

/// What a pane's status line can show, each part as its pane gives it.
#[derive(Debug, Default, Clone)]
pub(crate) struct Parts {
    /// The mode's word and its chip's style.
    pub(crate) mode: Option<(String, Style)>,
    /// The branch, and the changes: added, changed, deleted.
    pub(crate) git: Option<crate::git::Git>,
    /// The directory, home as `~`.
    pub(crate) path: Option<String>,
    /// What the pane says about itself.
    pub(crate) status: Option<String>,
    /// The keys likely next: key, title.
    pub(crate) keys: Vec<(String, String)>,
    /// The program or title.
    pub(crate) program: Option<String>,
    /// The host, when not this one.
    pub(crate) host: Option<String>,
    /// Where the cursor is.
    pub(crate) position: Option<String>,
    /// The host's or plugins' own segments, by name.
    pub(crate) own: Vec<(String, String)>,
}

/// A run of text and its style.
type Piece = (String, Style);

impl Parts {
    /// The pieces of one segment, none when it has nothing to show.
    fn pieces(&self, segment: &Segment, band: Style, theme: &Theme) -> Vec<Piece> {
        let chip = self
            .mode
            .as_ref()
            .map_or_else(|| Theme::chip(theme.focused), |(_, style)| *style);
        let strong = band.fg(theme.text);
        match segment {
            Segment::Mode => self
                .mode
                .iter()
                .map(|(word, style)| (format!(" {word} "), *style))
                .collect(),
            Segment::Git => self.git.as_ref().map_or_else(Vec::new, |git| {
                let mut pieces = vec![(format!("  {} ", git.branch), strong)];
                for (count, sign, colour) in [
                    (git.added, '+', theme.ok),
                    (git.changed, '~', theme.warning),
                    (git.deleted, '-', theme.danger),
                ] {
                    if count > 0 {
                        pieces.push((format!("{sign}{count} "), band.fg(colour)));
                    }
                }
                pieces
            }),
            Segment::Path => one(self.path.as_deref(), band.fg(theme.text)),
            Segment::Status => one(self.status.as_deref(), band),
            Segment::Keys => self
                .keys
                .iter()
                .flat_map(|(keys, title)| {
                    [
                        (
                            format!(" {}", super::frame::key_text(keys)),
                            band.fg(theme.focused).add_modifier(Modifier::BOLD),
                        ),
                        (format!(" {title} "), band),
                    ]
                })
                .collect(),
            Segment::Program => one(self.program.as_deref(), band),
            Segment::Host => one(
                self.host
                    .as_deref()
                    .map(|host| format!("@{host}"))
                    .as_deref(),
                band.fg(theme.info),
            ),
            Segment::Position => one(self.position.as_deref(), chip),
            Segment::Own(name) => one(
                self.own
                    .iter()
                    .find(|(named, _)| named == name)
                    .map(|(_, text)| text.as_str()),
                band.fg(theme.text),
            ),
        }
    }
}

/// A segment of one text, padded; none when there is none.
fn one(text: Option<&str>, style: Style) -> Vec<Piece> {
    text.filter(|text| !text.is_empty())
        .map(|text| vec![(format!(" {text} "), style)])
        .unwrap_or_default()
}

fn wide(pieces: &[Piece]) -> usize {
    pieces.iter().map(|(text, _)| width(text)).sum()
}

/// Draws the whole status line on `line`: the left's segments from the
/// left edge, the right's up to the right edge. What does not fit is
/// left out, the right's first segments first, then the left's last
/// cut short.
pub(crate) fn draw(buf: &mut Buffer, line: Rect, shows: &StatusLine, parts: &Parts, theme: &Theme) {
    let line = line.intersection(buf.area);
    if line.is_empty() {
        return;
    }
    let band = Style::default().fg(theme.muted).bg(theme.tabs);
    blank(buf, line, band);
    let total = usize::from(line.width);
    let left: Vec<Vec<Piece>> = shows
        .left
        .iter()
        .map(|segment| parts.pieces(segment, band, theme))
        .filter(|pieces| !pieces.is_empty())
        .collect();
    let mut right: Vec<Vec<Piece>> = shows
        .right
        .iter()
        .map(|segment| parts.pieces(segment, band, theme))
        .filter(|pieces| !pieces.is_empty())
        .collect();
    // The mode always shows; the right gives way to it and the rest of
    // the left up to a few cells.
    let left_wide: usize = left.iter().map(|pieces| wide(pieces)).sum();
    let least = left_wide.min(left.first().map_or(0, |pieces| wide(pieces)) + 8);
    while !right.is_empty()
        && least + right.iter().map(|pieces| wide(pieces)).sum::<usize>() > total
    {
        right.remove(0);
    }
    let right: Vec<Piece> = right.into_iter().flatten().collect();
    let right_wide = wide(&right);
    let mut x = line.x;
    let mut room = total.saturating_sub(right_wide);
    for (text, style) in left.into_iter().flatten() {
        if room == 0 {
            break;
        }
        let text = fit(&text, room);
        let used = width(&text);
        buf.set_string(x, line.y, &text, style);
        x += cells(used);
        room = room.saturating_sub(used);
    }
    let mut x = line.x + cells(total.saturating_sub(right_wide));
    for (text, style) in right {
        buf.set_string(x, line.y, &text, style);
        x += cells(width(&text));
    }
}

/// Blanks `line` in `style`, keeping what marks it (the underline of
/// the edge the next pane opens at).
fn blank(buf: &mut Buffer, line: Rect, style: Style) {
    for x in line.x..line.x + line.width {
        buf[(x, line.y)].set_symbol(" ");
    }
    buf.set_style(line, style);
}

/// Draws a faint status line on `line`, as nvim's for a window without
/// the focus: `said` alone, dim.
pub(crate) fn draw_faint(buf: &mut Buffer, line: Rect, said: &str, theme: &Theme) {
    let line = line.intersection(buf.area);
    if line.is_empty() {
        return;
    }
    let style = Style::default().fg(theme.unfocused).bg(theme.ground);
    blank(buf, line, style);
    let total = usize::from(line.width);
    buf.set_string(line.x, line.y, fit(&format!(" {said}"), total), style);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(buf: &Buffer, w: u16) -> String {
        (0..w).map(|x| buf[(x, 0)].symbol().to_owned()).collect()
    }

    fn parts() -> Parts {
        Parts {
            mode: Some(("COMMAND".to_owned(), Style::default())),
            git: Some(crate::git::Git {
                branch: "main".to_owned(),
                added: 1,
                changed: 4,
                deleted: 2,
            }),
            path: Some("~/Projects/imux".to_owned()),
            program: Some("zsh".to_owned()),
            position: Some("12:4".to_owned()),
            ..Parts::default()
        }
    }

    #[test]
    fn the_left_from_the_left_edge_the_right_up_to_the_right_edge() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 1));
        let area = buf.area;
        draw(
            &mut buf,
            area,
            &StatusLine::default(),
            &parts(),
            &Theme::default(),
        );
        let line = text(&buf, 70);
        assert!(
            line.starts_with(" COMMAND   main +1 ~4 -2  ~/Projects/imux"),
            "{line:?}"
        );
        assert!(line.ends_with(" zsh  12:4 "), "{line:?}");
    }

    #[test]
    fn the_right_gives_way_first_the_mode_last() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 24, 1));
        let area = buf.area;
        draw(
            &mut buf,
            area,
            &StatusLine::default(),
            &parts(),
            &Theme::default(),
        );
        let line = text(&buf, 24);
        assert!(line.starts_with(" COMMAND "), "{line:?}");
        assert!(line.ends_with(" 12:4 "), "the place kept last: {line:?}");
        assert!(!line.contains("zsh"), "{line:?}");
    }
}
