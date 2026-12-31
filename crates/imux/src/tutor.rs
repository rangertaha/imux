//! The tutor (`imux tutor`, `:tutor`): a pane of lessons beside a
//! terminal, each done with the keys as this session binds them, the
//! next shown once it is done. What is looked at is the session as it
//! is (its panes, its focus, its mode), not the keys pressed: the menu
//! or the mouse does a lesson as well as its key.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use i3tui_components::{Border, Markdown};
use i3tui_tiles::{
    Chord, Component, ComponentPane, Key, Manager, NoApp, Outcome, PaneCtx, PaneView, Theme,
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::{Value, json};

use crate::shell::Shell;

/// The component's name, as `:open tutor` names it, and the command's.
pub(crate) const NAME: &str = "tutor";

/// What a lesson asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Goal {
    /// The focus on another pane than the tutor.
    Terminal,
    /// INPUT mode, and out of it (`keys i3`).
    Input,
    Open,
    Focus,
    /// The pane over the whole screen, and back.
    Zoom,
    Menu,
    /// Another workspace, and back.
    Workspace,
    Close,
}

/// The lessons, in order.
const LESSONS: [Goal; 8] = [
    Goal::Terminal,
    Goal::Input,
    Goal::Open,
    Goal::Focus,
    Goal::Zoom,
    Goal::Menu,
    Goal::Workspace,
    Goal::Close,
];

/// The session as a lesson looks at it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Now {
    focused: Option<u32>,
    panes: usize,
    workspace: u16,
    zoomed: bool,
    input: bool,
    menu: bool,
}

impl Now {
    pub(crate) fn of(manager: &Manager) -> Self {
        let tree = manager.tree();
        Self {
            focused: tree.focused().map(i3tui_tiles::PaneId::get),
            // This view's: another person's are not the learner's.
            panes: tree.panes().len(),
            workspace: tree.current(),
            zoomed: tree
                .current_workspace()
                .is_some_and(|workspace| workspace.fullscreen.is_some()),
            input: manager.mode() == i3tui_tiles::INPUT_MODE,
            menu: manager.overlay_open() || manager.prefix_pending(),
        }
    }
}

/// Where a session is in the lessons.
#[derive(Debug)]
pub(crate) struct Tutor {
    /// The tutor's own pane.
    pane: u32,
    /// The lesson, from 0; past the last when all are done.
    lesson: usize,
    /// The session as the lesson began, none until it is seen (begun from
    /// another view).
    was: Option<Now>,
    /// Of a lesson there and back: there already.
    there: bool,
    /// Whether typing is the panes' from the start (`keys simple`): no
    /// lesson on INPUT then.
    simple: bool,
}

impl Tutor {
    pub(crate) fn new(pane: u32, lesson: usize, simple: bool, now: Option<Now>) -> Self {
        let mut tutor = Self {
            pane,
            lesson: lesson.min(LESSONS.len()),
            was: now,
            there: false,
            simple,
        };
        tutor.pass_over(true);
        tutor
    }

    /// The lesson that is not for these keys gone over.
    fn pass_over(&mut self, on: bool) {
        if self.simple && LESSONS.get(self.lesson) == Some(&Goal::Input) {
            self.lesson = if on { self.lesson + 1 } else { self.lesson - 1 };
        }
    }

    /// The next lesson (`on`) or the one before; whether there was one.
    pub(crate) fn step(&mut self, on: bool, now: Option<Now>) -> bool {
        if on && self.lesson == LESSONS.len() || !on && self.lesson == 0 {
            return false;
        }
        self.lesson = if on { self.lesson + 1 } else { self.lesson - 1 };
        self.pass_over(on);
        self.was = now;
        self.there = false;
        true
    }

    /// Whether the lesson is done, the session being as in `now`.
    pub(crate) fn done(&mut self, now: &Now) -> bool {
        let Some(goal) = LESSONS.get(self.lesson) else {
            return false;
        };
        let was = self.was.get_or_insert_with(|| now.clone());
        let there = match goal {
            Goal::Terminal => return now.focused.is_some_and(|pane| pane != self.pane),
            Goal::Open => {
                was.panes = was.panes.min(now.panes);
                return now.panes > was.panes;
            }
            Goal::Close => {
                was.panes = was.panes.max(now.panes);
                return now.panes < was.panes;
            }
            Goal::Focus => {
                // Moved by a pane opened or closed: not by the person.
                if now.panes != was.panes {
                    *was = now.clone();
                }
                return now.focused != was.focused;
            }
            Goal::Input => now.input,
            Goal::Zoom => now.zoomed,
            Goal::Menu => now.menu,
            Goal::Workspace => now.workspace != was.workspace,
        };
        self.there |= there;
        self.there && !there
    }

