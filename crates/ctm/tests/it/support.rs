//! A host for the tests: a registry of one component that records what
//! it is handed, and keys written as a binding writes them.

use std::borrow::Cow;

use ctm::{
    Act, Bind, Chord, Component, Components, Config, Effect, Event, Key, Keymaps, Manager, ModeMap,
    Outcome, PaneCtx, PaneView,
};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

/// A component that keeps the keys it was handed, and saves them: a test
/// reads them back from [`Manager::state`].
///
/// `x` asks for `kill`, `y` for a command of the host's, `i` starts
/// taking text and Escape stops; a digit reports that row to the pane's
/// model, and Tab goes to the row the model predicts. Made with
/// `wheel:kill` saved, the wheel asks for `kill` too.
pub(crate) struct Probe {
    title: String,
    keys: Vec<String>,
    at: Option<ratatui::layout::Position>,
}

impl Component for Probe {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.title)
    }

    fn cursor(&self) -> Option<ratatui::layout::Position> {
        self.at
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        self.at = Some(ratatui::layout::Position::new(area.x + 1, area.y));
        let text = format!("{} {}", pane.name, self.keys.join(""));
        buf.set_stringn(
            area.x,
            area.y,
            text,
            usize::from(area.width),
            ratatui::style::Style::default(),
        );
    }

    fn scroll(&mut self, down: bool, lines: usize, _pane: &mut PaneCtx<'_>) -> Outcome {
        if self.keys.first().is_some_and(|key| key == "wheel:kill") {
            return Outcome::Run(ctm::Command::Kill);
        }
        self.keys
            .push(format!("{}{lines}", if down { "⇣" } else { "⇡" }));
        Outcome::Handled
    }

    fn keymaps(&self) -> Keymaps {
        let mut normal = ModeMap::new("normal", "NORMAL").binds([
            Bind::act("x", "kill", "ask for kill"),
            Bind::act("y", "host", "ask the host for a command"),
            Bind::act("i", "input", "take text"),
            Bind::act("Tab", "predict", "the predicted row"),
            Bind::act("Ctrl+o", "choose", "choose one"),
            Bind::act("Ctrl+k", "choose-several", "choose several"),
        ]);
        // Each recorded key its own action, named after it.
        normal.binds.extend(
            (0..10).map(|n| Bind::act(&n.to_string(), &format!("jump:{n}"), "go to that row")),
        );
        normal.binds.extend(
            "abcdefghjklmnopqrstuvwzABCDEFGHIJKLMNOPQRSTUVWXYZ"
                .chars()
                .map(|c| Bind::act(&c.to_string(), &format!("key:{c}"), "kept")),
        );
        Keymaps {
            component: "probe".to_owned(),
            modes: vec![
                normal,
                ModeMap::new("input", "INPUT")
                    .text()
                    .border(ctm::Border::Double)
                    .binds([Bind::act("Esc", "normal", "stop taking text")]),
            ],
        }
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        if let Some(c) = act.text {
            self.keys.push(c.to_string());
            return Outcome::Handled;
        }
        if let Some(key) = act.action.strip_prefix("key:") {
            self.keys.push(key.to_owned());
            return Outcome::Handled;
        }
        if let Some(row) = act.action.strip_prefix("jump:") {
            self.keys.push(row.to_owned());
            pane.observe(row, "jump");
            return Outcome::Handled;
        }
        match act.action.as_str() {
            "choose" => Outcome::Choose(Box::new(Letters { several: false })),
            "choose-several" => Outcome::Choose(Box::new(Letters { several: true })),
            "kill" => {
                self.keys.push("x".to_owned());
                Outcome::Run(ctm::Command::Kill)
            }
            "host" => {
                self.keys.push("y".to_owned());
                Outcome::Host("refresh the wire".to_owned())
            }
            "input" => {
                self.keys.push("i".to_owned());
                pane.set_mode("input");
                Outcome::Handled
            }
            "normal" => {
                pane.set_mode("normal");
                Outcome::Handled
            }
            "predict" => {
                match pane.predict() {
                    Some((row, _)) => {
                        pane.say(format!("predicted row {row}"));
                        pane.observe(&row, "predict");
                    }
                    None => pane.say("nothing learned"),
                }
                Outcome::Handled
            }
            _ => Outcome::Ignored,
        }
    }

    fn save(&self) -> serde_json::Value {
        serde_json::json!(self.keys)
    }
}

/// A chooser over three words; a pick labels the pane with it.
pub(crate) struct Letters {
    pub(crate) several: bool,
}

