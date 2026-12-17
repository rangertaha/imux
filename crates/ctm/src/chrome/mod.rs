//! The chrome: what ctm draws that is not a pane.
//!
//! The bar, the command line with its completions, the which-key panel
//! of the leader, and the overlays (picker, settings, help, the map).
//! Each of the ones that take keys is an [`Overlay`]: the State pattern.
//! While one is open it is handed every key, and what it returns
//! ([`Flow`]) says whether it stays, closes, or closes and has the
//! manager do something.
//!
//! An overlay is a plain list: rows with a label and a note, one of them
//! selected, found by typing ([`fuzzy`]).

pub(crate) mod away;
pub(crate) mod bar;
pub(crate) mod chooser;
pub(crate) mod cmdline;
pub(crate) mod colours;
pub(crate) mod confirm;
pub(crate) mod explorer;
pub(crate) mod frame;
pub mod fuzzy;
pub(crate) mod help;
pub(crate) mod list;
pub(crate) mod map;
pub(crate) mod menu;
pub(crate) mod panebox;
pub(crate) mod picker;
pub(crate) mod settings;
pub(crate) mod statusline;
pub(crate) mod telescope;
pub(crate) mod timer;
pub(crate) mod whichkey;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use crate::app::App;
use crate::chrome::map::MapNode;
use crate::command::Command;
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::theme::Theme;
use crate::tree::PaneId;

/// What an overlay asks for after a key.
pub(crate) enum Flow {
    /// It stays open.
    Stay,
    /// It closes.
    Close,
    /// It closes, and the command runs.
    Run(Command),
    /// It closes, and the pane gets the focus.
    Focus(PaneId),
    /// It closes, the pane gets the focus, and the text is pasted into it
    /// as a terminal's paste is (the explorer's path, typed for the
    /// shell).
    Paste(PaneId, String),
    /// It closes, and the key goes on as if it had not been open: a card
    /// nothing needs.
    Pass,
}

/// Something over the tiling that takes every key while it is open.
pub(crate) trait Overlay<A: App> {
    /// Takes a key, `$mod` already told from the key.
    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow;

    /// Draws itself, and gives where the text cursor is when it has a
    /// line of text.
    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position>;

    /// What the bar's chip says while it is open.
    fn chip(&self) -> &'static str {
        "PROMPT"
    }

    /// What it is, as input monitoring names what a click lands on
    /// (`picker`, `map`): its own, never read from its chip's word.
    fn kind(&self) -> &'static str;

    /// How an event it takes came in, as input monitoring counts it: a
    /// finder's by default; the `:` line's and the pane's box's typed,
    /// the menu's its own.
    fn via(&self) -> ctm_core::operator::Via {
        ctm_core::operator::Via::Finder
    }

    /// Called when it goes, however it goes.
    fn closed(&mut self, _manager: &mut Manager<A>) {}

    /// The key of the host's list it chooses from
    /// ([`crate::ChooserSource::key`]): a chooser's only.
    fn chooses(&self) -> Option<String> {
        None
    }

    /// `tree` as it would be were it closed now, nothing it is part-way
    /// through kept (the map's browsing undone): what a save or another
    /// view reads, never the tree an overlay is changing.
    fn settle(&self, _tree: &mut crate::tree::Tree) {}

    /// Whether keys it does not want go on to what is under it (the
    /// away card, the leader's panel on a pane's tab): Ctrl+c then
    /// reaches the pane, rather than being read as Esc.
    fn passes_keys_on(&self) -> bool {
        false
    }

    /// Takes a left click at `at`, on the screen: by default a click
    /// anywhere closes it, as Esc would.
    fn click(&mut self, at: Position, manager: &mut Manager<A>) -> Flow {
        let _ = (at, manager);
        Flow::Close
    }

    /// Takes a turn of the wheel: by default as the arrow keys, which
    /// move every list's row on (one that reads them otherwise, a line's
    /// history, says nothing here).
    fn wheel(&mut self, down: bool, manager: &mut Manager<A>) -> Flow {
        let key = if down { Key::Down } else { Key::Up };
        self.key(Chord::plain(key), manager)
    }

    /// Whether it would draw differently now with no key (an answer it
    /// waited for came): the loop draws again.
    fn stale(&self) -> bool {
        false
    }

    /// The pane it previews, by number, when it shows one (the chooser's
    /// row on is a pane): ctm draws it just before the overlay draws,
    /// for the overlay to show (the manager's `shot`).
    fn preview_pane(&mut self) -> Option<u32> {
        None
    }

    /// Whether it is a which-key panel, which rises from the command line.
    fn rises(&self) -> bool {
        false
    }

    /// The node it previews as a tree, and where: the node and the panes
    /// under it laid out there, each pane drawn as it shows, before the
    /// overlay draws (the map's preview over the workspace's area).
    fn preview_tree(&self, _manager: &Manager<A>, _screen: &Screen) -> Option<(MapNode, Rect)> {
        None
    }

    /// Whether it holds every key, `$mod`'s way out included (the
    /// timer).
    fn locks(&self) -> bool {
        false
    }

    /// Called as time passes with no key: what to do now, if anything (a
    /// timer done).
    fn tick(&mut self, manager: &mut Manager<A>) -> Option<Flow> {
        let _ = manager;
        None
    }

    /// The pane it is drawn in, for a pane's command box: that pane's
    /// mode word is COMMAND while it is open.
    fn pane(&self) -> Option<crate::tree::PaneId> {
        None
    }
}