    /// What the pane shows, in Markdown, the keys as `manager` binds
    /// them; for the session `session`.
    pub(crate) fn page(&self, manager: &Manager, session: &str) -> String {
        let key = |command: &str| {
            manager
                .resolve(command)
                .ok()
                .and_then(|command| manager.key_of(&command))
                .map_or_else(|| format!("`:{command}`"), |key| format!("**{key}**"))
        };
        let moves = arrows(manager);
        let (title, text) = match LESSONS.get(self.lesson) {
            Some(Goal::Terminal) => (
                "Move to the terminal",
                format!(
                    "This pane is the tutor. Beside it is a terminal, yours to try things in.\n\n\
                     Go to it with {moves}, or click it. The pane with the bright border has the focus."
                ),
            ),
            Some(Goal::Input) => (
                "Type, and stop typing",
                format!(
                    "The mode is at the right end of the bottom line. In COMMAND, keys are imux's; in INPUT, they go to the program.\n\n\
                     1. In the terminal, press {} for INPUT and type `ls`.\n\
                     2. Press **Escape twice**, quickly, to be back in COMMAND.",
                    key("mode input")
                ),
            ),
            Some(Goal::Open) => (
                "Open a terminal",
                format!(
                    "{}, then {}: another terminal, below the one you are in. The panes share the screen.\n\n\
                     Without the first key it opens beside it, where there is room.",
                    key("split v"),
                    key("open")
                ),
            ),
            Some(Goal::Focus) => (
                "Go from pane to pane",
                format!("Move again, with {moves}. A click does it too."),
            ),
            Some(Goal::Zoom) => (
                "One pane, the whole screen",
                format!(
                    "{} puts the pane over everything, this tutor too. The same key brings the others back.",
                    key("fullscreen toggle")
                ),
            ),
            Some(Goal::Menu) => (
                "The menu, when you forget a key",
                format!(
                    "{} lists every action with its key. Look around, then close it with **Escape**.\n\n\
                     A click on **{}** at the left of the bar does the same.",
                    key("leader"),
                    crate::server::MENU
                ),
            ),
            Some(Goal::Workspace) => {
                let here = self.was.as_ref().map_or(1, |was| was.workspace);
                let other = if here == 2 { 1 } else { 2 };
                (
                    "Another workspace",
                    format!(
                        "A workspace is another screen of panes. Go to workspace {other} with {}, and come back with {}.",
                        key(&format!("workspace {other}")),
                        key(&format!("workspace {here}"))
                    ),
                )
            }
            Some(Goal::Close) => (
                "Close a pane",
                format!(
                    "Go to a terminal you opened and close it with {}. If it asks, press **y**.",
                    key("kill")
                ),
            ),
            None => {
                let leave = if session == NAME {
                    format!(
                        "Leave with {}: the session runs on, and `imux tutor` comes back to it. `imux kill -t {NAME}` ends it.",
                        key("detach")
                    )
                } else {
                    format!(
                        "{} leaves the session running, and `imux attach` comes back to it.",
                        key("detach")
                    )
                };
                return format!(
                    "# That is all of it\n\n{leave}\n\n{} lists every key.\n\n**n** closes the tutor, **b** goes back.",
                    key("help")
                );
            }
        };
        let (at, of) = self.place();
        format!(
            "# {at}/{of} {title}\n\n{text}\n\n---\n\nIn this pane, **n** skips a lesson and **b** goes back. `:tutor stop` closes it."
        )
    }

    /// The lesson's number, from 1, and how many there are.
    fn place(&self) -> (usize, usize) {
        let gone = |lessons: &[Goal]| {
            lessons
                .iter()
                .filter(|goal| !(self.simple && **goal == Goal::Input))
                .count()
        };
        (
            gone(LESSONS.get(..self.lesson).unwrap_or(&LESSONS)) + 1,
            gone(&LESSONS),
        )
    }

