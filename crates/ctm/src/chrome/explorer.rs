//! The explorer: the files under a directory as a tree, as snacks.nvim's
//! (a floating box, the filter on its first line, guides and line
//! numbers relative to the row on). A file picked opens a list of what
//! to insert (its name, its path from here, from home, as a URI...), and
//! that is typed into the pane it was opened from.
//!
//! Keys: j / k (↓ / ↑) move, l / Enter open a folder (or a file's list),
//! h closes one or goes to its folder, - goes up a directory, g / G the
//! first and last, / filters (typing, Enter or Esc back to the list),
//! Ctrl+r reads the disk again, Esc or q leaves.
//!
//! The disk is read once: each folder's listing when first shown, and
//! the files a filter searches when it is first typed; a filter that
//! only grows searches what the last one found. It is read on a thread
//! of its own, never the session's (a folder on a slow or hung mount
//! leaves every pane and client as they were): the rows come as it
//! answers, "reading…" until then.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Position, Rect};
use ratatui::style::Modifier;
use ratatui::text::Span;
use ratatui::widgets::{Block, Widget as _};

use super::{Flow, Overlay, Query, fuzzy};
use crate::app::App;
use crate::keys::{Chord, Key};
use crate::layout::{self, Screen};
use crate::manager::Manager;
use crate::text::cells;
use crate::theme::Theme;
use crate::tree::PaneId;

/// The most entries a folder shows, and a filter searches.
const MOST: usize = 5000;
/// How deep a filter searches.
const DEEP: usize = 8;
/// Folders a filter does not go into.
const SKIPPED: [&str; 3] = [".git", "node_modules", "target"];

/// A row of the tree.
#[derive(Debug, Clone)]
struct Node {
    path: PathBuf,
    dir: bool,
    depth: usize,
    /// Whether it is its folder's last: `└─` rather than `├─`.
    last: bool,
    /// For each folder above it, whether that one was its folder's last:
    /// a blank rather than `│`.
    above: Vec<bool>,
    /// In a filter, the letters matched (of its path from the root).
    hits: Vec<usize>,
}

/// What can be inserted of a file.
const FORMS: [&str; 7] = [
    "BASENAME",
    "EXTENSION",
    "FILENAME",
    "PATH",
    "PATH (CWD)",
    "PATH (HOME)",
    "URI",
];

/// A folder's entries as read: each path, and whether a folder.
type Listing = Rc<[(PathBuf, bool)]>;

/// Everything a filter searches: each path from the root, the path,
/// whether a folder.
type Index = Vec<(String, PathBuf, bool)>;

/// What a reading thread read, for the read it was asked in (a Ctrl+r
/// since makes it stale).
enum Read {
    Listing(u64, PathBuf, Vec<(PathBuf, bool)>),
    Index(u64, PathBuf, Index),
}

/// The disk's reads asked for and come.
struct Reading {
    sent: mpsc::Sender<Read>,
    came: mpsc::Receiver<Read>,
    /// Come, not yet taken in.
    arrived: Vec<Read>,
    /// The folders asked for, not yet come.
    asked: HashSet<PathBuf>,
    /// The index asked for, not yet come.
    index_asked: bool,
    /// Which read of the disk: one more at each Ctrl+r.
    read: u64,
}

impl Reading {
    fn new() -> Self {
        let (sent, came) = mpsc::channel();
        Self {
            sent,
            came,
            arrived: Vec::new(),
            asked: HashSet::new(),
            index_asked: false,
            read: 0,
        }
    }

    /// What came since, kept until taken in.
    fn poll(&mut self) {
        while let Ok(read) = self.came.try_recv() {
            self.arrived.push(read);
        }
    }

    /// Whether anything asked has yet to come.
    fn waiting(&self) -> bool {
        self.index_asked || !self.asked.is_empty()
    }
}

