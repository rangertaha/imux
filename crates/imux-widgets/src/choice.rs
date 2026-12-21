//! Choices: checkboxes, a radio group, toggles, a multi-select list.
//!
//! [`Choices`] is the model: options, which are chosen, a cursor, and
//! whether one or many may be chosen. A radio group is one of
//! [`Pick::One`]; a multi-select list or a column of checkboxes is of
//! [`Pick::Many`]; a single checkbox or toggle is a [`Choices`] of one
//! option. [`ChoicesView`] draws them, each its mark ([`Look`]: `[x]`,
//! `(•)`, or a switch `━●`) and its label, the cursor's reversed when
//! focused. [`ChoicesWidget`] is a pane's part with its keys: `j` / `k`
//! move, Space chooses, `a` chooses all (many), `n` none.
//!
//! ```
//! use imux_widgets::choice::{Choices, Pick};
//!
//! let mut level = Choices::new(["error", "warn", "info"], Pick::One);
//! level.step(1);
//! level.toggle();
//! assert_eq!(level.chosen(), ["warn"]);
//! level.step(1);
//! level.toggle();
//! assert_eq!(level.chosen(), ["info"], "one at a time");
//! ```

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::widgets::Widget;

/// How many may be chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// One at most: choosing one takes the others off (a radio group).
    One,
    /// Any number (checkboxes, a multi-select list).
    Many,
}

/// How a choice's mark is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// `[x]` / `[ ]`.
    Check,
    /// `(•)` / `( )`.
    Radio,
    /// A switch: `━●` on, `○━` off.
    Toggle,
}

impl Look {
    /// Its mark, on or off, in Unicode or ASCII.
    #[must_use]
    pub const fn mark(self, on: bool, ascii: bool) -> &'static str {
        match (self, on, ascii) {
            (Self::Check, true, _) => "[x]",
            (Self::Check, false, _) => "[ ]",
            (Self::Radio, true, false) => "(•)",
            (Self::Radio, true, true) => "(*)",
            (Self::Radio, false, _) => "( )",
            (Self::Toggle, true, false) => "━●",
            (Self::Toggle, false, false) => "○━",
            (Self::Toggle, true, true) => "-O",
            (Self::Toggle, false, true) => "o-",
        }
    }
}

/// Options, which are chosen, a cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    options: Vec<String>,
    chosen: Vec<bool>,
    cursor: usize,
    pick: Pick,
}

impl Choices {
    /// `options`, none chosen, of `pick`.
    #[must_use]
    pub fn new<S: Into<String>>(options: impl IntoIterator<Item = S>, pick: Pick) -> Self {
        let options: Vec<String> = options.into_iter().map(Into::into).collect();
        Self {
            chosen: vec![false; options.len()],
            options,
            cursor: 0,
            pick,
        }
    }

    /// One option, `label`, chosen or not: a checkbox or a toggle.
    #[must_use]
    pub fn single(label: &str, on: bool) -> Self {
        let mut choices = Self::new([label], Pick::Many);
        choices.chosen[0] = on;
        choices
    }

    /// The options.
    #[must_use]
    pub fn options(&self) -> &[String] {
        &self.options
    }

    /// The cursor's option.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Whether option `at` is chosen.
    #[must_use]
    pub fn is_chosen(&self, at: usize) -> bool {
        self.chosen.get(at).copied().unwrap_or(false)
    }

    /// The chosen options, in order.
    #[must_use]
    pub fn chosen(&self) -> Vec<&str> {
        self.options
            .iter()
            .zip(&self.chosen)
            .filter(|(_, on)| **on)
            .map(|(option, _)| option.as_str())
            .collect()
    }

    /// Moves the cursor `by` options, held at the ends.
    pub fn step(&mut self, by: isize) {
        let last = self.options.len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(by).min(last);
    }

    /// Space: the cursor's option chosen or not (one of [`Pick::One`]:
    /// chosen, the others not).
    pub fn toggle(&mut self) {
        let at = self.cursor;
        if at >= self.options.len() {
            return;
        }
        match self.pick {
            Pick::Many => self.chosen[at] = !self.chosen[at],
            Pick::One => {
                let on = !self.chosen[at];
                self.chosen.iter_mut().for_each(|chosen| *chosen = false);
                self.chosen[at] = on;
            }
        }
    }

    /// Chooses every option (many), or none.
    pub fn choose_all(&mut self, on: bool) {
        if self.pick == Pick::Many || !on {
            self.chosen.iter_mut().for_each(|chosen| *chosen = on);
        }
    }

    /// Chooses the options named in `names`, and only them.
    pub fn set_chosen(&mut self, names: &[&str]) {
        for (option, chosen) in self.options.iter().zip(&mut self.chosen) {
            *chosen = names.contains(&option.as_str());
        }
        if self.pick == Pick::One
            && let Some(first) = self.chosen.iter().position(|on| *on)
        {
            self.chosen
                .iter_mut()
                .skip(first + 1)
                .for_each(|on| *on = false);
        }
    }
}

/// Draws [`Choices`], an option a line.
pub struct ChoicesView<'a> {
    choices: &'a Choices,
    theme: &'a Theme,
    look: Look,
    focused: bool,
}

