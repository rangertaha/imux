use i3tui_tiles::{Chord, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::json;

use super::{Event, Tab, Table, colours};
use crate::input::Value;

fn press(table: &mut Table, keys: &str) {
    for key in keys.split_whitespace() {
        let Ok(chord) = key.parse::<Chord>() else {
            panic!("{key} reads");
        };
        table.key(chord);
    }
}

fn prices() -> Table {
    let mut table = Table::new(Theme::default());
    let messages = [
        json!({"schema": {
            "title": "Prices",
            "columns": [
                {"key": "ticker", "name": "Ticker"},
                {"key": "price", "name": "Price", "type": "number"},
            ],
            "actions": [
                {"key": "b", "name": "Buy", "intent": "fdc3.Trade", "fields": [
                    {"name": "qty", "label": "Qty", "type": "number", "min": 1, "max": 9,
                     "required": true, "message": "Qty must be from 1 to 9"},
                    {"name": "note", "label": "Note", "type": "text"},
                ]},
                {"key": "w", "name": "Watch"},
            ],
        }}),
        json!({"rows": [
            {"key": "a", "ticker": "AAPL", "price": 190.5, "context": {"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}},
            {"key": "m", "ticker": "MSFT", "price": 410},
            {"key": "g", "ticker": "GOOG", "price": 150},
        ]}),
    ];
    for message in &messages {
        assert_eq!(table.apply(message, "09:30:00"), Ok(()));
    }
    table
}

fn screen(table: &mut Table, width: u16, height: u16) -> (Vec<String>, Option<Position>) {
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    table.render(area, &mut buf);
    let lines = (0..height)
        .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect();
    (lines, table.typing())
}

#[test]
fn it_draws_the_headings_rows_marks_and_bar() {
    let mut table = prices();
    let (lines, _) = screen(&mut table, 40, 6);
    assert!(lines[0].starts_with("Ticker"), "{lines:?}");
    assert!(lines[0].ends_with('M'), "the menu's mark: {lines:?}");
    assert!(
        lines[1].starts_with("AAPL") && lines[1].ends_with('A'),
        "{lines:?}"
    );
    assert!(lines[5].contains("Prices · -/3"), "{lines:?}");
}

#[test]
fn k_reaches_the_headings_where_s_sorts_and_the_cursor_keeps_its_row() {
    let mut table = prices();
    press(&mut table, "j l");
    assert_eq!(table.cursor().row, Some(0));
    press(&mut table, "s");
    assert!(
        matches!(table.take_events()[..], [Event::Say(_)]),
        "s on a row says why not"
    );
    press(&mut table, "k s");
    assert_eq!(table.model().sort(), Some(("price", true)));
    let (lines, _) = screen(&mut table, 40, 6);
    assert!(lines[1].starts_with("GOOG"), "cheapest first: {lines:?}");
    press(&mut table, "j j Return");
    let events = table.take_events();
    let [Event::Pick(row)] = &events[..] else {
        panic!("a pick: {events:?}");
    };
    assert_eq!(row.key, "a", "AAPL, second cheapest");
    assert!(row.context.is_some(), "its FDC3 context goes with it");
    // The rows change under it: the cursor stays on AAPL.
    table
        .apply(&json!({"upsert": [{"key": "a", "price": 1}]}), "09:31:00")
        .ok();
    assert_eq!(table.cursor().row, Some(0), "AAPL went first");
}

#[test]
fn an_action_s_form_is_checked_then_sent_with_its_values_and_intent() {
    let mut table = prices();
    press(&mut table, "j a");
    assert!(table.has_popup());
    press(&mut table, "b");
    press(&mut table, "1 2 ctrl+s");
    let events = table.take_events();
    assert_eq!(
        events,
        vec![Event::Say("Qty must be from 1 to 9".to_owned())],
        "the source's words"
    );
    let (lines, at) = screen(&mut table, 50, 14);
    assert!(
        lines.iter().any(|line| line.contains("Buy parameters")),
        "{lines:?}"
    );
    assert!(at.is_some(), "typing goes in Qty");
    press(&mut table, "BackSpace Tab h i Return t h e r e ctrl+s");
    let events = table.take_events();
    let [
        Event::Action {
            action,
            intent,
            row,
            values,
            ..
        },
    ] = &events[..]
    else {
        panic!("an action: {events:?}");
    };
    assert_eq!(
        (*action, intent.as_deref(), row.key.as_str()),
        ('b', Some("fdc3.Trade"), "a")
    );
    assert_eq!(
        values,
        &vec![
            ("qty".to_owned(), Value::Number(1.0)),
            ("note".to_owned(), Value::Text("hi\nthere".to_owned())),
        ]
    );
    assert!(!table.has_popup());
    press(&mut table, "a w");
    assert!(
        matches!(table.take_events()[..], [Event::Action { action: 'w', .. }]),
        "no form: at once"
    );
}

#[test]
fn the_menu_reorders_hides_and_sorts_columns_and_lists_alerts() {
    let mut table = prices();
    press(&mut table, "m");
    let (lines, _) = screen(&mut table, 72, 16);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("Order") && line.contains("Mean")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.contains("Price") && line.contains("250")),
        "the mean: {lines:?}"
    );
    press(&mut table, "j h");
    assert_eq!(table.model().order(), ["price", "ticker"]);
    press(&mut table, "j Return");
    assert!(table.model().is_hidden("ticker"));
    press(&mut table, "Escape");
    let (lines, _) = screen(&mut table, 40, 6);
    assert!(
        lines[0].trim_start().starts_with("Price") && !lines[0].contains("Ticker"),
        "{lines:?}"
    );
    table
        .apply(
            &json!({"alert": {"level": "warn", "text": "MSFT halted", "row": "m"}}),
            "09:32:00",
        )
        .ok();
    table.open_menu(Tab::Alerts);
    let (lines, _) = screen(&mut table, 72, 16);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("09:32:00 warn") && line.contains("MSFT halted [m]")),
        "{lines:?}"
    );
    press(&mut table, "Return");
    assert!(!table.has_popup());
    assert_eq!(table.position(), "2/3", "on MSFT");
}