/// The explorer.
pub(crate) struct Explorer {
    root: PathBuf,
    /// The pane's directory: what `PATH (CWD)` is from.
    cwd: PathBuf,
    /// The pane a path goes into.
    target: Option<PaneId>,
    open: HashSet<PathBuf>,
    query: Query,
    /// Typing the filter, rather than moving in the list.
    filtering: bool,
    on: usize,
    rows: Vec<Node>,
    /// The file whose list of forms is open, and the form on.
    choosing: Option<(PathBuf, usize)>,
    /// How many a filter searched: what it found is of these.
    searched: usize,
    /// Each folder's entries, as read.
    listings: RefCell<HashMap<PathBuf, Listing>>,
    /// Everything a filter searches under the root. Read at the first
    /// filter.
    index: Option<Index>,
    /// The reads of the disk asked for, on threads of their own.
    reading: RefCell<Reading>,
    /// The last filter, and the places in the index it found.
    last: Option<(String, Vec<usize>)>,
    /// The list's keys, as every list's (`gg`, `Ctrl+d`, `PageDown`).
    nav: super::NavKeys,
    /// Where it was drawn, the list in it and its first row: what a click
    /// picks, and how far a page goes.
    drawn: Option<(Rect, Rect, usize)>,
}

impl Explorer {
    /// The explorer at `root`, for pane `target` working in `cwd`.
    pub(crate) fn new(root: PathBuf, cwd: PathBuf, target: Option<PaneId>) -> Self {
        let mut explorer = Self {
            open: HashSet::from([root.clone()]),
            root,
            cwd,
            target,
            query: Query::new("explorer"),
            filtering: false,
            on: 0,
            rows: Vec::new(),
            choosing: None,
            searched: 0,
            listings: RefCell::new(HashMap::new()),
            index: None,
            reading: RefCell::new(Reading::new()),
            last: None,
            nav: super::NavKeys::default(),
            drawn: None,
        };
        explorer.refresh();
        explorer
    }

    /// How many rows a page is: the list's height as last drawn.
    fn page(&self) -> usize {
        self.drawn
            .map_or(1, |(_, list, _)| usize::from(list.height))
    }

    /// The folder's entries, read once: none until they come, asked for
    /// on a thread of its own.
    fn listing(&self, dir: &Path) -> Listing {
        if let Some(kept) = self.listings.borrow().get(dir) {
            return Rc::clone(kept);
        }
        let mut reading = self.reading.borrow_mut();
        if reading.asked.insert(dir.to_path_buf()) {
            let (sent, read, dir) = (reading.sent.clone(), reading.read, dir.to_path_buf());
            std::thread::spawn(move || {
                let entries = Self::entries(&dir);
                let _ = sent.send(Read::Listing(read, dir, entries));
            });
        }
        Rc::from([])
    }

    /// Takes in what the disk's reads gave since, the rows made again
    /// with it: whether anything came.
    fn take_read(&mut self) -> bool {
        let came = {
            let mut reading = self.reading.borrow_mut();
            reading.poll();
            std::mem::take(&mut reading.arrived)
        };
        let now = self.reading.borrow().read;
        let mut any = false;
        for read in came {
            match read {
                Read::Listing(read, dir, entries) if read == now => {
                    self.reading.borrow_mut().asked.remove(&dir);
                    self.listings.borrow_mut().insert(dir, entries.into());
                    any = true;
                }
                // An index of the root the tree has now: one read before
                // `-` moved it up is not.
                Read::Index(read, root, index) if read == now && root == self.root => {
                    self.reading.borrow_mut().index_asked = false;
                    self.index = Some(index);
                    self.last = None;
                    any = true;
                }
                // A read from before a Ctrl+r.
                _ => {}
            }
        }
        if any {
            self.refresh();
        }
        any
    }

    /// Forgets what was read: the next rows read the disk again, and a
    /// read still under way is let go.
    fn forget(&mut self) {
        self.listings.borrow_mut().clear();
        self.index = None;
        self.last = None;
        let mut reading = self.reading.borrow_mut();
        reading.read += 1;
        reading.asked.clear();
        reading.index_asked = false;
        reading.arrived.clear();
    }

