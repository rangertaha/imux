//! A task panel: work running in the background, its progress, a way to
//! cancel it, and a count for the bar (as yazi's task manager shows).
//!
//! [`Tasks`] is the list, shared (`Clone`, `Send`): any thread starts a
//! task and gets a [`TaskHandle`], with which the work reports how far
//! it has come, finishes or fails, and asks whether it was cancelled.
//! [`TasksView`] draws each task a line: its mark (running, done, failed,
//! cancelled) and its [`ProgressBar`]. [`TasksWidget`] is a pane part:
//! `j` / `k`, `x` cancels, `c` clears the finished; its bar word is the
//! count running (`⟳ 2`).
//!
//! ```
//! use std::time::Instant;
//! use imux_widgets::tasks::{State, Tasks};
//!
//! let tasks = Tasks::default();
//! let export = tasks.start("Exporting", Some(10), Instant::now());
//! export.set(4, Instant::now());
//! assert_eq!(tasks.running(), 1);
//! tasks.cancel(export.id());
//! assert!(export.cancelled(), "the work sees it, and stops");
//! export.stopped();
//! assert_eq!(tasks.list()[0].state, State::Cancelled);
//! ```

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::widgets::Widget;

use crate::progress::{Progress, ProgressBar};

/// Where a task is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Working.
    Running,
    /// Finished.
    Done,
    /// Failed: why.
    Failed(String),
    /// Cancelled, and stopped.
    Cancelled,
}

/// A task as the panel shows it.
#[derive(Debug, Clone)]
pub struct Task {
    /// Its id.
    pub id: u64,
    /// Its progress (its label the task's).
    pub progress: Progress,
    /// Where it is.
    pub state: State,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug, Default)]
struct List {
    tasks: Vec<Task>,
    next: u64,
}

/// The tasks, shared by whoever starts them and the panel.
#[derive(Debug, Clone, Default)]
pub struct Tasks {
    list: Arc<Mutex<List>>,
}

impl Tasks {
    fn with<T>(&self, f: impl FnOnce(&mut List) -> T) -> T {
        f(&mut self.list.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Starts a task `label`, of `total` steps (none: not known), at
    /// `now`: its handle, for the work.
    #[must_use]
    pub fn start(&self, label: &str, total: Option<u64>, now: Instant) -> TaskHandle {
        let cancel = Arc::new(AtomicBool::new(false));
        let id = self.with(|list| {
            list.next += 1;
            list.tasks.push(Task {
                id: list.next,
                progress: Progress::new(label, total, now),
                state: State::Running,
                cancel: Arc::clone(&cancel),
            });
            list.next
        });
        TaskHandle {
            tasks: self.clone(),
            id,
            cancel,
        }
    }

    /// The tasks, the oldest first.
    #[must_use]
    pub fn list(&self) -> Vec<Task> {
        self.with(|list| list.tasks.clone())
    }

    /// How many are running.
    #[must_use]
    pub fn running(&self) -> usize {
        self.with(|list| {
            list.tasks
                .iter()
                .filter(|task| task.state == State::Running)
                .count()
        })
    }

    /// Asks task `id` to stop: its work sees it ([`TaskHandle::cancelled`])
    /// and says when it has ([`TaskHandle::stopped`]).
    pub fn cancel(&self, id: u64) {
        self.with(|list| {
            if let Some(task) = list.tasks.iter().find(|task| task.id == id) {
                task.cancel.store(true, Ordering::Relaxed);
            }
        });
    }

    /// Takes off the tasks no longer running.
    pub fn clear_finished(&self) {
        self.with(|list| list.tasks.retain(|task| task.state == State::Running));
    }

    fn update(&self, id: u64, f: impl FnOnce(&mut Task)) {
        self.with(|list| {
            if let Some(task) = list.tasks.iter_mut().find(|task| task.id == id) {
                f(task);
            }
        });
    }
}

/// A task's handle, for its work: how far it has come, how it ended,
/// whether it was cancelled.
#[derive(Debug, Clone)]
pub struct TaskHandle {
    tasks: Tasks,
    id: u64,
    cancel: Arc<AtomicBool>,
}

impl TaskHandle {
    /// Its id.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// `done` steps done, at `now`.
    pub fn set(&self, done: u64, now: Instant) {
        self.tasks
            .update(self.id, |task| task.progress.set(done, now));
    }

    /// Whether it was asked to stop.
    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// It finished.
    pub fn done(&self) {
        self.tasks.update(self.id, |task| task.state = State::Done);
    }

    /// It failed: `why`.
    pub fn fail(&self, why: &str) {
        self.tasks
            .update(self.id, |task| task.state = State::Failed(why.to_owned()));
    }

    /// It stopped, as it was asked.
    pub fn stopped(&self) {
        self.tasks
            .update(self.id, |task| task.state = State::Cancelled);
    }
}

/// Draws the tasks, a line each: its mark and its progress bar, or how
/// it ended.
pub struct TasksView<'a> {
    tasks: &'a [Task],
    cursor: usize,
    theme: &'a Theme,
    now: Instant,
    focused: bool,
}

impl<'a> TasksView<'a> {
    /// `tasks` at `now`, the cursor on `cursor`, in `theme`.
    #[must_use]
    pub const fn new(tasks: &'a [Task], cursor: usize, theme: &'a Theme, now: Instant) -> Self {
        Self {
            tasks,
            cursor,
            theme,
            now,
            focused: false,
        }
    }