#[test]
fn clicks_reach_the_marks_headings_rows_and_tabs() {
    let mut table = prices();
    screen(&mut table, 40, 6);
    table.click(Position::new(0, 2));
    assert_eq!(table.cursor().row, Some(1));
    table.click(Position::new(39, 2));
    assert!(table.has_popup(), "a row's A: its actions");
    let (_, _) = screen(&mut table, 40, 6);
    table.click(Position::new(0, 0));
    assert!(!table.has_popup(), "a click outside closes them");
    screen(&mut table, 40, 6);
    table.click(Position::new(39, 0));
    let (lines, _) = screen(&mut table, 40, 12);
    assert!(
        lines.iter().any(|line| line.contains("Table menu")),
        "{lines:?}"
    );
}

#[test]
fn a_huge_table_draws_only_what_is_in_sight() {
    let mut table = prices();
    let rows: Vec<_> = (0..50_000)
        .map(|n| json!({"key": n.to_string(), "ticker": format!("T{n}"), "price": n}))
        .collect();
    table.apply(&json!({"rows": rows}), "09:33:00").ok();
    press(&mut table, "G");
    let (lines, _) = screen(&mut table, 40, 8);
    assert!(lines[6].starts_with("T49999"), "{lines:?}");
    assert!(lines[7].contains("50000/50000"), "{lines:?}");
    // Only the rows scroll: the headings stay on the top line.
    assert!(lines[0].starts_with("Ticker"), "{lines:?}");
    for _ in 0..3 {
        table.scroll(false);
    }
    let (scrolled, _) = screen(&mut table, 40, 8);
    assert!(
        scrolled[0].starts_with("Ticker") && scrolled[1] != lines[1],
        "{scrolled:?}"
    );
}

