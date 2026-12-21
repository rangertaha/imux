//! Date pickers: a day (and a time) on a month's calendar, and a range
//! of days on two months side by side.
//!
//! [`DatePicker`] is the model of one day, and a time of day if asked:
//! the cursor moves by the day, week or month, `+` / `-` the time by
//! five minutes; a date (and time) can be typed, `2026-12-01 14:30`.
//! [`RangePicker`] picks a range: Space on its first day, then on its
//! last; presets (the last 24 hours, 7 days, 30 days); or typed,
//! `2026-11-01 2026-11-30`. Both are pure: today is handed to them, as a
//! day since 1970-01-01 ([`i3tui_tiles::time`]'s). [`MonthView`] draws a month,
//! its weeks from Monday, today marked, the cursor reversed, a range
//! shaded; [`DatePickerView`] and [`RangePickerView`] draw the pickers;
//! [`DatePickerWidget`] and [`RangePickerWidget`] are pane parts with
//! their keys.
//!
//! ```
//! use i3tui_tiles::time::days_from_civil;
//! use imux_widgets::datepick::{DatePicker, RangePicker};
//!
//! let today = days_from_civil(2026, 12, 1);
//! let mut due = DatePicker::new(today);
//! due.step_month(1);
//! assert_eq!(due.text(), "2027-01-01");
//! assert!(due.typed("2026-02-30").is_err(), "no such day");
//!
//! let mut range = RangePicker::new(today);
//! range.preset(7);
//! assert_eq!(range.text(), "2026-11-25 → 2026-12-01");
//! ```

use i3tui_tiles::Theme;
use i3tui_tiles::time::{DAY, HOUR, MINUTE, civil, days_from_civil};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;

/// The months' names.
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A month's grid is this wide: seven days of three cells, less one.
pub const MONTH_WIDTH: u16 = 20;

/// And this tall: its name, the weekdays, six weeks.
pub const MONTH_HEIGHT: u16 = 8;

/// The days in `month` of `year`.
#[must_use]
pub const fn days_in(year: i64, month: u32) -> u32 {
    let next = if month == 12 {
        days_from_civil(year + 1, 1, 1)
    } else {
        days_from_civil(year, month + 1, 1)
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let days = (next - days_from_civil(year, month, 1)) as u32;
    days
}

/// Day `day`'s weekday, 0 Monday to 6 Sunday (1970-01-01 was a
/// Thursday).
#[must_use]
pub const fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

/// `day` as `2026-12-01`.
#[must_use]
pub fn day_text(day: i64) -> String {
    i3tui_tiles::time::date_text(day * DAY)
}

/// The day `2026-12-01` names.
///
/// # Errors
///
/// Why it is no date.
pub fn parse_day(text: &str) -> Result<i64, String> {
    let parts: Vec<&str> = text.trim().split('-').collect();
    let [year, month, day] = parts.as_slice() else {
        return Err(format!("{text} is no date: 2026-12-01"));
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<i64>(),
        month.parse::<u32>(),
        day.parse::<u32>(),
    ) else {
        return Err(format!("{text} is no date: 2026-12-01"));
    };
    // Years of four digits: one further counts its seconds past an i64.
    if !(0..=9999).contains(&year) {
        return Err(format!("{text}: years 0 to 9999"));
    }
    if !(1..=12).contains(&month) || day == 0 || day > days_in(year, month) {
        return Err(format!("{text}: no such day"));
    }
    Ok(days_from_civil(year, month, day))
}

/// `day` moved `months` months, its day of the month kept as far as the
/// month has it (January 31 and a month: February's last).
#[must_use]
pub fn add_months(day: i64, months: i64) -> i64 {
    let (year, month, of_month) = civil(day);
    let index = year * 12 + i64::from(month) - 1 + months;
    let (year, month) = (index.div_euclid(12), index.rem_euclid(12) + 1);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let month = month as u32;
    days_from_civil(year, month, of_month.min(days_in(year, month)))
}

/// A day, and a time of day if asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatePicker {
    day: i64,
    today: i64,
    /// Minutes into the day, when a time is picked too.
    minutes: Option<i64>,
}