    /// The line that has the pane show its page ([`TutorPane`]'s `run`).
    pub(crate) fn line(&self, manager: &Manager, session: &str) -> String {
        format!(
            "page {}",
            json!({ "lesson": self.lesson, "text": self.page(manager, session) })
        )
    }
}

/// The arrow keys that move the focus, as bound: one name for the four,
/// or each command's key when they are not all there.
fn arrows(manager: &Manager) -> String {
    // Held with $mod where a plain key is typed.
    let held = manager.config().home == i3tui_tiles::INPUT_MODE;
    let ways = [
        ("focus left", Key::Left),
        ("focus down", Key::Down),
        ("focus up", Key::Up),
        ("focus right", Key::Right),
    ];
    let arrow = |(command, key): (&str, Key)| {
        let command = manager.resolve(command).ok()?;
        manager
            .config()
            .chords_in(i3tui_tiles::DEFAULT_MODE, &command)
            .into_iter()
            .find(|chord| chord.key == key && chord.alt == held && !chord.ctrl && !chord.shift)
    };
    let found: Vec<Chord> = ways.into_iter().filter_map(arrow).collect();
    match found.first() {
        Some(_) if found.len() < ways.len() => {}
        Some(left) if held => {
            let left = manager.show_chord(*left);
            return format!("**{}arrows**", left.strip_suffix("Left").unwrap_or(&left));
        }
        Some(_) => return "**the arrow keys**".to_owned(),
        None => {}
    }
    let keys: Vec<String> = ways
        .iter()
        .map(|(command, _)| {
            manager
                .resolve(command)
                .ok()
                .and_then(|command| manager.key_of(&command))
                .map_or_else(|| format!("`:{command}`"), |key| format!("**{key}**"))
        })
        .collect();
    keys.join(", ")
}

/// `text` as the pane shows it: the pane's own box is its border.
fn sheet(text: &str) -> Markdown {
    Markdown::new(text).border(Border::None)
}

/// The tutor's pane: the page it was last given.
pub(crate) struct TutorPane {
    lesson: usize,
    text: String,
    body: ComponentPane,
    theme: Option<Theme>,
    changed: bool,
    shell: Arc<Shell>,
}

impl TutorPane {
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        shell.tutors.fetch_add(1, Ordering::Relaxed);
        let lesson = saved
            .and_then(|saved| saved["lesson"].as_u64())
            .and_then(|lesson| usize::try_from(lesson).ok())
            .unwrap_or(0);
        Self {
            lesson,
            text: String::new(),
            body: ComponentPane::new(NAME, sheet("")),
            theme: None,
            changed: false,
            shell: Arc::clone(shell),
        }
    }
}

impl Drop for TutorPane {
    fn drop(&mut self) {
        self.shell.tutors.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Component for TutorPane {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(NAME)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        self.changed = false;
        Component::<NoApp>::render(&mut self.body, area, buf, view);
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, _: &mut PaneCtx<'_>) -> Outcome {
        if chord == Chord::plain(Key::Char('n')) {
            Outcome::Host(format!("{NAME} next"))
        } else if chord == Chord::plain(Key::Char('b')) {
            Outcome::Host(format!("{NAME} back"))
        } else {
            Outcome::Ignored
        }
    }

    fn scroll_at(
        &mut self,
        at: Position,
        down: bool,
        lines: usize,
        pane: &mut PaneCtx<'_>,
    ) -> Outcome {
        self.body.scroll_at(at, down, lines, pane)
    }

    fn set_theme(&mut self, theme: &Theme) {
        self.theme = Some(*theme);
        Component::<NoApp>::set_theme(&mut self.body, theme);
    }

    fn stale(&self) -> bool {
        self.changed || Component::<NoApp>::stale(&self.body)
    }

    fn due(&self) -> Option<std::time::Duration> {
        Component::<NoApp>::due(&self.body)
    }

    fn text(&self, _: usize) -> Option<String> {
        Some(self.text.clone())
    }

    fn report(&self) -> Option<Value> {
        Some(json!({ "kind": NAME, "lesson": self.lesson }))
    }

    fn save(&self) -> Value {
        json!({ "lesson": self.lesson })
    }

    /// `page JSON`: the session's, what it shows now.
    fn run(&mut self, line: &str, _: &mut PaneCtx<'_>) -> Outcome {
        let Some(page) = line
            .strip_prefix("page ")
            .and_then(|page| serde_json::from_str::<Value>(page).ok())
        else {
            return Outcome::Ignored;
        };
        self.lesson = page["lesson"]
            .as_u64()
            .and_then(|lesson| usize::try_from(lesson).ok())
            .unwrap_or(0);
        page["text"]
            .as_str()
            .unwrap_or("")
            .clone_into(&mut self.text);
        self.body = ComponentPane::new(NAME, sheet(&self.text));
        if let Some(theme) = &self.theme {
            Component::<NoApp>::set_theme(&mut self.body, theme);
        }
        self.changed = true;
        Outcome::Handled
    }
}

#[cfg(test)]
mod tests {
    use super::{Goal, LESSONS, Now, Tutor};

