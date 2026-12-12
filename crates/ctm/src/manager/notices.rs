//! Notices: what a person is told without having to look, from
//! anywhere. A notice is posted by `notify` (the command line, a script,
//! `imux notify` from any program, the kernel), by a program's own escape
//! (OSC 9, OSC 777), or by a long command ending. Each is kept, the
//! newest last; the bar counts those not seen (`⚑3`), in the colour of
//! the most urgent, for every client; a click there or `notices` lists
//! them, and Enter goes to one's pane. A warning or an error weighs its
//! pane on the tree as a failure does, until it is seen: its pane
//! focused, `Shift+c` there, or `notices clear`.
//!
//! The host takes each one posted ([`Manager::take_posted`]) to publish
//! it, and to tell the desktop when no one is looking.

use super::Manager;
use crate::app::App;
use crate::command::{Level, NoticesArg};
use crate::component::{Choice, ChooserSource, Outcome};
use crate::tree::PaneId;
use ctm_core::usage::now_ms;

/// The notices kept, and the most posted waiting for the host; the
/// oldest go first.
const KEPT: usize = 200;

/// The longest text a notice keeps, in bytes; past it, cut with `…`.
const TEXT_MOST: usize = 4096;

/// The longest title a notice keeps, in characters; past it, cut.
const TITLE_MOST: usize = 256;

/// `text` cut to `most` bytes at a character's end, `…` after when cut.
fn cut(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_owned();
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// One notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Its number, counted from 1 in the session.
    pub id: u64,
    /// How much it asks for attention.
    pub level: Level,
    /// Its title, when it has one (OSC 777's, `imux notify --title`).
    pub title: Option<String>,
    /// What it says.
    pub text: String,
    /// The pane it is about.
    pub pane: Option<PaneId>,
    /// Who posted it: `command`, `osc`, `shell` (a long command), `cli`,
    /// a service's name.
    pub from: String,
    /// When, in milliseconds since 1970.
    pub at_ms: u64,
    /// Whether it was seen.
    pub seen: bool,
}

impl Notice {
    /// Its weight on the tree, while not seen: a warning one, an error
    /// the whole of a failure's scale.
    #[must_use]
    pub const fn weight(&self) -> u64 {
        match self.level {
            Level::Info => 0,
            Level::Warn => 1,
            Level::Error => super::FULL,
        }
    }

    /// Its title and text as one line.
    #[must_use]
    pub fn line(&self) -> String {
        match &self.title {
            Some(title) if !title.is_empty() => format!("{title}: {}", self.text),
            _ => self.text.clone(),
        }
    }
}

impl<A: App> Manager<A> {
    /// Posts a notice: kept, counted on the bar, handed to the host.
    /// Gives its number.
    pub fn notify(
        &mut self,
        level: Level,
        title: Option<String>,
        text: &str,
        pane: Option<PaneId>,
        from: &str,
    ) -> u64 {
        self.notice_id += 1;
        // One line however it was told: a line's end or a tab is a space
        // (drawn, a control would vanish and glue the words).
        // Cut to its most: a program's or a caller's megabytes are never
        // kept, a notice at a time (the line made of a bounded piece
        // only, so a huge one costs no more than a long one).
        let one_line = |text: &str, most: usize| {
            let line = cut(text, most * 4)
                .split(|c: char| c.is_control())
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            cut(&line, most)
        };
        let notice = Notice {
            id: self.notice_id,
            level,
            title: title
                .map(|title| {
                    let line = one_line(&title, TITLE_MOST * 4);
                    match line.char_indices().nth(TITLE_MOST) {
                        Some((end, _)) => format!("{}…", &line[..end]),
                        None => line,
                    }
                })
                .filter(|title| !title.is_empty()),
            text: one_line(text, TEXT_MOST),
            // The pane itself, told on a place showing it: the notice
            // stays its when that place closes.
            pane: pane.map(|pane| self.panes.pane_of(pane)),
            from: from.to_owned(),
            at_ms: now_ms(),
            // Told to someone looking at it: seen as it comes. No one
            // there (away), it waits, and the desktop is told.
            seen: pane.is_some_and(|pane| self.looked_at(pane)),
        };
        // Both bounded, each notice's cost the same however many came:
        // the host not taking them (a turn's flood) loses the oldest.
        if self.notices.len() >= KEPT {
            self.notices.pop_front();
        }
        if self.posted.len() >= KEPT {
            self.posted.pop_front();
        }
        self.posted.push_back(notice.clone());
        self.notices.push_back(notice);
        self.notice_id
    }

    /// The notices kept, the oldest first.
    #[must_use]
    pub const fn notices(&self) -> &std::collections::VecDeque<Notice> {
        &self.notices
    }