impl DatePicker {
    /// Today chosen, today being day `today`.
    #[must_use]
    pub const fn new(today: i64) -> Self {
        Self {
            day: today,
            today,
            minutes: None,
        }
    }

    /// A time of day picked too, `minutes` into the day at first.
    #[must_use]
    pub const fn with_time(mut self, minutes: i64) -> Self {
        self.minutes = Some(minutes.rem_euclid(DAY / MINUTE));
        self
    }

    /// The day chosen.
    #[must_use]
    pub const fn day(&self) -> i64 {
        self.day
    }

    /// Today.
    #[must_use]
    pub const fn today(&self) -> i64 {
        self.today
    }

    /// The time chosen, in seconds since 1970-01-01: the day's start, or
    /// its time.
    #[must_use]
    pub const fn time(&self) -> i64 {
        let minutes = match self.minutes {
            Some(minutes) => minutes,
            None => 0,
        };
        self.day * DAY + minutes * MINUTE
    }

    /// What is chosen, as text: `2026-12-01`, or `2026-12-01 14:30`.
    #[must_use]
    pub fn text(&self) -> String {
        match self.minutes {
            Some(_) => format!(
                "{} {}",
                day_text(self.day),
                i3tui_tiles::time::clock_text(self.time())
            ),
            None => day_text(self.day),
        }
    }

    /// The cursor `days` days on.
    pub const fn step_day(&mut self, days: i64) {
        self.day += days;
    }

    /// The cursor `months` months on.
    pub fn step_month(&mut self, months: i64) {
        self.day = add_months(self.day, months);
    }

    /// The cursor on today.
    pub const fn to_today(&mut self) {
        self.day = self.today;
    }

    /// The time `steps` five minutes on, round the clock (none picked:
    /// nothing).
    pub const fn step_time(&mut self, steps: i64) {
        if let Some(minutes) = self.minutes {
            self.minutes = Some((minutes + steps * 5).rem_euclid(DAY / MINUTE));
        }
    }

    /// Takes a typed date, and time when it picks one: `2026-12-01
    /// 14:30`.
    ///
    /// # Errors
    ///
    /// Why it is no date or time.
    pub fn typed(&mut self, text: &str) -> Result<(), String> {
        let mut parts = text.split_whitespace();
        let day = parse_day(parts.next().unwrap_or_default())?;
        let minutes = match (self.minutes, parts.next()) {
            (Some(_), Some(clock)) => Some(parse_clock(clock)?),
            (kept, _) => kept,
        };
        self.day = day;
        self.minutes = minutes;
        Ok(())
    }
}

/// The minutes into a day `14:30` names.
fn parse_clock(text: &str) -> Result<i64, String> {
    let (hours, minutes) = text
        .split_once(':')
        .ok_or_else(|| format!("{text} is no time: 14:30"))?;
    match (hours.parse::<i64>(), minutes.parse::<i64>()) {
        (Ok(hours), Ok(minutes)) if (0..24).contains(&hours) && (0..60).contains(&minutes) => {
            Ok(hours * (HOUR / MINUTE) + minutes)
        }
        _ => Err(format!("{text} is no time: 14:30")),
    }
}

/// A range of days: its first, its last, and the cursor picking them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangePicker {
    cursor: i64,
    today: i64,
    /// The first day, once picked, and the last.
    from: Option<i64>,
    until: Option<i64>,
}

impl RangePicker {
    /// No range yet, the cursor on today, day `today`.
    #[must_use]
    pub const fn new(today: i64) -> Self {
        Self {
            cursor: today,
            today,
            from: None,
            until: None,
        }
    }

    /// The cursor's day.
    #[must_use]
    pub const fn cursor(&self) -> i64 {
        self.cursor
    }

    /// The range's days, first and last, once both are picked.
    #[must_use]
    pub const fn days(&self) -> Option<(i64, i64)> {
        match (self.from, self.until) {
            (Some(from), Some(until)) => Some((from, until)),
            _ => None,
        }
    }