/// A line of text being typed: the picker's, the map's, the command
/// line's, a label's ([`ctm_core::line`]).
pub(crate) use ctm_core::line::LineEdit as Input;

/// A finder's query: the line typed, and what was typed into this finder
/// before, Ctrl+Up and Ctrl+Down stepping through it (kept with the
/// session, as the command line's history is). Read as its line.
#[derive(Debug, Clone, Default)]
pub(crate) struct Query {
    line: Input,
    recall: ctm_core::line::Recall,
    /// Whose history it is: `find:help`, `find:picker`.
    what: String,
}

impl Query {
    /// An empty query for the finder `what` names.
    pub(crate) fn new(what: &str) -> Self {
        Self {
            what: format!("find:{what}"),
            ..Self::default()
        }
    }

    /// Takes a key that edits the query, moves in it, or steps through
    /// its history. True when the line changed or the cursor moved.
    pub(crate) fn key<A: App>(&mut self, chord: Chord, manager: &Manager<A>) -> bool {
        if let Some(back) = ctm_core::line::Recall::key_of(chord) {
            let before = self.line.clone();
            let history = manager.history(&self.what);
            self.recall.step(&mut self.line, back, history);
            return self.line != before;
        }
        let took = self.line.key(chord);
        if took {
            self.recall.reset();
        }
        took
    }

    /// What is typed, kept last in this finder's history: a pick was made
    /// with it.
    pub(crate) fn remember<A: App>(&self, manager: &mut Manager<A>) {
        manager.remember(&self.what, self.line.text());
    }

    /// `name` picked, with what is typed: both counted, the one ranked
    /// higher next time ([`Self::boost`]), the other kept in the history.
    /// A row with no name (Help's marks) is no pick: nothing is counted.
    pub(crate) fn picked<A: App>(&self, manager: &mut Manager<A>, name: &str) {
        self.remember(manager);
        if !name.is_empty() {
            manager.picked(&self.what, name);
        }
    }

    /// Enter in a finder, on row `name` or on none: the one way every
    /// finder keeps what was typed (Ctrl+Up brings it back) and counts
    /// the pick.
    pub(crate) fn entered<A: App>(&self, manager: &mut Manager<A>, name: Option<&str>) {
        match name {
            Some(name) => self.picked(manager, name),
            None => self.remember(manager),
        }
    }

    /// How much a row called `name` is raised for being picked here
    /// before ([`fuzzy::boost_of`]).
    pub(crate) fn boost<'a, A: App>(&self, manager: &'a Manager<A>) -> impl Fn(&str) -> f64 + 'a {
        let book = manager.model().pick_use.get(&self.what);
        let now = ctm_core::usage::now_ms();
        move |name| {
            book.and_then(|book| book.0.get(name))
                .map_or(0.0, |usage| fuzzy::boost_of(usage.score_at(now)))
        }
    }

    /// The key its history and picks are kept under.
    pub(crate) fn what(&self) -> &str {
        &self.what
    }

    /// Empties it.
    pub(crate) fn clear(&mut self) {
        self.line.clear();
        self.recall.reset();
    }
}