    /// Focused: the cursor's mark reversed.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

impl Widget for TasksView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width < 4 || area.height == 0 {
            return;
        }
        if self.tasks.is_empty() {
            buf.set_stringn(
                area.x,
                area.y,
                "no tasks",
                usize::from(area.width),
                self.theme.dim(),
            );
            return;
        }
        let ascii = self.theme.glyphs.cursor.is_ascii();
        // From the first task that keeps the cursor's in sight.
        let top = (self.cursor + 1).saturating_sub(usize::from(area.height));
        let shown = self.tasks.iter().enumerate().skip(top);
        for (y, (at, task)) in (area.y..area.bottom()).zip(shown) {
            let (mark, colour) = match (&task.state, ascii) {
                (State::Running, false) => ("⟳", self.theme.focused),
                (State::Running, true) => ("~", self.theme.focused),
                (State::Done, false) => ("✓", self.theme.ok),
                (State::Done, true) => ("+", self.theme.ok),
                (State::Failed(_), false) => ("✗", self.theme.danger),
                (State::Failed(_), true) => ("x", self.theme.danger),
                (State::Cancelled, false) => ("⊘", self.theme.muted),
                (State::Cancelled, true) => ("-", self.theme.muted),
            };
            let mut style = Theme::coloured(colour);
            if self.focused && at == self.cursor {
                style = style.add_modifier(Modifier::REVERSED);
            }
            buf.set_stringn(area.x, y, mark, 1, style);
            let rest = Rect::new(area.x + 2, y, area.width - 2, 1);
            match &task.state {
                State::Running => {
                    ProgressBar::new(&task.progress, self.theme, self.now).render(rest, buf);
                }
                ended => {
                    let said = match ended {
                        State::Failed(why) => format!("{}: failed: {why}", task.progress.label()),
                        State::Cancelled => format!("{}: cancelled", task.progress.label()),
                        _ => format!("{}: done", task.progress.label()),
                    };
                    buf.set_stringn(rest.x, y, said, usize::from(rest.width), self.theme.dim());
                }
            }
        }
    }
}

/// A task panel as a part of a pane, with its keys.
pub struct TasksWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    tasks: Tasks,
    cursor: usize,
    theme: Theme,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
    /// The rows last drawn: what half a page and a page move.
    page: usize,
}

