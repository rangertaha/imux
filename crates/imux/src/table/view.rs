//! i3tui's `StreamTable` as a pane's part, for each pane that shows one:
//! the table pane, the channels pane, a nushell pane's values. [`Rows`]
//! is the side that is filled, from any thread, a copy of the rows kept
//! there (what `pane.read` says with no client drawing); [`TableView`] is
//! the side that is drawn and worked, on the session's.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use i3tui_components::{
    Border, FeedSender, FeedStream, StreamTable, TableControl, TableEvent, feed_channel,
};
use i3tui_kernel::{Element, Handled, KeyCode};
use i3tui_rows::Model;
use i3tui_tiles::{Chord, Component, ComponentPane, Outcome, PaneCtx};
use serde_json::{Value, json};

use crate::shell::Shell;

/// The most rows a table's text holds (`pane.read`): a table of more is
/// read in part.
const MOST_TEXT_ROWS: usize = 10_000;

/// A table's rows as they were sent, and where they are handed on to the
/// table drawn.
pub(crate) struct Rows {
    pub(crate) model: Model,
    out: FeedSender,
    /// What the table is told past its lines.
    pub(crate) control: TableControl,
}

/// The table's end of its [`Rows`]: what [`TableView::new`] draws from.
pub(crate) struct Changes {
    lines: FeedStream,
    control: TableControl,
}

impl Rows {
    /// No rows yet, and the end a table is drawn from.
    pub(crate) fn new() -> (Self, Changes) {
        let (out, lines) = feed_channel();
        let control = TableControl::new();
        let rows = Self {
            model: Model::default(),
            out,
            control: control.clone(),
        };
        (rows, Changes { lines, control })
    }

    /// A line of the table's format, kept and handed on: why not, when it
    /// is none (`now` the time its alerts are said at).
    pub(crate) fn apply(&mut self, line: Value, now: &str) -> Result<(), String> {
        // One wrong partway is handed on too: the table drawn takes as
        // much of it as this one did, never shows other rows than it says.
        let taken = self.model.apply(&line, now);
        self.out.send(line);
        taken
    }

    /// The table as text: its headings and rows as the table drawn sorts
    /// them, a tab between cells.
    pub(crate) fn text(&mut self) -> String {
        // With no sort chosen, one with a time has its newest first.
        let time = self.model.time_field().map(str::to_owned);
        let by_time = time.filter(|_| self.model.sort().is_none());
        if let Some(time) = &by_time {
            self.model.set_sort(Some((time, false)));
        }
        let text = self.text_as_sorted();
        if by_time.is_some() {
            self.model.set_sort(None);
        }
        text
    }

    fn text_as_sorted(&mut self) -> String {
        let model = &mut self.model;
        let (keys, names): (Vec<String>, Vec<&str>) = model
            .shown()
            .iter()
            .map(|column| (column.key.clone(), column.name.as_str()))
            .unzip();
        let mut text = names.join("\t");
        for row in model.rows(0, MOST_TEXT_ROWS) {
            text.push('\n');
            let cells: Vec<String> = keys
                .iter()
                .map(|key| i3tui_rows::model::shown(row.cells.get(key)))
                .collect();
            text.push_str(&cells.join("\t"));
        }
        text
    }

    /// The sort the table steps to from `key`: down, up, then off, as
    /// the table's own `sort` does.
    pub(crate) fn step_sort(&mut self, key: &str) {
        let next = match self.model.sort() {
            Some((on, false)) if on == key => Some((key, true)),
            Some((on, true)) if on == key => None,
            _ => Some((key, false)),
        };
        self.model.set_sort(next);
    }

    /// What the table said of its view, kept: its columns' order and
    /// what is hidden, or its sort. Any other event is passed over.
    pub(crate) fn heard(&mut self, event: &Value) {
        let mut view = self.model.view();
        match event["event"].as_str() {
            Some("columns") => {
                view["order"] = event["values"]["order"].clone();
                view["hidden"] = event["values"]["hidden"].clone();
            }
            Some("sort") => {
                view["sort"] = match (event["path"][0].as_str(), event["state"].as_str()) {
                    (Some(column), Some(state)) => json!({"column": column, "up": state == "asc"}),
                    _ => Value::Null,
                };
            }
            _ => return,
        }
        self.model.set_view(&view);
    }
}

/// What a key came to in a table.
pub(crate) struct Pressed {
    /// What it asks of the session (a copy), else taken.
    pub(crate) outcome: Outcome,
    /// The table did not take it.
    pub(crate) unheard: bool,
}

/// A table drawn, in a kernel of its own.
pub(crate) struct TableView {
    pub(crate) pane: ComponentPane,
    /// What was done in it, not yet taken.
    pub(super) told: Rc<RefCell<Vec<Value>>>,
    selected: Rc<RefCell<Option<String>>>,
    /// Tab came past the table: its kernel keeps no note of that one.
    tab_unheard: Rc<Cell<bool>>,
}