impl std::ops::Deref for Query {
    type Target = Input;

    fn deref(&self) -> &Input {
        &self.line
    }
}

/// Which way a key moves the selection of a list, if it does: the
/// arrows, Ctrl+n and Ctrl+p, Ctrl+j and Ctrl+k (what moves while typing).
/// Tab never moves a row: it is a tab's, or a completion's.
pub(crate) fn step_of(chord: Chord) -> Option<isize> {
    match (chord.key, chord.ctrl) {
        (Key::Down, false) | (Key::Char('n' | 'j'), true) => Some(1),
        (Key::Up, false) | (Key::Char('p' | 'k'), true) => Some(-1),
        _ => None,
    }
}

/// What a key moves in a list that takes text: the arrows, Ctrl+n Ctrl+p,
/// Ctrl+j Ctrl+k, Page Down and Page Up, and Tab for tabs.
pub(crate) fn typing_nav(chord: Chord) -> Option<Nav> {
    NavKeys::default().read(chord, true)
}

/// A movement a list's key asks for: ctm's navigation, the same in every
/// overlay as in every pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Nav {
    /// Rows down (up when negative).
    Step(isize),
    /// The first row.
    First,
    /// The last row.
    Last,
    /// Half a page down (up when negative).
    Half(isize),
    /// A page down (up when negative).
    Page(isize),
    /// The next tab (the one before when negative).
    Tab(isize),
}

impl Nav {
    /// Where the selection `on` of `len` rows, `page` of them shown,
    /// goes; none for a tab's movement.
    pub(crate) fn moved(self, on: usize, len: usize, page: usize) -> Option<usize> {
        let page = page.max(1);
        let by = |rows: isize| moved(on, rows, len);
        let signed = |n: usize| isize::try_from(n).unwrap_or(isize::MAX);
        Some(match self {
            Self::Step(rows) => by(rows),
            Self::First => 0,
            Self::Last => len.saturating_sub(1),
            Self::Half(sign) => by(sign * signed(page / 2).max(1)),
            Self::Page(sign) => by(sign * signed(page)),
            Self::Tab(_) => return None,
        })
    }
}

/// The navigation of a list in an overlay, as a pane's: `j` `k` and the
/// arrows, `gg` `G` and Home End, Ctrl+d Ctrl+u, Ctrl+f Ctrl+b and Page
/// Down and Page Up; `gt` `gT` and Tab Shift+Tab for tabs. While text is typed,
/// only what typing leaves free: the arrows, Ctrl+n Ctrl+p, Ctrl+j
/// Ctrl+k, Page Down and Page Up, and Tab for tabs. Keeps a pending `g`.
#[derive(Debug, Default)]
pub(crate) struct NavKeys {
    g: bool,
}