    /// The range in seconds since 1970-01-01: from its first day's start
    /// to its last day's end.
    #[must_use]
    pub const fn range(&self) -> Option<(i64, i64)> {
        match self.days() {
            Some((from, until)) => Some((from * DAY, (until + 1) * DAY)),
            None => None,
        }
    }

    /// The range as text, `2026-11-25 → 2026-12-01`, or what is picked.
    #[must_use]
    pub fn text(&self) -> String {
        match (self.from, self.until) {
            (Some(from), Some(until)) => format!("{} → {}", day_text(from), day_text(until)),
            (Some(from), None) => format!("{} → …", day_text(from)),
            _ => "pick its first day".to_owned(),
        }
    }

    /// Whether `day` is in the range (or between its first day and the
    /// cursor, while its last is picked).
    #[must_use]
    pub fn holds(&self, day: i64) -> bool {
        match (self.from, self.until) {
            (Some(from), Some(until)) => (from..=until).contains(&day),
            (Some(from), None) => (from.min(self.cursor)..=from.max(self.cursor)).contains(&day),
            _ => false,
        }
    }

    /// The cursor `days` days on.
    pub const fn step_day(&mut self, days: i64) {
        self.cursor += days;
    }

    /// The cursor `months` months on.
    pub fn step_month(&mut self, months: i64) {
        self.cursor = add_months(self.cursor, months);
    }

    /// The cursor on today.
    pub const fn to_today(&mut self) {
        self.cursor = self.today;
    }

    /// Space: the cursor's day is the first (a new range) or, after one,
    /// the last (the two in order). Whether the range is whole.
    pub fn pick(&mut self) -> bool {
        if let (Some(from), None) = (self.from, self.until) {
            self.from = Some(from.min(self.cursor));
            self.until = Some(from.max(self.cursor));
            true
        } else {
            self.from = Some(self.cursor);
            self.until = None;
            false
        }
    }

    /// The last `days` days, today the last.
    pub fn preset(&mut self, days: i64) {
        self.from = Some(self.today - days.max(1) + 1);
        self.until = Some(self.today);
        self.cursor = self.today;
    }

    /// Takes a typed range: `2026-11-01 2026-11-30` (or `..` between).
    ///
    /// # Errors
    ///
    /// Why it is no range.
    pub fn typed(&mut self, text: &str) -> Result<(), String> {
        let text = text.replace("..", " ");
        let parts: Vec<&str> = text.split_whitespace().collect();
        let [from, until] = parts.as_slice() else {
            return Err("a range is two dates: 2026-11-01 2026-11-30".to_owned());
        };
        let (from, until) = (parse_day(from)?, parse_day(until)?);
        self.from = Some(from.min(until));
        self.until = Some(from.max(until));
        self.cursor = from.max(until);
        Ok(())
    }
}

/// Draws one month: its name, the weekdays, its weeks from Monday.
pub struct MonthView<'a> {
    year: i64,
    month: u32,
    theme: &'a Theme,
    today: i64,
    cursor: Option<i64>,
    shaded: &'a dyn Fn(i64) -> bool,
}

impl<'a> MonthView<'a> {
    /// The month of `day`, today marked, in `theme`.
    #[must_use]
    pub const fn new(day: i64, today: i64, theme: &'a Theme) -> Self {
        let (year, month, _) = civil(day);
        Self {
            year,
            month,
            theme,
            today,
            cursor: None,
            shaded: &|_| false,
        }
    }

    /// The cursor on `day`, reversed.
    #[must_use]
    pub const fn cursor(mut self, day: i64) -> Self {
        self.cursor = Some(day);
        self
    }

    /// The days `shaded` says, shaded (a range).
    #[must_use]
    pub const fn shaded(mut self, shaded: &'a dyn Fn(i64) -> bool) -> Self {
        self.shaded = shaded;
        self
    }
}

