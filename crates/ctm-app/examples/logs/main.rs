//! A log viewer, a small app on ctm-app: a live tail of a service's log
//! (generated), filtered by level; a timeline of its errors and warnings
//! by the hour; the counts by level. Its session is kept.
//!
//! In the tail: `j` / `k` and `g` / `G` move, `e` `w` `i` `d` show or hide
//! errors, warnings, info, debug, `f` follows the end. In the timeline:
//! `Tab` card to card, `+` / `-` zoom. `$mod+h j k l` between panes. `:q`
//! quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "../support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ctm::{Act, Component, Keymaps, Outcome, PaneCtx, PaneView, Theme};
use ctm_widgets::list::{ListModel, ListView};
use ctm_widgets::timeline::{Entry, Source, Timeline, TimelineView};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;
use support::{Demo, Registry};

/// The levels, the most urgent first.
const LEVELS: [&str; 4] = ["ERROR", "WARN", "INFO", "DEBUG"];

/// What the service says, by level.
const SAYS: [&[&str]; 4] = [
    &[
        "payment refused by the gateway",
        "database connection lost",
        "timeout calling the ledger",
    ],
    &[
        "retrying the ledger",
        "slow query: 2.4 s",
        "cache nearly full",
    ],
    &[
        "order placed",
        "user signed in",
        "report written",
        "invoice sent",
    ],
    &["cache hit", "query planned", "token refreshed"],
];

/// Where it comes from.
const SOURCES: [&str; 4] = ["api", "worker", "ledger", "auth"];

/// One line of the log.
#[derive(Clone)]
struct Line {
    at: i64,
    level: usize,
    source: &'static str,
    said: &'static str,
}

/// The log, made as time passes: six hours of it at first, then a line
/// every few tenths of a second, the same each run (a seeded generator).
struct Log {
    lines: Vec<Line>,
    seed: u64,
    next: Instant,
}

impl Log {
    fn new() -> Self {
        let now = unix_now();
        let mut log = Self {
            lines: Vec::new(),
            seed: 7,
            next: Instant::now(),
        };
        // Six hours, a line about every 40 seconds, bursts of errors on
        // the hour's half.
        for step in 0..540_i64 {
            let at = now - 6 * 3600 + step * 40;
            let burst = (at / 60) % 60 > 28 && (at / 60) % 60 < 33;
            log.push(at, burst);
        }
        log
    }

    fn roll(&mut self, below: u64) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.seed >> 33) % below.max(1)
    }

    fn push(&mut self, at: i64, burst: bool) {
        let level = if burst && self.roll(3) == 0 {
            0
        } else {
            match self.roll(20) {
                0 => 0,
                1..=3 => 1,
                4..=13 => 2,
                _ => 3,
            }
        };
        let says = SAYS[level];
        let said = says[usize::try_from(self.roll(says.len() as u64)).unwrap_or(0)];
        let source = SOURCES[usize::try_from(self.roll(SOURCES.len() as u64)).unwrap_or(0)];
        self.lines.push(Line {
            at,
            level,
            source,
            said,
        });
    }

    /// The lines due since it was last looked at.
    fn catch_up(&mut self) {
        let now = Instant::now();
        while self.next <= now {
            let burst = self.roll(10) == 0;
            self.push(unix_now(), burst);
            let wait = Duration::from_millis(300 + self.roll(900));
            self.next += wait;
        }
    }
}

thread_local! {
    /// The one log every pane reads.
    static LOG: RefCell<Log> = RefCell::new(Log::new());
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(0))
}

/// `at` as `HH:MM:SS`, in UTC.
fn clock(at: i64) -> String {
    let of_day = at.rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        of_day / 3600,
        (of_day % 3600) / 60,
        of_day % 60
    )
}

/// The tail: the lines of the levels shown, the newest last.
struct Tail {
    list: ListModel,
    shown: [bool; 4],
    follow: bool,
    seen: usize,
}

impl Tail {
    fn new() -> Self {
        Self {
            list: ListModel::new(
                ["time", "level", "source", "message"]
                    .map(str::to_owned)
                    .to_vec(),
            ),
            shown: [true, true, true, false],
            follow: true,
            seen: usize::MAX,
        }
    }

    /// The rows again, from the log, as the levels shown say.
    fn refill(&mut self, lines: &[Line]) {
        let rows = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| self.shown[line.level])
            .map(|(at, line)| {
                (
                    at.to_string(),
                    vec![
                        clock(line.at),
                        LEVELS[line.level].to_owned(),
                        line.source.to_owned(),
                        line.said.to_owned(),
                    ],
                )
            })
            .collect();
        self.list.set_rows(rows);
        if self.follow {
            self.list.to_end(false);
        }
    }
}

impl Component for Tail {
    fn title(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed("tail")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        LOG.with(|log| {
            let mut log = log.borrow_mut();
            log.catch_up();
            if log.lines.len() != self.seen {
                self.seen = log.lines.len();
                self.refill(&log.lines);
            }
        });
        self.list
            .keep_in_sight(usize::from(area.height.saturating_sub(1)));
        ListView::new(&self.list, &Theme::default())
            .focused(pane.focused)
            .render(area, buf);
    }

