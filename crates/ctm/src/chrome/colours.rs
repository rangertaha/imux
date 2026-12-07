//! The Colours tab of the settings overlay: every role with a swatch,
//! its hex and its contrast, edited with the change shown at once.
//!
//! `Enter` edits a role's hex, `t` cycles the named themes, `r` puts a
//! role back to its theme's colour. Nothing is kept until `Ctrl+s`,
//! which keeps them for the session (over the config, read again or
//! not) and says the config's lines that keep them for good; leaving any
//! other way puts the colours back as they were.

use std::collections::BTreeMap;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Color;
use ratatui::text::{Line, Span};

use super::{Input, NavKeys, list};
use crate::app::App;
use crate::config::{Rgb, Role, THEMES};
use crate::keys::{Chord, Key};
use crate::manager::Manager;
use crate::text::fit;
use crate::theme::{Theme, contrast};

/// What a key in the tab comes to.
pub(crate) enum Step {
    /// Stays open.
    Stay,
    /// Kept: the overlay closes.
    Kept,
}

/// The tab's state while the overlay is open.
pub(crate) struct Colours {
    /// The colours when the overlay opened, put back unless kept.
    before: Theme,
    /// The theme `t` chose, when it did.
    theme: Option<&'static str>,
    /// The colours the config gives (its theme and `client.*` lines): a
    /// role reset (`r`) shows this, as `Ctrl+s` then keeps it.
    configured: Theme,
    /// Each role changed: its colour, or none to reset it.
    changed: BTreeMap<Role, Option<Rgb>>,
    /// The role under the cursor.
    on: usize,
    /// The hex being typed, and why the last one did not read.
    editing: Option<(Input, Option<String>)>,
    /// Whether `Ctrl+s` kept the changes.
    kept: bool,
    /// The navigation's pending `g`.
    nav: NavKeys,
}

/// A colour as `#rrggbb`, or what it is when it has no red, green and
/// blue (`NO_COLOR`).
fn hex(colour: Color) -> String {
    match colour {
        Color::Rgb(r, g, b) => Rgb(r, g, b).to_string(),
        other => format!("{other:?}").to_lowercase(),
    }
}

impl Colours {
    /// The tab over `manager`'s colours now.
    pub(crate) fn of<A: App>(manager: &Manager<A>) -> Self {
        Self {
            before: *manager.theme(),
            theme: None,
            configured: manager.reset_theme(),
            changed: BTreeMap::new(),
            on: 0,
            editing: None,
            kept: false,
            nav: NavKeys::default(),
        }
    }

    /// The roles, in the config's order.
    fn roles() -> Vec<Role> {
        Role::all().collect()
    }

    /// The theme the tab shows: the one `t` chose (else the one open),
    /// with the roles changed over it, the glyphs and lines kept.
    fn draft(&self) -> Theme {
        let base = self
            .theme
            .and_then(Theme::named)
            .map_or(self.before, |named| {
                named
                    .with_glyphs(self.before.glyphs)
                    .with_low_lines(self.before.low_lines)
            });
        // A role reset is the theme `t` chose, else the config's.
        let reset = self.theme.and_then(Theme::named).unwrap_or(self.configured);
        let mut theme = base;
        for (role, colour) in &self.changed {
            let Color::Rgb(r, g, b) =
                colour.map_or_else(|| reset.colour(*role), |Rgb(r, g, b)| Color::Rgb(r, g, b))
            else {
                continue;
            };
            theme = theme.with_colours([(role, &Rgb(r, g, b))]);
        }
        theme
    }

    /// Shows the draft on the screen at once.
    fn preview<A: App>(&self, manager: &mut Manager<A>) {
        manager.set_theme(self.draft());
    }