impl TableView {
    /// The table `changes` fill, named `name`, set up further by `with`.
    pub(crate) fn new(
        name: &str,
        changes: Changes,
        shell: &Arc<Shell>,
        with: impl FnOnce(StreamTable) -> StreamTable,
    ) -> Self {
        let told: Rc<RefCell<Vec<Value>>> = Rc::default();
        let selected: Rc<RefCell<Option<String>>> = Rc::default();
        let tab_unheard: Rc<Cell<bool>> = Rc::default();
        let (telling, selecting) = (Rc::clone(&told), Rc::clone(&selected));
        let table = with(
            StreamTable::new(Vec::new())
                .stream(changes.lines)
                .control(changes.control)
                .border(Border::None)
                .autofocus(true),
        )
        .on_event(move |event: &TableEvent| {
            if let Ok(event) = serde_json::to_value(event) {
                telling.borrow_mut().push(event);
            }
        })
        .on_select(move |key: &str| *selecting.borrow_mut() = Some(key.to_owned()));
        let tab = Rc::clone(&tab_unheard);
        let root = Element::from(table).on_key(move |key| {
            if key.code == KeyCode::Tab {
                tab.set(true);
            }
            Handled::No
        });
        let waking = Arc::clone(shell);
        Self {
            // A key the table leaves is the pane's, not the tree's too.
            pane: ComponentPane::new(name, root)
                .tree_keys(false)
                .with_waker(Arc::new(move || waking.waker.wake())),
            told,
            selected,
            tab_unheard,
        }
    }

    /// Brought up to date with no client drawing it: laid out at `size`
    /// (rows, columns), a terminal's usual one when it has none yet.
    pub(crate) fn catch_up(&mut self, size: (u16, u16)) {
        let (rows, cols) = match size {
            (0, _) | (_, 0) => (24, 80),
            size => size,
        };
        self.pane.draw_unseen(cols, rows);
    }

    /// `chord` handed to the table, brought up to date first.
    pub(crate) fn press(
        &mut self,
        chord: Chord,
        size: (u16, u16),
        pane: &mut PaneCtx<'_>,
    ) -> Pressed {
        self.catch_up(size);
        self.tab_unheard.set(false);
        let outcome = Component::key(&mut self.pane, chord, pane);
        let unheard = !self.pane.take_unheard().is_empty() || self.tab_unheard.get();
        Pressed { outcome, unheard }
    }

    /// `text` pasted into what types in it, as a key is pressed: what the
    /// keys before it opened is there to take it.
    pub(crate) fn paste(&mut self, text: &str, size: (u16, u16), pane: &mut PaneCtx<'_>) {
        self.catch_up(size);
        <ComponentPane as Component>::paste(&mut self.pane, text, pane);
    }

    /// What was done in it since last asked, as its events' JSON.
    pub(crate) fn take_events(&self) -> Vec<Value> {
        std::mem::take(&mut *self.told.borrow_mut())
    }