    fn now() -> Now {
        Now {
            focused: Some(2),
            panes: 2,
            workspace: 1,
            ..Now::default()
        }
    }

    fn at(goal: Goal) -> Tutor {
        let lesson = LESSONS.iter().position(|is| *is == goal).unwrap_or(0);
        Tutor::new(2, lesson, false, Some(now()))
    }

    #[test]
    fn a_lesson_there_and_back_is_done_only_once_back() {
        let was = now;
        let cases = [
            (
                Goal::Input,
                Now {
                    input: true,
                    ..was()
                },
            ),
            (
                Goal::Zoom,
                Now {
                    zoomed: true,
                    ..was()
                },
            ),
            (
                Goal::Menu,
                Now {
                    menu: true,
                    ..was()
                },
            ),
            (
                Goal::Workspace,
                Now {
                    workspace: 2,
                    ..was()
                },
            ),
        ];
        for (goal, gone) in cases {
            let mut tutor = at(goal);
            assert!(!tutor.done(&now()), "{goal:?} before");
            assert!(!tutor.done(&gone), "{goal:?} there");
            assert!(tutor.done(&now()), "{goal:?} back");
        }
    }

    #[test]
    fn a_pane_closed_first_does_not_hold_up_the_next_opened() {
        let mut tutor = at(Goal::Open);
        let with = |panes| Now { panes, ..now() };
        assert!(!tutor.done(&with(1)));
        assert!(tutor.done(&with(2)));
        let mut tutor = at(Goal::Close);
        assert!(!tutor.done(&with(3)));
        assert!(tutor.done(&with(2)));
    }

    /// A lesson gone to from another view begins as its own is next seen.
    #[test]
    fn a_lesson_begun_from_another_view_is_not_done_by_it() {
        let mut tutor = at(Goal::Open);
        assert!(tutor.step(true, None));
        assert_eq!(LESSONS[tutor.lesson], Goal::Focus);
        let elsewhere = Now {
            focused: Some(1),
            ..now()
        };
        assert!(!tutor.done(&elsewhere), "where it begins");
        assert!(tutor.done(&now()));
    }

    #[test]
    fn a_focus_moved_by_a_pane_opening_is_not_the_person_s() {
        let mut tutor = at(Goal::Focus);
        let opened = Now {
            panes: 3,
            focused: Some(3),
            ..now()
        };
        assert!(!tutor.done(&opened));
        assert!(tutor.done(&Now {
            focused: Some(1),
            ..opened
        }));
    }

    #[test]
    fn typing_keys_have_no_lesson_on_input() {
        let mut tutor = Tutor::new(2, 0, true, Some(now()));
        assert_eq!(tutor.place(), (1, 7));
        assert!(tutor.step(true, Some(now())));
        assert_eq!(LESSONS.get(tutor.lesson), Some(&Goal::Open));
        assert_eq!(tutor.place(), (2, 7));
        assert!(tutor.step(false, Some(now())));
        assert_eq!((tutor.lesson, tutor.step(false, Some(now()))), (0, false));
        for _ in 0..7 {
            assert!(tutor.step(true, Some(now())));
        }
        assert!(!tutor.step(true, Some(now())));
    }
}
