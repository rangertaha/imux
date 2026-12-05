//! What is drawn around a pane's content, the component's own drawing:
//! which lines show, and how a key is written short. One place draws
//! around every pane (here and `statusline.rs`), so a component draws
//! its content and nothing else.

/// Which panes' lines show (`:set borders`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Outline {
    /// What the focus is on alone: its outline in the accent, every
    /// other line faint, the titles kept.
    #[default]
    Focus,
    /// Every pane's, as each pane's mode draws them.
    All,
}

impl Outline {
    /// The setting named `name` (`focus`, `all`).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "focus" => Some(Self::Focus),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

pub use crate::config::Bars;

/// A key as a status bar shows it: short (`⏎`, `Del`).
#[must_use]
pub(crate) fn key_text(keys: &str) -> String {
    keys.replace("Return", "⏎")
        .replace("Delete", "Del")
        .replace("Escape", "Esc")
        .replace("Backspace", "⌫")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_held_by_its_pin_else_by_the_setting() {
        assert!(Bars::Focused.holds(None));
        assert!(!Bars::Off.holds(None));
        assert!(Bars::Off.holds(Some(true)), "pinned on");
        assert!(!Bars::All.holds(Some(false)), "pinned off");
        assert!(Bars::Focused.whole(true) && !Bars::Focused.whole(false));
        assert!(Bars::All.whole(false));
        assert_eq!(key_text("Return"), "⏎");
    }
}
