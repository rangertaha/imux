//! The colours, by role: one [`Theme`], from the config's
//! `client.<role>` lines over the defaults, and the glyph set.
//!
//! Colours are given by role, never by component: the chrome's (focused,
//! unfocused, the bar…) and the UX system's tokens (`text`, `dim` as
//! `muted`, `accent` as `focused`, `line` as `unfocused`, the meanings
//! `danger` `warning` `ok` `info` `new`, `rule.1`–`rule.4` for highlight
//! rules, `series.1`–`series.5` for charts). No meaning rests on a colour
//! alone: each has its glyph or word, so [`Theme::without_colour`]
//! (`NO_COLOR`) loses nothing.

use ratatui::style::{Color, Modifier, Style};

use crate::config::{Config, Lines, Rgb, Role};

/// The colours ctm draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// The border and title of the focused pane, and what is selected.
    pub focused: Color,
    /// The selected row of a menu, a list or a finder (`client.selected`):
    /// the focused colour unless the config gives it one.
    pub selected: Color,
    /// The border and title of every other pane.
    pub unfocused: Color,
    /// INPUT's colour: its chip, the focused pane's lines and name in it
    /// (`client.indicator`).
    pub indicator: Color,
    /// The panes of the focused container.
    pub scope: Color,
    /// The background of the bar and the command line.
    pub bar: Color,
    /// The ground every pane is drawn on.
    pub ground: Color,
    /// A tab line's background: the tabs not selected are drawn on it.
    pub tabs: Color,
    /// A table's heading row's background.
    pub heading: Color,
    /// The tint of the cursor's column.
    pub column: Color,
    /// Text.
    pub text: Color,
    /// Text that matters less.
    pub muted: Color,
    /// The bar's chip while a binding mode is on.
    pub mode: Color,
    /// A refused write.
    pub danger: Color,
    /// A failure, a conflict.
    pub warning: Color,
    /// Written.
    pub ok: Color,
    /// A crossing, a link.
    pub info: Color,
    /// New since seen.
    pub new: Color,
    /// A target's text: what the person monitors.
    pub target: Color,
    /// The highlight rules' styles, `rule.1` to `rule.4`.
    pub rule: [Color; 4],
    /// A chart's series, `series.1` to `series.5`.
    pub series: [Color; 5],
    /// The glyphs drawn for states and marks: one of the two sets.
    pub glyphs: &'static Glyphs,
    /// How single lines are drawn (`lines`): [`Theme::lines`].
    pub line_style: Lines,
    /// Whether colours are off (`NO_COLOR`): every style keeps its
    /// weight, and selection is reversed rather than coloured.
    pub no_colour: bool,
}

/// `lines edge`'s glyphs: a top line on its row's top eighth, a bottom
/// line on its bottom eighth, a left line on its column's right eighth,
/// a right line on its left eighth.
pub const LOW_TOP: &str = "\u{2594}";
/// A bottom line's, on its row's bottom eighth.
pub const LOW_BOTTOM: &str = "\u{2581}";
/// A left line's, on its column's right eighth.
pub const LOW_LEFT: &str = "\u{2595}";
/// A right line's, on its column's left eighth.
pub const LOW_RIGHT: &str = "\u{258f}";

/// The glyphs drawn for states and marks: Unicode, or plain stand-ins
/// for a terminal or font without them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyphs {
    /// The cursor's row.
    pub cursor: &'static str,
    /// New since seen.
    pub new: &'static str,
    /// A target: what the person monitors.
    pub target: &'static str,
    /// Something locked: a group (it moves and closes as one), or a pane,
    /// field or column kept in its place.
    pub locked: &'static str,
    /// A rule matched.
    pub rule: &'static str,
    /// Followed.
    pub follow: &'static str,
    /// Moved up, down.
    pub up: &'static str,
    /// Moved down.
    pub down: &'static str,
    /// Crossed into an area.
    pub into: &'static str,
    /// Crossed out of one.
    pub out: &'static str,
    /// A time range.
    pub time: &'static str,
    /// Writable.
    pub write: &'static str,
    /// From a peer.
    pub peer: &'static str,
    /// A cut, at a cell's end.
    pub cut: &'static str,
    /// An open group.
    pub open: &'static str,
    /// A folded group.
    pub folded: &'static str,
}