#[test]
fn a_field_from_a_column_begins_with_the_rows_cell() {
    let mut table = prices();
    let schema = json!({"schema": {
        "columns": [{"key": "ticker", "name": "Ticker"}, {"key": "price", "name": "Price", "type": "number"}],
        "actions": [{"key": "e", "name": "Edit", "fields": [
            {"name": "ticker", "label": "Ticker", "from": "ticker", "default": "none"},
            {"name": "note", "label": "Note", "from": "missing", "default": "kept"},
        ]}],
    }});
    assert_eq!(table.apply(&schema, "09:30:00"), Ok(()));
    press(&mut table, "j j a e ctrl+s");
    let events = table.take_events();
    let [Event::Action { row, values, .. }] = &events[..] else {
        panic!("an action: {events:?}");
    };
    assert_eq!(row.key, "m");
    assert_eq!(
        values,
        &vec![
            ("ticker".to_owned(), Value::Text("MSFT".to_owned())),
            ("note".to_owned(), Value::Text("kept".to_owned())),
        ],
        "the row's cell, else the default"
    );
}

/// A ticking quotes table: a price that ticks, a change by its sign, a
/// bid side, a row's highlight.
fn quotes() -> Table {
    let mut table = Table::new(Theme::default());
    let messages = [
        json!({"schema": {"columns": [
            {"key": "sym", "name": "Sym"},
            {"key": "last", "name": "Last", "type": "number", "trend": true},
            {"key": "chg", "name": "Chg", "type": "number", "sign": true},
            {"key": "bid", "name": "Bid", "type": "number", "tone": "bid"},
        ]}}),
        json!({"rows": [
            {"key": "a", "sym": "AAPL", "last": 100, "chg": 1.5, "bid": 99},
            {"key": "m", "sym": "MSFT", "last": 200, "chg": -2, "bid": 199, "highlight": "warn"},
        ]}),
    ];
    for message in &messages {
        assert_eq!(table.apply(message, "09:30:00"), Ok(()));
    }
    table
}

/// The cell at `x`, `y` as drawn: its symbol, text colour and ground.
fn cell_at(
    table: &mut Table,
    x: u16,
    y: u16,
) -> (String, ratatui::style::Color, ratatui::style::Color) {
    let area = Rect::new(0, 0, 40, 6);
    let mut buf = Buffer::empty(area);
    table.render(area, &mut buf);
    let cell = &buf[(x, y)];
    (cell.symbol().to_owned(), cell.fg, cell.bg)
}

#[test]
fn prices_tick_up_and_down_in_the_colour_code_and_flash() {
    use super::colours;
    use ratatui::style::Color;
    let mut table = quotes();
    let (lines, _) = screen(&mut table, 40, 6);
    // The text's ground is the terminal's own: the table is see-through.
    assert_eq!(cell_at(&mut table, 0, 1).2, Color::Reset, "{lines:?}");
    // Not ticked yet: no arrow, plain.
    assert!(
        !lines[1].contains('▲') && !lines[1].contains('▼'),
        "{lines:?}"
    );
    // A change's sign: up green, down red; the bid column green.
    let chg = lines[0].find("Chg").unwrap_or_default();
    let chg = u16::try_from(chg).unwrap_or_default() + 2;
    assert_eq!(cell_at(&mut table, chg, 1).1, colours::UP);
    assert_eq!(
        cell_at(&mut table, 0, 2).2,
        colours::WARN_GROUND,
        "a warn row"
    );
    assert_eq!(
        cell_at(&mut table, 38, 2).2,
        colours::WARN_GROUND,
        "highlighted to the marks"
    );
    assert_eq!(
        table.apply(
            &json!({"upsert": [{"key": "a", "last": 101}, {"key": "m", "last": 199}]}),
            "09:30:01"
        ),
        Ok(())
    );
    let (lines, _) = screen(&mut table, 40, 6);
    assert!(lines[1].contains("101▲"), "{lines:?}");
    assert!(lines[2].contains("199▼"), "{lines:?}");
    let last = u16::try_from(lines[1].find("101").unwrap_or_default()).unwrap_or_default();
    assert_eq!(
        cell_at(&mut table, last, 1).2,
        colours::FLASH_UP,
        "flashing"
    );
    assert!(!table.flash_ended(), "the flash lasts");
    // The same price again is no tick: the arrow stays as it was.
    assert_eq!(
        table.apply(&json!({"upsert": [{"key": "a", "last": 101}]}), "09:30:02"),
        Ok(())
    );
    let (lines, _) = screen(&mut table, 40, 6);
    assert!(lines[1].contains("101▲"), "{lines:?}");
    // A highlight taken away with null; red-up swaps the colours.
    assert_eq!(
        table.apply(
            &json!({"upsert": [{"key": "m", "highlight": null}]}),
            "09:30:03"
        ),
        Ok(())
    );
    assert_eq!(cell_at(&mut table, 0, 2).2, Color::Reset);
    assert!(
        table
            .apply(
                &json!({"rows": [{"key": "x", "highlight": "purple"}]}),
                "09:30:04"
            )
            .is_err(),
        "a tone not in the code"
    );
}

