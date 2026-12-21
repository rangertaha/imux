//! Feedback: a spinner, gauges, toasts and dialogs, live.
//!
//! `i` `o` `w` `e` say a toast of each level, Esc takes the newest off;
//! `a` an alert, `c` a dangerous confirm, `p` a prompt (Tab, Enter, Esc
//! in them, their answer a toast); `q` quits. It drives the terminal
//! itself with ratatui.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::time::{Duration, Instant};

use i3tui_tiles::Theme;
use imux_widgets::dialog::{Answer, Dialog, DialogView};
use imux_widgets::gauge::{Gauge, GaugeView};
use imux_widgets::spinner::{Spinner, SpinnerView, Style};
use imux_widgets::toast::{Level, Toasts, ToastsView};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;

/// What the example shows, and the dialog open, if any.
struct Demo {
    theme: Theme,
    start: Instant,
    spinners: [(Spinner, &'static str); 3],
    gauges: [Gauge; 3],
    toasts: Toasts,
    dialog: Option<Dialog>,
}

impl Demo {
    fn new() -> Self {
        let start = Instant::now();
        Self {
            theme: Theme::default(),
            start,
            spinners: [
                (Spinner::new(Style::Dots, start), "Reading the feed"),
                (Spinner::new(Style::Circle, start), "Indexing"),
                (Spinner::new(Style::Line, start), "Exporting"),
            ],
            gauges: [
                Gauge::new("disk", 0.0, 100.0)
                    .unit("%")
                    .warn_at(80.0)
                    .danger_at(95.0),
                Gauge::new("battery", 0.0, 100.0)
                    .unit("%")
                    .warn_at(20.0)
                    .danger_at(8.0)
                    .falling(),
                Gauge::new("cpu", 20.0, 100.0)
                    .unit(" °C")
                    .warn_at(70.0)
                    .danger_at(85.0),
            ],
            toasts: Toasts::default(),
            dialog: None,
        }
    }

    /// The readings and toasts as they are at `now`.
    fn tick(&mut self, now: Instant) {
        let secs = now.duration_since(self.start).as_secs_f64();
        self.gauges[0].set((secs * 4.0) % 100.0);
        self.gauges[1].set(100.0 - (secs * 3.0) % 100.0);
        self.gauges[2].set(55.0 + 35.0 * (secs / 3.0).sin());
        self.toasts.tick(now);
    }

    fn draw(&self, frame: &mut Frame<'_>, now: Instant) {
        let theme = &self.theme;
        let [title, spin, _, gauges, _, big, _] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Fill(1),
        ])
        .areas(frame.area());
        frame.render_widget(
            Line::from("feedback: i o w e toasts · Esc · a c p dialogs · q quits"),
            title,
        );
        let lines = Layout::vertical([Constraint::Length(1); 3]).split(spin);
        for ((spinner, label), at) in self.spinners.iter().zip(lines.iter()) {
            frame.render_widget(SpinnerView::new(spinner, theme, now).label(label), *at);
        }
        let lines = Layout::vertical([Constraint::Length(1); 3]).split(gauges);
        for (gauge, at) in self.gauges.iter().zip(lines.iter()) {
            frame.render_widget(GaugeView::new(gauge, theme), narrow(*at, 50));
        }
        // Three lines: the reading large above its bar.
        frame.render_widget(GaugeView::new(&self.gauges[2], theme), narrow(big, 30));
        frame.render_widget(ToastsView::new(&self.toasts, theme), frame.area());
        if let Some(dialog) = &self.dialog {
            let view = DialogView::new(dialog, theme);
            if let Some(cursor) = view.cursor(frame.area()) {
                frame.set_cursor_position(cursor);
            }
            frame.render_widget(view, frame.area());
        }
    }

    /// A key while a dialog is open: its answer, a toast.
    fn on_dialog_key(&mut self, code: KeyCode) {
        let Some(open) = &mut self.dialog else {
            return;
        };
        let answer = match code {
            KeyCode::Enter => open.enter(),
            KeyCode::Esc => open.escape(),
            KeyCode::Tab => return open.next_button(),
            KeyCode::Backspace => return open.backspace(),
            KeyCode::Left | KeyCode::Right => return open.step_cursor(code == KeyCode::Right),
            KeyCode::Char(c) => return open.type_char(c),
            _ => return,
        };
        self.dialog = None;
        let said = match answer {
            Answer::Ok => "seen".to_owned(),
            Answer::Yes => "deleted (not really)".to_owned(),
            Answer::No => "kept".to_owned(),
            Answer::Text(text) => format!("renamed to {text}"),
            Answer::Cancel => "cancelled".to_owned(),
        };
        self.toasts.push(Level::Info, &said, Instant::now());
    }

    /// A key: whether to quit.
    fn on_key(&mut self, code: KeyCode) -> bool {
        if self.dialog.is_some() {
            self.on_dialog_key(code);
            return false;
        }
        let now = Instant::now();
        let toast = |level, text| (level, text);
        let said = match code {
            KeyCode::Char('q') => return true,
            KeyCode::Char('i') => Some(toast(Level::Info, "a new story names Ada Okafor")),
            KeyCode::Char('o') => Some(toast(Level::Ok, "saved")),
            KeyCode::Char('w') => Some(toast(Level::Warning, "the server is slow to answer")),
            KeyCode::Char('e') => Some(toast(Level::Error, "the export failed: disk full")),
            _ => None,
        };
        if let Some((level, text)) = said {
            self.toasts.push(level, text, now);
            return false;
        }
        self.dialog = match code {
            KeyCode::Esc => {
                self.toasts.dismiss_newest();
                None
            }
            KeyCode::Char('a') => Some(Dialog::alert(
                "About",
                "ctm-widgets: feedback. Toasts come and go; an error stays until Esc \
                 takes it off.",
            )),
            KeyCode::Char('c') => Some(
                Dialog::confirm(
                    "Delete",
                    "Delete Ada Okafor and every item's link to the entity? It cannot be \
                     undone.",
                )
                .dangerous(),
            ),
            KeyCode::Char('p') => Some(Dialog::prompt("Rename", "The workspace's name:", "news")),
            _ => None,
        };
        false
    }
}

/// `area`, at most `width` wide.
fn narrow(area: Rect, width: u16) -> Rect {
    Rect {
        width: area.width.min(width),
        ..area
    }
}

fn main() -> std::io::Result<()> {
    let mut demo = Demo::new();
    let mut terminal = ratatui::init();
    let result = loop {
        let now = Instant::now();
        demo.tick(now);
        if let Err(err) = terminal.draw(|frame| demo.draw(frame, now)) {
            break Err(err);
        }
        match event::poll(Duration::from_millis(40)) {
            Ok(true) => {
                if let Ok(Event::Key(key)) = event::read()
                    && key.kind == KeyEventKind::Press
                    && demo.on_key(key.code)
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