impl Widget for MonthView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width < MONTH_WIDTH || area.height < 3 {
            return;
        }
        let theme = self.theme;
        let name = format!("{} {}", MONTHS[(self.month - 1) as usize], self.year);
        let pad = (usize::from(MONTH_WIDTH) - name.len().min(20)) / 2;
        buf.set_stringn(
            area.x + u16::try_from(pad).unwrap_or(0),
            area.y,
            &name,
            usize::from(MONTH_WIDTH),
            Theme::coloured(theme.heading.colour()).add_modifier(Modifier::BOLD),
        );
        buf.set_stringn(area.x, area.y + 1, "Mo Tu We Th Fr Sa Su", 20, theme.dim());
        let first = days_from_civil(self.year, self.month, 1);
        let lead = weekday(first);
        let days = i64::from(days_in(self.year, self.month));
        for n in 0..days {
            let day = first + n;
            let cell = lead + n;
            let (week, column) = (cell / 7, cell % 7);
            let y = area.y + 2 + u16::try_from(week).unwrap_or(0);
            if y >= area.bottom() {
                break;
            }
            let x = area.x + u16::try_from(column * 3).unwrap_or(0);
            let mut style = if column >= 5 {
                theme.dim()
            } else {
                theme.plain()
            };
            if (self.shaded)(day) {
                style = Style::default()
                    .fg(theme.text.colour())
                    .bg(theme.scope.colour());
            }
            if day == self.today {
                style = style
                    .fg(theme.focused.colour())
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            }
            if self.cursor == Some(day) {
                style = style.add_modifier(Modifier::REVERSED);
            }
            buf.set_stringn(x, y, format!("{:>2}", n + 1), 2, style);
        }
    }
}

/// Draws a [`DatePicker`]: its month, and its time under it if it has
/// one.
pub struct DatePickerView<'a> {
    picker: &'a DatePicker,
    theme: &'a Theme,
}

impl<'a> DatePickerView<'a> {
    /// `picker` in `theme`.
    #[must_use]
    pub const fn new(picker: &'a DatePicker, theme: &'a Theme) -> Self {
        Self { picker, theme }
    }
}

impl Widget for DatePickerView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let picker = self.picker;
        MonthView::new(picker.day, picker.today, self.theme)
            .cursor(picker.day)
            .render(area, buf);
        let y = area.y + MONTH_HEIGHT;
        if y < area.bottom() {
            buf.set_stringn(
                area.x,
                y,
                picker.text(),
                usize::from(area.width),
                self.theme.plain(),
            );
        }
    }
}

/// Draws a [`RangePicker`]: the cursor's month and the next side by
/// side (one alone when narrow), the range shaded, the range said under.
pub struct RangePickerView<'a> {
    picker: &'a RangePicker,
    theme: &'a Theme,
}

impl<'a> RangePickerView<'a> {
    /// `picker` in `theme`.
    #[must_use]
    pub const fn new(picker: &'a RangePicker, theme: &'a Theme) -> Self {
        Self { picker, theme }
    }
}

impl Widget for RangePickerView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let picker = self.picker;
        let holds = |day: i64| picker.holds(day);
        let month = |day: i64| {
            MonthView::new(day, picker.today, self.theme)
                .cursor(picker.cursor)
                .shaded(&holds)
        };
        month(picker.cursor).render(area, buf);
        let second = Rect {
            x: area.x + MONTH_WIDTH + 3,
            width: area.width.saturating_sub(MONTH_WIDTH + 3),
            ..area
        };
        month(add_months(picker.cursor, 1)).render(second, buf);
        let y = area.y + MONTH_HEIGHT;
        if y < area.bottom() {
            buf.set_stringn(
                area.x,
                y,
                picker.text(),
                usize::from(area.width),
                self.theme.plain(),
            );
        }
    }
}

/// Today, as a day since 1970-01-01, in UTC.
pub(crate) fn today_utc() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(0))
        .div_euclid(DAY)
}