    /// The key of the row the cursor last moved to.
    pub(crate) fn selected(&self) -> Option<String> {
        self.selected.borrow().clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use i3tui_kernel::{Event, KeyCode, KeyEvent, Mods};
    use serde_json::json;

    use super::{Rows, TableView};
    use crate::shell::Shell;

    /// What `keys` do in a table with an action asking a name first, no
    /// client drawing it.
    fn told(keys: &[(KeyCode, Mods)]) -> Vec<serde_json::Value> {
        let (mut rows, changes) = Rows::new();
        let schema = json!({"schema": {"columns": ["name"], "actions": [
            {"key": "e", "name": "Edit", "fields": [
                {"name": "name", "label": "Name", "from": "name"},
            ]},
        ]}});
        assert_eq!(rows.apply(schema, ""), Ok(()));
        let row = json!({"rows": [{"key": "a", "name": "Red"}]});
        assert_eq!(rows.apply(row, ""), Ok(()));
        let shell = Arc::new(Shell::default());
        let mut table = TableView::new("t", changes, &shell, |table| table);
        let view = table.pane.view();
        table.catch_up((0, 0));
        for (code, mods) in keys {
            let key = Event::Key(KeyEvent::new(*code, *mods));
            table.pane.with_kernel(|kernel| kernel.event(view, key));
            table.catch_up((0, 0));
        }
        table.take_events()
    }

    #[test]
    fn a_row_picked_is_told_with_its_cells() {
        let told = told(&[(KeyCode::Enter, Mods::NONE)]);
        let Some(pick) = told.iter().find(|event| event["event"] == "pick") else {
            panic!("a pick: {told:?}");
        };
        assert_eq!(
            (&pick["row"], &pick["cells"]["name"]),
            (&json!("a"), &json!("Red"))
        );
    }

    #[test]
    fn what_the_table_does_with_the_keys_is_its_mode() {
        use i3tui_kernel::KeyMode;
        let (mut rows, changes) = Rows::new();
        let schema = json!({"schema": {"columns": ["name"]}});
        assert_eq!(rows.apply(schema, ""), Ok(()));
        let row = json!({"rows": [{"key": "a", "name": "Red"}]});
        assert_eq!(rows.apply(row, ""), Ok(()));
        let shell = Arc::new(Shell::default());
        let mut table = TableView::new("t", changes, &shell, |table| table);
        let view = table.pane.view();
        table.catch_up((0, 0));
        let mut after = |code| {
            let key = Event::Key(KeyEvent::new(code, Mods::NONE));
            table.pane.with_kernel(|kernel| kernel.event(view, key));
            table.catch_up((0, 0));
            table.pane.key_mode()
        };
        assert_eq!(after(KeyCode::Char('j')), KeyMode::Normal);
        assert_eq!(after(KeyCode::Char('v')), KeyMode::Visual, "choosing rows");
        assert_eq!(after(KeyCode::Esc), KeyMode::Normal);
        assert_eq!(after(KeyCode::Char('/')), KeyMode::Input, "searching");
        assert_eq!(after(KeyCode::Esc), KeyMode::Normal);
    }

    #[test]
    fn a_move_at_the_table_s_edge_is_the_table_s_own() {
        let (mut rows, changes) = Rows::new();
        let schema = json!({"schema": {"columns": ["name"]}});
        assert_eq!(rows.apply(schema, ""), Ok(()));
        let row = json!({"rows": [{"key": "a", "name": "Red"}]});
        assert_eq!(rows.apply(row, ""), Ok(()));
        let shell = Arc::new(Shell::default());
        let mut table = TableView::new("t", changes, &shell, |table| table);
        let view = table.pane.view();
        table.catch_up((0, 0));
        let unheard = |code| {
            let key = Event::Key(KeyEvent::new(code, Mods::NONE));
            table.pane.with_kernel(|kernel| kernel.event(view, key));
            !table.pane.take_unheard().is_empty()
        };
        // One row, one column: each of these is at an edge.
        for code in [
            KeyCode::Char('h'),
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char('l'),
            KeyCode::Left,
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Right,
        ] {
            assert!(!unheard(code), "{code:?}");
        }
        assert!(unheard(KeyCode::F(9)), "one it has no use for");
    }

    #[test]
    fn an_action_s_form_takes_what_is_typed_and_is_told_with_it() {
        let told = told(&[
            (KeyCode::Char('a'), Mods::NONE),
            (KeyCode::Char('e'), Mods::NONE),
            (KeyCode::Char('X'), Mods::NONE),
            (KeyCode::Char('s'), Mods::CTRL),
        ]);
        let Some(action) = told.iter().find(|event| event["event"] == "action") else {
            panic!("an action: {told:?}");
        };
        assert_eq!(action["values"]["name"], "RedX");
    }

    #[test]
    fn esc_leaves_an_action_s_form_untold_and_the_table_hears_keys_again() {
        let told = told(&[
            (KeyCode::Char('a'), Mods::NONE),
            (KeyCode::Char('e'), Mods::NONE),
            (KeyCode::Char('X'), Mods::NONE),
            (KeyCode::Esc, Mods::NONE),
            (KeyCode::Enter, Mods::NONE),
        ]);
        assert!(told.iter().all(|event| event["event"] != "action"));
        assert!(told.iter().any(|event| event["event"] == "pick"));
    }

    #[test]
    fn a_key_the_table_leaves_starts_no_mode_of_the_tree_s() {
        let (mut rows, changes) = Rows::new();
        let row = |key: &str| json!({"key": key, "name": key});
        let schema = json!({"schema": {"columns": ["name"]}});
        assert_eq!(rows.apply(schema, ""), Ok(()));
        let all = json!({"rows": [row("a"), row("b"), row("c"), row("d")]});
        assert_eq!(rows.apply(all, ""), Ok(()));
        let mut table = TableView::new("t", changes, &Arc::new(Shell::default()), |table| table);
        let view = table.pane.view();
        table.catch_up((0, 0));
        // Alt+r is the tree's resizing, which would take the j.
        for (code, mods) in [('r', Mods::ALT), ('j', Mods::NONE)] {
            let key = Event::Key(KeyEvent::new(KeyCode::Char(code), mods));
            table.pane.with_kernel(|kernel| kernel.event(view, key));
            table.catch_up((0, 0));
        }
        assert_eq!(table.selected().as_deref(), Some("b"));
    }
}
