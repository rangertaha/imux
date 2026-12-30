//! The channels pane (`:open channels`): the FDC3 agent as a person sees
//! it, in two tables. Channels: each channel's name, panes, the last
//! context type broadcast on it, its description, colour and id; Enter goes to its
//! pane, and its actions edit it, add one, delete it. Intents: each
//! handler, the intent it takes and for which context types; Enter goes
//! to a pane handling one, `x` takes the intent from its handler.
//!
//! The session fills it (`view JSON`, run when what it shows changed,
//! and only while one is open); what is done in it goes back to the
//! session as it does from a table pane, by the shell's events.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use i3tui_components::Nav;
use i3tui_tiles::{Chord, Component, ComponentPane, Key, Outcome, PaneCtx, PaneView, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::{Value, json};

use crate::shell::Shell;
use crate::table::view::{Rows, TableView};

/// The component's name, as `:open channels` names it.
pub(crate) const NAME: &str = "channels";

/// What the pane tells the session: what was done in it, or that it
/// wants filling. Never a method a caller may name (it is not `fdc3.`).
pub(crate) const VIEWED: &str = "view.fdc3";

/// Its tabs.
const TABS: [&str; 2] = ["Channels", "Intents"];

/// One of its tables: its rows, and the table drawn.
struct Tab {
    /// Read by `pane.read` too, which only borrows the pane.
    rows: RefCell<Rows>,
    table: TableView,
}

impl Tab {
    fn new(name: &str, schema: Value, shell: &Arc<Shell>) -> Self {
        let (mut rows, changes) = Rows::new();
        let _ = rows.apply(schema, "");
        Self {
            rows: RefCell::new(rows),
            table: TableView::new(name, changes, shell, |table| table),
        }
    }
}

/// The channels pane.
pub(crate) struct ChannelsPane {
    /// Channels, Intents: as [`TABS`].
    tabs: [Tab; 2],
    /// The tab shown.
    tab: usize,
    /// The row of tabs, and the one clicked on it since last asked.
    strip: ComponentPane,
    clicked: Rc<Cell<Option<usize>>>,
    theme: Theme,
    shell: Arc<Shell>,
    pane: u32,
    /// The tables' size as last drawn: rows, columns.
    size: (u16, u16),
}

/// The row of tabs, `tab` the one shown; one clicked goes to `clicked`.
fn strip(tab: usize, clicked: &Rc<Cell<Option<usize>>>) -> ComponentPane {
    let clicked = Rc::clone(clicked);
    let nav = Nav::new(TABS)
        .selected(tab)
        .on_change(move |tab| clicked.set(Some(tab)));
    ComponentPane::new(NAME, nav)
}

impl ChannelsPane {
    /// A channels pane, asking the session to fill it; `saved` its tab
    /// as kept.
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        shell.channel_views.fetch_add(1, Ordering::AcqRel);
        let tab = usize::from(saved.is_some_and(|saved| saved["tab"] == TABS[1]));
        let clicked = Rc::default();
        let pane = Self {
            tabs: [
                Tab::new(TABS[0], channels_schema(), shell),
                Tab::new(TABS[1], intents_schema(), shell),
            ],
            tab,
            strip: strip(tab, &clicked),
            clicked,
            theme: Theme::default(),
            shell: Arc::clone(shell),
            pane: 0,
            size: (0, 0),
        };
        pane.tell(json!({ "event": "fill" }));
        pane
    }

    /// Tab `tab` shown.
    fn show(&mut self, tab: usize) {
        if tab != self.tab {
            self.tab = tab;
            self.strip = strip(tab, &self.clicked);
            Component::<i3tui_tiles::NoApp>::set_theme(&mut self.strip, &self.theme);
        }
    }

    /// Tells the session `event`, from this pane.
    fn tell(&self, event: Value) {
        self.shell.push(crate::shell::TermEvent::Fdc3 {
            pane: self.pane,
            method: VIEWED,
            params: event,
        });
    }

    /// What the table shown did, told to the session; its view kept.
    fn take_events(&mut self) {
        let shown = &self.tabs[self.tab];
        for event in shown.table.take_events() {
            match event["event"].as_str() {
                Some("pick") => self.tell(json!({
                    "event": "go", "tab": TABS[self.tab],
                    "row": event["row"], "cells": event["cells"],
                })),
                Some("action") => self.tell(json!({
                    "event": "action", "tab": TABS[self.tab], "action": event["action"],
                    "row": event["row"], "cells": event["cells"], "values": event["values"],
                })),
                _ => shown.rows.borrow_mut().heard(&event),
            }
        }
    }
}

