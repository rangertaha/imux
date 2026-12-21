//! A timeline: a fortnight of news on a vertical time axis, two sources
//! side by side: each day's stories a card (a table: title, source; one
//! story a thin line), and the events (two strikes spanning days, a
//! port closure a moment) in a lane of their own.
//!
//! `j` / `k` scroll, `Tab` / `Shift+Tab` go card to card, `Enter` into a
//! card's rows and `Esc` out, `+` / `-` zoom, `q` quits. Until ctm-app's
//! runner lands, it drives the terminal itself with ratatui.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::time::Duration;

use i3tui_tiles::Theme;
use imux_widgets::timeline::{Entry, Source, Timeline, TimelineView};
use ratatui::crossterm::event::{self, Event, KeyCode};
use ratatui::layout::{Constraint, Layout};
use ratatui::text::Line;

/// A day, an hour, in seconds.
const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;

fn main() -> std::io::Result<()> {
    let theme = Theme::default();
    // 2026-11-16, 00:00 UTC.
    let start = 20_773 * DAY;
    let mut timeline = Timeline::new();
    timeline.set_sources(vec![
        Source {
            name: "stories".to_owned(),
            columns: vec!["title".to_owned(), "source".to_owned()],
            entries: stories(start),
        },
        Source {
            name: "events".to_owned(),
            columns: vec!["what".to_owned()],
            entries: events(start),
        },
    ]);
    timeline.go_to(start);
    let mut terminal = ratatui::init();
    let result = loop {
        let drawn = terminal.draw(|frame| {
            let [title, body] =
                Layout::vertical([Constraint::Length(2), Constraint::Min(3)]).areas(frame.area());
            frame.render_widget(
                Line::from(format!(
                    "ctm-widgets: a timeline by the {} · j k scroll · Tab card · \
                     Enter rows · + - zoom · q quits",
                    timeline.step().name()
                )),
                title,
            );
            frame.render_widget(TimelineView::new(&timeline, &theme), body);
        });
        if let Err(err) = drawn {
            break Err(err);
        }
        match event::poll(Duration::from_millis(200)) {
            Ok(true) => {
                let Ok(Event::Key(key)) = event::read() else {
                    continue;
                };
                match key.code {
                    KeyCode::Char('q') => break Ok(()),
                    KeyCode::Char('j') | KeyCode::Down => {
                        if !timeline.step_row(true) {
                            timeline.scroll(1);
                        }
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        if !timeline.step_row(false) {
                            timeline.scroll(-1);
                        }
                    }
                    KeyCode::Tab => {
                        timeline.next_card(true);
                    }
                    KeyCode::BackTab => {
                        timeline.next_card(false);
                    }
                    KeyCode::Enter => {
                        timeline.enter();
                    }
                    KeyCode::Esc => {
                        timeline.leave();
                    }
                    KeyCode::Char('+') => {
                        timeline.zoom(true);
                    }
                    KeyCode::Char('-') => {
                        timeline.zoom(false);
                    }
                    _ => {}
                }
            }
            Ok(false) => {}
            Err(err) => break Err(err),
        }
    };
    ratatui::restore();
    result
}

/// A fortnight's stories from `start`, one to four a day.
fn stories(start: i64) -> Vec<Entry> {
    let stories = [
        ("Minister backs port deal", "Reuters"),
        ("Maersk reroutes Asia–Europe sailings", "Lloyd's List"),
        ("Santos strike talks resume", "Valor"),
        ("China freight index rises", "Caixin"),
        ("Nigeria signs LNG supply pact", "BusinessDay"),
        ("Sweden weighs Baltic port subsidy", "SVT"),
        ("Dockers walk out over night shifts", "Folha"),
    ];
    (0..14)
        .flat_map(|day| {
            let count = 1 + (day * 7 + 3) % 4;
            (0..count).map(move |n| (day, n))
        })
        .map(|(day, n)| {
            let (title, source) = stories[usize::try_from((day + n) % 7).unwrap_or(0)];
            Entry::at(
                format!("story:{day}:{n}"),
                start + day * DAY + (8 + n * 3) * HOUR,
                vec![title.to_owned(), source.to_owned()],
            )
        })
        .collect()
}

/// Two strikes that span days, and a port closed for a moment.
fn events(start: i64) -> Vec<Entry> {
    vec![
        Entry::span(
            "event:santos",
            start + 2 * DAY,
            start + 6 * DAY,
            vec!["Santos dock strike".to_owned()],
        ),
        Entry::at(
            "event:busan",
            start + 7 * DAY + 6 * HOUR,
            vec!["Busan port closed: typhoon".to_owned()],
        ),
        Entry::span(
            "event:rotterdam",
            start + 9 * DAY,
            start + 11 * DAY,
            vec!["Rotterdam pilots' strike".to_owned()],
        ),
    ]
}