impl<'a> ChoicesView<'a> {
    /// `choices` drawn with `look`'s marks, in `theme`.
    #[must_use]
    pub const fn new(choices: &'a Choices, look: Look, theme: &'a Theme) -> Self {
        Self {
            choices,
            theme,
            look,
            focused: false,
        }
    }

    /// Focused: the cursor's option reversed.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

impl Widget for ChoicesView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let ascii = self.theme.glyphs.cursor.is_ascii();
        let width = usize::from(area.width);
        // The cursor's option in sight.
        let rows = usize::from(area.height);
        let top = self.choices.cursor.saturating_sub(rows.saturating_sub(1));
        for (y, (at, option)) in
            (area.y..area.bottom()).zip(self.choices.options.iter().enumerate().skip(top))
        {
            let on = self.choices.is_chosen(at);
            let mark = self.look.mark(on, ascii);
            let mark_style = if on {
                Theme::coloured(self.theme.focused)
            } else {
                self.theme.dim()
            };
            let label_style = if self.focused && at == self.choices.cursor {
                self.theme.plain().add_modifier(Modifier::REVERSED)
            } else {
                self.theme.plain()
            };
            buf.set_stringn(area.x, y, mark, width, mark_style);
            let used = mark.chars().count() + 1;
            if width > used {
                buf.set_stringn(
                    area.x + u16::try_from(used).unwrap_or(0),
                    y,
                    option,
                    width - used,
                    label_style,
                );
            }
        }
    }
}

/// Choices as a part of a pane (a ctm widget), with its keys.
pub struct ChoicesWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    choices: Choices,
    look: Look,
    theme: Theme,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
    /// The rows last drawn: what half a page and a page move.
    page: usize,
}

impl<A: i3tui_tiles::App> ChoicesWidget<A> {
    /// `choices` drawn with `look`'s marks, in `theme`.
    #[must_use]
    pub fn new(choices: Choices, look: Look, theme: Theme) -> Self {
        Self {
            choices,
            look,
            theme,
            actions: std::rc::Rc::new(Self::actions()),
            page: 1,
        }
    }

    /// Its choices.
    #[must_use]
    pub const fn choices(&self) -> &Choices {
        &self.choices
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("choices")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(i3tui_tiles::keymap::row_navigation(), Self::moved)
            .bind(Bind::act("Space", "toggle", "chosen, or not"), Self::chose)
            .bind(Bind::act("a", "all", "every option chosen"), Self::chose)
            .bind(Bind::act("n", "none", "no option chosen"), Self::chose)
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let by = match i3tui_tiles::keymap::Move::of(&act.action, act.count, self.page) {
            Some(i3tui_tiles::keymap::Move::By(by)) => by,
            Some(i3tui_tiles::keymap::Move::First) => isize::MIN,
            Some(i3tui_tiles::keymap::Move::Last) => isize::MAX,
            Some(i3tui_tiles::keymap::Move::Row(n)) => {
                // To row n: the first, then n on.
                self.choices.step(isize::MIN);
                isize::try_from(n).unwrap_or(isize::MAX)
            }
            None => return i3tui_tiles::Outcome::Ignored,
        };
        self.choices.step(by);
        i3tui_tiles::Outcome::Handled
    }

    fn chose(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match act.action.as_str() {
            "toggle" => self.choices.toggle(),
            "all" => self.choices.choose_all(true),
            _ => self.choices.choose_all(false),
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for ChoicesWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        self.page = usize::from(area.height);
        ChoicesView::new(&self.choices, self.look, &self.theme)
            .focused(view.focused)
            .render(area, buf);
    }

    fn height(&self, _width: u16) -> Option<u16> {
        u16::try_from(self.choices.options.len()).ok()
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn status(&self) -> Option<String> {
        Some(format!(
            "{} of {} chosen",
            self.choices.chosen().len(),
            self.choices.options.len()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_are_chosen_alone_all_or_none() {
        let mut tags = Choices::new(["a", "b", "c"], Pick::Many);
        tags.toggle();
        tags.step(2);
        tags.toggle();
        assert_eq!(tags.chosen(), ["a", "c"]);
        tags.step(5);
        assert_eq!(tags.cursor(), 2, "held at the end");
        tags.choose_all(true);
        assert_eq!(tags.chosen().len(), 3);
        tags.choose_all(false);
        assert_eq!(tags.chosen(), Vec::<&str>::new());
        let mut one = Choices::new(["x", "y"], Pick::One);
        one.choose_all(true);
        assert_eq!(one.chosen(), Vec::<&str>::new(), "all is no radio's choice");
        one.set_chosen(&["x", "y"]);
        assert_eq!(one.chosen(), ["x"], "one at most");
    }

    #[test]
    fn each_look_draws_its_mark_before_the_label() {
        let theme = Theme::default();
        let row = |look: Look, on: bool| -> String {
            let choices = Choices::single("Follow", on);
            let mut buf = Buffer::empty(Rect::new(0, 0, 12, 1));
            ChoicesView::new(&choices, look, &theme).render(buf.area, &mut buf);
            (0..12).map(|x| buf[(x, 0)].symbol()).collect()
        };
        assert_eq!(row(Look::Check, true), "[x] Follow  ");
        assert_eq!(row(Look::Radio, false), "( ) Follow  ");
        assert_eq!(row(Look::Toggle, true), "━● Follow   ");
    }

    #[test]
    fn every_key_does_something() {
        let actions = ChoicesWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
