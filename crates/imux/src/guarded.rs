//! Drawing that panics: caught, so a bug in what one screen shows does
//! not end the session and every program in it.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, PanicHookInfo, catch_unwind};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

thread_local! {
    /// Whether this thread is drawing, a panic of its caught.
    static DRAWING: Cell<bool> = const { Cell::new(false) };
    /// What the last panic caught said, and where it was.
    static LAST: RefCell<String> = const { RefCell::new(String::new()) };
    /// Whether that one was the first from its place.
    static NEW: Cell<bool> = const { Cell::new(false) };
    /// The places in the code a drawing panicked at.
    static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// A drawing that panicked.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Panicked {
    /// What it said, and where it was.
    pub(crate) why: String,
    /// Whether it is the first from its place in the code: a screen drawn
    /// again and again is told of once, whatever it says each time.
    pub(crate) new: bool,
}

/// Runs `draw`, its panic caught.
pub(crate) fn guarded<T>(draw: impl FnOnce() -> T) -> Result<T, Panicked> {
    DRAWING.set(true);
    let drawn = catch_unwind(AssertUnwindSafe(draw));
    DRAWING.set(false);
    drawn.map_err(|_| Panicked {
        why: LAST.with_borrow(Clone::clone),
        new: NEW.get(),
    })
}

/// For the panic hook: whether this panic is one of a drawing already
/// told of, so that it is not logged at every frame.
pub(crate) fn told_already(info: &PanicHookInfo<'_>) -> bool {
    if !DRAWING.get() {
        return false;
    }
    let said = info.payload_as_str().unwrap_or("a panic");
    let at = info
        .location()
        .map(|at| format!("{}:{}", at.file(), at.line()))
        .unwrap_or_default();
    LAST.set(format!("{said} ({at})"));
    let new = SEEN.with_borrow_mut(|seen| {
        let new = !seen.contains(&at);
        if new {
            seen.push(at);
        }
        new
    });
    NEW.set(new);
    !new
}

/// What a screen that cannot be drawn shows, whatever was half drawn.
pub(crate) fn in_its_place(why: &str, area: Rect, buf: &mut Buffer) {
    buf.reset();
    let lines = [
        "This screen cannot be drawn: a bug in imux.",
        "The session and its programs go on, and keys still work:",
        "go to another workspace, or close the pane that shows it.",
        "",
        why,
    ];
    for (y, line) in (area.top()..area.bottom()).zip(lines) {
        buf.set_stringn(area.x, y, line, usize::from(area.width), Style::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawing_that_panics_is_caught_and_told_of_once() {
        // The hook as the program installs it; other tests' panics go on
        // to the one before.
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !told_already(info) {
                before(info);
            }
        }));
        let backend = ratatui::backend::TestBackend::new(60, 6);
        let Ok(mut terminal) = ratatui::Terminal::new(backend);
        let bad = |frame: &mut ratatui::Frame<'_>, why: &str| {
            let area = frame.area();
            frame
                .buffer_mut()
                .set_string(0, 5, "half", Style::default());
            assert!(area.is_empty(), "{why}");
        };
        let mut news = Vec::new();
        for why in ["one", "one", "two"] {
            let drawn = guarded(|| terminal.draw(|frame| bad(frame, why)).map(drop));
            let Err(panicked) = drawn else {
                panic!("it panics");
            };
            assert!(panicked.why.starts_with(why), "{panicked:?}");
            assert!(panicked.why.contains("guarded.rs:"), "{panicked:?}");
            news.push(panicked.new);
        }
        assert_eq!(news, [true, false, false], "once a place");
        let other = guarded(|| assert!(news.is_empty(), "elsewhere"));
        assert!(other.is_err_and(|panicked| panicked.new));
        // The same terminal draws on, nothing half drawn left.
        let said = terminal.draw(|frame| in_its_place("why", frame.area(), frame.buffer_mut()));
        assert!(said.is_ok());
        let shown = terminal.backend().to_string();
        assert!(shown.contains("cannot be drawn"), "{shown}");
        assert!(shown.contains("why"), "{shown}");
        assert!(!shown.contains("half"), "{shown}");
        assert_eq!(guarded(|| 3), Ok(3));
    }
}