impl NavKeys {
    /// What `chord` moves, in a list that takes text (`typing`) or not;
    /// none when it is not a movement (and then it is the list's).
    pub(crate) fn read(&mut self, chord: Chord, typing: bool) -> Option<Nav> {
        // Shift with a letter is the capital (`G`, `gT`).
        let chord = match chord.key {
            Key::Char(c) if chord.shift && c.is_ascii_lowercase() => Chord {
                key: Key::Char(c.to_ascii_uppercase()),
                ..chord
            },
            _ => chord,
        };
        let plain = !chord.ctrl && !chord.alt;
        if std::mem::take(&mut self.g) && plain {
            return match chord.key {
                Key::Char('g') => Some(Nav::First),
                Key::Char('t') => Some(Nav::Tab(1)),
                Key::Char('T') => Some(Nav::Tab(-1)),
                _ => None,
            };
        }
        if let Some(rows) = step_of(chord) {
            return Some(Nav::Step(rows));
        }
        match (chord.key, chord.ctrl, chord.shift) {
            (Key::Tab, false, false) => return Some(Nav::Tab(1)),
            (Key::Tab, false, true) => return Some(Nav::Tab(-1)),
            (Key::PageDown, ..) => return Some(Nav::Page(1)),
            (Key::PageUp, ..) => return Some(Nav::Page(-1)),
            _ => {}
        }
        if typing {
            return None;
        }
        match (chord.key, chord.ctrl) {
            (Key::Char('j'), false) => Some(Nav::Step(1)),
            (Key::Char('k'), false) => Some(Nav::Step(-1)),
            (Key::Char('g'), false) => {
                self.g = true;
                None
            }
            (Key::Char('G'), false) | (Key::End, _) => Some(Nav::Last),
            (Key::Home, _) => Some(Nav::First),
            (Key::Char('d'), true) => Some(Nav::Half(1)),
            (Key::Char('u'), true) => Some(Nav::Half(-1)),
            (Key::Char('f'), true) => Some(Nav::Page(1)),
            (Key::Char('b'), true) => Some(Nav::Page(-1)),
            _ => None,
        }
    }
}

/// `on` moved by `step` within a list of `len` rows.
pub(crate) fn moved(on: usize, step: isize, len: usize) -> usize {
    on.saturating_add_signed(step).min(len.saturating_sub(1))
}

/// Keys that share their modifiers, written once: `Alt+Shift+j`,
/// `Alt+Shift+k` read as `Alt+Shift+j k`.
pub(crate) fn keys_joined(keys: &[String]) -> String {
    let mut out = String::new();
    for key in keys {
        if out.is_empty() {
            out.push_str(key);
        } else {
            out.push(' ');
            out.push_str(key.rsplit('+').next().unwrap_or(key));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> Chord {
        match text.parse::<Chord>() {
            Ok(chord) => chord,
            Err(err) => panic!("{text}: {err:?}"),
        }
    }

    fn read(keys: &[&str], typing: bool) -> Option<Nav> {
        let mut nav = NavKeys::default();
        let mut last = None;
        for key in keys {
            last = nav.read(chord(key), typing);
        }
        last
    }

    #[test]
    fn an_overlay_s_list_moves_as_a_pane_does() {
        assert_eq!(read(&["j"], false), Some(Nav::Step(1)));
        assert_eq!(read(&["Down"], false), Some(Nav::Step(1)));
        assert_eq!(read(&["k"], false), Some(Nav::Step(-1)));
        assert_eq!(read(&["g", "g"], false), Some(Nav::First));
        assert_eq!(read(&["Home"], false), Some(Nav::First));
        assert_eq!(read(&["G"], false), Some(Nav::Last));
        assert_eq!(read(&["End"], false), Some(Nav::Last));
        assert_eq!(read(&["Ctrl+d"], false), Some(Nav::Half(1)));
        assert_eq!(read(&["Ctrl+b"], false), Some(Nav::Page(-1)));
        assert_eq!(read(&["PageDown"], false), Some(Nav::Page(1)));
        assert_eq!(read(&["g", "t"], false), Some(Nav::Tab(1)));
        assert_eq!(read(&["Tab"], false), Some(Nav::Tab(1)));
        assert_eq!(read(&["Shift+Tab"], false), Some(Nav::Tab(-1)));
    }

    #[test]
    fn while_typing_only_what_typing_leaves_free_moves_and_tab_never_steps() {
        assert_eq!(read(&["j"], true), None, "j is typed");
        assert_eq!(read(&["Home"], true), None, "Home is the text's");
        assert_eq!(read(&["Down"], true), Some(Nav::Step(1)));
        assert_eq!(read(&["Ctrl+n"], true), Some(Nav::Step(1)));
        assert_eq!(read(&["Ctrl+k"], true), Some(Nav::Step(-1)));
        assert_eq!(read(&["PageUp"], true), Some(Nav::Page(-1)));
        assert_eq!(step_of(chord("Tab")), None, "Tab is a tab's");
        assert_eq!(Nav::Tab(1).moved(3, 10, 5), None);
        assert_eq!(Nav::Half(1).moved(3, 10, 6), Some(6));
    }
}