#[test]
fn red_up_draws_gains_red_as_eastern_markets_do() {
    use super::colours;
    let mut table = quotes();
    let schema = json!({"schema": {"colours": "red-up", "columns": [
        {"key": "sym", "name": "Sym"},
        {"key": "chg", "name": "Chg", "type": "number", "sign": true},
    ]}});
    assert_eq!(table.apply(&schema, "09:30:00"), Ok(()));
    let (lines, _) = screen(&mut table, 40, 6);
    let chg = u16::try_from(lines[0].find("Chg").unwrap_or_default()).unwrap_or_default() + 2;
    assert_eq!(cell_at(&mut table, chg, 1).1, colours::DOWN, "{lines:?}");
}

#[test]
fn the_headings_sit_on_a_band_and_a_pane_not_focused_draws_no_bar() {
    let mut table = prices();
    // The headings' band runs to the marks, past the last heading.
    for x in [0, 30] {
        let (_, fg, bg) = cell_at(&mut table, x, 0);
        assert_eq!(bg, colours::HEADING_GROUND, "at {x}");
        if x == 0 {
            assert_eq!(fg, colours::HEADING);
        }
    }
    // Not focused: no bar, its row given to the rows.
    table.show_bar(false);
    let (lines, _) = screen(&mut table, 40, 4);
    assert!(lines[3].starts_with("GOOG"), "{lines:?}");
    assert!(
        !lines.iter().any(|line| line.contains("Prices")),
        "{lines:?}"
    );
    table.show_bar(true);
    let (lines, _) = screen(&mut table, 40, 4);
    assert!(lines[3].contains("Prices"), "{lines:?}");
}

#[test]
fn an_action_s_form_takes_clicks_on_its_fields_and_buttons() {
    let mut table = prices();
    press(&mut table, "j a b");
    let (lines, _) = screen(&mut table, 50, 14);
    let find = |text: &str| -> Position {
        lines
            .iter()
            .enumerate()
            .find_map(|(y, line)| {
                line.find(text).map(|x| {
                    let x = line[..x].chars().count();
                    Position::new(
                        u16::try_from(x).unwrap_or(0) + 2,
                        u16::try_from(y).unwrap_or(0),
                    )
                })
            })
            .unwrap_or_else(|| panic!("{text} drawn: {lines:?}"))
    };
    let (submit, cancel) = (find("[ Submit ]"), find("[ Cancel ]"));
    // Submit with Qty empty: refused, the form stays.
    table.click(submit);
    assert!(table.has_popup());
    assert!(matches!(table.take_events()[..], [Event::Say(_)]));
    // A click on Qty puts typing there; Submit sends it.
    table.click(find("Qty"));
    press(&mut table, "3");
    let _ = screen(&mut table, 50, 14);
    table.click(submit);
    assert!(!table.has_popup(), "submitted");
    assert!(matches!(
        table.take_events()[..],
        [Event::Action { action: 'b', .. }]
    ));
    // Cancel closes it, nothing sent.
    press(&mut table, "a b");
    let _ = screen(&mut table, 50, 14);
    table.click(cancel);
    assert!(!table.has_popup());
    assert_eq!(table.take_events(), Vec::new());
}

