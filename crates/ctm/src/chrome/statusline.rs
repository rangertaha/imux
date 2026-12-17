//! The status line, as lualine draws nvim's: the mode in its colour at
//! the left end, where the pane is in the tiling (`1>1>3`), its program
//! and where its cursor is at the right (`statusline mode pane | program
//! position`). The config names the segments and their order; more are
//! there (`git path status | keys host percent`).
//!
//! By default it is the screen's own ([`draw_screen`]), across its foot
//! on the bar's band, the command line on the row below: the mode written
//! whole on a wide screen, its first letter on a narrow one. A pane's own
//! (`statusbars focused`) is drawn on no colour, the mode's first letter
//! alone; every other pane keeps the row blank. A pane's is the command
//! line too: `:` types over it, a message shows on it, Esc gives it back.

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
    /// Where the pane is in the tiling: `1>1>3`.
    pub(crate) pane: Option<String>,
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
    /// The pieces of one segment, none when it has nothing to show; the
    /// mode `whole` (`Command`), else its first letter.
    fn pieces(&self, segment: &Segment, band: Style, whole: bool, theme: &Theme) -> Vec<Piece> {
        let chip = self
            .mode
            .as_ref()
            .map_or_else(|| Theme::chip(theme.focused), |(_, style)| *style);
        let strong = band.fg(theme.text);
        match segment {
            Segment::Mode => self
                .mode
                .iter()
                .map(|(word, style)| {
                    let word = if whole { titled(word) } else { initials(word) };
                    (format!(" {word} "), style.add_modifier(Modifier::BOLD))
                })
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
            Segment::Pane => one(self.pane.as_deref(), band.fg(theme.text)),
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
            Segment::Percent => one(
                self.position
                    .as_deref()
                    .and_then(|place| place.split_whitespace().find(|word| word.ends_with('%'))),
                chip,
            ),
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

/// The mode's chip as the status line shows it: each word's first
/// letter (`C` for COMMAND, `V › S` for VISUAL › SCROLL).
pub(crate) fn initials(word: &str) -> String {
    word.split(' ')
        .map(|part| part.chars().next().map(String::from).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The mode's word as a wide status line writes it, each word's first
/// letter alone a capital (`Command`, `Visual › Scroll`).
pub(crate) fn titled(word: &str) -> String {
    word.split(' ')
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |first| {
                first
                    .to_uppercase()
                    .chain(chars.flat_map(char::to_lowercase))
                    .collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// How wide the screen's status line is at least for the mode to be
/// written whole.
pub(crate) const WHOLE_MODE: u16 = 100;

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
    // On no colour of its own: the terminal's background shows through.
    let band = Style::default()
        .fg(theme.muted)
        .bg(ratatui::style::Color::Reset);
    draw_on(buf, line, shows, parts, (band, false), theme);
}

/// Draws the screen's status line on `line`, as nvim's: on the bar's
/// band, the mode written whole when the line is [`WHOLE_MODE`] wide.
pub(crate) fn draw_screen(
    buf: &mut Buffer,
    line: Rect,
    shows: &StatusLine,
    parts: &Parts,
    theme: &Theme,
) {
    let whole = line.width >= WHOLE_MODE;
    draw_on(buf, line, shows, parts, (theme.on_bar(), whole), theme);
}

/// Draws a status line on `line`, on `band`, the mode whole or not.
fn draw_on(
    buf: &mut Buffer,
    line: Rect,
    shows: &StatusLine,
    parts: &Parts,
    (band, whole): (Style, bool),
    theme: &Theme,
) {
    let line = line.intersection(buf.area);
    if line.is_empty() {
        return;
    }
    blank(buf, line, band);
    let total = usize::from(line.width);
    let left: Vec<Vec<Piece>> = shows
        .left
        .iter()
        .map(|segment| parts.pieces(segment, band, whole, theme))
        .filter(|pieces| !pieces.is_empty())
        .collect();
    let mut right: Vec<Vec<Piece>> = shows
        .right
        .iter()
        .map(|segment| parts.pieces(segment, band, whole, theme))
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

/// Blanks `line`, a pane's status line while it has not the focus: it
/// keeps the row (the focus moving never resizes a program), shows
/// nothing, and lets the terminal's background through.
pub(crate) fn draw_hidden(buf: &mut Buffer, line: Rect) {
    let line = line.intersection(buf.area);
    if line.is_empty() {
        return;
    }
    blank(buf, line, Style::reset());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(buf: &Buffer, w: u16) -> String {
        (0..w).map(|x| buf[(x, 0)].symbol().to_owned()).collect()
    }

    /// Every segment ctm has, as the config would name them.
    fn full() -> StatusLine {
        StatusLine {
            left: vec![Segment::Mode, Segment::Git, Segment::Path, Segment::Status],
            right: vec![
                Segment::Keys,
                Segment::Program,
                Segment::Host,
                Segment::Position,
            ],
        }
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
            position: Some("42% 12:4".to_owned()),
            ..Parts::default()
        }
    }

    #[test]
    fn the_left_from_the_left_edge_the_right_up_to_the_right_edge() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 1));
        let area = buf.area;
        draw(&mut buf, area, &full(), &parts(), &Theme::default());
        let line = text(&buf, 70);
        assert!(
            line.starts_with(" C   main +1 ~4 -2  ~/Projects/imux"),
            "{line:?}"
        );
        assert!(line.ends_with(" zsh  42% 12:4 "), "{line:?}");
    }

    #[test]
    fn the_right_gives_way_first_the_mode_last() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 22, 1));
        let area = buf.area;
        draw(&mut buf, area, &full(), &parts(), &Theme::default());
        let line = text(&buf, 22);
        assert!(line.starts_with(" C "), "{line:?}");
        assert!(
            line.ends_with(" 42% 12:4 "),
            "the place kept last: {line:?}"
        );
        assert!(!line.contains("zsh"), "{line:?}");
    }

    #[test]
    fn the_screen_s_line_writes_the_mode_whole_when_wide_and_where_the_pane_is() {
        let parts = Parts {
            pane: Some("1>1>3".to_owned()),
            position: Some("1:1".to_owned()),
            ..parts()
        };
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 120, 1));
        let area = buf.area;
        draw_screen(&mut buf, area, &StatusLine::default(), &parts, &theme);
        let line = text(&buf, 120);
        assert!(line.starts_with(" Command  1>1>3 "), "{line:?}");
        assert!(line.ends_with(" zsh  1:1 "), "{line:?}");
        // On the bar's band, not the terminal's background.
        assert_eq!(buf[(60, 0)].bg, theme.on_bar().bg.unwrap_or_default());
        // Narrow: the mode's first letter.
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
        let area = buf.area;
        draw_screen(&mut buf, area, &StatusLine::default(), &parts, &theme);
        assert!(
            text(&buf, 40).starts_with(" C  1>1>3 "),
            "{:?}",
            text(&buf, 40)
        );
        assert_eq!(titled("VISUAL › SCROLL"), "Visual › Scroll");
    }

    #[test]
    fn the_mode_shows_by_its_first_letter_on_no_colour_of_the_line_s_own() {
        assert_eq!(initials("COMMAND"), "C");
        assert_eq!(initials("VISUAL › SCROLL"), "V › S");
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
        let area = buf.area;
        draw(&mut buf, area, &full(), &parts(), &Theme::default());
        let path = buf[(20, 0)].clone();
        assert_eq!(path.bg, ratatui::style::Color::Reset, "{path:?}");
    }

    #[test]
    fn a_status_line_without_the_focus_is_hidden_its_row_kept_blank() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 1));
        buf.set_string(
            0,
            0,
            "something",
            Style::default().bg(ratatui::style::Color::Red),
        );
        let area = buf.area;
        draw_hidden(&mut buf, area);
        assert_eq!(text(&buf, 20), " ".repeat(20));
        assert_eq!(buf[(0, 0)].bg, ratatui::style::Color::Reset);
    }
}
