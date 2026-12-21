//! A text viewer: lines of styled text, wrapped between words, scrolled
//! and searched; plain text, or Markdown (the `markdown` feature).
//!
//! [`Document`] is the model: its lines, each spans of text and a role
//! ([`Role`]: plain, a heading, emphasis, code, a quote, a link…), so it
//! is drawn in any theme. [`Document::plain`] makes one of text;
//! [`Document::markdown`] (with the `markdown` feature) of `CommonMark`,
//! read with pulldown-cmark: headings, emphasis, inline and block code,
//! lists, quotes, links with their address after, rules. [`Reader`]
//! holds a document, the top line and a search; [`ReaderView`] draws it;
//! [`ReaderWidget`] is a pane part: `j` / `k`, Ctrl+d / Ctrl+u, `gg` /
//! `G`, `/` a search (case ignored when it is all lower case), `n` / `N`.
//!
//! ```
//! use imux_widgets::textview::{Document, Reader};
//!
//! let mut reader = Reader::new(Document::plain("one\ntwo\nthree two"));
//! assert!(reader.search("two"));
//! assert_eq!(reader.top(), 1);
//! assert!(reader.next_match(true));
//! assert_eq!(reader.top(), 2);
//! ```

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthStr;

/// What a span of text is: how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Plain text.
    Plain,
    /// A heading, its level.
    Heading(u8),
    /// Emphasis.
    Emphasis,
    /// Strong emphasis.
    Strong,
    /// Code, inline or in a block.
    Code,
    /// A quote.
    Quote,
    /// A link's text.
    Link,
    /// A link's address, a list's mark, a rule: around the text.
    Muted,
    /// A colour of its own (highlighted code), red, green, blue.
    Colour(u8, u8, u8),
}

impl Role {
    /// Its style in `theme`.
    #[must_use]
    pub fn style(self, theme: &Theme) -> Style {
        match self {
            Self::Plain => theme.plain(),
            Self::Heading(1) => Theme::coloured(theme.heading.colour())
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            Self::Heading(_) => {
                Theme::coloured(theme.heading.colour()).add_modifier(Modifier::BOLD)
            }
            Self::Emphasis => theme.plain().add_modifier(Modifier::ITALIC),
            Self::Strong => theme.plain().add_modifier(Modifier::BOLD),
            Self::Code => Theme::coloured(theme.info),
            Self::Quote => Theme::coloured(theme.muted).add_modifier(Modifier::ITALIC),
            Self::Link => Theme::coloured(theme.focused).add_modifier(Modifier::UNDERLINED),
            Self::Muted => theme.dim(),
            Self::Colour(red, green, blue) => {
                Style::default().fg(ratatui::style::Color::Rgb(red, green, blue))
            }
        }
    }
}

/// A line: its spans, each a text and its role.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    /// Its spans.
    pub spans: Vec<(String, Role)>,
}

impl Line {
    /// The line's text, its spans joined.
    #[must_use]
    pub fn text(&self) -> String {
        self.spans.iter().map(|(text, _)| text.as_str()).collect()
    }

    fn push(&mut self, text: &str, role: Role) {
        if text.is_empty() {
            return;
        }
        match self.spans.last_mut() {
            Some((last, was)) if *was == role => last.push_str(text),
            _ => self.spans.push((text.to_owned(), role)),
        }
    }
}

/// A document: lines of styled spans.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    /// Its lines.
    pub lines: Vec<Line>,
}

impl Document {
    /// `text`, a line a line, plain.
    #[must_use]
    pub fn plain(text: &str) -> Self {
        Self {
            lines: text
                .lines()
                .map(|line| Line {
                    spans: if line.is_empty() {
                        Vec::new()
                    } else {
                        vec![(line.to_owned(), Role::Plain)]
                    },
                })
                .collect(),
        }
    }

    /// `CommonMark` `text`, read with pulldown-cmark.
    #[cfg(feature = "markdown")]
    #[must_use]
    pub fn markdown(text: &str) -> Self {
        markdown::read(text)
    }