#[test]
fn the_input_tab_lists_its_sources_and_asks_for_one_s_pane_or_script() {
    let mut table = prices();
    table.set_input(vec!["JSON lines to: feed".to_owned()]);
    table.set_sources(vec![
        super::Source {
            name: "tail".to_owned(),
            detail: "pid 7".to_owned(),
            script: None,
            in_pane: false,
        },
        super::Source {
            name: "market.py".to_owned(),
            detail: "pid 9 · in a pane".to_owned(),
            script: Some("/src/market.py".to_owned()),
            in_pane: true,
        },
    ]);
    table.open_menu(Tab::Input);
    let (lines, _) = screen(&mut table, 80, 16);
    let all = lines.join("\n");
    assert!(all.contains("Inputs (Enter: its pane"), "{all}");
    assert!(all.contains("● market.py"), "{all}");
    assert!(all.contains("/src/market.py"), "{all}");
    press(&mut table, "e");
    assert_eq!(
        table.take_events(),
        vec![Event::Say("tail runs no script file".to_owned())]
    );
    press(&mut table, "j e");
    assert_eq!(
        table.take_events(),
        vec![Event::Source {
            source: 1,
            edit: true
        }]
    );
    table.open_menu(Tab::Input);
    // A click on the first source's row (under the line, a blank, the
    // heading), then Enter: it runs in no pane.
    let Some(row) = lines.iter().position(|line| line.contains("○ tail")) else {
        panic!("tail listed: {all}");
    };
    let Some(x) = lines[row]
        .find("○ tail")
        .map(|at| lines[row][..at].chars().count())
    else {
        panic!("its cells");
    };
    table.click(Position::new(
        u16::try_from(x).unwrap_or(0),
        u16::try_from(row).unwrap_or(0),
    ));
    press(&mut table, "Return");
    assert_eq!(
        table.take_events(),
        vec![Event::Say("tail runs in no pane here".to_owned())]
    );
}

#[test]
fn a_table_without_its_menu_actions_and_status_draws_and_takes_none() {
    let mut holders = std::mem::replace(&mut prices(), Table::new(Theme::default()))
        .with_menu(false)
        .with_actions(false)
        .with_status(false);
    // As the source's schema says it.
    let mut sourced = Table::new(Theme::default());
    let schema = json!({"schema": {
        "columns": [{"key": "ticker", "name": "Ticker"}],
        "menu": false,
        "actions": false,
        "status": false,
    }});
    assert_eq!(sourced.apply(&schema, "09:30:00"), Ok(()));
    let rows = json!({"rows": [{"key": "a", "ticker": "AAPL"}]});
    assert_eq!(sourced.apply(&rows, "09:30:00"), Ok(()));
    for table in [&mut holders, &mut sourced] {
        press(table, "j");
        let (lines, _) = screen(table, 40, 6);
        assert!(!lines[0].ends_with('M'), "no menu's mark: {lines:?}");
        assert!(!lines[1].ends_with('A'), "no action's mark: {lines:?}");
        assert!(
            lines.iter().all(|line| !line.contains("hjkl")),
            "no status bar, focused as it is: {lines:?}"
        );
        assert!(
            !table.key(Chord::plain(i3tui_tiles::Key::Char('m'))),
            "m not its"
        );
        assert!(
            !table.key(Chord::plain(i3tui_tiles::Key::Char('a'))),
            "a not its"
        );
        table.open_menu(Tab::Columns);
        table.click(Position::new(39, 0));
        table.click(Position::new(39, 1));
        assert!(!table.has_popup(), "nothing opens");
        assert_eq!(table.take_events(), Vec::new());
    }
}