impl Glyphs {
    /// The Unicode set: the default.
    pub const UNICODE: &'static Self = &Self {
        cursor: "▸",
        new: "●",
        target: "◎",
        locked: "◈",
        rule: "◆",
        follow: "⚑",
        up: "▲",
        down: "▼",
        into: "→",
        out: "←",
        time: "⏱",
        write: "✎",
        peer: "⇄",
        cut: "…",
        open: "▾",
        folded: "▸",
    };

    /// The ASCII set (`:set glyphs ascii`).
    pub const ASCII: &'static Self = &Self {
        cursor: ">",
        new: "*",
        target: "@",
        locked: "#",
        rule: "+",
        follow: "F",
        up: "^",
        down: "v",
        into: ">",
        out: "<",
        time: "T",
        write: "e",
        peer: "<>",
        cut: "~",
        open: "v",
        folded: ">",
    };
}

impl Default for Theme {
    /// The `tron` palette.
    fn default() -> Self {
        Self::TRON
    }
}

pub use crate::config::THEMES;

/// The relative luminance of `colour` (WCAG 2); 0 for one not given as
/// red, green and blue.
fn luminance(colour: Color) -> f64 {
    let Color::Rgb(r, g, b) = colour else {
        return 0.0;
    };
    let channel = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

/// How far apart two colours read, from 1 to 21 (WCAG 2): text wants
/// 4.5 on its ground, a line 3.
#[must_use]
pub fn contrast(a: Color, b: Color) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

impl Theme {
    /// The `tron` palette.
    const TRON: Self = Self {
        // Lime: the focus stands apart from the teal of every other line.
        focused: Color::Rgb(0x39, 0xff, 0x14),
        selected: Color::Rgb(0x39, 0xff, 0x14),
        unfocused: Color::Rgb(0x2f, 0x8a, 0x99),
        indicator: Color::Rgb(0xff, 0x9a, 0x1f),
        scope: Color::Rgb(0x7d, 0xf9, 0xff),
        // The terminal's own: the bar is transparent (`client.bar`).
        bar: Color::Reset,
        ground: Color::Rgb(0x05, 0x07, 0x0a),
        tabs: Color::Rgb(0x0b, 0x2a, 0x33),
        heading: Color::Rgb(0x10, 0x1c, 0x24),
        column: Color::Rgb(0x0d, 0x1f, 0x27),
        text: Color::Rgb(0xd8, 0xf6, 0xff),
        muted: Color::Rgb(0x7a, 0x9a, 0xa8),
        mode: Color::Rgb(0xff, 0x9a, 0x1f),
        danger: Color::Rgb(0xff, 0x4d, 0x5e),
        warning: Color::Rgb(0xff, 0x9a, 0x1f),
        ok: Color::Rgb(0x3d, 0xff, 0x9a),
        info: Color::Rgb(0x4d, 0x9d, 0xff),
        new: Color::Rgb(0x4f, 0xc3, 0xff),
        target: Color::Rgb(0xff, 0x5f, 0xd7),
        rule: [
            Color::Rgb(0xff, 0x4f, 0xd8),
            Color::Rgb(0xb6, 0xff, 0x3d),
            Color::Rgb(0xb4, 0x8c, 0xff),
            Color::Rgb(0xff, 0xd2, 0x3f),
        ],
        series: [
            Color::Rgb(0x00, 0xe5, 0xff),
            Color::Rgb(0xff, 0x9a, 0x1f),
            Color::Rgb(0xff, 0x4f, 0xd8),
            Color::Rgb(0xb6, 0xff, 0x3d),
            Color::Rgb(0xb4, 0x8c, 0xff),
        ],
        glyphs: Glyphs::UNICODE,
        line_style: Lines::Rounded,
        no_colour: false,
    };
    /// The `amber` palette.
    const AMBER: Self = Self {
        focused: Color::Rgb(0xe3, 0xa8, 0x57),
        selected: Color::Rgb(0xe3, 0xa8, 0x57),
        unfocused: Color::Rgb(0x5c, 0x73, 0x89),
        indicator: Color::Rgb(0x62, 0xb4, 0xc6),
        scope: Color::Rgb(0x8f, 0xc9, 0xa3),
        // The terminal's own: the bar is transparent (`client.bar`).
        bar: Color::Reset,
        ground: Color::Rgb(0x0b, 0x0f, 0x14),
        tabs: Color::Rgb(0x1a, 0x27, 0x33),
        heading: Color::Rgb(0x15, 0x1d, 0x26),
        column: Color::Rgb(0x18, 0x22, 0x2c),
        text: Color::Rgb(0xd7, 0xde, 0xe7),
        muted: Color::Rgb(0x85, 0x92, 0xa1),
        mode: Color::Rgb(0xe0, 0x70, 0x7a),
        danger: Color::Rgb(0xe8, 0x74, 0x7d),
        warning: Color::Rgb(0xf0, 0x88, 0x4a),
        ok: Color::Rgb(0x98, 0xc3, 0x79),
        info: Color::Rgb(0x61, 0xaf, 0xef),
        new: Color::Rgb(0x56, 0xb6, 0xc2),
        target: Color::Rgb(0xff, 0x87, 0x5f),
        rule: [
            Color::Rgb(0xc6, 0x78, 0xdd),
            Color::Rgb(0xff, 0x79, 0xc6),
            Color::Rgb(0xa9, 0xb6, 0x65),
            Color::Rgb(0xbd, 0x93, 0xf9),
        ],
        series: [
            Color::Rgb(0x61, 0xaf, 0xef),
            Color::Rgb(0xe5, 0xc0, 0x7b),
            Color::Rgb(0x98, 0xc3, 0x79),
            Color::Rgb(0xc6, 0x78, 0xdd),
            Color::Rgb(0xe0, 0x6c, 0x75),
        ],
        glyphs: Glyphs::UNICODE,
        line_style: Lines::Rounded,
        no_colour: false,
    };
    /// The `mono` palette.
    const MONO: Self = Self {
        focused: Color::Rgb(0xff, 0xff, 0xff),
        selected: Color::Rgb(0xff, 0xff, 0xff),
        unfocused: Color::Rgb(0x6e, 0x6e, 0x6e),
        indicator: Color::Rgb(0xcf, 0xcf, 0xcf),
        scope: Color::Rgb(0xbd, 0xbd, 0xbd),
        // The terminal's own: the bar is transparent (`client.bar`).
        bar: Color::Reset,
        ground: Color::Rgb(0x0b, 0x0b, 0x0b),
        tabs: Color::Rgb(0x26, 0x26, 0x26),
        heading: Color::Rgb(0x1c, 0x1c, 0x1c),
        column: Color::Rgb(0x20, 0x20, 0x20),
        text: Color::Rgb(0xe6, 0xe6, 0xe6),
        muted: Color::Rgb(0x9e, 0x9e, 0x9e),
        mode: Color::Rgb(0xff, 0xff, 0xff),
        danger: Color::Rgb(0xf2, 0xf2, 0xf2),
        warning: Color::Rgb(0xd9, 0xd9, 0xd9),
        ok: Color::Rgb(0xc4, 0xc4, 0xc4),
        info: Color::Rgb(0xb0, 0xb0, 0xb0),
        new: Color::Rgb(0xe0, 0xe0, 0xe0),
        target: Color::Rgb(0xff, 0xff, 0xff),
        rule: [
            Color::Rgb(0xff, 0xff, 0xff),
            Color::Rgb(0xd0, 0xd0, 0xd0),
            Color::Rgb(0xb8, 0xb8, 0xb8),
            Color::Rgb(0xa0, 0xa0, 0xa0),
        ],
        series: [
            Color::Rgb(0xff, 0xff, 0xff),
            Color::Rgb(0xcf, 0xcf, 0xcf),
            Color::Rgb(0xaf, 0xaf, 0xaf),
            Color::Rgb(0x8f, 0x8f, 0x8f),
            Color::Rgb(0xdc, 0xdc, 0xdc),
        ],
        glyphs: Glyphs::UNICODE,
        line_style: Lines::Rounded,
        no_colour: false,
    };
    /// The `light` palette.
    const LIGHT: Self = Self {
        focused: Color::Rgb(0x00, 0x6e, 0x85),
        selected: Color::Rgb(0x00, 0x6e, 0x85),
        unfocused: Color::Rgb(0x5c, 0x77, 0x82),
        indicator: Color::Rgb(0xb8, 0x57, 0x00),
        scope: Color::Rgb(0x2b, 0x7a, 0x78),
        // The terminal's own: the bar is transparent (`client.bar`).
        bar: Color::Reset,
        ground: Color::Rgb(0xfa, 0xfa, 0xfa),
        tabs: Color::Rgb(0xd5, 0xe2, 0xe8),
        heading: Color::Rgb(0xe8, 0xee, 0xf1),
        column: Color::Rgb(0xee, 0xf3, 0xf5),
        text: Color::Rgb(0x1b, 0x24, 0x30),
        muted: Color::Rgb(0x56, 0x62, 0x6e),
        mode: Color::Rgb(0xb8, 0x57, 0x00),
        danger: Color::Rgb(0xb3, 0x26, 0x1e),
        warning: Color::Rgb(0x9a, 0x48, 0x00),
        ok: Color::Rgb(0x1e, 0x6b, 0x30),
        info: Color::Rgb(0x1a, 0x5f, 0xb4),
        new: Color::Rgb(0x00, 0x6e, 0x85),
        target: Color::Rgb(0xa0, 0x1c, 0x7c),
        rule: [
            Color::Rgb(0x8e, 0x24, 0xaa),
            Color::Rgb(0xad, 0x14, 0x57),
            Color::Rgb(0x4d, 0x66, 0x00),
            Color::Rgb(0x5e, 0x35, 0xb1),
        ],
        series: [
            Color::Rgb(0x00, 0x6e, 0x85),
            Color::Rgb(0x9a, 0x48, 0x00),
            Color::Rgb(0x8e, 0x24, 0xaa),
            Color::Rgb(0x4d, 0x66, 0x00),
            Color::Rgb(0x1a, 0x5f, 0xb4),
        ],
        glyphs: Glyphs::UNICODE,
        line_style: Lines::Rounded,
        no_colour: false,
    };

    /// The palette named `name`, if there is one (`THEMES`).
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "tron" => Some(Self::TRON),
            "amber" => Some(Self::AMBER),
            "mono" => Some(Self::MONO),
            "light" => Some(Self::LIGHT),
            _ => None,
        }
    }

    /// What is drawn on a ground of `colour`: dark or light, whichever
    /// reads better on it.
    fn on(colour: Color) -> Color {
        let (dark, light) = (Color::Rgb(0x11, 0x16, 0x1c), Color::Rgb(0xff, 0xff, 0xff));
        if contrast(dark, colour) >= contrast(light, colour) {
            dark
        } else {
            light
        }
    }

    /// The config's palette (`theme`, else `tron`) with its
    /// `client.<role>` colours over it.
    #[must_use]
    pub fn of(config: &Config) -> Self {
        let mut theme = config
            .theme
            .as_deref()
            .and_then(Self::named)
            .unwrap_or_default();
        // Colours, then clears, then whether the selected rows follow the
        // focused colour, judged by every role the config set, coloured
        // or cleared: `client.selected` given keeps its own whatever is
        // done to `client.focused`.
        let mut set: Vec<Role> = Vec::new();
        for (role, Rgb(r, g, b)) in &config.colours {
            *theme.slot(*role) = Color::Rgb(*r, *g, *b);
            set.push(*role);
        }
        for role in &config.clear {
            *theme.slot(*role) = Color::Reset;
            set.push(*role);
        }
        theme.selected_follows(&set).with_lines(config.lines)
    }

    /// This theme with its single lines drawn as `line_style` says.
    #[must_use]
    pub const fn with_lines(self, line_style: Lines) -> Self {
        Self { line_style, ..self }
    }

    /// The single lines a pane, a finder or a float is framed by.
    /// Rounded (`lines rounded`, the default): box drawing's, its corners
    /// rounded. Middle: box drawing's, square. Edge: eighth blocks at the
    /// edge of their cells, a top line on its row's top, a bottom line on
    /// its row's bottom, a side line on its column's inner side; the
    /// corners left blank. With the plain glyphs, square box drawing's.
    #[must_use]
    pub fn lines(&self) -> ratatui::symbols::border::Set<'static> {
        if std::ptr::eq(self.glyphs, Glyphs::ASCII) {
            return ratatui::symbols::border::PLAIN;
        }
        match self.line_style {
            Lines::Rounded => return ratatui::symbols::border::ROUNDED,
            Lines::Middle => return ratatui::symbols::border::PLAIN,
            Lines::Edge => {}
        }
        // No corners: the lines stop short of them.
        ratatui::symbols::border::Set {
            top_left: " ",
            top_right: " ",
            bottom_left: " ",
            bottom_right: " ",
            vertical_left: LOW_LEFT,
            vertical_right: LOW_RIGHT,
            horizontal_top: LOW_TOP,
            horizontal_bottom: LOW_BOTTOM,
        }
    }

    /// This theme with `roles` drawn on the terminal's own colour.
    #[must_use]
    pub fn with_clear<'a>(mut self, roles: impl IntoIterator<Item = &'a Role>) -> Self {
        let mut set = Vec::new();
        for role in roles {
            *self.slot(*role) = Color::Reset;
            set.push(*role);
        }
        self.selected_follows(&set)
    }

    /// This theme with `colours` over it, by role.
    #[must_use]
    pub fn with_colours<'a>(
        mut self,
        colours: impl IntoIterator<Item = (&'a Role, &'a Rgb)>,
    ) -> Self {
        let mut set = Vec::new();
        for (role, Rgb(r, g, b)) in colours {
            *self.slot(*role) = Color::Rgb(*r, *g, *b);
            set.push(*role);
        }
        self.selected_follows(&set)
    }

    /// This theme with the selected rows in the focused colour when
    /// `set` changed that colour and not theirs: `client.focused` alone
    /// colours both, as it did before `client.selected` was its own.
    fn selected_follows(mut self, set: &[Role]) -> Self {
        if set.contains(&Role::Focused) && !set.contains(&Role::Selected) {
            self.selected = self.focused;
        }
        self
    }

    /// A selected row: a menu's, a list's, a finder's (`client.selected`).
    #[must_use]
    pub fn selected_row(&self) -> Style {
        Self::chip(self.selected)
    }

    /// The colour of `role`.
    #[must_use]
    pub fn colour(&self, role: Role) -> Color {
        let mut copy = *self;
        *copy.slot(role)
    }

    /// Where `role`'s colour is kept; a rule or series out of range is
    /// the text's.
    fn slot(&mut self, role: Role) -> &mut Color {
        match role {
            Role::Focused => &mut self.focused,
            Role::Selected => &mut self.selected,
            Role::Unfocused => &mut self.unfocused,
            Role::Indicator => &mut self.indicator,
            Role::Scope => &mut self.scope,
            Role::Bar => &mut self.bar,
            Role::Ground => &mut self.ground,
            Role::Tabs => &mut self.tabs,
            Role::Heading => &mut self.heading,
            Role::Column => &mut self.column,
            Role::Text => &mut self.text,
            Role::Muted => &mut self.muted,
            Role::Mode => &mut self.mode,
            Role::Danger => &mut self.danger,
            Role::Warning => &mut self.warning,
            Role::Ok => &mut self.ok,
            Role::Info => &mut self.info,
            Role::New => &mut self.new,
            Role::Target => &mut self.target,
            Role::Rule(n) => match usize::from(n).checked_sub(1).filter(|at| *at < 4) {
                Some(at) => &mut self.rule[at],
                None => &mut self.text,
            },
            Role::Series(n) => match usize::from(n).checked_sub(1).filter(|at| *at < 5) {
                Some(at) => &mut self.series[at],
                None => &mut self.text,
            },
        }
    }

    /// What is wrong with `role`'s colour against what it is drawn on,
    /// if anything: text under 4.5:1 on the ground or the bar, a line
    /// under 3:1 on the ground. Said, never refused.
    #[must_use]
    pub fn contrast_issue(&self, role: Role) -> Option<String> {
        let colour = self.colour(role);
        let line = matches!(role, Role::Unfocused | Role::Indicator | Role::Scope);
        let grounds: &[(&str, Color)] = match role {
            Role::Ground | Role::Bar | Role::Tabs | Role::Heading | Role::Column => return None,
            _ if line => &[("the ground", self.ground)],
            _ => &[("the ground", self.ground), ("the bar", self.bar)],
        };
        let least = if line { 3.0 } else { 4.5 };
        // On the terminal's own colour: nothing to measure.
        grounds
            .iter()
            .filter(|(_, ground)| *ground != Color::Reset)
            .find_map(|(name, ground)| {
                let ratio = contrast(colour, *ground);
                (ratio < least).then(|| format!("{ratio:.1}:1 on {name}, under {least}:1"))
            })
    }

    /// This theme with no colour (`NO_COLOR`): every colour the
    /// terminal's own, selection reversed; the glyphs and words stay.
    #[must_use]
    pub const fn without_colour(self) -> Self {
        let none = Color::Reset;
        Self {
            focused: none,
            selected: none,
            unfocused: none,
            indicator: none,
            scope: none,
            bar: none,
            ground: none,
            tabs: none,
            heading: none,
            column: none,
            text: none,
            muted: none,
            mode: none,
            danger: none,
            warning: none,
            ok: none,
            info: none,
            new: none,
            target: none,
            rule: [none; 4],
            series: [none; 5],
            no_colour: true,
            ..self
        }
    }

    /// This theme with the glyph set `glyphs`.
    #[must_use]
    pub const fn with_glyphs(self, glyphs: &'static Glyphs) -> Self {
        Self { glyphs, ..self }
    }

    /// A highlight rule's colour, `rule.1` to `rule.4`.
    #[must_use]
    pub fn rule(&self, slot: u8) -> Color {
        self.rule
            .get(usize::from(slot).wrapping_sub(1))
            .copied()
            .unwrap_or(self.text)
    }

    /// Plain text.
    #[must_use]
    pub fn plain(&self) -> Style {
        Style::default().fg(self.text).bg(self.ground)
    }

    /// Text that matters less.
    #[must_use]
    pub fn dim(&self) -> Style {
        Style::default().fg(self.muted)
    }

    /// Text on the bar or the command line.
    #[must_use]
    pub fn on_bar(&self) -> Style {
        Style::default().fg(self.muted).bg(self.bar)
    }

    /// The colour of a weight (a pane's, a container's, a workspace's
    /// failures not cleared): the warning's at 1, toward the danger's
    /// as it grows, the danger's from `full` on. Colours that are not
    /// RGB step from one to the other at half.
    #[must_use]
    pub fn weighed(&self, weight: u64, full: u64) -> Color {
        let full = full.max(2);
        let step = weight.clamp(1, full) - 1;
        let steps = full - 1;
        match (self.warning, self.danger) {
            (Color::Rgb(r0, g0, b0), Color::Rgb(r1, g1, b1)) => {
                let mix = |a: u8, b: u8| {
                    let (a, b) = (i64::from(a), i64::from(b));
                    let (step, steps) = (
                        i64::try_from(step).unwrap_or(0),
                        i64::try_from(steps).unwrap_or(1),
                    );
                    u8::try_from(a + (b - a) * step / steps).unwrap_or(0)
                };
                Color::Rgb(mix(r0, r1), mix(g0, g1), mix(b0, b1))
            }
            _ if step * 2 >= steps => self.danger,
            _ => self.warning,
        }
    }

    /// The colour `t` (0 to 1) of the way from `from` to `to`; colours
    /// that are not RGB step at half.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a channel, clamped to 0..=255"
    )]
    pub fn between(from: Color, to: Color, t: f64) -> Color {
        let t = t.clamp(0.0, 1.0);
        match (from, to) {
            (Color::Rgb(r0, g0, b0), Color::Rgb(r1, g1, b1)) => {
                let mix = |a: u8, b: u8| {
                    (f64::from(a) + (f64::from(b) - f64::from(a)) * t)
                        .round()
                        .clamp(0.0, 255.0) as u8
                };
                Color::Rgb(mix(r0, r1), mix(g0, g1), mix(b0, b1))
            }
            _ if t >= 0.5 => to,
            _ => from,
        }
    }

    /// Something in `colour`.
    #[must_use]
    pub fn coloured(colour: Color) -> Style {
        Style::default().fg(colour)
    }

    /// A chip, or a selected row: dark text on `colour`; reversed when
    /// `colour` is the terminal's own (`NO_COLOR`).
    #[must_use]
    pub fn chip(colour: Color) -> Style {
        if colour == Color::Reset {
            return Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED);
        }
        Style::default()
            .fg(Self::on(colour))
            .bg(colour)
            .add_modifier(Modifier::BOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_colour_meets_four_and_a_half_to_one_on_the_ground() {
        for name in THEMES {
            let theme = Theme::named(name).unwrap_or_default();
            check(name, &theme);
        }
    }

    fn check(name: &str, theme: &Theme) {
        let mut text = vec![
            ("text", theme.text),
            ("dim", theme.muted),
            ("accent", theme.focused),
            ("danger", theme.danger),
            ("warning", theme.warning),
            ("ok", theme.ok),
            ("info", theme.info),
            ("new", theme.new),
        ];
        text.extend(theme.rule.iter().map(|colour| ("rule", *colour)));
        text.extend(theme.series.iter().map(|colour| ("series", *colour)));
        for (label, colour) in text {
            for ground in [theme.bar, theme.ground, theme.heading, theme.column]
                .into_iter()
                .filter(|ground| *ground != Color::Reset)
            {
                let ratio = contrast(colour, ground);
                assert!(
                    ratio >= 4.5,
                    "{name}: {label} {colour:?} on {ground:?}: {ratio:.2}"
                );
            }
        }
        // The tabs not selected, muted, on the tab line.
        assert!(contrast(theme.muted, theme.tabs) >= 4.5, "{name}: tabs");
        // A line (unfocused, the indicator) meets 3:1 on the ground.
        for line in [theme.unfocused, theme.indicator] {
            assert!(contrast(line, theme.ground) >= 3.0, "{line:?}");
        }
        for role in [Role::Focused, Role::Text, Role::Warning] {
            assert_eq!(theme.contrast_issue(role), None, "{name} {role:?}");
        }
        for chip in [theme.focused, theme.selected] {
            assert!(
                contrast(Theme::on(chip), chip) >= 4.5,
                "{name}: a chip's text"
            );
        }
    }

    #[test]
    fn selected_rows_take_client_selected_else_follow_client_focused() {
        let parse = |text: &str| Theme::of(&Config::parse(text).unwrap_or_default());
        // Their own colour: the focus's left as it was.
        let theme = parse("client.selected #ff0000\n");
        assert_eq!(theme.selected, Color::Rgb(0xff, 0, 0));
        assert_eq!(theme.focused, Theme::default().focused);
        assert_eq!(theme.selected_row().bg, Some(Color::Rgb(0xff, 0, 0)));
        // client.focused alone colours both, as before.
        let theme = parse("client.focused #00ff00\n");
        assert_eq!(theme.selected, Color::Rgb(0, 0xff, 0));
        // Both: each its own, whichever line comes first.
        let theme = parse("client.selected #ff0000\nclient.focused #00ff00\n");
        assert_eq!(
            (theme.focused, theme.selected),
            (Color::Rgb(0, 0xff, 0), Color::Rgb(0xff, 0, 0))
        );
        // The focus's colour cleared: theirs kept, as when it is set.
        let theme = parse("client.selected #ff0000\nclient.focused none\n");
        assert_eq!(
            (theme.focused, theme.selected),
            (Color::Reset, Color::Rgb(0xff, 0, 0))
        );
        // Cleared alone: the selected rows follow it, as a colour.
        let theme = parse("client.focused none\n");
        assert_eq!(theme.selected, Color::Reset);
        // Each palette's selected rows are its focus's colour.
        for name in THEMES {
            let theme = Theme::named(name).unwrap_or_default();
            assert_eq!(theme.selected, theme.focused, "{name}");
        }
    }

    #[test]
    fn no_colour_keeps_the_glyphs_and_reverses_selection() {
        let theme = Theme::default().without_colour().with_glyphs(Glyphs::ASCII);
        assert_eq!(theme.text, Color::Reset);
        assert_eq!(theme.glyphs.cursor, ">");
        assert!(
            Theme::chip(theme.focused)
                .add_modifier
                .contains(Modifier::REVERSED)
        );
    }

    #[test]
    fn a_config_s_theme_names_a_palette_its_client_lines_go_over() {
        let Ok(config) = Config::parse("theme light\nclient.text #000000\n") else {
            panic!("it reads");
        };
        let theme = Theme::of(&config);
        let light = Theme::named("light").unwrap_or_default();
        assert_eq!(theme.ground, light.ground);
        assert_eq!(theme.text, Color::Rgb(0, 0, 0));
        for name in THEMES {
            assert!(Theme::named(name).is_some(), "{name}");
        }
    }
}