    /// The folder's entries, folders first, each by name.
    fn entries(dir: &Path) -> Vec<(PathBuf, bool)> {
        let Ok(read) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut entries: Vec<(PathBuf, bool)> = read
            .filter_map(Result::ok)
            .take(MOST)
            .map(|entry| {
                let dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                (entry.path(), dir)
            })
            .collect();
        entries.sort_by(|a, b| {
            b.1.cmp(&a.1).then_with(|| {
                let name = |path: &Path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().to_lowercase())
                };
                name(&a.0).cmp(&name(&b.0))
            })
        });
        entries
    }

    /// The rows again: the tree as it is open, or what the filter finds.
    fn refresh(&mut self) {
        let query = self.query.text().trim().to_owned();
        self.searched = 0;
        self.rows = if query.is_empty() {
            let mut rows = vec![Node {
                path: self.root.clone(),
                dir: true,
                depth: 0,
                last: true,
                above: Vec::new(),
                hits: Vec::new(),
            }];
            self.walk(&self.root.clone(), 1, &[], &mut rows);
            rows
        } else {
            self.found(&query)
        };
        self.on = self.on.min(self.rows.len().saturating_sub(1));
    }

    fn walk(&self, dir: &Path, depth: usize, above: &[bool], rows: &mut Vec<Node>) {
        let entries = self.listing(dir);
        let count = entries.len();
        for (at, (path, is_dir)) in entries.iter().enumerate() {
            let (path, is_dir) = (path.clone(), *is_dir);
            let last = at + 1 == count;
            let open = is_dir && self.open.contains(&path);
            rows.push(Node {
                path: path.clone(),
                dir: is_dir,
                depth,
                last,
                above: above.to_vec(),
                hits: Vec::new(),
            });
            if open {
                let mut deeper = above.to_vec();
                deeper.push(last);
                self.walk(&path, depth + 1, &deeper, rows);
            }
        }
    }

    /// The files and folders under the root whose path from it matches
    /// `query`, the best first.
    fn found(&mut self, query: &str) -> Vec<Node> {
        let Some(index) = self.index.take() else {
            self.ask_index();
            return Vec::new();
        };
        self.searched = index.len();
        // A filter that only grew finds a part of what the last one did;
        // not one that excludes (`!`), offers either (`|`) or anchors an
        // end (`$`), where typing more can find more.
        let narrows = |was: &str| query.starts_with(was) && !query.contains(['!', '|', '$']);
        let among: Vec<(usize, &str)> = match &self.last {
            Some((was, places)) if narrows(was) => places
                .iter()
                .map(|at| (*at, index[*at].0.as_str()))
                .collect(),
            _ => index
                .iter()
                .enumerate()
                .map(|(at, (text, _, _))| (at, text.as_str()))
                .collect(),
        };
        let found = fuzzy::filter(query, among, |(_, text)| text);
        self.last = Some((
            query.to_owned(),
            found.iter().map(|((at, _), _)| *at).collect(),
        ));
        let rows = found
            .into_iter()
            .map(|((at, _), matched)| Node {
                path: index[at].1.clone(),
                dir: index[at].2,
                depth: 0,
                last: false,
                above: Vec::new(),
                hits: matched.hits,
            })
            .collect();
        self.index = Some(index);
        rows
    }

    /// `-`: the root's folder becomes the root.
    fn up(&mut self) {
        if let Some(up) = self.root.parent().map(Path::to_path_buf) {
            self.open.insert(up.clone());
            self.root = up;
            self.on = 0;
            self.index = None;
            // The index is the new root's, asked again: an answer for
            // the old one is dropped when it comes.
            self.reading.borrow_mut().index_asked = false;
            self.last = None;
            self.refresh();
        }
    }

    /// Asks for the index a filter searches, on a thread of its own.
    fn ask_index(&self) {
        let mut reading = self.reading.borrow_mut();
        if std::mem::replace(&mut reading.index_asked, true) {
            return;
        }
        let (sent, read, root) = (reading.sent.clone(), reading.read, self.root.clone());
        std::thread::spawn(move || {
            let index = Self::read_index(&root);
            let _ = sent.send(Read::Index(read, root, index));
        });
    }

    /// The files and folders a filter searches under `root`: breadth
    /// first, so that what is nearest the root is kept when there are
    /// more than [`MOST`].
    fn read_index(root: &Path) -> Index {
        let mut all = Vec::new();
        let mut queue = VecDeque::from([(root.to_path_buf(), 0)]);
        'reading: while let Some((dir, depth)) = queue.pop_front() {
            for (path, is_dir) in Self::entries(&dir) {
                if all.len() >= MOST {
                    break 'reading;
                }
                let skipped = path
                    .file_name()
                    .is_some_and(|name| SKIPPED.contains(&name.to_string_lossy().as_ref()));
                if is_dir && depth < DEEP && !skipped {
                    queue.push_back((path.clone(), depth + 1));
                }
                all.push((relative(root, &path), path, is_dir));
            }
        }
        all
    }

    /// `path` from the root.
    fn relative(&self, path: &Path) -> String {
        relative(&self.root, path)
    }

    /// Form `form` (of [`FORMS`]) of `path`, as typed for a shell.
    fn form(&self, path: &Path, form: usize) -> String {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let text = match form {
            0 => path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned()),
            // None (a Makefile's): none, never the path.
            1 => Some(
                path.extension()
                    .map(|ext| ext.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            2 => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            4 => path
                .strip_prefix(&self.cwd)
                .ok()
                .map(|rel| rel.display().to_string()),
            5 => home
                .as_ref()
                .and_then(|home| path.strip_prefix(home).ok())
                .map(|rel| format!("~/{}", rel.display())),
            6 => Some(format!("file://{}", path.display())),
            _ => None,
        }
        .unwrap_or_else(|| path.display().to_string());
        quoted(&text, form == 5)
    }

    /// The row on, for a key that acts on it.
    fn row(&self) -> Option<Node> {
        self.rows.get(self.on).cloned()
    }

    /// The forms' list's keys.
    fn choose_key(&mut self, chord: Chord) -> Flow {
        let Some((path, on)) = self.choosing.clone() else {
            return Flow::Stay;
        };
        let pick = |at: usize| match self.target {
            Some(pane) => Flow::Paste(pane, self.form(&path, at)),
            None => Flow::Close,
        };
        match chord.key {
            Key::Esc | Key::Char('q' | 'h') | Key::Left => self.choosing = None,
            Key::Char(c @ '1'..='7') => return pick(usize::from(c as u8 - b'1')),
            Key::Enter | Key::Char('l') => return pick(on),
            // Moved as every list moves (j k, the arrows, Ctrl+n Ctrl+p,
            // Home End, the pages).
            _ => {
                if let Some(to) = super::NavKeys::default()
                    .read(chord, false)
                    .and_then(|nav| nav.moved(on, FORMS.len(), FORMS.len()))
                {
                    self.choosing = Some((path, to));
                }
            }
        }
        Flow::Stay
    }

    /// Draws `node`, row `index`, at row `y` of `list`: its number from
    /// the row on, its guides, its mark and its name.
    fn draw_row(
        &self,
        node: &Node,
        index: usize,
        y: u16,
        list: Rect,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let on = index == self.on;
        let base = if on {
            theme.plain().bg(theme.tabs)
        } else {
            theme.plain()
        };
        buf.set_style(Rect::new(list.x, y, list.width, 1), base);
        // The line's number, from the row on (vim's relativenumber).
        let number = format!("{:>3} ", index.abs_diff(self.on));
        let number_style = if on {
            base.add_modifier(Modifier::BOLD)
        } else {
            theme.dim()
        };
        crate::text::put(buf, list.x, y, &number, 4, number_style);
        let mut guides = String::new();
        if self.query.text().trim().is_empty() && node.depth > 0 {
            for was_last in &node.above {
                guides.push_str(if *was_last { "  " } else { "│ " });
            }
            guides.push_str(if node.last { "└─" } else { "├─" });
        }
        let name = if self.query.text().trim().is_empty() {
            if node.depth == 0 {
                // The folder's own name, as snacks shows it.
                node.path.file_name().map_or_else(
                    || node.path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                )
            } else {
                node.path
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
            }
        } else {
            self.relative(&node.path)
        };
        let mark = match (node.dir, self.open.contains(&node.path)) {
            (true, true) => "▾ ",
            (true, false) => "▸ ",
            (false, _) => "  ",
        };
        let x = list.x + 4;
        let room = list.width.saturating_sub(4);
        crate::text::put(buf, x, y, &guides, usize::from(room), theme.dim());
        let x = x + cells(crate::text::width(&guides));
        let name_style = if node.dir {
            base.fg(theme.focused).add_modifier(Modifier::BOLD)
        } else {
            base
        };
        crate::text::put(buf, x, y, mark, 2, name_style);
        let spans: Vec<Span<'_>> = name
            .chars()
            .enumerate()
            .map(|(at, c)| {
                let style = if node.hits.contains(&at) {
                    name_style.fg(theme.indicator)
                } else {
                    name_style
                };
                Span::styled(c.to_string(), style)
            })
            .collect();
        crate::text::put_line(
            buf,
            x + 2,
            y,
            &ratatui::text::Line::from(spans),
            room.saturating_sub(cells(crate::text::width(&guides)) + 2),
        );
    }

    /// Where the forms' list is drawn over the explorer in `area`, its
    /// frame included: what a click on it is read against too.
    fn forms_area(area: Rect) -> Rect {
        let width = area.width.saturating_sub(8).min(100);
        let height = cells(FORMS.len()) + 2;
        Rect::new(
            area.x + (area.width - width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height.min(area.height),
        )
    }

    /// Draws the forms' list over the explorer, in `area`.
    fn draw_choosing(&self, area: Rect, theme: &Theme, buf: &mut Buffer) {
        let Some((path, on)) = &self.choosing else {
            return;
        };
        let inner = framed(
            "Insert into the terminal",
            Self::forms_area(area),
            theme,
            buf,
        );
        for (row, name) in FORMS.iter().enumerate() {
            let y = inner.y + cells(row);
            if y >= inner.y + inner.height {
                break;
            }
            let line = format!(" {}. {name}: {}", row + 1, self.form(path, row));
            let style = if row == *on {
                theme.selected_row()
            } else {
                theme.plain()
            };
            buf.set_style(Rect::new(inner.x, y, inner.width, 1), style);
            crate::text::put(buf, inner.x, y, &line, usize::from(inner.width), style);
        }
    }
}

/// `text` as a shell takes it: in single quotes when it has anything a
/// shell reads (a `~/` kept outside them when `home`).
fn quoted(text: &str, home: bool) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+:@%,=~".contains(c);
    if text.chars().all(plain) {
        return text.to_owned();
    }
    let (lead, rest) = if home && text.starts_with("~/") {
        ("~/", &text[2..])
    } else {
        ("", text)
    };
    format!("{lead}'{}'", rest.replace('\'', r"'\''"))
}