/// A context told over the channel moves the cursor to its row, as
/// sorted, and tells nothing back; one naming no row leaves it.
#[test]
fn a_context_told_moves_the_cursor_to_its_row_and_says_nothing() {
    let mut table = prices();
    let rows = json!({"upsert": [
        {"key": "m", "context": {"type": "fdc3.instrument", "id": {"ticker": "MSFT"}}},
        {"key": "g", "context": {"type": "fdc3.instrument", "id": {"ticker": "GOOG", "ISIN": "US02079K1079"}}},
    ]});
    assert_eq!(table.apply(&rows, "09:30:01"), Ok(()));
    press(&mut table, "j");
    assert_eq!(table.cursor().row, Some(0));
    let goog = json!({"type": "fdc3.instrument", "id": {"ISIN": "US02079K1079"}});
    assert!(table.go_to_context(&goog));
    assert_eq!(table.cursor().row, Some(2));
    // Sorted by price, up: GOOG first now, found where it is shown.
    table.model_mut().step_sort("price");
    assert!(table.go_to_context(&goog));
    assert_eq!(table.position(), "1/3");
    let msft = json!({"type": "fdc3.instrument", "id": {"ticker": "MSFT"}});
    assert!(table.go_to_context(&msft));
    assert_eq!(table.position(), "3/3");
    let other = json!({"type": "fdc3.instrument", "id": {"ticker": "TSLA"}});
    assert!(!table.go_to_context(&other));
    let currency = json!({"type": "fdc3.currency", "id": {"ticker": "MSFT"}});
    assert!(!table.go_to_context(&currency));
    assert_eq!(table.position(), "3/3");
    assert_eq!(table.take_events().len(), 0, "nothing told back");
}

#[test]
fn contexts_match_on_their_type_and_an_identifier_both_have() {
    use super::same_context;
    let a = json!({"type": "fdc3.instrument", "id": {"ticker": "AAPL"}});
    let b = json!({"type": "fdc3.instrument", "name": "Apple", "id": {"ticker": "AAPL", "ISIN": "US0378331005"}});
    assert!(same_context(&a, &b) && same_context(&b, &a));
    assert!(!same_context(
        &a,
        &json!({"type": "fdc3.instrument", "id": {"ticker": "MSFT"}})
    ));
    assert!(!same_context(
        &a,
        &json!({"type": "fdc3.contact", "id": {"ticker": "AAPL"}})
    ));
    let named = json!({"type": "fdc3.instrument", "name": "Apple"});
    assert!(same_context(
        &named,
        &json!({"type": "fdc3.instrument", "name": "Apple", "id": {}})
    ));
    assert!(!same_context(&json!({}), &json!({})));
}

/// A new sort, from the menu or the holder (`:sort`), keeps the cursor
/// on the row it was on, as rows sent do; a column hidden keeps it on
/// a column shown.
#[test]
fn a_new_sort_keeps_the_cursor_on_its_row() {
    let mut table = prices();
    press(&mut table, "j j");
    assert_eq!(table.row_key().as_deref(), Some("m"));
    // Price up: GOOG, AAPL, MSFT.
    table.step_sort("price");
    assert_eq!(table.row_key().as_deref(), Some("m"));
    assert_eq!(table.position(), "3/3");
    // `s` on the Columns tab: price down, MSFT first.
    table.open_menu(Tab::Columns);
    press(&mut table, "j s");
    assert_eq!(table.model().sort(), Some(("price", false)));
    assert_eq!(table.row_key().as_deref(), Some("m"));
    assert_eq!(table.position(), "1/3");
    press(&mut table, "l");
    table.toggle_hidden("price");
    assert_eq!(table.cursor().col, 0, "on the one column shown");
}