    /// The lines it takes at `width` cells, wrapped between words: each
    /// the spans of one row, and the line it is of.
    #[must_use]
    pub fn wrapped(&self, width: usize) -> Vec<(usize, Line)> {
        let width = width.max(1);
        let mut rows = Vec::new();
        for (at, line) in self.lines.iter().enumerate() {
            let mut row = Line::default();
            let mut used = 0;
            for (text, role) in &line.spans {
                for word in text.split_inclusive(' ') {
                    let wide = word.width();
                    if used + wide.min(width) > width && used > 0 {
                        rows.push((at, std::mem::take(&mut row)));
                        used = 0;
                    }
                    // A word longer than a row, cut.
                    let mut rest = word;
                    while rest.width() > width - used {
                        let cut = rest
                            .char_indices()
                            .scan(0, |taken, (i, c)| {
                                *taken += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                                Some((i, *taken))
                            })
                            .take_while(|(_, taken)| *taken <= width - used)
                            .last()
                            .map_or(0, |(i, _)| {
                                i + rest[i..].chars().next().map_or(0, char::len_utf8)
                            });
                        if cut == 0 {
                            break;
                        }
                        row.push(&rest[..cut], *role);
                        rows.push((at, std::mem::take(&mut row)));
                        used = 0;
                        rest = &rest[cut..];
                    }
                    row.push(rest, *role);
                    used += rest.width();
                }
            }
            rows.push((at, row));
        }
        rows
    }
}

/// A document read: the top line and a search.
#[derive(Debug, Clone, Default)]
pub struct Reader {
    document: Document,
    top: usize,
    /// The rows of the top line above the view: a line wrapped to more
    /// rows than the view's is read a row at a time.
    row: usize,
    /// The width it was last drawn at, which wraps its lines into rows
    /// (none yet: it scrolls a line at a time).
    width: std::cell::Cell<usize>,
    search: Option<String>,
}

impl Reader {
    /// `document`, from its top.
    #[must_use]
    pub const fn new(document: Document) -> Self {
        Self {
            document,
            top: 0,
            row: 0,
            width: std::cell::Cell::new(0),
            search: None,
        }
    }

    /// Its document.
    #[must_use]
    pub const fn document(&self) -> &Document {
        &self.document
    }

    /// The line at the top.
    #[must_use]
    pub const fn top(&self) -> usize {
        self.top
    }

    /// The search, if any.
    #[must_use]
    pub fn search_text(&self) -> Option<&str> {
        self.search.as_deref()
    }

    /// Its document replaced, the top kept where it can be.
    pub fn set_document(&mut self, document: Document) {
        self.document = document;
        self.top = self.top.min(self.document.lines.len().saturating_sub(1));
        self.row = 0;
    }

    /// Scrolls `by` rows as last drawn (lines, before it is drawn), held
    /// at the ends.
    pub fn scroll(&mut self, by: isize) {
        let width = self.width.get();
        if width == 0 {
            self.top = self
                .top
                .saturating_add_signed(by)
                .min(self.document.lines.len().saturating_sub(1));
            self.row = 0;
            return;
        }
        let rows = self.document.wrapped(width);
        let Some(first) = rows.iter().position(|(line, _)| *line >= self.top) else {
            return;
        };
        let at = (first + self.row)
            .saturating_add_signed(by)
            .min(rows.len().saturating_sub(1));
        if let Some((line, _)) = rows.get(at) {
            self.top = *line;
            self.row = at - rows.iter().position(|(of, _)| of == line).unwrap_or(at);
        }
    }

    /// The first line at the top, or the last.
    pub const fn to_end(&mut self, first: bool) {
        self.row = 0;
        self.top = if first {
            0
        } else {
            self.document.lines.len().saturating_sub(1)
        };
    }

    /// The lines holding the search (case ignored when it is all lower
    /// case).
    fn matches(&self) -> Vec<usize> {
        let Some(wanted) = &self.search else {
            return Vec::new();
        };
        self.document
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| !found_in(wanted, &line.text()).is_empty())
            .map(|(at, _)| at)
            .collect()
    }

    /// Searches for `text` (empty: none): its first line from the top
    /// on, round. Whether it is found.
    pub fn search(&mut self, text: &str) -> bool {
        self.search = (!text.is_empty()).then(|| text.to_owned());
        let matches = self.matches();
        match matches
            .iter()
            .find(|at| **at >= self.top)
            .or(matches.first())
        {
            Some(at) => {
                self.top = *at;
                self.row = 0;
                true
            }
            None => false,
        }
    }

    /// The search's next (or last) line, round. Whether there is one.
    pub fn next_match(&mut self, forward: bool) -> bool {
        let matches = self.matches();
        let found = if forward {
            matches
                .iter()
                .find(|at| **at > self.top)
                .or(matches.first())
        } else {
            matches
                .iter()
                .rev()
                .find(|at| **at < self.top)
                .or(matches.last())
        };
        found.is_some_and(|at| {
            self.top = *at;
            self.row = 0;
            true
        })
    }
}