impl ctm::ChooserSource for Letters {
    fn title(&self) -> String {
        "Choose a word".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<ctm::Choice> {
        ["alpha", "beta", "gamma"]
            .into_iter()
            .filter(|word| word.contains(text))
            .map(|word| ctm::Choice {
                id: word.to_owned(),
                label: word.to_owned(),
                note: format!("{} letters", word.len()),
                ticked: false,
                tone: ctm::Tone::Plain,
                chip: String::new(),
            })
            .collect()
    }

    fn several(&self) -> bool {
        self.several
    }

    fn pick(&mut self, ids: Vec<String>) -> Outcome {
        Outcome::Run(ctm::Command::Label(Some(ids.join(","))))
    }

    // A word none has: made, the pane labelled with it.
    fn can_create(&self) -> bool {
        true
    }

    fn create(&mut self, text: &str) -> Outcome {
        Outcome::Run(ctm::Command::Label(Some(format!("new {}", text.trim()))))
    }
}

/// A component with items `a`, `b`, `c` side by side: its cursor, its
/// order, its locks. It draws `list:` then its items in order, the one
/// under its cursor in brackets, a locked one after a `#`.
pub(crate) struct List {
    items: Vec<(char, bool)>,
    at: usize,
}

impl Component for List {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("List")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _pane: &PaneView<'_>) {
        let text: String = self
            .items
            .iter()
            .enumerate()
            .map(|(at, (item, locked))| {
                let lock = if *locked { "#" } else { "" };
                if at == self.at {
                    format!("[{lock}{item}]")
                } else {
                    format!(" {lock}{item} ")
                }
            })
            .collect();
        buf.set_stringn(
            area.x,
            area.y,
            format!("list:{text}"),
            usize::from(area.width),
            ratatui::style::Style::default(),
        );
    }

    fn has_items(&self) -> bool {
        true
    }

    fn focus_item(&mut self, direction: ctm::Direction) -> bool {
        match direction {
            ctm::Direction::Left | ctm::Direction::Up if self.at > 0 => self.at -= 1,
            ctm::Direction::Right | ctm::Direction::Down if self.at + 1 < self.items.len() => {
                self.at += 1;
            }
            _ => return false,
        }
        true
    }

    fn enter_items(&mut self, from: ctm::Direction) {
        self.at = match from {
            ctm::Direction::Right | ctm::Direction::Down => self.items.len() - 1,
            ctm::Direction::Left | ctm::Direction::Up => 0,
        };
    }

    fn move_item(&mut self, direction: ctm::Direction) -> bool {
        if self.items[self.at].1 {
            return false;
        }
        let later = matches!(direction, ctm::Direction::Right | ctm::Direction::Down);
        // The next place that way not locked: a locked item keeps its own.
        let mut to = self.at;
        loop {
            to = if later {
                match to.checked_add(1).filter(|next| *next < self.items.len()) {
                    Some(next) => next,
                    None => return false,
                }
            } else {
                match to.checked_sub(1) {
                    Some(next) => next,
                    None => return false,
                }
            };
            if !self.items[to].1 {
                break;
            }
        }
        self.items.swap(self.at, to);
        self.at = to;
        true
    }

    fn lock_item(&mut self) -> Option<bool> {
        let item = self.items.get_mut(self.at)?;
        item.1 = !item.1;
        Some(item.1)
    }

    fn item_name(&self) -> Option<String> {
        self.items.get(self.at).map(|(item, _)| item.to_string())
    }
}

/// The test host's components: `table` (the default), `chart`, and
/// `list` (one with items, made by name, not offered in the picker).
pub(crate) struct Registry;

impl Components for Registry {
    fn names(&self) -> Vec<String> {
        vec!["table".to_owned(), "chart".to_owned()]
    }

    fn default_name(&self) -> String {
        "table".to_owned()
    }

    fn title(&self, name: &str) -> Option<String> {
        match name {
            "table" => Some("Table".to_owned()),
            "chart" => Some("Chart".to_owned()),
            "list" => Some("List".to_owned()),
            "desk" => Some("Desk".to_owned()),
            _ => None,
        }
    }

    // `desk`: one a session, typed into, as a host's chat is.
    fn single(&self, name: &str) -> bool {
        name == "desk"
    }

    fn typed_in(&self, name: &str) -> bool {
        name == "desk"
    }

    // `say`: the host's, taking text, as a host's chat message does;
    // hidden, so no list offers it.
    fn hidden_commands(&self) -> Vec<String> {
        vec!["say".to_owned()]
    }

    fn text_commands(&self) -> Vec<String> {
        vec!["say".to_owned()]
    }

    // `bye`: the host's way out, as imux's detach.
    fn leaves(&self, line: &str) -> bool {
        line == "bye"
    }