    /// The notices posted since the host last took them.
    pub fn take_posted(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.posted).into()
    }

    /// The notices not seen: how many, and the most urgent's level.
    #[must_use]
    pub fn unseen_notices(&self) -> (usize, Option<Level>) {
        let unseen = self.notices.iter().filter(|notice| !notice.seen);
        let count = unseen.clone().count();
        (count, unseen.map(|notice| notice.level).max())
    }

    /// Pane `id`'s weight of notices not seen.
    #[must_use]
    pub fn pane_notices(&self, id: PaneId) -> u64 {
        self.notices
            .iter()
            .filter(|notice| !notice.seen && self.notice_on(notice, id))
            .map(Notice::weight)
            .sum()
    }

    /// Whether `notice` is about pane `id`: about the pane it shows,
    /// told by its own id or by any place showing it (a notice is the
    /// pane's, never one place's).
    fn notice_on(&self, notice: &Notice, id: PaneId) -> bool {
        notice
            .pane
            .is_some_and(|pane| self.panes.pane_of(pane) == self.panes.pane_of(id))
    }

    /// Pane `id`'s notices seen (by its own id or a place's).
    pub(crate) fn see_notices(&mut self, id: PaneId) {
        let panes = &self.panes;
        let id = panes.pane_of(id);
        for notice in &mut self.notices {
            if notice.pane.is_some_and(|pane| panes.pane_of(pane) == id) {
                notice.seen = true;
            }
        }
    }

    /// Pane `id`'s progress, as its program says.
    #[must_use]
    pub fn pane_progress(&self, id: PaneId) -> Option<crate::component::Progress> {
        self.panes.get(&id)?.instance.progress()
    }

    /// How long pane `id`'s command has run.
    #[must_use]
    pub fn pane_running(&self, id: PaneId) -> Option<std::time::Duration> {
        self.panes.get(&id)?.instance.running()
    }

    /// Workspace `n`'s progress: its least advanced pane's, an error's
    /// before any.
    #[must_use]
    pub fn workspace_progress(&self, n: u16) -> Option<crate::component::Progress> {
        use crate::component::Progress;
        let all: Vec<Progress> = self
            .shown_on(Some(n))
            .into_iter()
            .filter_map(|id| self.pane_progress(id))
            .collect();
        let rank = |p: &Progress| match p {
            Progress::Error(_) => (0, 0),
            Progress::Paused(p) => (1, *p),
            Progress::Percent(p) => (2, *p),
            Progress::Busy => (3, 0),
        };
        all.into_iter().min_by_key(rank)
    }

    /// Whether a running command's time on a title has moved on a second
    /// since the last draw: the screen is drawn again for it.
    pub(crate) fn running_due(&self) -> bool {
        let second = now_ms() / 1000;
        second != self.running_drawn.get()
            && self
                .panes
                .values()
                .any(|pane| pane.instance.running().is_some_and(|d| d.as_secs() >= 2))
    }

    /// `notify`, `notices …`.
    pub(crate) fn notices_command(
        &mut self,
        arg: Option<NoticesArg>,
        notify: Option<(Level, &str)>,
    ) {
        if let Some((level, text)) = notify {
            let pane = self.tree.focused();
            self.notify(level, None, text, pane, "command");
            self.message = Some(format!("{}: {text}", level.name()));
            return;
        }
        match arg {
            Some(NoticesArg::List) | None => {
                if self.notices.is_empty() {
                    self.message = Some("no notices · notify TEXT posts one".to_owned());
                    return;
                }
                let rows = self
                    .notices
                    .iter()
                    .rev()
                    .map(|notice| self.notice_row(notice))
                    .collect();
                self.choose(Box::new(NoticeList { rows }));
            }
            Some(NoticesArg::Clear) => {
                let count = self.notices.iter().filter(|notice| !notice.seen).count();
                for notice in &mut self.notices {
                    notice.seen = true;
                }
                self.message = Some(format!(
                    "{count} notice{} seen",
                    if count == 1 { "" } else { "s" }
                ));
            }
            Some(NoticesArg::Go(n)) => {
                let Some(notice) = self.notices.iter().find(|notice| notice.id == n) else {
                    self.fail(format!("no notice {n}"));
                    return;
                };
                let (pane, line) = (notice.pane, notice.line());
                // Seen once its pane is reached (brought into this view if
                // it is not here), or when it has none to reach.
                let reached = if let Some(pane) = pane.filter(|pane| self.panes.contains_key(pane))
                {
                    let went = self.bring_into_view(pane);
                    let reached = went.is_ok();
                    match went {
                        Ok(()) => self.message = Some(line),
                        Err(why) => self.fail(why),
                    }
                    reached
                } else {
                    self.message = Some(format!("{line} (its pane is gone)"));
                    true
                };
                if reached
                    && let Some(notice) = self.notices.iter_mut().find(|notice| notice.id == n)
                {
                    notice.seen = true;
                }
            }
        }
    }

    /// A notice as the list shows it.
    fn notice_row(&self, notice: &Notice) -> Choice {
        let mark = match notice.level {
            Level::Info => "·",
            Level::Warn => "!",
            Level::Error => "✗",
        };
        let ago = now_ms().saturating_sub(notice.at_ms) / 1000;
        let ago = match ago {
            0..60 => format!("{ago}s"),
            60..3600 => format!("{}m", ago / 60),
            _ => format!("{}h", ago / 3600),
        };
        let pane = notice.pane.map_or_else(String::new, |pane| {
            format!(" · {}", self.pane_caption(pane))
        });
        Choice {
            id: notice.id.to_string(),
            label: format!(
                "{mark} {}{}",
                notice.line(),
                if notice.seen { "" } else { "  •" }
            ),
            note: format!("{ago} ago · {}{pane}", notice.from),
            ticked: false,
            tone: crate::component::Tone::Plain,
            chip: String::new(),
        }
    }
}

/// The notices, as a chooser lists them: Enter goes to one.
struct NoticeList {
    rows: Vec<Choice>,
}

impl<A: App> ChooserSource<A> for NoticeList {
    fn title(&self) -> String {
        "Notices".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<Choice> {
        // Found as every list finds, by what each row shows: the one
        // fuzzy matcher, smart case, its letters the ones coloured.
        crate::chrome::fuzzy::filter(text.trim(), self.rows.clone(), |row| &row.label)
            .into_iter()
            .map(|(row, _)| row)
            .collect()
    }

    fn total(&mut self) -> Option<usize> {
        Some(self.rows.len())
    }

    fn pick(&mut self, ids: Vec<String>) -> Outcome<A> {
        ids.first()
            .and_then(|id| id.parse().ok())
            .map_or(Outcome::Handled, |n| {
                Outcome::Run(crate::command::Command::Notices(NoticesArg::Go(n)))
            })
    }
}
