//! A headless harness for an [`Application`]'s tests: keys handed to it,
//! its screen drawn as text at a size, and a wait for the screen to show
//! something while its background work goes on. No terminal, no clock of
//! its own: the application is handed `Instant::now()` as the runner
//! would.
//!
//! ```
//! use ctm_app::Application;
//! use ctm_app::testing::{draw, type_text, until};
//!
//! /// A test of any application: a table opened by its command.
//! fn opens_people<T: Application>(app: &mut T) {
//!     type_text(app, ":open people");
//!     let shown = until(app, |app| draw(app, 100, 24), |shown| shown.contains("NAME"));
//!     assert!(shown.contains("people"));
//! }
//! ```

use std::time::{Duration, Instant};

use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Modifier;

use crate::Application;

/// How long [`until`] waits for the screen before it fails.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// Hands `app` the key `code` with `mods`.
pub fn key<T: Application>(app: &mut T, code: KeyCode, mods: KeyModifiers) {
    app.event(ctm::Event::Key(KeyEvent::new(code, mods)), Instant::now());
}

/// Hands `app` each of `codes`, no modifiers.
pub fn press<T: Application>(app: &mut T, codes: &[KeyCode]) {
    for code in codes {
        key(app, *code, KeyModifiers::NONE);
    }
}

/// Types `text` into `app`, a capital with Shift as a terminal sends it.
pub fn type_text<T: Application>(app: &mut T, text: &str) {
    for c in text.chars() {
        let mods = if c.is_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        key(app, KeyCode::Char(c), mods);
    }
}

/// `app`'s screen at `width` by `height`, as text: a line a row, each
/// trimmed at its end.
pub fn draw<T: Application>(app: &mut T, width: u16, height: u16) -> String {
    rows(app, width, height, false)
}

/// As [`draw`], a row drawn reversed (a cursor's row) ending in ` ▸`, so
/// a test can find it in the text.
pub fn draw_marked<T: Application>(app: &mut T, width: u16, height: u16) -> String {
    rows(app, width, height, true)
}

fn rows<T: Application>(app: &mut T, width: u16, height: u16, marked: bool) -> String {
    let Ok(mut terminal) = ratatui::Terminal::new(TestBackend::new(width, height));
    let drawn = terminal.draw(|frame| app.manager().view(frame));
    assert!(drawn.is_ok(), "drawn on a test terminal");
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            let text = (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned();
            let reversed =
                marked && (0..width).any(|x| buffer[(x, y)].modifier.contains(Modifier::REVERSED));
            if reversed {
                format!("{text} ▸")
            } else {
                text
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The screen once `ready` holds of it: `app` ticked and drawn by
/// `draw`, a moment apart, while its background work goes on, for up to
/// [`PATIENCE`]. A test waits on what it checks, not on one draw.
///
/// # Panics
///
/// When the screen never shows it, with the screen last drawn.
pub fn until<T: Application>(
    app: &mut T,
    mut draw: impl FnMut(&mut T) -> String,
    ready: impl Fn(&str) -> bool,
) -> String {
    let deadline = Instant::now() + PATIENCE;
    let mut shown = String::new();
    while Instant::now() < deadline {
        app.tick(Instant::now());
        shown = draw(app);
        if ready(&shown) {
            return shown;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the screen never showed it:\n{shown}");
}