    fn create(
        &mut self,
        name: &str,
        saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component>> {
        if name == "vtabs" {
            use ctm::widget::{Tabs, Text, WidgetPane};
            return Some(Box::new(WidgetPane::new(
                "Tabs",
                Tabs::vertical(ctm::Theme::default())
                    .tab("one", Text::new("first"))
                    .tab("two", Text::new("second"))
                    .tab("three", Text::new("third")),
            )));
        }
        if name == "stack" {
            return Some(Box::new(stack().restored(saved)));
        }
        if name == "still" {
            return Some(Box::new(Still::default()));
        }
        if let Some(says) = name.strip_prefix("rows") {
            return Some(Box::new(Rows {
                says: (says == "-saying").then(|| "said".to_owned()),
            }));
        }
        if name == "list" {
            return Some(Box::new(List {
                items: vec![('a', false), ('b', false), ('c', false)],
                at: 0,
            }));
        }
        let keys = saved
            .and_then(serde_json::Value::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Some(Box::new(Probe {
            title: self.title(name)?,
            at: None,
            keys,
        }))
    }
}

/// A pane that says what it draws: `still:<draws> v<version>`; `b`
/// moves its version. Kept, its draws stay as they were.
#[derive(Default)]
struct Still {
    draws: u64,
    version: u64,
    /// The version last drawn: a newer one is stale.
    drawn: u64,
}

impl Component for Still {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Still")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _pane: &PaneView<'_>) {
        self.draws += 1;
        self.drawn = self.version;
        buf.set_stringn(
            area.x,
            area.y,
            format!("still:{} v{}", self.draws, self.version),
            usize::from(area.width),
            ratatui::style::Style::default(),
        );
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: "still".to_owned(),
            modes: vec![ModeMap::new("normal", "NORMAL").binds([Bind::act(
                "b",
                "bump",
                "a new version",
            )])],
        }
    }

    fn act(&mut self, act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome {
        if act.action == "bump" {
            self.version += 1;
            return Outcome::Handled;
        }
        Outcome::Ignored
    }

    fn drawn_key(&self) -> Option<u64> {
        Some(self.version)
    }

    fn stale(&self) -> bool {
        self.drawn != self.version
    }
}

/// A pane that writes the height it is given, `rows:<n>`, on its
/// first line: `rows` says nothing for a status bar, `rows-saying` says
/// `said`.
struct Rows {
    says: Option<String>,
}

impl Component for Rows {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Rows")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _pane: &PaneView<'_>) {
        buf.set_stringn(
            area.x,
            area.y,
            format!("rows:{}", area.height),
            usize::from(area.width),
            ratatui::style::Style::default(),
        );
    }

    fn status(&self) -> Option<String> {
        self.says.clone()
    }
}

/// Three parts side by side, `one` `two` `three`, as a pane.
pub(crate) fn stack() -> ctm::widget::WidgetPane<ctm::widget::Stack> {
    use ctm::widget::{Axis, Stack, Text, WidgetPane};
    WidgetPane::new(
        "Stack",
        Stack::new(Axis::Across)
            .part(Text::new("one"))
            .part(Text::new("two"))
            .part(Text::new("three")),
    )
}

/// A manager over the default config and the test registry.
pub(crate) fn manager() -> Manager {
    manager_with("")
}

/// A manager over the default config with `config` read over it. The
/// tests press the keys a person has: a key the defaults lack is bound by
/// the test that needs it, here, so no test leans on keys nobody has.
///
/// The mode's letter in a pane's corner is off here (`mode_chip off`), so
/// a test of the lines sees their corners; a test of the letter turns it
/// on. The focus's lines are thin here (`focus_lines thin`), as every
/// other line, so a test of what is on a line reads one kind of line; a
/// test of the focus's lines sets them. The screen has no status line of
/// its own here (`statusbars off`, the mode on the bar), so a test of
/// the tiling counts its rows as they were; a test of the status line
/// turns it on. Closing a pane by hand closes it here, unasked
/// (`confirm_kill off`); a test of the question turns it on.
pub(crate) fn manager_with(config: &str) -> Manager {
    let Ok(config) = Config::parse(&format!(
        "keys i3\nmode_chip off\nfocus_lines thin\nstatusbars off\nconfirm_kill off\n{config}"
    )) else {
        panic!("the test's config reads");
    };
    Manager::new(config, Box::new(Registry))
}

/// A manager over the default config with i3's keys (`keys i3`): what a
/// person got before `keys simple` was the default, the keys most tests
/// press. [`simple_manager`] is the default alone.
pub(crate) fn plain_manager() -> Manager {
    Manager::new(i3_config(), Box::new(Registry))
}

/// The default config with i3's keys (`keys i3`), the keys the tests
/// were written for.
pub(crate) fn i3_config() -> Config {
    let mut config = Config::default();
    if let Err(err) = config.extend("keys i3") {
        panic!("keys i3 reads: {err}");
    }
    config
}