/// Draws a [`Reader`]: its document wrapped, from its top line, the
/// search's matches marked.
pub struct ReaderView<'a> {
    reader: &'a Reader,
    theme: &'a Theme,
}

impl<'a> ReaderView<'a> {
    /// `reader` in `theme`.
    #[must_use]
    pub const fn new(reader: &'a Reader, theme: &'a Theme) -> Self {
        Self { reader, theme }
    }
}

impl Widget for ReaderView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        self.reader.width.set(usize::from(area.width));
        let rows = self.reader.document.wrapped(usize::from(area.width));
        let first = rows
            .iter()
            .position(|(line, _)| *line >= self.reader.top)
            .map_or(0, |first| {
                (first + self.reader.row).min(rows.len().saturating_sub(1))
            });
        let wanted = self.reader.search.as_deref();
        for (y, (_, row)) in (area.y..area.bottom()).zip(rows.iter().skip(first)) {
            let mut x = area.x;
            for (text, role) in &row.spans {
                let room = usize::from(area.right().saturating_sub(x));
                buf.set_stringn(x, y, text, room, role.style(self.theme));
                x += u16::try_from(text.width()).unwrap_or(u16::MAX);
                if x >= area.right() {
                    break;
                }
            }
            // Marked where the search found it, by the one matcher.
            if let Some(wanted) = wanted {
                let text = row.text();
                for (start, end) in found_in(wanted, &text) {
                    let before = text.get(..start).map_or(0, UnicodeWidthStr::width);
                    let width = text.get(start..end).map_or(0, UnicodeWidthStr::width);
                    let mark = Rect::new(
                        area.x + u16::try_from(before).unwrap_or(0),
                        y,
                        u16::try_from(width).unwrap_or(0),
                        1,
                    )
                    .intersection(area);
                    buf.set_style(
                        mark,
                        Theme::coloured(self.theme.warning).add_modifier(Modifier::REVERSED),
                    );
                }
            }
        }
    }
}