/// Clears `area` and draws a box with square corners (its lines the theme's) there, `title`
/// centred on its top line; gives the inside.
fn framed(title: &str, area: Rect, theme: &Theme, buf: &mut Buffer) -> Rect {
    crate::text::clear(buf, area);
    let block = Block::bordered()
        .border_set(theme.lines())
        .border_style(Theme::coloured(theme.focused))
        .title(Span::styled(
            format!(" {title} "),
            Theme::coloured(theme.focused).add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .style(theme.plain());
    let inner = block.inner(area);
    block.render(area, buf);
    inner
}

impl<A: App> Overlay<A> for Explorer {
    fn kind(&self) -> &'static str {
        "explorer"
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        self.take_read();
        if self.choosing.is_some() {
            return self.choose_key(chord);
        }
        if self.filtering {
            match chord.key {
                Key::Enter => {
                    self.query.remember(manager);
                    self.filtering = false;
                }
                Key::Esc => self.filtering = false,
                // Nothing left to take back: the filter given up, as the
                // command line's is.
                Key::Backspace if self.query.is_empty() => self.filtering = false,
                _ => {
                    if let Some(on) = super::typing_nav(chord)
                        .and_then(|nav| nav.moved(self.on, self.rows.len(), self.page()))
                    {
                        self.on = on;
                    } else if self.query.key(chord, manager) {
                        self.on = 0;
                        self.refresh();
                    }
                }
            }
            return Flow::Stay;
        }
        if let Some(on) = self
            .nav
            .read(chord, false)
            .and_then(|nav| nav.moved(self.on, self.rows.len(), self.page()))
        {
            self.on = on;
            return Flow::Stay;
        }
        match (chord.key, chord.ctrl) {
            (Key::Esc | Key::Char('q'), _) => {
                if self.query.is_empty() {
                    return Flow::Close;
                }
                // A filter first: Esc goes back to the tree.
                self.query.clear();
                self.refresh();
            }
            (Key::Char('/'), false) => self.filtering = true,
            (Key::Char('r'), true) => {
                self.forget();
                self.refresh();
            }
            (Key::Char('-') | Key::Backspace, false) => self.up(),
            // Enter on no row (a filter that finds nothing): closed, as
            // every finder closes on it.
            (Key::Enter, false) if self.row().is_none() => return Flow::Close,
            (Key::Char('l') | Key::Right | Key::Enter, false) => {
                if let Some(row) = self.row() {
                    if row.dir && row.path != self.root {
                        if !self.open.remove(&row.path) {
                            self.open.insert(row.path.clone());
                        }
                        self.refresh();
                    } else if !row.dir {
                        self.choosing = Some((row.path, 3));
                    }
                }
            }
            (Key::Char('h') | Key::Left, false) => {
                if let Some(row) = self.row() {
                    if row.dir && self.open.contains(&row.path) && row.path != self.root {
                        self.open.remove(&row.path);
                        self.refresh();
                    } else if let Some(parent) = row.path.parent() {
                        // To its folder's row.
                        if let Some(at) = self.rows.iter().position(|node| node.path == parent) {
                            self.on = at;
                        }
                    }
                }
            }
            _ => {}
        }
        Flow::Stay
    }

    fn draw(
        &mut self,
        _: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        self.take_read();
        let area = layout::floating(screen.whole());
        let inner = framed("Explorer", area, theme, buf);
        if inner.height < 3 {
            return None;
        }
        // The filter, how many are shown of how many, and a line under them.
        let of = if self.searched == 0 {
            self.rows.len()
        } else {
            self.searched
        };
        let count = if self.reading.borrow().waiting() {
            "reading…".to_owned()
        } else {
            format!("{}/{of}", self.rows.len())
        };
        let prompt = format!("> {}", self.query.text());
        crate::text::put(
            buf,
            inner.x,
            inner.y,
            &prompt,
            usize::from(inner.width),
            theme.plain(),
        );
        let count_x = inner.x
            + inner
                .width
                .saturating_sub(cells(crate::text::width(&count)));
        crate::text::put(
            buf,
            count_x,
            inner.y,
            &count,
            usize::from(inner.width),
            theme.dim(),
        );
        let rule = "─".repeat(usize::from(inner.width));
        crate::text::put(
            buf,
            inner.x,
            inner.y + 1,
            &rule,
            usize::from(inner.width),
            Theme::coloured(theme.focused),
        );
        let list = Rect::new(inner.x, inner.y + 2, inner.width, inner.height - 2);
        let height = usize::from(list.height).max(1);
        let top = (self.on + 1).saturating_sub(height);
        self.drawn = Some((area, list, top));
        for (line, (index, node)) in self
            .rows
            .iter()
            .enumerate()
            .skip(top)
            .take(height)
            .enumerate()
        {
            self.draw_row(node, index, list.y + cells(line), list, theme, buf);
        }
        self.draw_choosing(area, theme, buf);
        if self.filtering {
            let typed = crate::text::width("> ") + crate::text::width(self.query.split().0);
            let at = inner.x + cells(typed).min(inner.width.saturating_sub(1));
            return Some(Position::new(at, inner.y));
        }
        None
    }

    fn chip(&self) -> &'static str {
        "EXPLORE"
    }

    /// A read of the disk came: drawn again with it.
    fn stale(&self) -> bool {
        let mut reading = self.reading.borrow_mut();
        reading.poll();
        !reading.arrived.is_empty()
    }

    /// A click on a row opens it, as Enter on it; one elsewhere in it is
    /// nothing; one outside it is Esc, as in every finder.
    fn click(&mut self, at: Position, manager: &mut Manager<A>) -> Flow {
        self.take_read();
        let Some((area, list, top)) = self.drawn else {
            return Flow::Close;
        };
        if self.choosing.is_some() {
            // A row picked as Enter on it picks it, as in every list.
            let forms = Self::forms_area(area);
            let inner = Rect::new(
                forms.x + 1,
                forms.y + 1,
                forms.width.saturating_sub(2),
                forms.height.saturating_sub(2),
            );
            if inner.contains(at) {
                let row = usize::from(at.y - inner.y);
                return match u8::try_from(row)
                    .ok()
                    .filter(|row| usize::from(*row) < FORMS.len())
                {
                    Some(row) => self.choose_key(Chord::plain(Key::Char(char::from(b'1' + row)))),
                    None => Flow::Stay,
                };
            }
            return if area.contains(at) {
                Flow::Stay
            } else {
                self.choose_key(Chord::plain(Key::Esc))
            };
        }
        if list.contains(at) {
            let row = top + usize::from(at.y - list.y);
            if row < self.rows.len() {
                self.on = row;
                // Opened as Enter in the list opens it, the filter kept.
                if self.filtering {
                    self.query.remember(manager);
                    self.filtering = false;
                }
                return self.key(Chord::plain(Key::Enter), manager);
            }
            return Flow::Stay;
        }
        if area.contains(at) {
            return Flow::Stay;
        }
        self.key(Chord::plain(Key::Esc), manager)
    }
}