/// The keys both pickers share: by the day, the week, the month, today,
/// and a date typed (`i`, then Enter).
fn picker_actions<W, A: i3tui_tiles::App>(
    component: &str,
    moved: i3tui_tiles::actions::Handler<W, A>,
    typing: i3tui_tiles::actions::Handler<W, A>,
) -> i3tui_tiles::actions::Actions<W, A> {
    use i3tui_tiles::Bind;
    i3tui_tiles::actions::Actions::new(component)
        .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
        .bind_all(
            [
                Bind::motion("h", "day-before", "the day before"),
                Bind::motion("l", "day-after", "the day after"),
                Bind::motion("k", "week-before", "a week before"),
                Bind::motion("j", "week-after", "a week after"),
                Bind::motion("H", "month-before", "a month before"),
                Bind::motion("L", "month-after", "a month after"),
                Bind::act("t", "today", "today"),
            ],
            moved,
        )
        .bind(
            Bind::act("i", "type-date", "type it").enters_mode("typing"),
            typing,
        )
        .mode(i3tui_tiles::ModeMap::new("typing", "INPUT").text())
        .bind_all(
            [
                Bind::act("Enter", "typed-end", "take what is typed"),
                Bind::act("Esc", "typed-cancel", "leave it as it was"),
                Bind::act("Backspace", "typed-back", "delete a character"),
            ],
            typing,
        )
}

/// How many days a motion moves.
fn days_of(action: &str) -> Option<(i64, bool)> {
    Some(match action {
        "day-before" => (-1, false),
        "day-after" => (1, false),
        "week-before" => (-7, false),
        "week-after" => (7, false),
        "month-before" => (-1, true),
        "month-after" => (1, true),
        _ => return None,
    })
}

/// A date picker as a part of a pane, with its keys.
pub struct DatePickerWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    picker: DatePicker,
    theme: Theme,
    typing: Option<String>,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

/// What a widget does with a typed line: the text, or why not.
fn typed_line(
    typing: &mut Option<String>,
    act: &i3tui_tiles::Act,
    pane: &mut i3tui_tiles::PaneCtx<'_>,
) -> Option<String> {
    match act.action.as_str() {
        "type-date" => *typing = Some(String::new()),
        "type" => {
            if let (Some(line), Some(c)) = (typing.as_mut(), act.text) {
                line.push(c);
            }
        }
        "typed-back" => {
            if let Some(line) = typing.as_mut() {
                line.pop();
            }
        }
        "typed-cancel" => {
            *typing = None;
            pane.set_mode("normal");
        }
        "typed-end" => {
            pane.set_mode("normal");
            return typing.take();
        }
        _ => {}
    }
    None
}