impl Drop for ChannelsPane {
    fn drop(&mut self) {
        self.shell.channel_views.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What a channels pane wants of the session.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Wanted {
    /// Filling again.
    Fill,
    /// Pane N focused.
    Go(u32),
    /// An `fdc3.*` method called, with these params.
    Call(&'static str, Value),
    /// Nothing, said why.
    Nothing(String),
}

/// What `told` (a channels pane's event) wants.
pub(crate) fn wanted(told: &Value) -> Wanted {
    let cells = &told["cells"];
    let first_pane = || {
        let pane = if told["tab"] == TABS[0] {
            cells["pane_ids"][0].as_u64()
        } else {
            // An app's is the pane it runs in.
            let handler = &cells["handler_json"];
            handler["pane"].as_u64().or_else(|| {
                handler["instance"]
                    .as_u64()
                    .filter(|id| *id < crate::fdc3::APP_BASE)
            })
        };
        pane.and_then(|pane| u32::try_from(pane).ok()).map_or_else(
            || Wanted::Nothing("no pane to go to".to_owned()),
            Wanted::Go,
        )
    };
    let values = &told["values"];
    let given = |key: &str| values[key].as_str().map(str::to_owned);
    match (told["event"].as_str(), told["action"].as_str()) {
        (Some("fill"), _) => Wanted::Fill,
        (Some("go"), _) | (Some("action"), Some("o")) => first_pane(),
        (Some("action"), Some(action)) if told["tab"] == TABS[0] => {
            let channel = told["row"].clone();
            match action {
                "e" => Wanted::Call(
                    "fdc3.channel.edit",
                    json!({
                        "channel": channel, "name": given("name"),
                        "colour": given("colour"), "description": given("description").unwrap_or_default(),
                    }),
                ),
                "n" => Wanted::Call(
                    "fdc3.channel.add",
                    json!({
                        "channel": given("id"), "name": given("name"),
                        "colour": given("colour"), "description": given("description"),
                    }),
                ),
                "d" if given("sure").as_deref() == Some("yes") => {
                    Wanted::Call("fdc3.channel.remove", json!({ "channel": channel }))
                }
                "d" => Wanted::Nothing("kept".to_owned()),
                _ => Wanted::Nothing(format!("no action {action}")),
            }
        }
        (Some("action"), Some("x")) => {
            let mut params = cells["handler_json"].clone();
            if !params.is_object() {
                return Wanted::Nothing("no handler".to_owned());
            }
            params["intent"] = cells["intent"].clone();
            Wanted::Call("fdc3.intent.remove", params)
        }
        _ => Wanted::Nothing("nothing to do".to_owned()),
    }
}

/// What the channels panes show: `channels` as `fdc3.channels` gives
/// them, the intent `handlers` as `fdc3.intents` does, an instance named
/// by `label`.
pub(crate) fn view(channels: &Value, handlers: &Value, label: &dyn Fn(u64) -> String) -> Value {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let channels: Vec<Value> = list(&channels["channels"])
        .iter()
        .map(|channel| {
            // The panes on it: an app is on no channel.
            let panes: Vec<u64> = list(&channel["instances"])
                .iter()
                .filter_map(Value::as_u64)
                .filter(|id| *id < crate::fdc3::APP_BASE)
                .collect();
            let shown: Vec<String> = panes.iter().map(ToString::to_string).collect();
            json!({
                "key": channel["id"],
                "name": channel["name"],
                "panes": shown.join(", "),
                "pane_ids": panes,
                "last": channel["last"].as_str().unwrap_or(""),
                "description": channel["description"],
                "colour": channel["colour"],
                "id": channel["id"],
            })
        })
        .collect();
    let intents: Vec<Value> = list(handlers)
        .iter()
        .map(|handler| {
            let instance = handler["instance"].as_u64().unwrap_or_default();
            let contexts: Vec<String> = list(&handler["contexts"])
                .iter()
                .filter_map(|kind| kind.as_str().map(str::to_owned))
                .collect();
            let mut handler_json = json!({ "instance": instance });
            if let Some(pane) = handler.get("pane") {
                handler_json["pane"] = pane.clone();
            }
            json!({
                "key": json!([instance, handler["intent"]]).to_string(),
                "intent": handler["intent"],
                "handler": label(instance),
                "handler_json": handler_json,
                "contexts": if contexts.is_empty() {
                    "any".to_owned()
                } else {
                    contexts.join(", ")
                },
            })
        })
        .collect();
    json!({ "channels": channels, "intents": intents })
}

/// The Channels table's columns and actions.
fn channels_schema() -> Value {
    let colour = json!({
        "name": "colour", "label": "Colour", "from": "colour", "required": true,
        "message": "#rrggbb, or red, orange, yellow, green, cyan, blue, magenta, purple",
    });
    json!({ "schema": {
        "title": "Channels",
        "columns": [
            { "key": "name", "name": "Channel" },
            { "key": "panes", "name": "Panes" },
            { "key": "last", "name": "Last context" },
            { "key": "description", "name": "Description" },
            { "key": "colour", "name": "Colour" },
            { "key": "id", "name": "Id" },
        ],
        "actions": [
            { "key": "e", "name": "Edit", "fields": [
                { "name": "name", "label": "Name", "from": "name", "required": true },
                colour,
                { "name": "description", "label": "Description", "from": "description" },
            ] },
            { "key": "n", "name": "New channel", "fields": [
                { "name": "id", "label": "Id", "required": true,
                  "message": "1 to 64 characters, no other channel's" },
                { "name": "name", "label": "Name" },
                { "name": "colour", "label": "Colour", "default": "#888888", "required": true,
                  "message": "#rrggbb, or a colour's name" },
                { "name": "description", "label": "Description" },
            ] },
            { "key": "d", "name": "Delete", "fields": [
                { "name": "sure", "label": "Delete it? Its panes leave it", "type": "choice",
                  "options": ["no", "yes"], "default": "no" },
            ] },
            { "key": "o", "name": "Go to its pane" },
        ],
    } })
}

/// The Intents table's columns and actions.
fn intents_schema() -> Value {
    json!({ "schema": {
        "title": "Intents",
        "columns": [
            { "key": "intent", "name": "Intent" },
            { "key": "handler", "name": "Handler" },
            { "key": "contexts", "name": "Context types" },
        ],
        "actions": [
            { "key": "x", "name": "Take it from its handler" },
            { "key": "o", "name": "Go to its pane" },
        ],
    } })
}

impl Component for ChannelsPane {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("channels")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        self.pane = view.id.get();
        if area.height < 4 || area.width < 12 {
            return;
        }
        let strip = Rect::new(area.x, area.y, area.width, 1);
        Component::<i3tui_tiles::NoApp>::render(&mut self.strip, strip, buf, view);
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        self.size = (body.height, body.width);
        let table = &mut self.tabs[self.tab].table.pane;
        Component::<i3tui_tiles::NoApp>::render(table, body, buf, view);
        self.take_events();
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        self.pane = pane.id.get();
        let pressed = self.tabs[self.tab].table.press(chord, self.size, pane);
        self.take_events();
        if pressed.unheard {
            // Neither the table's nor a form's over it: the pane's own.
            if chord == Chord::plain(Key::Tab) {
                self.show(1 - self.tab);
            } else if chord == Chord::plain(Key::Char('r')) {
                self.tell(json!({ "event": "fill" }));
            } else {
                return Outcome::Ignored;
            }
        }
        pressed.outcome
    }

    fn takes_paste(&self) -> bool {
        true
    }

    /// Into what types in the tab shown: its search, a form's field.
    fn paste(&mut self, text: &str, pane: &mut PaneCtx<'_>) {
        self.pane = pane.id.get();
        self.tabs[self.tab].table.paste(text, self.size, pane);
        self.take_events();
    }

    /// A click on a tab shows it; one below is the table's (a row, a
    /// heading, a form's field or button).
    fn click(&mut self, at: Position, double: bool, pane: &mut PaneCtx<'_>) -> Outcome {
        self.pane = pane.id.get();
        if at.y == 0 {
            let _: Outcome = self.strip.click(at, double, pane);
            if let Some(tab) = self.clicked.take() {
                self.show(tab);
            }
            return Outcome::Handled;
        }
        let at = Position::new(at.x, at.y - 1);
        let clicked = self.tabs[self.tab].table.pane.click(at, double, pane);
        self.take_events();
        clicked
    }

    fn scroll_at(
        &mut self,
        at: Position,
        down: bool,
        lines: usize,
        pane: &mut PaneCtx<'_>,
    ) -> Outcome {
        let at = Position::new(at.x, at.y.saturating_sub(1));
        self.tabs[self.tab]
            .table
            .pane
            .scroll_at(at, down, lines, pane)
    }

    fn stale(&self) -> bool {
        // Both asked: a hidden one's frame is taken there, else it would
        // stay due.
        let stale = self
            .tabs
            .each_ref()
            .map(|tab| Component::<i3tui_tiles::NoApp>::stale(&tab.table.pane));
        stale[self.tab]
    }

    fn due(&self) -> Option<std::time::Duration> {
        Component::<i3tui_tiles::NoApp>::due(&self.tabs[self.tab].table.pane)
    }

    fn focus_lost(&mut self) {
        for tab in &mut self.tabs {
            Component::<i3tui_tiles::NoApp>::focus_lost(&mut tab.table.pane);
        }
    }

    fn set_theme(&mut self, theme: &Theme) {
        self.theme = *theme;
        Component::<i3tui_tiles::NoApp>::set_theme(&mut self.strip, theme);
        for tab in &mut self.tabs {
            Component::<i3tui_tiles::NoApp>::set_theme(&mut tab.table.pane, theme);
        }
    }

    fn set_keymap(&mut self, keymap: &i3tui_kernel::Keymap) {
        for tab in &mut self.tabs {
            tab.table.pane.set_keymap(keymap.clone());
        }
    }

    /// What it is doing with the keys, for the bar's mode.
    fn shown_mode(&self) -> i3tui_kernel::KeyMode {
        self.tabs[self.tab].table.pane.key_mode()
    }

    fn own_keys(&self) -> Vec<(String, String)> {
        Component::<i3tui_tiles::NoApp>::own_keys(&self.tabs[self.tab].table.pane)
    }

    fn cursor(&self) -> Option<Position> {
        Component::<i3tui_tiles::NoApp>::cursor(&self.tabs[self.tab].table.pane)
    }

    fn text(&self, _: usize) -> Option<String> {
        let rows = self.tabs[self.tab].rows.borrow_mut().text();
        Some(format!("{}\n{rows}", TABS[self.tab]))
    }

    fn report(&self) -> Option<Value> {
        let rows = |tab: usize| self.tabs[tab].rows.borrow().model.len();
        Some(json!({
            "kind": NAME,
            "tab": TABS[self.tab],
            "channels": rows(0),
            "intents": rows(1),
        }))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            ("tab".to_owned(), "show the other table".to_owned()),
            ("key <keys>".to_owned(), "press keys in it".to_owned()),
        ]
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        self.pane = pane.id.get();
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        match word {
            // The session's: what it shows now.
            "view" => {
                let Ok(view) = serde_json::from_str::<Value>(rest) else {
                    return Outcome::Handled;
                };
                for (tab, rows) in self.tabs.iter().zip(["channels", "intents"]) {
                    let _ = tab
                        .rows
                        .borrow_mut()
                        .apply(json!({ "rows": view[rows] }), "");
                }
            }
            "tab" => self.show(1 - self.tab),
            // The session's: why what was asked was not done.
            "say" => pane.say(rest.to_owned()),
            "key" => {
                for key in rest.split_whitespace() {
                    match key.parse::<Chord>() {
                        Ok(chord) => {
                            self.key(chord, pane);
                        }
                        Err(_) => pane.say(format!("no key {key}")),
                    }
                }
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn min_size(&self) -> (u16, u16) {
        (20, 5)
    }

    fn save(&self) -> Value {
        json!({ "tab": TABS[self.tab] })
    }
}

#[cfg(test)]
mod tests {
    use super::{Wanted, view, wanted};
    use crate::fdc3::APP_BASE;
    use serde_json::json;

    #[test]
    fn the_view_has_a_row_per_channel_and_per_intent() {
        let channels = json!({"channels": [
            {"id": "red", "name": "Red", "colour": "#ff0000", "description": "", "instances": [3, 5], "last": "fdc3.instrument"},
            {"id": "blue", "name": "Blue", "colour": "#0000ff", "description": "rates", "instances": [], "last": null},
        ]});
        let handlers = json!([
            {"instance": 3, "app": "table", "intent": "fdc3.ViewChart", "contexts": ["fdc3.instrument"]},
            {"instance": APP_BASE, "app": "charts", "intent": "fdc3.ViewNews", "contexts": []},
        ]);
        let label = |id: u64| {
            if id < APP_BASE {
                format!("book (pane {id})")
            } else {
                "charts (app)".to_owned()
            }
        };
        let view = view(&channels, &handlers, &label);
        assert_eq!(view["channels"][0]["key"], "red");
        assert_eq!(view["channels"][0]["panes"], "3, 5");
        assert_eq!(view["channels"][0]["last"], "fdc3.instrument");
        assert_eq!(view["channels"][1]["last"], "");
        assert_eq!(view["intents"][0]["handler"], "book (pane 3)");
        assert_eq!(view["intents"][1]["handler"], "charts (app)");
        assert_eq!(view["intents"][1]["contexts"], "any");
    }

    #[test]
    fn what_is_done_in_the_pane_becomes_a_method() {
        let channel = |action: &str, values| {
            json!({"event": "action", "tab": "Channels", "action": action, "row": "red",
                   "cells": {"pane_ids": [4]}, "values": values})
        };
        assert_eq!(wanted(&json!({"event": "fill"})), Wanted::Fill);
        assert_eq!(
            wanted(&json!({"event": "go", "tab": "Channels", "cells": {"pane_ids": [4, 6]}})),
            Wanted::Go(4)
        );
        assert!(matches!(
            wanted(&json!({"event": "go", "tab": "Channels", "cells": {"pane_ids": []}})),
            Wanted::Nothing(_)
        ));
        assert_eq!(
            wanted(&channel("e", json!({"name": "Desk", "colour": "#123456"}))),
            Wanted::Call(
                "fdc3.channel.edit",
                json!({"channel": "red", "name": "Desk", "colour": "#123456", "description": ""})
            )
        );
        assert!(matches!(
            wanted(&channel("d", json!({"sure": "no"}))),
            Wanted::Nothing(_)
        ));
        assert_eq!(
            wanted(&channel("d", json!({"sure": "yes"}))),
            Wanted::Call("fdc3.channel.remove", json!({"channel": "red"}))
        );
        let intent = json!({"event": "action", "tab": "Intents", "action": "x",
            "cells": {"intent": "fdc3.ViewChart", "handler_json": {"instance": 3}}});
        assert_eq!(
            wanted(&intent),
            Wanted::Call(
                "fdc3.intent.remove",
                json!({"instance": 3, "intent": "fdc3.ViewChart"})
            )
        );
    }
}