/// `path` from `root`.
fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).map_or_else(
        |_| path.display().to_string(),
        |rel| rel.display().to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The explorer once every read asked for has come.
    fn read_all(explorer: &mut Explorer) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            explorer.take_read();
            if !explorer.reading.borrow().waiting() {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the disk never answered"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_path_is_quoted_only_when_a_shell_would_read_it() {
        assert_eq!(quoted("src/main.rs", false), "src/main.rs");
        assert_eq!(quoted("my notes.txt", false), "'my notes.txt'");
        assert_eq!(quoted("it's", false), r"'it'\''s'");
        assert_eq!(quoted("~/my dir/a", true), "~/'my dir/a'");
    }

    #[test]
    fn a_file_of_no_extension_has_none_never_its_path() {
        let root = PathBuf::from("/work");
        let explorer = Explorer::new(root.clone(), root.clone(), None);
        assert_eq!(explorer.form(&root.join("Makefile"), 1), "");
        assert_eq!(explorer.form(&root.join("main.rs"), 1), "rs");
    }

    #[test]
    fn the_disk_is_read_once_until_ctrl_r_and_a_growing_filter_narrows() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        let root = dir.path().to_path_buf();
        let touch = |name: &str| {
            let path = root.join(name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, "");
        };
        touch("src/main.rs");
        touch("src/lib.rs");
        touch("README.md");
        let mut explorer = Explorer::new(root.clone(), root.clone(), None);
        let names = |explorer: &mut Explorer, query: &str| -> Vec<String> {
            explorer.found(query);
            read_all(explorer);
            explorer
                .found(query)
                .iter()
                // As written here: Windows shows its own separator.
                .map(|node| explorer.relative(&node.path).replace('\\', "/"))
                .collect()
        };
        assert_eq!(names(&mut explorer, "rs").len(), 2);
        assert_eq!(names(&mut explorer, "rs mai"), ["src/main.rs"]);
        // A file made since is not seen until the disk is read again.
        touch("src/new.rs");
        assert_eq!(names(&mut explorer, "rs").len(), 2);
        explorer.forget();
        assert_eq!(names(&mut explorer, "rs").len(), 3);
    }

    /// `-` while the index of the folder below is still being read: the
    /// filter searches the new root, never the old one's index.
    #[test]
    fn going_up_while_the_index_is_read_searches_the_new_root() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        let root = dir.path().to_path_buf();
        let _ = std::fs::create_dir_all(root.join("sub"));
        let _ = std::fs::write(root.join("sub/a.rs"), "");
        let _ = std::fs::write(root.join("b.rs"), "");
        let sub = root.join("sub");
        let mut explorer = Explorer::new(sub.clone(), sub, None);
        // The index of sub asked for, not yet taken in.
        explorer.found("rs");
        explorer.up();
        read_all(&mut explorer);
        explorer.found("rs");
        read_all(&mut explorer);
        let mut names: Vec<String> = explorer
            .found("rs")
            .iter()
            .map(|node| explorer.relative(&node.path).replace('\\', "/"))
            .collect();
        names.sort();
        assert_eq!(names, ["b.rs", "sub/a.rs"]);
    }
}
