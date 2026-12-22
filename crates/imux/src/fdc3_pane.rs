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
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use i3tui_tiles::{Chord, Component, Key, Outcome, PaneCtx, PaneView, Theme};
use imux_widgets::table::{Event, Table};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use serde_json::{Map, Value, json};

use crate::shell::Shell;

/// The component's name, as `:open channels` names it.
pub(crate) const NAME: &str = "channels";

/// What the pane tells the session: what was done in it, or that it
/// wants filling. Never a method a caller may name (it is not `fdc3.`).
pub(crate) const VIEWED: &str = "view.fdc3";

/// Its tabs.
const TABS: [&str; 2] = ["Channels", "Intents"];

struct Tables {
    channels: Table,
    intents: Table,
    /// The tab shown: 0 Channels, 1 Intents.
    tab: usize,
}

impl Tables {
    fn shown(&mut self) -> &mut Table {
        if self.tab == 0 {
            &mut self.channels
        } else {
            &mut self.intents
        }
    }
}

/// The channels pane.
pub(crate) struct ChannelsPane {
    tables: Mutex<Tables>,
    shell: Arc<Shell>,
    pane: u32,
}

impl ChannelsPane {
    /// A channels pane, asking the session to fill it; `saved` its tab
    /// as kept.
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        let mut channels = Table::new(Theme::default());
        let _ = channels.apply(&channels_schema(), "");
        let mut intents = Table::new(Theme::default());
        let _ = intents.apply(&intents_schema(), "");
        shell.channel_views.fetch_add(1, Ordering::AcqRel);
        let pane = Self {
            tables: Mutex::new(Tables {
                channels,
                intents,
                tab: usize::from(saved.is_some_and(|saved| saved["tab"] == TABS[1])),
            }),
            shell: Arc::clone(shell),
            pane: 0,
        };
        pane.tell(json!({ "event": "fill" }));
        pane
    }

    fn tables(&self) -> MutexGuard<'_, Tables> {
        self.tables.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the session `event`, from this pane.
    fn tell(&self, event: Value) {
        self.shell.push(crate::shell::TermEvent::Fdc3 {
            pane: self.pane,
            method: VIEWED,
            params: event,
        });
    }

    /// What the table shown did, told to the session.
    fn take_events(&mut self, pane: &mut PaneCtx<'_>) {
        let (tab, events) = {
            let mut tables = self.tables();
            let tab = tables.tab;
            (tab, tables.shown().take_events())
        };
        for event in events {
            match event {
                Event::Pick(row) => self.tell(json!({
                    "event": "go", "tab": TABS[tab], "row": row.key, "cells": row.cells,
                })),
                Event::Action {
                    action,
                    row,
                    values,
                    ..
                } => {
                    let values: Map<String, Value> = values
                        .into_iter()
                        .map(|(name, value)| (name, value.to_json()))
                        .collect();
                    self.tell(json!({
                        "event": "action", "tab": TABS[tab], "action": action.to_string(),
                        "row": row.key, "cells": row.cells, "values": values,
                    }));
                }
                Event::Say(text) => pane.say(text),
                // It sets no sources: none is asked for.
                Event::Source { .. } => {}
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
            cells["handler_json"]["instance"]
                .as_u64()
                .filter(|id| *id < crate::fdc3::APP_BASE)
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
            json!({
                "key": json!([instance, handler["intent"]]).to_string(),
                "intent": handler["intent"],
                "handler": label(instance),
                "handler_json": { "instance": instance },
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
        let mut tables = self.tables();
        // The tabs, a row of their own.
        i3tui_tiles::text::clear(buf, Rect::new(area.x, area.y, area.width, 1));
        let mut x = area.x + 1;
        for (n, tab) in TABS.iter().enumerate() {
            let style = if n == tables.tab {
                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            let text = format!(" {tab} ");
            let wide = u16::try_from(text.chars().count()).unwrap_or(0);
            if x + wide > area.x + area.width {
                break;
            }
            buf.set_string(x, area.y, &text, style);
            x += wide + 1;
        }
        let hint = "Tab switches";
        let hint_x = area.x + area.width.saturating_sub(13);
        if hint_x > x {
            buf.set_string(hint_x, area.y, hint, Style::default().fg(Color::DarkGray));
        }
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
        let table = tables.shown();
        table.show_bar(view.focused);
        table.render(body, buf);
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        self.pane = pane.id.get();
        {
            let mut tables = self.tables();
            let switch = chord.key == Key::Tab && !chord.ctrl && !chord.alt;
            if switch && !tables.shown().has_popup() {
                tables.tab = 1 - tables.tab;
                return Outcome::Handled;
            }
            if chord == Chord::plain(Key::Char('r')) && !tables.shown().has_popup() {
                drop(tables);
                self.tell(json!({ "event": "fill" }));
                return Outcome::Handled;
            }
            if !tables.shown().key(chord) {
                return Outcome::Ignored;
            }
        }
        self.take_events(pane);
        Outcome::Handled
    }

    /// A click on a tab shows it; one below is the table's (a row, a
    /// heading, a form's field or button).
    fn click(&mut self, at: Position, _double: bool, pane: &mut PaneCtx<'_>) -> Outcome {
        self.pane = pane.id.get();
        {
            let mut tables = self.tables();
            if at.y == 0 {
                // As drawn: from the second cell, each " TAB " and a gap.
                let mut x = 1u16;
                for (n, tab) in TABS.iter().enumerate() {
                    let wide = u16::try_from(tab.chars().count() + 2).unwrap_or(0);
                    if (x..x + wide).contains(&at.x) {
                        if !tables.shown().has_popup() {
                            tables.tab = n;
                        }
                        return Outcome::Handled;
                    }
                    x += wide + 1;
                }
                return Outcome::Ignored;
            }
            tables.shown().click(Position::new(at.x, at.y - 1));
        }
        self.take_events(pane);
        Outcome::Handled
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        use ratatui::crossterm::event::MouseEventKind;
        let mut tables = self.tables();
        match mouse.kind {
            MouseEventKind::ScrollDown => tables.shown().scroll(true),
            MouseEventKind::ScrollUp => tables.shown().scroll(false),
            _ => return false,
        }
        true
    }

    fn cursor(&self) -> Option<Position> {
        self.tables().shown().typing()
    }

    fn text(&self, _: usize) -> Option<String> {
        let mut tables = self.tables();
        let tab = tables.tab;
        Some(format!(
            "{}\n{}",
            TABS[tab],
            crate::table::as_text(tables.shown())
        ))
    }

    fn report(&self) -> Option<Value> {
        let tables = self.tables();
        Some(json!({
            "kind": NAME,
            "tab": TABS[tables.tab],
            "channels": tables.channels.model().len(),
            "intents": tables.intents.model().len(),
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
                let mut tables = self.tables();
                let _ = tables
                    .channels
                    .apply(&json!({ "rows": view["channels"] }), "");
                let _ = tables
                    .intents
                    .apply(&json!({ "rows": view["intents"] }), "");
            }
            "tab" => {
                let mut tables = self.tables();
                tables.tab = 1 - tables.tab;
            }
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
        json!({ "tab": TABS[self.tables().tab] })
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