impl<A: i3tui_tiles::App> DatePickerWidget<A> {
    /// `picker` in `theme`.
    #[must_use]
    pub fn new(picker: DatePicker, theme: Theme) -> Self {
        Self {
            picker,
            theme,
            typing: None,
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// Today chosen, today read from the clock (UTC).
    #[must_use]
    pub fn today(theme: Theme) -> Self {
        Self::new(DatePicker::new(today_utc()), theme)
    }

    /// Its picker.
    #[must_use]
    pub const fn picker(&self) -> &DatePicker {
        &self.picker
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        picker_actions("date", Self::moved, Self::typed)
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL"))
            .bind_all(
                [
                    Bind::act("+", "later", "five minutes later"),
                    Bind::act("-", "earlier", "five minutes earlier"),
                ],
                Self::moved,
            )
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let times = i64::try_from(act.count.unwrap_or(1)).unwrap_or(1);
        match (act.action.as_str(), days_of(&act.action)) {
            (_, Some((by, true))) => self.picker.step_month(by * times),
            (_, Some((by, false))) => self.picker.step_day(by * times),
            ("later", _) => self.picker.step_time(times),
            ("earlier", _) => self.picker.step_time(-times),
            _ => self.picker.to_today(),
        }
        i3tui_tiles::Outcome::Handled
    }

    fn typed(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if let Some(line) = typed_line(&mut self.typing, act, pane)
            && let Err(why) = self.picker.typed(&line)
        {
            pane.say(why);
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for DatePickerWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &i3tui_tiles::PaneView<'_>) {
        DatePickerView::new(&self.picker, &self.theme).render(area, buf);
        if let Some(line) = &self.typing {
            let y = area.y + MONTH_HEIGHT;
            if y < area.bottom() {
                let shown = format!("{line}▏");
                buf.set_stringn(
                    area.x,
                    y,
                    " ".repeat(usize::from(area.width)),
                    usize::from(area.width),
                    self.theme.plain(),
                );
                buf.set_stringn(
                    area.x,
                    y,
                    shown,
                    usize::from(area.width),
                    Theme::coloured(self.theme.focused),
                );
            }
        }
    }

    fn height(&self, _width: u16) -> Option<u16> {
        Some(MONTH_HEIGHT + 1)
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if act.action == "type" {
            return self.typed(act, pane);
        }
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn status(&self) -> Option<String> {
        Some(self.picker.text())
    }
}

/// A range picker as a part of a pane, with its keys.
pub struct RangePickerWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    picker: RangePicker,
    theme: Theme,
    typing: Option<String>,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> RangePickerWidget<A> {
    /// `picker` in `theme`.
    #[must_use]
    pub fn new(picker: RangePicker, theme: Theme) -> Self {
        Self {
            picker,
            theme,
            typing: None,
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// No range yet, today read from the clock (UTC).
    #[must_use]
    pub fn today(theme: Theme) -> Self {
        Self::new(RangePicker::new(today_utc()), theme)
    }

    /// Its picker.
    #[must_use]
    pub const fn picker(&self) -> &RangePicker {
        &self.picker
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        picker_actions("date-range", Self::moved, Self::typed)
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL"))
            .bind(
                Bind::act("Space", "pick", "its first day, then its last"),
                Self::picked,
            )
            .bind_all(
                [
                    // Letters, not digits: a digit is a count here.
                    Bind::act("d", "preset-1", "the last 24 hours"),
                    Bind::act("w", "preset-7", "the last 7 days"),
                    Bind::act("m", "preset-30", "the last 30 days"),
                ],
                Self::picked,
            )
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let times = i64::try_from(act.count.unwrap_or(1)).unwrap_or(1);
        match days_of(&act.action) {
            Some((by, true)) => self.picker.step_month(by * times),
            Some((by, false)) => self.picker.step_day(by * times),
            None => self.picker.to_today(),
        }
        i3tui_tiles::Outcome::Handled
    }

    fn picked(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if let Some(days) = act
            .action
            .strip_prefix("preset-")
            .and_then(|days| days.parse::<i64>().ok())
        {
            self.picker.preset(days);
        } else if self.picker.pick() {
            pane.say(self.picker.text());
        }
        i3tui_tiles::Outcome::Handled
    }

    fn typed(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if let Some(line) = typed_line(&mut self.typing, act, pane)
            && let Err(why) = self.picker.typed(&line)
        {
            pane.say(why);
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for RangePickerWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &i3tui_tiles::PaneView<'_>) {
        RangePickerView::new(&self.picker, &self.theme).render(area, buf);
        if let Some(line) = &self.typing {
            let y = area.y + MONTH_HEIGHT;
            if y < area.bottom() {
                let width = usize::from(area.width);
                buf.set_stringn(area.x, y, " ".repeat(width), width, self.theme.plain());
                buf.set_stringn(
                    area.x,
                    y,
                    format!("{line}▏"),
                    width,
                    Theme::coloured(self.theme.focused),
                );
            }
        }
    }

    fn height(&self, _width: u16) -> Option<u16> {
        Some(MONTH_HEIGHT + 1)
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if act.action == "type" {
            return self.typed(act, pane);
        }
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn status(&self) -> Option<String> {
        Some(self.picker.text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `keys` come to in a widget's first mode named `normal`, as the
    /// manager reads them: the last step's action, if it acts.
    fn acted(keymaps: &i3tui_tiles::Keymaps, keys: &str) -> Option<String> {
        use i3tui_tiles::keymap::{Reader, Step, keys_of};
        let mode = keymaps.modes.iter().find(|mode| mode.name == "normal")?;
        let mut reader = Reader::default();
        let mut last = None;
        for chord in keys_of(keys).ok()? {
            last = Some(reader.feed(mode, chord));
        }
        match last {
            Some(Step::Act(act)) => Some(act.action),
            _ => None,
        }
    }

    #[test]
    fn every_key_of_the_pickers_is_read_in_their_one_normal_mode() {
        let date = DatePickerWidget::<i3tui_tiles::NoApp>::actions().keymaps();
        assert_eq!(
            date.modes
                .iter()
                .filter(|mode| mode.name == "normal")
                .count(),
            1
        );
        assert_eq!(acted(&date, "+").as_deref(), Some("later"));
        assert_eq!(acted(&date, "-").as_deref(), Some("earlier"));
        let range = RangePickerWidget::<i3tui_tiles::NoApp>::actions().keymaps();
        assert_eq!(acted(&range, "Space").as_deref(), Some("pick"));
        assert_eq!(acted(&range, "w").as_deref(), Some("preset-7"));
        // A digit still a count: 3 days after.
        assert_eq!(acted(&range, "3l").as_deref(), Some("day-after"));
    }

    #[test]
    fn a_year_past_four_digits_is_no_day() {
        assert!(parse_day("1000000000000-01-01").is_err());
        assert!(parse_day("10000-01-01").is_err());
        assert_eq!(
            day_text(parse_day("9999-12-31").unwrap_or_default()),
            "9999-12-31"
        );
    }

    #[test]
    fn months_have_their_days_and_a_month_on_keeps_the_day_it_can() {
        assert_eq!(days_in(2024, 2), 29);
        assert_eq!(days_in(2026, 2), 28);
        assert_eq!(days_in(2026, 12), 31);
        assert_eq!(weekday(days_from_civil(2026, 12, 1)), 1, "a Tuesday");
        let jan31 = days_from_civil(2026, 1, 31);
        assert_eq!(day_text(add_months(jan31, 1)), "2026-02-28");
        assert_eq!(day_text(add_months(jan31, -2)), "2025-11-30");
    }

    #[test]
    fn a_time_is_picked_by_five_minutes_and_typed() {
        let today = days_from_civil(2026, 12, 1);
        let mut at = DatePicker::new(today).with_time(23 * 60 + 55);
        at.step_time(1);
        assert_eq!(
            at.text(),
            "2026-12-01 00:00",
            "round the clock, the day kept"
        );
        assert!(at.typed("2026-12-24 18:30").is_ok());
        assert_eq!(at.text(), "2026-12-24 18:30");
        assert!(at.typed("2026-12-24 25:00").is_err());
        assert_eq!(at.time() % DAY, (18 * 60 + 30) * 60);
    }

    #[test]
    fn a_range_is_picked_either_way_round_and_typed() {
        let today = days_from_civil(2026, 12, 1);
        let mut range = RangePicker::new(today);
        assert!(!range.pick(), "its first day");
        range.step_day(-3);
        assert!(range.holds(today - 1), "shaded to the cursor while picking");
        assert!(range.pick());
        assert_eq!(range.text(), "2026-11-28 → 2026-12-01");
        assert_eq!(range.range(), Some(((today - 3) * DAY, (today + 1) * DAY)));
        assert!(range.typed("2026-11-30..2026-11-01").is_ok());
        assert_eq!(range.text(), "2026-11-01 → 2026-11-30");
        range.preset(1);
        assert_eq!(
            range.days(),
            Some((today, today)),
            "the last 24 hours: today"
        );
    }

    #[test]
    fn a_month_is_drawn_from_monday_its_cursor_reversed() {
        let theme = Theme::default();
        let today = days_from_civil(2026, 12, 1);
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 8));
        MonthView::new(today, today, &theme)
            .cursor(today + 1)
            .render(buf.area, &mut buf);
        let row = |y: u16| -> String { (0..20).map(|x| buf[(x, y)].symbol()).collect() };
        assert_eq!(row(0).trim(), "December 2026");
        assert_eq!(row(1), "Mo Tu We Th Fr Sa Su");
        assert_eq!(row(2), "    1  2  3  4  5  6");
        assert!(buf[(6, 2)].modifier.contains(Modifier::REVERSED), "the 2nd");
        assert!(buf[(4, 2)].modifier.contains(Modifier::UNDERLINED), "today");
    }

    #[test]
    fn every_key_does_something() {
        let date = DatePickerWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(date.unhandled(), Vec::<String>::new());
        let range = RangePickerWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(range.unhandled(), Vec::<String>::new());
    }
}
