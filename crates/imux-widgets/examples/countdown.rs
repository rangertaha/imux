//! A countdown in large seven-segment digits; a bell at 10 s left and 0.
//!
//! From `COUNTDOWN` seconds (60 if not set): `COUNTDOWN=90 make
//! example-countdown`. Space pauses, r restarts, + and - add or take off
//! a minute, u counts up instead, . shows tenths, p the progress bar under
//! the digits, q quits. Until ctm-app's runner lands, it drives the
//! terminal itself with ratatui.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::io::Write as _;
use std::time::{Duration, Instant};

use i3tui_tiles::Theme;
use imux_widgets::timer::{Signal, Timer, TimerView};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::text::Line;

/// The rows the clock takes: its digits (five), the progress bar and the
/// caption under them.
const CLOCK_ROWS: u16 = 7;

/// The mark a bell rings at, before zero.
const WARNING: Duration = Duration::from_secs(10);

fn main() -> std::io::Result<()> {
    let seconds = std::env::var("COUNTDOWN")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(60);
    let from = Duration::from_secs(seconds);
    let theme = Theme::default();
    let new_countdown = |now| {
        let mut timer = Timer::countdown(from, now);
        timer.signal_at(WARNING);
        timer
    };
    let mut timer = new_countdown(Instant::now());
    let mut tenths = false;
    let mut bar = true;
    let mut said = String::from("counting down");
    let mut terminal = ratatui::init();
    let result = loop {
        let now = Instant::now();
        for signal in timer.tick(now) {
            // The terminal's bell: the app's own signal of choice.
            print!("\x07");
            let _ = std::io::stdout().flush();
            said = match signal {
                Signal::Zero => "zero".to_owned(),
                Signal::Mark(left) => format!("{} s left", left.as_secs()),
            };
        }
        let state = if timer.running() { "running" } else { "paused" };
        let caption = format!("{said} · {state}");
        let drawn = terminal.draw(|frame| {
            // A band seven rows high, centred: digits five rows tall, the
            // bar and the caption, whatever the terminal's size.
            let [_, clock, _, keys] = Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(CLOCK_ROWS),
                Constraint::Fill(1),
                Constraint::Length(1),
            ])
            .areas(frame.area());
            frame.render_widget(
                TimerView::new(&timer, &theme, now)
                    .tenths(tenths)
                    .progress(bar)
                    .label(&caption),
                clock,
            );
            frame.render_widget(
                Line::from(
                    "Space pause · r restart · + / - a minute · u up · t tenths · p bar · q quit",
                )
                .centered(),
                keys,
            );
        });
        if let Err(err) = drawn {
            break Err(err);
        }
        match event::poll(Duration::from_millis(50)) {
            Ok(true) => {
                let Ok(Event::Key(key)) = event::read() else {
                    continue;
                };
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                let now = Instant::now();
                match key.code {
                    KeyCode::Char('q') => break Ok(()),
                    KeyCode::Char(' ') => timer.toggle(now),
                    KeyCode::Char('r') => {
                        timer.restart(now);
                        "restarted".clone_into(&mut said);
                    }
                    KeyCode::Char('+') => timer.add(Duration::from_secs(60), now),
                    KeyCode::Char('-') => timer.take(Duration::from_secs(60), now),
                    KeyCode::Char('.') => tenths = !tenths,
                    KeyCode::Char('p') => bar = !bar,
                    KeyCode::Char('u') => {
                        timer = if timer.counts_down() {
                            "counting up".clone_into(&mut said);
                            Timer::stopwatch(now)
                        } else {
                            "counting down".clone_into(&mut said);
                            new_countdown(now)
                        };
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