    /// The next named theme after the one shown.
    fn next_theme(&self) -> &'static str {
        let shown = self.draft();
        let at = THEMES.iter().position(|name| {
            Theme::named(name)
                .is_some_and(|named| named.ground == shown.ground && named.focused == shown.focused)
        });
        at.map_or(THEMES[0], |at| THEMES[(at + 1) % THEMES.len()])
    }

    /// A key; `Kept` once `Ctrl+s` has kept the changes.
    pub(crate) fn key<A: App>(&mut self, chord: Chord, manager: &mut Manager<A>) -> Step {
        if let Some((input, why)) = &mut self.editing {
            match chord.key {
                Key::Enter => match input.text().trim().parse::<Rgb>() {
                    Ok(rgb) => {
                        if let Some(role) = Self::roles().get(self.on) {
                            self.changed.insert(*role, Some(rgb));
                        }
                        self.editing = None;
                        self.preview(manager);
                    }
                    Err(err) => *why = Some(err),
                },
                Key::Esc => self.editing = None,
                _ => {
                    input.key(chord);
                    *why = None;
                }
            }
            return Step::Stay;
        }
        let roles = Self::roles();
        match chord.key {
            Key::Char('s') if chord.ctrl => {
                self.keep(manager);
                return Step::Kept;
            }
            Key::Enter | Key::Char('i') => {
                let now = roles
                    .get(self.on)
                    .map(|role| hex(self.draft().colour(*role)));
                self.editing = Some((Input::of(&now.unwrap_or_default()), None));
            }
            Key::Char('t') => {
                self.theme = Some(self.next_theme());
                self.changed.clear();
                self.preview(manager);
            }
            Key::Char('r') => {
                if let Some(role) = roles.get(self.on) {
                    self.changed.insert(*role, None);
                    self.preview(manager);
                }
            }
            _ => {
                if let Some(on) = self
                    .nav
                    .read(chord, false)
                    .and_then(|nav| nav.moved(self.on, roles.len(), 12))
                {
                    self.on = on;
                }
            }
        }
        Step::Stay
    }

    /// Keeps the changes for the session (a reload keeps them too), and
    /// says the config's lines that keep them for good.
    fn keep<A: App>(&mut self, manager: &mut Manager<A>) {
        manager.keep_colours(self.theme, &self.changed);
        let mut lines: Vec<String> = self
            .theme
            .map(|theme| format!("theme {theme}"))
            .into_iter()
            .collect();
        lines.extend(self.changed.iter().filter_map(|(role, colour)| {
            colour.map(|rgb| format!("client.{} {rgb}", role.name()))
        }));
        if !lines.is_empty() {
            manager.say(format!(
                "kept for this session; for good, in the config: {}",
                lines.join(" · ")
            ));
        }
        self.kept = true;
    }

    /// The overlay is going: unless kept, the colours as they were.
    pub(crate) fn closed<A: App>(&self, manager: &mut Manager<A>) {
        if !self.kept {
            manager.set_theme(self.before);
        }
    }

    /// Whether a hex is being typed (Esc then ends that, not the overlay).
    pub(crate) const fn editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Draws the tab in `area`; gives the cursor while a hex is typed.
    pub(crate) fn draw(&self, area: Rect, theme: &Theme, buf: &mut Buffer) -> Option<Position> {
        let draft = self.draft();
        let roles = Self::roles();
        let height = usize::from(area.height);
        // The cursor's row kept in view.
        let top = self.on.saturating_sub(height.saturating_sub(2));
        let named = self
            .theme
            .map_or_else(String::new, |name| format!(" · theme {name}"));
        let head = format!(
            "{} roles{named} · Enter edits · t theme · r reset · Ctrl+s keeps · Esc",
            roles.len()
        );
        list::line(&fit(&head, usize::from(area.width)), area, theme.dim(), buf);
        let mut cursor = None;
        for (index, role) in roles.iter().enumerate().skip(top) {
            let y = area.y + 1 + u16::try_from(index - top).unwrap_or(u16::MAX);
            if y >= area.y + area.height {
                break;
            }
            let colour = draft.colour(*role);
            let said = draft.contrast_issue(*role).map_or_else(
                || match role {
                    Role::Ground | Role::Bar => String::new(),
                    _ => format!("{:.1}:1", contrast(colour, draft.ground)),
                },
                |issue| format!("⚠ {issue}"),
            );
            let mark = if self.changed.contains_key(role) {
                "*"
            } else {
                " "
            };
            let on = index == self.on;
            let style = if on {
                Theme::chip(theme.focused)
            } else {
                theme.plain()
            };
            let row = Rect::new(area.x, y, area.width, 1);
            let line = Line::from(vec![
                Span::styled(format!(" {:<11}", role.name()), style),
                Span::styled("███", ratatui::style::Style::default().fg(colour)),
                Span::styled(format!(" {}{mark} {said}", hex(colour)), style),
            ]);
            crate::text::put_line(buf, row.x, row.y, &line, row.width);
            if on && let Some((input, why)) = &self.editing {
                let hint = why.as_deref().unwrap_or("#rrggbb · Enter sets · Esc");
                cursor = Some(list::input(
                    &format!(" {}: ", role.name()),
                    input,
                    hint,
                    row,
                    theme,
                    buf,
                ));
                if let Some(why) = why {
                    let x = row.x + u16::try_from(role.name().len() + 12).unwrap_or(0);
                    let room = usize::from(row.width.saturating_sub(x - row.x));
                    crate::text::put(buf, x, row.y, fit(why, room), room, theme.dim());
                }
            }
        }
        cursor
    }
}
