//! Progress bars: determinate, a group lined up, and one with no total.
//!
//! Runs until every bar is done, or `q`. It drives the terminal itself
//! with ratatui: ctm-app, whose runner the other examples use, is built on
//! this crate (its gallery shows these bars in a pane).
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::time::{Duration, Instant};

use i3tui_tiles::Theme;
use imux_widgets::progress::{Progress, ProgressBar, ProgressGroup};
use ratatui::crossterm::event::{self, Event, KeyCode};
use ratatui::layout::{Constraint, Layout};
use ratatui::text::Line;

fn main() -> std::io::Result<()> {
    let theme = Theme::default();
    let start = Instant::now();
    let mut export = Progress::new("Exporting stories", Some(2_400), start);
    let mut index = Progress::new("Indexing", Some(600), start);
    let mut group = vec![
        Progress::new("Topics", Some(120), start),
        Progress::new("Entities by source", Some(900), start),
        Progress::new("Places", Some(300), start),
    ];
    let mut reading = Progress::new("Reading the feed", None, start);
    let mut terminal = ratatui::init();
    let result = loop {
        let now = Instant::now();
        let secs = now.duration_since(start).as_secs_f64();
        // Each at its own pace, the index in bursts.
        export.set(steps(secs * 180.0, 2_400), now);
        index.set(steps((secs * 2.0).floor() * 50.0, 600), now);
        for (bar, pace) in group.iter_mut().zip([20.0, 110.0, 45.0]) {
            let total = bar.total().unwrap_or(0);
            bar.set(steps(secs * pace, total), now);
        }
        reading.set(steps(secs * 37.0, u64::MAX), now);
        let drawn = terminal.draw(|frame| {
            let [title, one, two, _, three, _, four] = Layout::vertical([
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(3),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(frame.area());
            frame.render_widget(Line::from("ctm-widgets: progress bars · q quits"), title);
            frame.render_widget(ProgressBar::new(&export, &theme, now), one);
            frame.render_widget(ProgressBar::new(&index, &theme, now), two);
            frame.render_widget(ProgressGroup::new(&group, &theme, now), three);
            frame.render_widget(ProgressBar::new(&reading, &theme, now), four);
        });
        if let Err(err) = drawn {
            break Err(err);
        }
        let all_done = export.is_done() && index.is_done() && group.iter().all(Progress::is_done);
        if all_done && secs > 1.0 {
            std::thread::sleep(Duration::from_millis(800));
            break Ok(());
        }
        match event::poll(Duration::from_millis(50)) {
            Ok(true) => {
                if let Ok(Event::Key(key)) = event::read()
                    && key.code == KeyCode::Char('q')
                {
                    break Ok(());
                }
            }
            Ok(false) => {}
            Err(err) => break Err(err),
        }
    };
    ratatui::restore();
    result
}

/// `count` items, whole, at most `total`.
fn steps(count: f64, total: u64) -> u64 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let count = count as u64;
    count.min(total)
}