    fn keymaps(&self) -> Keymaps {
        use ctm::{Bind, ModeMap};
        Keymaps {
            component: "tail".to_owned(),
            modes: vec![ModeMap::new("normal", "NORMAL").binds([
                Bind::motion("j", "down", "the line below"),
                Bind::motion("k", "up", "the line above"),
                Bind::motion("g", "first", "the first line"),
                Bind::motion("G", "last", "the last line"),
                Bind::act("e", "level-0", "errors shown, or not"),
                Bind::act("w", "level-1", "warnings shown, or not"),
                Bind::act("i", "level-2", "info shown, or not"),
                Bind::act("d", "level-3", "debug shown, or not"),
                Bind::act("f", "follow", "follow the end, or not"),
            ])],
        }
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        match act.action.as_str() {
            "down" => self.list.step(1),
            "up" => {
                self.follow = false;
                self.list.step(-1);
            }
            "first" => {
                self.follow = false;
                self.list.to_end(true);
            }
            "last" => self.list.to_end(false),
            "follow" => {
                self.follow = !self.follow;
                pane.say(if self.follow {
                    "following"
                } else {
                    "not following"
                });
            }
            level => {
                let Some(at) = level
                    .strip_prefix("level-")
                    .and_then(|at| at.parse::<usize>().ok())
                else {
                    return Outcome::Ignored;
                };
                self.shown[at] = !self.shown[at];
                pane.say(format!(
                    "{} {}",
                    LEVELS[at],
                    if self.shown[at] { "shown" } else { "hidden" }
                ));
                self.seen = usize::MAX;
            }
        }
        Outcome::Handled
    }

    fn animating(&self) -> bool {
        true
    }

    fn status(&self) -> Option<String> {
        let shown: Vec<&str> = LEVELS
            .iter()
            .zip(self.shown)
            .filter(|(_, shown)| *shown)
            .map(|(level, _)| *level)
            .collect();
        Some(format!(
            "{} · {}",
            shown.join(" "),
            if self.follow { "following" } else { "held" }
        ))
    }
}

/// The errors and warnings on a timeline, a lane each, by the hour.
struct Bursts {
    timeline: Timeline,
    seen: usize,
}

impl Component for Bursts {
    fn title(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed("bursts")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        LOG.with(|log| {
            let log = log.borrow();
            if log.lines.len() == self.seen {
                return;
            }
            self.seen = log.lines.len();
            let fresh = self.timeline.sources().is_empty();
            let lane = |level: usize, name: &str| Source {
                name: name.to_owned(),
                columns: vec!["message".to_owned()],
                entries: log
                    .lines
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| line.level == level)
                    .map(|(at, line)| {
                        Entry::at(at.to_string(), line.at, vec![line.said.to_owned()])
                    })
                    .collect(),
            };
            self.timeline
                .set_sources(vec![lane(0, "errors"), lane(1, "warnings")]);
            if fresh {
                self.timeline.zoom(true);
                if let Some(first) = log.lines.first() {
                    self.timeline.go_to(first.at);
                }
            }
        });
        TimelineView::new(&self.timeline, &Theme::default())
            .focused(pane.focused)
            .render(area, buf);
    }

    fn keymaps(&self) -> Keymaps {
        use ctm::{Bind, ModeMap};
        Keymaps {
            component: "bursts".to_owned(),
            modes: vec![ModeMap::new("normal", "NORMAL").binds([
                Bind::act("Tab", "next", "the next card"),
                Bind::act("Shift+Tab", "previous", "the card before"),
                Bind::act("j", "later", "later"),
                Bind::act("k", "earlier", "earlier"),
                Bind::act("+", "finer", "a finer step"),
                Bind::act("-", "coarser", "a coarser step"),
            ])],
        }
    }

    fn act(&mut self, act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome {
        match act.action.as_str() {
            "next" => {
                self.timeline.next_card(true);
            }
            "previous" => {
                self.timeline.next_card(false);
            }
            "later" => self.timeline.scroll(1),
            "earlier" => self.timeline.scroll(-1),
            "finer" => {
                self.timeline.zoom(true);
            }
            "coarser" => {
                self.timeline.zoom(false);
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn animating(&self) -> bool {
        true
    }
}

/// The lines by level, so far.
struct Counts;

impl Component for Counts {
    fn title(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Borrowed("counts")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _pane: &PaneView<'_>) {
        let counts = LOG.with(|log| {
            let log = log.borrow();
            let mut counts = [0usize; 4];
            for line in &log.lines {
                counts[line.level] += 1;
            }
            counts
        });
        for (y, (level, count)) in (area.y..area.bottom()).zip(LEVELS.iter().zip(counts)) {
            buf.set_stringn(
                area.x + 1,
                y,
                format!("{level:<6} {count:>6}"),
                usize::from(area.width.saturating_sub(1)),
                ratatui::style::Style::default(),
            );
        }
    }

    fn animating(&self) -> bool {
        true
    }
}

fn main() {
    let registry = Registry::new(vec![
        ("tail", "tail", |_| Box::new(Tail::new())),
        ("bursts", "bursts", |_| {
            Box::new(Bursts {
                timeline: Timeline::new(),
                seen: usize::MAX,
            })
        }),
        ("counts", "counts", |_| Box::new(Counts)),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "logs: e w i d levels · f follow · Tab cards in bursts · Alt+h j k l panes · :q quits",
    );
    if !demo.with_session("ctm-example-logs.json") {
        demo.command("open tail");
        demo.command("open bursts");
        demo.command("split v");
        demo.command("open counts");
        demo.command("focus left");
    }
    demo.run();
}