impl<A: i3tui_tiles::App> TasksWidget<A> {
    /// A panel of `tasks`, in `theme`.
    #[must_use]
    pub fn new(tasks: Tasks, theme: Theme) -> Self {
        Self {
            tasks,
            cursor: 0,
            theme,
            actions: std::rc::Rc::new(Self::actions()),
            page: 1,
        }
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("tasks")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(i3tui_tiles::keymap::row_navigation(), Self::acted)
            .bind_all(
                [
                    Bind::act("x", "cancel", "cancel the task"),
                    Bind::act("c", "clear", "clear the finished tasks"),
                ],
                Self::acted,
            )
    }

    fn acted(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let tasks = self.tasks.list();
        let end = tasks.len().saturating_sub(1);
        if let Some(moved) = i3tui_tiles::keymap::Move::of(&act.action, act.count, self.page) {
            self.cursor = match moved {
                i3tui_tiles::keymap::Move::By(by) => self.cursor.saturating_add_signed(by).min(end),
                i3tui_tiles::keymap::Move::First => 0,
                i3tui_tiles::keymap::Move::Last => end,
                i3tui_tiles::keymap::Move::Row(n) => n.min(end),
            };
            return i3tui_tiles::Outcome::Handled;
        }
        if act.action == "cancel" {
            match tasks.get(self.cursor) {
                Some(task) if task.state == State::Running => {
                    self.tasks.cancel(task.id);
                    pane.say(format!("cancelling {}", task.progress.label()));
                }
                _ => pane.say("no task running here"),
            }
        } else {
            self.tasks.clear_finished();
            self.cursor = 0;
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for TasksWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        self.page = usize::from(area.height);
        let list = self.tasks.list();
        self.cursor = self.cursor.min(list.len().saturating_sub(1));
        TasksView::new(&list, self.cursor, &self.theme, Instant::now())
            .focused(view.focused)
            .render(area, buf);
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn animating(&self) -> bool {
        self.tasks.running() > 0
    }

    /// The count running, for the bar: `⟳ 2`.
    fn bar_word(&self) -> Option<String> {
        let running = self.tasks.running();
        (running > 0).then(|| format!("⟳ {running}"))
    }

    fn status(&self) -> Option<String> {
        Some(format!("{} running", self.tasks.running()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_runs_ends_and_is_cleared_from_another_thread() {
        let tasks = Tasks::default();
        let handle = tasks.start("Indexing", Some(3), Instant::now());
        let work = std::thread::spawn(move || {
            for done in 1..=3 {
                handle.set(done, Instant::now());
            }
            handle.done();
        });
        let _ = work.join();
        let failing = tasks.start("Export", None, Instant::now());
        failing.fail("disk full");
        assert_eq!(tasks.running(), 0);
        let list = tasks.list();
        assert_eq!(list[0].state, State::Done);
        assert_eq!(list[0].progress.done(), 3);
        assert_eq!(list[1].state, State::Failed("disk full".to_owned()));
        tasks.clear_finished();
        assert!(tasks.list().is_empty());
    }

    #[test]
    fn a_line_each_its_mark_and_bar_or_how_it_ended() {
        let theme = Theme::default();
        let start = Instant::now();
        let tasks = Tasks::default();
        let running = tasks.start("Copying", Some(4), start);
        running.set(2, start);
        let old = tasks.start("Old", None, start);
        old.stopped();
        let list = tasks.list();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 2));
        TasksView::new(&list, 0, &theme, start).render(buf.area, &mut buf);
        let row = |y: u16| -> String { (0..40).map(|x| buf[(x, y)].symbol()).collect() };
        assert!(
            row(0).starts_with("⟳ Copying") && row(0).contains("50%"),
            "{:?}",
            row(0)
        );
        assert!(row(1).starts_with("⊘ Old: cancelled"), "{:?}", row(1));
        // The cursor on the second of two in one row: that row shows it.
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
        TasksView::new(&list, 1, &theme, start).render(buf.area, &mut buf);
        let row: String = (0..40).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(row.starts_with("⊘ Old: cancelled"), "{row:?}");
    }

    #[test]
    fn every_key_does_something() {
        let actions = TasksWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