/// [`i3_config`] with `text` read over it, as `Config::parse` reads it
/// over the default.
pub(crate) fn parse_i3(text: &str) -> Result<Config, ctm::ConfigError> {
    let mut config = i3_config();
    config.extend(text)?;
    Ok(config)
}

/// A manager over the default config alone, as a person gets it: `keys
/// simple`, typing going to the pane from the start.
pub(crate) fn simple_manager() -> Manager {
    Manager::new(Config::default(), Box::new(Registry))
}

/// The key event a terminal sends for `chord`, with Alt as `$mod`.
pub(crate) fn event(chord: Chord) -> KeyEvent {
    let mut mods = KeyModifiers::NONE;
    if chord.modifier || chord.alt {
        mods |= KeyModifiers::ALT;
    }
    if chord.ctrl {
        mods |= KeyModifiers::CONTROL;
    }
    if chord.shift {
        mods |= KeyModifiers::SHIFT;
    }
    let code = match chord.key {
        Key::Char(c) if chord.shift && c.is_ascii_digit() => {
            // What a US keyboard sends for Shift and a digit.
            let over = [')', '!', '@', '#', '$', '%', '^', '&', '*', '('];
            KeyCode::Char(
                c.to_digit(10)
                    .and_then(|d| over.get(d as usize))
                    .copied()
                    .unwrap_or(c),
            )
        }
        Key::Char(c) if chord.shift => KeyCode::Char(c.to_ascii_uppercase()),
        Key::Char(c) => KeyCode::Char(c),
        Key::Enter => KeyCode::Enter,
        Key::Esc => KeyCode::Esc,
        Key::Tab if chord.shift => KeyCode::BackTab,
        Key::Tab => KeyCode::Tab,
        Key::Space => KeyCode::Char(' '),
        Key::Backspace => KeyCode::Backspace,
        Key::Delete => KeyCode::Delete,
        Key::Insert => KeyCode::Insert,
        Key::Left => KeyCode::Left,
        Key::Right => KeyCode::Right,
        Key::Up => KeyCode::Up,
        Key::Down => KeyCode::Down,
        Key::Home => KeyCode::Home,
        Key::End => KeyCode::End,
        Key::PageUp => KeyCode::PageUp,
        Key::PageDown => KeyCode::PageDown,
        Key::F(n) => KeyCode::F(n),
    };
    KeyEvent::new(code, mods)
}

/// Presses the keys `keys` names, separated by spaces and written as a
/// binding writes them (`$mod+Shift+h`, `Return`, `j`), and gives every
/// effect asked for.
pub(crate) fn press(manager: &mut Manager, keys: &str) -> Vec<Effect> {
    let mut effects = Vec::new();
    for text in keys.split_whitespace() {
        let Ok(chord) = text.parse::<Chord>() else {
            panic!("{text} is a key");
        };
        effects.extend(manager.update(Event::Key(event(chord))));
    }
    effects
}

/// The keys the component of pane `id` was handed, joined.
pub(crate) fn keys_of(manager: &Manager, id: ctm::PaneId) -> String {
    manager
        .state()
        .panes
        .get(&id)
        .and_then(|pane| pane.state.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|key| key.as_str())
        .collect()
}

/// Types `text`, a key a character.
pub(crate) fn type_in(manager: &mut Manager, text: &str) {
    for c in text.chars() {
        let key = if c == ' ' {
            Key::Space
        } else {
            Key::Char(c.to_ascii_lowercase())
        };
        let mut chord = Chord::plain(key);
        chord.shift = c.is_ascii_uppercase();
        manager.update(Event::Key(event(chord)));
    }
}

/// The screen `manager` draws on a terminal of `width` by `height`, a
/// line of text a row.
pub(crate) fn screen(manager: &mut Manager, width: u16, height: u16) -> String {
    let terminal = terminal(manager, width, height);
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A test terminal of `width` by `height` that `manager` has drawn on.
pub(crate) fn terminal(
    manager: &mut Manager,
    width: u16,
    height: u16,
) -> ratatui::Terminal<ratatui::backend::TestBackend> {
    let Ok(mut terminal) =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height));
    assert!(terminal.draw(|frame| manager.view(frame)).is_ok());
    terminal
}

/// The value of `result`, else a failure naming the step `what`: the
/// workspace's lints keep `expect` out of every target, tests included.
pub(crate) fn ok<T, E: std::fmt::Debug>(result: Result<T, E>, what: &str) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("{what}: {err:?}"),
    }
}

/// The value of `option`, else a failure naming the step `what`.
pub(crate) fn some<T>(option: Option<T>, what: &str) -> T {
    match option {
        Some(value) => value,
        None => panic!("{what}"),
    }
}