/// Trend cells' flashes are forgotten once ended or their row gone,
/// drawn or not: a table fed with no client attached never piles them
/// up.
#[test]
fn flashes_ended_or_of_rows_gone_never_pile_up_undrawn() {
    let mut table = Table::new(Theme::default());
    let schema = json!({"schema": {"columns": [
        {"key": "price", "type": "number", "trend": true},
    ]}});
    assert_eq!(table.apply(&schema, "09:30:00"), Ok(()));
    let old = json!({"rows": [{"key": "old", "price": 1}]});
    assert_eq!(table.apply(&old, "09:30:00"), Ok(()));
    let Some(long_ago) = std::time::Instant::now().checked_sub(colours::FLASH * 2) else {
        panic!("a clock that has run past a flash");
    };
    let ended = ("old".to_owned(), "price".to_owned());
    table.flashes.insert(ended.clone(), long_ago);
    for round in 0..50 {
        let keys: Vec<String> = (0..20).map(|n| format!("{round}-{n}")).collect();
        for price in [1, 2] {
            let rows: Vec<_> = keys
                .iter()
                .map(|key| json!({"key": key, "price": price}))
                .collect();
            assert_eq!(table.apply(&json!({"upsert": rows}), "09:30:01"), Ok(()));
        }
        assert_eq!(table.apply(&json!({"remove": keys}), "09:30:02"), Ok(()));
    }
    assert!(
        table.flashes.len() <= 2 * super::FLASHES_KEPT,
        "{} flashes kept",
        table.flashes.len()
    );
    assert!(
        !table.flashes.contains_key(&ended),
        "an ended one forgotten"
    );
}

#[test]
fn a_menu_in_a_table_too_short_for_it_draws_inside_its_buffer() {
    // Each tab, each height a table draws at, into a buffer of just the
    // table's size (as a map preview draws one): nothing past its edge.
    for tab in [Tab::Input, Tab::Columns, Tab::Alerts] {
        for bar in [false, true] {
            for height in 2..=8 {
                let mut table = prices();
                table.show_bar(bar);
                table.open_menu(tab);
                let (lines, _) = screen(&mut table, 8, height);
                assert_eq!(lines.len(), usize::from(height));
            }
        }
    }
}

#[test]
fn a_number_squeezed_shows_hashes_never_a_prefix_of_its_digits() {
    let mut table = Table::new(Theme::default());
    let messages = [
        json!({"schema": {"columns": [
            {"key": "ticker", "name": "Ticker"},
            {"key": "price", "name": "Price", "type": "number"},
        ]}}),
        json!({"rows": [{"key": "b", "ticker": "BTC", "price": 61200.5}]}),
    ];
    for message in &messages {
        assert_eq!(table.apply(message, "09:30:00"), Ok(()));
    }
    // Room for the ticker and two cells of the price, cut by the edge.
    let (lines, _) = screen(&mut table, 12, 3);
    let price: String = lines[1].chars().skip(8).take(2).collect();
    assert_eq!(price, "##", "{lines:?}");
    // With room, the number whole, from the right.
    let (lines, _) = screen(&mut table, 20, 3);
    assert!(lines[1].contains("61200.5"), "{lines:?}");
}

#[test]
fn lines_applied_together_keep_the_cursor_on_its_row_and_say_the_last_refused() {
    let mut table = prices();
    press(&mut table, "j j");
    assert_eq!(table.row_key().as_deref(), Some("m"));
    table.step_sort("price");
    let lines = vec![
        Ok(json!({"upsert": [{"key": "m", "price": 1}]})),
        Err("a line is not JSON".to_owned()),
        Ok(json!({"upsert": [{"key": "z", "ticker": "ZZZ", "price": 0.5}]})),
        Ok(json!({"nothing": 1})),
        Ok(json!({"upsert": [{"key": "g", "price": 2}]})),
    ];
    let refused = table.apply_lines(lines, "09:30:00");
    assert!(
        refused
            .as_deref()
            .is_some_and(|why| why.starts_with("nothing a table takes")),
        "{refused:?}"
    );
    assert_eq!(table.model().len(), 4);
    assert_eq!(table.row_key().as_deref(), Some("m"), "on its row, moved");
    assert_eq!(table.cursor().row, Some(1));
    assert_eq!(
        table.apply_lines(vec![Ok(json!({"status": "ok"}))], "09:30:00"),
        None
    );
}