/// Where `wanted` is in `text`, by smart case (case ignored when it is
/// all lower case): each place's byte range, none overlapping. What a
/// search finds and what it marks, read one way.
fn found_in(wanted: &str, text: &str) -> Vec<(usize, usize)> {
    if wanted.is_empty() {
        return Vec::new();
    }
    let fold = !wanted.chars().any(char::is_uppercase);
    let at = |from: usize| -> Option<usize> {
        let mut rest = text[from..].chars();
        let mut len = 0;
        for want in wanted.chars() {
            let have = rest.next()?;
            let same = if fold {
                have.to_lowercase().eq(want.to_lowercase())
            } else {
                have == want
            };
            if !same {
                return None;
            }
            len += have.len_utf8();
        }
        Some(from + len)
    };
    let mut found = Vec::new();
    let mut from = 0;
    while from < text.len() {
        if let Some(end) = at(from) {
            found.push((from, end));
            from = end;
        } else {
            from += text[from..].chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

/// A reader as a part of a pane, with its keys.
pub struct ReaderWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    reader: Reader,
    theme: Theme,
    typing: Option<String>,
    /// How many rows it last drew: what half a page and a page move.
    rows: u16,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> ReaderWidget<A> {
    /// `document`, in `theme`.
    #[must_use]
    pub fn new(document: Document, theme: Theme) -> Self {
        Self {
            reader: Reader::new(document),
            theme,
            typing: None,
            rows: 1,
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// Its reader.
    pub const fn reader_mut(&mut self) -> &mut Reader {
        &mut self.reader
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("reader")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(i3tui_tiles::keymap::row_navigation(), Self::moved)
            .bind_all(
                [
                    Bind::act("n", "match-next", "the next match"),
                    Bind::act("N", "match-back", "the match before"),
                    Bind::act("/", "search", "search").enters_mode("search"),
                ],
                Self::moved,
            )
            .mode(i3tui_tiles::ModeMap::new("search", "SEARCH").text())
            .bind_all(
                [
                    Bind::act("Enter", "search-end", "search for it"),
                    Bind::act("Esc", "search-cancel", "no search"),
                    Bind::act("Backspace", "search-back", "delete a character"),
                ],
                Self::searched,
            )
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if let Some(moved) =
            i3tui_tiles::keymap::Move::of(&act.action, act.count, usize::from(self.rows))
        {
            match moved {
                i3tui_tiles::keymap::Move::By(by) => self.reader.scroll(by),
                i3tui_tiles::keymap::Move::First => self.reader.to_end(true),
                i3tui_tiles::keymap::Move::Last => self.reader.to_end(false),
                i3tui_tiles::keymap::Move::Row(n) => {
                    // To row n: the first, then n on.
                    self.reader.to_end(true);
                    let by = isize::try_from(n).unwrap_or(isize::MAX);
                    self.reader.scroll(by);
                }
            }
            return i3tui_tiles::Outcome::Handled;
        }
        match act.action.as_str() {
            "match-next" | "match-back" => {
                if !self.reader.next_match(act.action == "match-next") {
                    pane.say("no match");
                }
            }
            _ => self.typing = Some(String::new()),
        }
        i3tui_tiles::Outcome::Handled
    }

    fn searched(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match act.action.as_str() {
            "type" => {
                if let (Some(line), Some(c)) = (self.typing.as_mut(), act.text) {
                    line.push(c);
                }
            }
            "search-back" => {
                if let Some(line) = self.typing.as_mut() {
                    line.pop();
                }
            }
            "search-end" => {
                let text = self.typing.take().unwrap_or_default();
                if !self.reader.search(&text) && !text.is_empty() {
                    pane.say(format!("not found: {text}"));
                }
                pane.set_mode("normal");
            }
            _ => {
                self.typing = None;
                self.reader.search("");
                pane.set_mode("normal");
            }
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for ReaderWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &i3tui_tiles::PaneView<'_>) {
        self.rows = area.height;
        let body = match &self.typing {
            Some(typed) if area.height > 1 => {
                let y = area.bottom() - 1;
                buf.set_stringn(
                    area.x,
                    y,
                    format!("/{typed}"),
                    usize::from(area.width),
                    self.theme.plain(),
                );
                Rect {
                    height: area.height - 1,
                    ..area
                }
            }
            _ => area,
        };
        ReaderView::new(&self.reader, &self.theme).render(body, buf);
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if act.action == "type" {
            return self.searched(act, pane);
        }
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn status(&self) -> Option<String> {
        Some(format!(
            "line {} of {}",
            self.reader.top + 1,
            self.reader.document.lines.len()
        ))
    }
}

/// `CommonMark` read into a document.
#[cfg(feature = "markdown")]
mod markdown {
    use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

    use super::{Document, Line, Role};

    /// `text`'s document: a block's lines, a blank line between blocks.
    pub(super) fn read(text: &str) -> Document {
        let mut reading = Reading::default();
        for event in Parser::new(text) {
            reading.take(event);
        }
        reading.end_line();
        while reading
            .lines
            .last()
            .is_some_and(|line| line.spans.is_empty())
        {
            reading.lines.pop();
        }
        Document {
            lines: reading.lines,
        }
    }

    #[derive(Default)]
    struct Reading {
        lines: Vec<Line>,
        line: Line,
        roles: Vec<Role>,
        /// Each open list: its next number, or none for bullets.
        lists: Vec<Option<u64>>,
        quote: usize,
        in_code: bool,
        /// The link being read: its address, and its text so far.
        link: Option<(String, String)>,
    }

    impl Reading {
        fn role(&self) -> Role {
            if self.in_code {
                return Role::Code;
            }
            self.roles.last().copied().unwrap_or(if self.quote > 0 {
                Role::Quote
            } else {
                Role::Plain
            })
        }

        fn end_line(&mut self) {
            if !self.line.spans.is_empty() {
                self.lines.push(std::mem::take(&mut self.line));
            }
        }

        fn blank(&mut self) {
            self.end_line();
            if self.lines.last().is_some_and(|line| !line.spans.is_empty()) {
                self.lines.push(Line::default());
            }
        }

        /// A line begun: a quote's bar, a list item's indent.
        fn lead(&mut self) {
            if self.line.spans.is_empty() {
                if self.quote > 0 {
                    self.line.push(&"│ ".repeat(self.quote), Role::Muted);
                }
                if !self.lists.is_empty() {
                    self.line.push(&"  ".repeat(self.lists.len()), Role::Plain);
                }
            }
        }

        fn text(&mut self, text: &str) {
            for (at, part) in text.split('\n').enumerate() {
                if at > 0 {
                    // A code block's empty line is one of its lines.
                    if self.in_code && self.line.spans.is_empty() {
                        self.lines.push(Line::default());
                    }
                    self.end_line();
                }
                if !part.is_empty() {
                    self.lead();
                    let role = self.role();
                    self.line.push(part, role);
                    if let Some((_, text)) = self.link.as_mut() {
                        text.push_str(part);
                    }
                }
            }
        }

        fn take(&mut self, event: Event<'_>) {
            match event {
                Event::Start(tag) => self.start(tag),
                Event::End(tag) => self.end(tag),
                Event::Text(text) => self.text(&text),
                Event::Code(code) => {
                    self.lead();
                    self.line.push(&code, Role::Code);
                }
                Event::SoftBreak => self.text(" "),
                Event::HardBreak => self.end_line(),
                Event::Rule => {
                    self.blank();
                    self.lines.push(Line {
                        spans: vec![("─".repeat(24), Role::Muted)],
                    });
                    self.lines.push(Line::default());
                }
                _ => {}
            }
        }

        fn start(&mut self, tag: Tag<'_>) {
            match tag {
                Tag::Heading { level, .. } => {
                    self.blank();
                    let level = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        _ => 3,
                    };
                    self.roles.push(Role::Heading(level));
                }
                Tag::Emphasis => self.roles.push(Role::Emphasis),
                Tag::Strong => self.roles.push(Role::Strong),
                Tag::BlockQuote(_) => {
                    self.blank();
                    self.quote += 1;
                }
                Tag::CodeBlock(_) => {
                    self.blank();
                    self.in_code = true;
                }
                Tag::List(first) => {
                    if self.lists.is_empty() {
                        self.blank();
                    } else {
                        self.end_line();
                    }
                    self.lists.push(first);
                }
                Tag::Item => {
                    self.end_line();
                    let depth = self.lists.len().saturating_sub(1);
                    let mark = match self.lists.last_mut() {
                        Some(Some(n)) => {
                            let mark = format!("{n}. ");
                            *n += 1;
                            mark
                        }
                        _ => "• ".to_owned(),
                    };
                    self.line.push(&"  ".repeat(depth), Role::Plain);
                    self.line.push(&mark, Role::Muted);
                }
                Tag::Link { dest_url, .. } => {
                    self.roles.push(Role::Link);
                    self.link = Some((dest_url.to_string(), String::new()));
                }
                Tag::Paragraph if self.lists.is_empty() => self.blank(),
                _ => {}
            }
        }

        fn end(&mut self, tag: TagEnd) {
            match tag {
                TagEnd::Heading(_) => {
                    self.roles.pop();
                    self.blank();
                }
                TagEnd::Emphasis | TagEnd::Strong => {
                    self.roles.pop();
                }
                TagEnd::BlockQuote(_) => {
                    self.quote = self.quote.saturating_sub(1);
                    self.blank();
                }
                TagEnd::CodeBlock => {
                    self.in_code = false;
                    self.blank();
                }
                TagEnd::List(_) => {
                    self.lists.pop();
                    if self.lists.is_empty() {
                        self.blank();
                    }
                }
                TagEnd::Item => self.end_line(),
                TagEnd::Link => {
                    self.roles.pop();
                    // Its address after it, unless its text is the address.
                    if let Some((url, text)) = self.link.take()
                        && url != text
                    {
                        self.line.push(&format!(" ({url})"), Role::Muted);
                    }
                }
                TagEnd::Paragraph => {
                    if self.lists.is_empty() {
                        self.blank();
                    } else {
                        self.end_line();
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_wrapped_past_the_view_is_read_a_row_at_a_time() {
        let theme = Theme::default();
        let mut reader = Reader::new(Document::plain("aa bb cc dd ee ff\nlast"));
        let draw = |reader: &Reader| -> Vec<String> {
            let mut buf = Buffer::empty(Rect::new(0, 0, 6, 2));
            ReaderView::new(reader, &theme).render(buf.area, &mut buf);
            (0..2)
                .map(|y| {
                    (0..6)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                        .trim_end()
                        .to_owned()
                })
                .collect()
        };
        assert_eq!(draw(&reader)[0].trim(), "aa bb");
        reader.scroll(1);
        assert_eq!(reader.top(), 0, "still its first line");
        assert_eq!(draw(&reader)[0].trim(), "cc dd");
        reader.scroll(1);
        assert_eq!(draw(&reader), ["ee ff", "last"]);
        reader.scroll(-2);
        assert_eq!(draw(&reader)[0].trim(), "aa bb");
    }

    #[test]
    fn a_search_marks_only_what_it_found_by_smart_case() {
        assert_eq!(found_in("foo", "Foo foo"), [(0, 3), (4, 7)]);
        assert_eq!(found_in("Foo", "Foo foo"), [(0, 3)], "a capital: case kept");
        assert_eq!(found_in("é", "Éa é"), [(0, 2), (4, 6)]);
    }

    #[test]
    fn lines_wrap_between_words_and_a_long_word_is_cut() {
        let document = Document::plain("the port strike ends\nabcdefghij");
        let rows: Vec<String> = document
            .wrapped(8)
            .iter()
            .map(|(_, row)| row.text())
            .collect();
        assert_eq!(rows, ["the ", "port ", "strike ", "ends", "abcdefgh", "ij"]);
    }

    #[test]
    fn a_search_goes_round_and_its_case_is_smart() {
        let mut reader = Reader::new(Document::plain("Port\nport\nnothing"));
        assert!(reader.search("port"));
        assert_eq!(reader.top(), 0);
        assert!(reader.next_match(true));
        assert_eq!(reader.top(), 1);
        assert!(reader.next_match(true));
        assert_eq!(reader.top(), 0, "round");
        assert!(reader.search("Port"));
        assert!(reader.next_match(true));
        assert_eq!(reader.top(), 0, "a capital: case kept, one match");
        assert!(!reader.search("absent"));
    }

    #[test]
    fn matches_are_marked_as_drawn() {
        let theme = Theme::default();
        let mut reader = Reader::new(Document::plain("a port, a Port"));
        reader.search("port");
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 1));
        ReaderView::new(&reader, &theme).render(buf.area, &mut buf);
        assert!(buf[(2, 0)].modifier.contains(Modifier::REVERSED));
        assert!(
            buf[(10, 0)].modifier.contains(Modifier::REVERSED),
            "case ignored"
        );
        assert!(!buf[(0, 0)].modifier.contains(Modifier::REVERSED));
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_is_read_into_roles() {
        let document = Document::markdown(
            "# Port strike\n\nThe *union* called it; see [the notice](https://x.example), \
             [a.md](a.md).\n\n\
             - one\n- `two`\n\n> calm\n\n```\ncode\n```\n",
        );
        let text: Vec<String> = document.lines.iter().map(Line::text).collect();
        assert_eq!(
            text,
            [
                "Port strike",
                "",
                "The union called it; see the notice (https://x.example), a.md.",
                "",
                "• one",
                "• two",
                "",
                "│ calm",
                "",
                "code",
            ]
        );
        assert_eq!(document.lines[0].spans[0].1, Role::Heading(1));
        assert!(
            document.lines[2]
                .spans
                .contains(&("union".to_owned(), Role::Emphasis))
        );
        assert!(
            document.lines[5]
                .spans
                .contains(&("two".to_owned(), Role::Code))
        );
        assert_eq!(document.lines[9].spans[0].1, Role::Code);
    }

    #[test]
    fn a_code_block_keeps_its_empty_lines() {
        let document = Document::markdown("```\nfirst\n\nthird\n```\n");
        let texts: Vec<String> = document
            .lines
            .iter()
            .map(|line| line.spans.iter().map(|(text, _)| text.as_str()).collect())
            .collect();
        assert_eq!(texts, ["first", "", "third"]);
    }

    #[test]
    fn every_key_does_something() {
        let actions = ReaderWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
