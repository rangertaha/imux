//! Login, lockout and logout screens.
//!
//! [`Login`] is the model of a login: a username and a password typed
//! hidden, nothing more; Enter in the username goes to the password,
//! Enter in the password logs in. It keeps the wrong tries so far. [`Login::submit`] hands the two to
//! a check the application gives and answers with an [`Attempt`]. After
//! [`Policy::tries`] wrong ones in a row it locks out for
//! [`Policy::wait`], twice as long each lockout after (up to
//! [`Policy::most`]); [`LoginView`] then draws the lockout screen, the
//! time left counting down, instead of the form.
//!
//! [`Logout`] is a confirm to log out: Log out or Stay, and, if given a
//! time, a countdown that logs out when it runs out (an idle session,
//! say). [`LogoutView`] draws it.
//!
//! With the `passphrase` feature, [`Passphrase`] keeps a passphrase as an
//! Argon2 hash (a PHC string, to store) and checks one against it.
//!
//! ```
//! use std::time::{Duration, Instant};
//! use imux_widgets::auth::{Attempt, Login, Policy};
//!
//! let now = Instant::now();
//! let check = |user: &str, secret: &str| user == "ada" && secret == "open sesame";
//! let mut login = Login::new("Sign in").with_policy(Policy {
//!     tries: 2,
//!     wait: Duration::from_secs(30),
//!     most: Duration::from_secs(600),
//! });
//! login.type_str("ada");
//! login.next();
//! login.type_str("wrong");
//! assert_eq!(login.submit(now, check), Attempt::Denied { left: 1 });
//! login.type_str("wrong again");
//! assert!(matches!(login.submit(now, check), Attempt::LockedOut { .. }));
//! assert_eq!(login.locked(now), Some(Duration::from_secs(30)));
//! // Locked: the right password waits too.
//! login.type_str("open sesame");
//! assert!(matches!(login.submit(now, check), Attempt::Waiting { .. }));
//! let later = now + Duration::from_secs(31);
//! login.type_str("open sesame");
//! assert_eq!(login.submit(later, check), Attempt::Granted("ada".to_owned()));
//! ```

use std::time::{Duration, Instant};

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Widget};
use unicode_width::UnicodeWidthStr;

/// The longest a wait is taken as (a hundred years): a host's policy of
/// `Duration::MAX` waits that long, never past what time can say.
const LONGEST: Duration = Duration::from_hours(100 * 365 * 24);

/// How many wrong tries lock a login out, and for how long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Wrong tries in a row before a lockout.
    pub tries: u32,
    /// The first lockout's length; each after it is twice the one before.
    pub wait: Duration,
    /// The longest a lockout grows.
    pub most: Duration,
}

impl Default for Policy {
    /// Three tries, then 30 seconds, doubling up to 15 minutes.
    fn default() -> Self {
        Self {
            tries: 3,
            wait: Duration::from_secs(30),
            most: Duration::from_mins(15),
        }
    }
}

/// What a login's submit came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    /// Let in: the user's name (empty for a passphrase alone).
    Granted(String),
    /// Wrong: the tries left before a lockout.
    Denied {
        /// Tries left.
        left: u32,
    },
    /// Wrong, and the last try: locked out until then.
    LockedOut {
        /// When it may be tried again.
        until: Instant,
    },
    /// Locked out already: not tried.
    Waiting {
        /// The time left.
        left: Duration,
    },
    /// A field left empty: not tried.
    Empty,
}

/// The fields of a login, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The user's name.
    User,
    /// The password.
    Secret,
}

/// A login. Its passphrase is never printed ([`Debug`] hides it) and
/// is overwritten when cleared, deleted or dropped.
#[derive(Clone)]
pub struct Login {
    title: String,
    user: Vec<char>,
    secret: Vec<char>,
    focus: Focus,
    failures: u32,
    lockouts: u32,
    until: Option<Instant>,
    message: Option<(bool, String)>,
    policy: Policy,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("title", &self.title)
            .field("user", &self.user())
            .field("secret", &format_args!("<{} hidden>", self.secret.len()))
            .field("focus", &self.focus)
            .field("failures", &self.failures)
            .field("lockouts", &self.lockouts)
            .field("until", &self.until)
            .field("message", &self.message)
            .field("policy", &self.policy)
            .finish()
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.forget_secret();
    }
}

/// Overwrites `bytes` with zeroes, kept from being optimised away.
fn wipe(mut bytes: Vec<u8>) {
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

impl Login {
    /// A login titled `title`, asking a user's name and a passphrase.
    #[must_use]
    pub fn new(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            user: Vec::new(),
            secret: Vec::new(),
            focus: Focus::User,
            failures: 0,
            lockouts: 0,
            until: None,
            message: None,
            policy: Policy::default(),
        }
    }

    /// The user's name filled in: the focus on the passphrase.
    #[must_use]
    pub fn with_user(mut self, user: &str) -> Self {
        self.user = user.chars().collect();
        self.focus = Focus::Secret;
        self
    }

    /// With `policy`'s tries and lockouts.
    #[must_use]
    pub fn with_policy(mut self, policy: Policy) -> Self {
        self.policy = policy;
        self
    }

    /// Its title.
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The user's name typed.
    #[must_use]
    pub fn user(&self) -> String {
        self.user.iter().collect()
    }

    /// The field with the focus.
    #[must_use]
    pub const fn focus(&self) -> Focus {
        self.focus
    }

    /// The wrong tries since the last lockout or the last let in.
    #[must_use]
    pub const fn failures(&self) -> u32 {
        self.failures
    }

    /// The lockouts so far.
    #[must_use]
    pub const fn lockouts(&self) -> u32 {
        self.lockouts
    }

    /// What it says under its fields: whether an error, and the words.
    #[must_use]
    pub fn message(&self) -> Option<(bool, &str)> {
        self.message
            .as_ref()
            .map(|(error, text)| (*error, text.as_str()))
    }

    /// The time left locked out at `now`, if locked out.
    #[must_use]
    pub fn locked(&self, now: Instant) -> Option<Duration> {
        self.until
            .and_then(|until| until.checked_duration_since(now))
            .filter(|left| !left.is_zero())
    }

    /// How long the next lockout lasts.
    #[must_use]
    pub fn next_wait(&self) -> Duration {
        let doubled = self
            .policy
            .wait
            .saturating_mul(2u32.saturating_pow(self.lockouts.min(31)));
        doubled.min(self.policy.most)
    }

    /// Types `c` into the field with the focus.
    pub fn type_char(&mut self, c: char) {
        match self.focus {
            Focus::User => self.user.push(c),
            Focus::Secret => self.secret.push(c),
        }
    }

    /// Types `text` into the field with the focus.
    pub fn type_str(&mut self, text: &str) {
        text.chars().for_each(|c| self.type_char(c));
    }

    /// Deletes the last character of the field with the focus.
    pub fn backspace(&mut self) {
        match self.focus {
            Focus::User => {
                self.user.pop();
            }
            Focus::Secret => {
                if let Some(last) = self.secret.last_mut() {
                    *last = '\0';
                }
                self.secret.pop();
            }
        }
    }

    /// Tab: the other field.
    pub const fn next(&mut self) {
        self.focus = match self.focus {
            Focus::User => Focus::Secret,
            Focus::Secret => Focus::User,
        };
    }

    /// Clears the passphrase typed, its characters overwritten.
    fn forget_secret(&mut self) {
        self.secret.iter_mut().for_each(|c| *c = '\0');
        std::hint::black_box(&self.secret);
        self.secret.clear();
    }

    /// Submits it at `now`: `check` is handed the user's name and the
    /// passphrase, unless locked out or a field is empty. The passphrase
    /// is cleared after, right or wrong.
    pub fn submit(&mut self, now: Instant, check: impl FnOnce(&str, &str) -> bool) -> Attempt {
        if let Some(left) = self.locked(now) {
            self.forget_secret();
            return Attempt::Waiting { left };
        }
        self.until = None;
        let user = self.user();
        if user.trim().is_empty() || self.secret.is_empty() {
            self.message = Some((true, "both fields are needed".to_owned()));
            self.focus = if user.trim().is_empty() {
                Focus::User
            } else {
                Focus::Secret
            };
            return Attempt::Empty;
        }
        let secret: String = self.secret.iter().collect();
        let right = check(&user, &secret);
        wipe(secret.into_bytes());
        self.forget_secret();
        if right {
            self.failures = 0;
            self.message = None;
            return Attempt::Granted(user);
        }
        self.failures += 1;
        self.focus = Focus::Secret;
        let left = self.policy.tries.saturating_sub(self.failures);
        if left == 0 {
            let until = now + self.next_wait().min(LONGEST);
            self.until = Some(until);
            self.lockouts += 1;
            self.failures = 0;
            self.message = None;
            return Attempt::LockedOut { until };
        }
        self.message = Some((
            true,
            format!(
                "wrong username or password · {left} {} left",
                if left == 1 { "try" } else { "tries" }
            ),
        ));
        Attempt::Denied { left }
    }
}

/// `left` as minutes and seconds, rounded up: `0:30`, `2:00`.
#[must_use]
pub fn countdown(left: Duration) -> String {
    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The width of the screens' boxes.
const WIDE: u16 = 44;

/// A box of `height` rows centred in `area`, cleared, its border in
/// `colour` and `title` on it: the room inside.
fn framed(
    area: Rect,
    height: u16,
    title: &str,
    edge: Style,
    theme: &Theme,
    buf: &mut Buffer,
) -> Rect {
    let width = WIDE.min(area.width);
    let height = height.min(area.height);
    let at = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    Clear.render(at, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(edge)
        .title(format!(" {title} "))
        .title_style(edge.add_modifier(Modifier::BOLD))
        .style(theme.plain());
    let inner = block.inner(at);
    block.render(at, buf);
    inner
}

/// `text` centred on row `y` of `inside`.
fn centred(buf: &mut Buffer, inside: Rect, y: u16, text: &str, style: Style) {
    if y >= inside.bottom() {
        return;
    }
    let width = u16::try_from(text.width())
        .unwrap_or(u16::MAX)
        .min(inside.width);
    buf.set_stringn(
        inside.x + (inside.width - width) / 2,
        y,
        text,
        usize::from(width),
        style,
    );
}

/// Draws a [`Login`] centred in an area: its form, or while locked out,
/// the lockout screen. Where the cursor goes is [`LoginView::draw`]'s
/// answer.
pub struct LoginView<'a> {
    login: &'a Login,
    theme: &'a Theme,
    now: Instant,
    focused: bool,
}

impl<'a> LoginView<'a> {
    /// `login` in `theme`, as at `now` (the lockout's time left).
    #[must_use]
    pub const fn new(login: &'a Login, theme: &'a Theme, now: Instant) -> Self {
        Self {
            login,
            theme,
            now,
            focused: true,
        }
    }

    /// Whether it has the focus: its cursor shown.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Draws it into `area`: where the cursor goes, in a field.
    pub fn draw(self, area: Rect, buf: &mut Buffer) -> Option<Position> {
        if area.width < 20 || area.height < 7 {
            return None;
        }
        if let Some(left) = self.login.locked(self.now) {
            self.draw_lockout(area, left, buf);
            return None;
        }
        let login = self.login;
        let theme = self.theme;
        let edge = Theme::coloured(theme.focused);
        // A blank, Username, a blank, Password, a line for what went
        // wrong, inside its edges.
        let inside = framed(area, 7, &login.title, edge, theme, buf);
        let label_width = 10;
        let room = usize::from(inside.width.saturating_sub(label_width + 2));
        let mut y = inside.y + 1;
        let mut cursor = None;
        let mut field = |buf: &mut Buffer, y: u16, label: &str, text: String, here: bool| {
            let x = inside.x + 1;
            buf.set_stringn(x, y, label, usize::from(label_width), theme.dim());
            let style = if here {
                Theme::coloured(theme.text).add_modifier(Modifier::UNDERLINED)
            } else {
                theme.plain().add_modifier(Modifier::UNDERLINED)
            };
            let at = x + label_width;
            buf.set_stringn(at, y, " ".repeat(room), room, style);
            let (shown, x) = crate::in_sight(&text, text.chars().count(), room);
            buf.set_stringn(at, y, &shown, room, style);
            if here {
                cursor = Some(Position::new(at + u16::try_from(x).unwrap_or(0), y));
            }
        };
        field(buf, y, "Username", login.user(), login.focus == Focus::User);
        y += 2;
        let dots = if theme.glyphs.cursor.is_ascii() {
            '*'
        } else {
            '•'
        };
        let hidden: String = std::iter::repeat_n(dots, login.secret.len()).collect();
        field(buf, y, "Password", hidden, login.focus == Focus::Secret);
        y += 1;
        if let Some((error, text)) = login.message() {
            let style = if error {
                Theme::coloured(theme.danger)
            } else {
                theme.dim()
            };
            buf.set_stringn(inside.x + 1, y, text, usize::from(inside.width - 2), style);
        }
        cursor.filter(|_| self.focused)
    }

    /// The lockout screen: why, and the time left counting down.
    fn draw_lockout(&self, area: Rect, left: Duration, buf: &mut Buffer) {
        let theme = self.theme;
        let danger = Theme::coloured(theme.danger);
        let inside = framed(area, 9, "Locked out", danger, theme, buf);
        let mut y = inside.y + 1;
        centred(buf, inside, y, "Too many wrong tries.", theme.plain());
        y += 2;
        centred(
            buf,
            inside,
            y,
            &format!("Try again in {}", countdown(left)),
            danger.add_modifier(Modifier::BOLD),
        );
        y += 1;
        // The time left as a bar draining.
        let whole = self.login.until.map_or(left, |_| {
            self.login
                .policy
                .wait
                .saturating_mul(2u32.saturating_pow(self.login.lockouts.saturating_sub(1).min(31)))
                .min(self.login.policy.most)
        });
        let width = inside.width.saturating_sub(6);
        let fraction = if whole.is_zero() {
            0.0
        } else {
            (left.as_secs_f64() / whole.as_secs_f64()).clamp(0.0, 1.0)
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let filled = (f64::from(width) * fraction).ceil() as u16;
        let bar: String = (0..width)
            .map(|at| if at < filled { '━' } else { '─' })
            .collect();
        if y >= inside.bottom() {
            return;
        }
        let bar_x = inside.x + (inside.width - width) / 2;
        buf.set_stringn(bar_x, y, &bar, usize::from(width), theme.dim());
        buf.set_stringn(
            bar_x,
            y,
            bar.chars().take(usize::from(filled)).collect::<String>(),
            usize::from(filled),
            danger,
        );
        y += 2;
        let next = countdown(self.login.next_wait());
        centred(
            buf,
            inside,
            y,
            &format!("lockout {} · the next lasts {next}", self.login.lockouts),
            theme.dim(),
        );
    }
}

/// What a logout was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogoutAnswer {
    /// Log out (chosen, or its countdown ran out).
    LogOut,
    /// Stay logged in.
    Stay,
}

/// A confirm to log out, with a countdown if given a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logout {
    user: String,
    message: String,
    button: usize,
    deadline: Option<(Instant, Duration)>,
}

impl Logout {
    /// Logging `user` out (empty: no name said).
    #[must_use]
    pub fn new(user: &str) -> Self {
        Self {
            user: user.to_owned(),
            message: String::new(),
            button: 0,
            deadline: None,
        }
    }

    /// Saying `message` under the question.
    #[must_use]
    pub fn with_message(mut self, message: &str) -> Self {
        message.clone_into(&mut self.message);
        self
    }

    /// Logging out by itself `after` from `now`, unless Stay is chosen.
    #[must_use]
    pub fn after(mut self, after: Duration, now: Instant) -> Self {
        self.deadline = Some((now + after.min(LONGEST), after));
        self
    }

    /// The button chosen: 0 Log out, 1 Stay.
    #[must_use]
    pub const fn button(&self) -> usize {
        self.button
    }

    /// Tab: the other button.
    pub const fn next_button(&mut self) {
        self.button = 1 - self.button;
    }

    /// A click at `at`, in the cells `hits` were drawn in
    /// ([`LogoutView::drawn`]): the button under it chosen and answered.
    pub fn click(&mut self, hits: &crate::button::Hits, at: Position) -> Option<LogoutAnswer> {
        self.button = hits.at(at)?;
        Some(self.enter())
    }

    /// Enter: the button chosen.
    #[must_use]
    pub const fn enter(&self) -> LogoutAnswer {
        if self.button == 0 {
            LogoutAnswer::LogOut
        } else {
            LogoutAnswer::Stay
        }
    }

    /// Esc: stay.
    #[must_use]
    pub const fn escape(&self) -> LogoutAnswer {
        LogoutAnswer::Stay
    }

    /// The countdown's time left at `now`, if it has one.
    #[must_use]
    pub fn left(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|(at, _)| at.checked_duration_since(now).unwrap_or_default())
    }

    /// Whether its countdown has run out at `now`.
    #[must_use]
    pub fn due(&self, now: Instant) -> bool {
        self.left(now).is_some_and(|left| left.is_zero())
    }
}

/// Draws a [`Logout`] centred in an area.
pub struct LogoutView<'a> {
    logout: &'a Logout,
    theme: &'a Theme,
    now: Instant,
}

impl<'a> LogoutView<'a> {
    /// `logout` in `theme`, as at `now` (its countdown).
    #[must_use]
    pub const fn new(logout: &'a Logout, theme: &'a Theme, now: Instant) -> Self {
        Self { logout, theme, now }
    }
}

impl Widget for LogoutView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let _ = self.drawn(area, buf);
    }
}

impl LogoutView<'_> {
    /// Draws it in `area`: where its buttons went, for a click
    /// ([`Logout::click`]).
    pub fn drawn(self, area: Rect, buf: &mut Buffer) -> crate::button::Hits {
        if area.width < 20 || area.height < 7 {
            return crate::button::Hits::default();
        }
        let logout = self.logout;
        let theme = self.theme;
        let edge = Theme::coloured(theme.focused);
        // Wrapped to the box as wide as the area lets it be, its edges
        // and a cell each side left.
        let lines = crate::dialog::wrapped(&logout.message, usize::from(WIDE.min(area.width) - 4));
        let message = if logout.message.is_empty() {
            0
        } else {
            lines.len() + 1
        };
        let countdown_rows = if logout.deadline.is_some() { 2 } else { 0 };
        let rows = 4 + u16::try_from(message).unwrap_or(0) + countdown_rows;
        let inside = framed(area, rows + 2, "Log out", edge, theme, buf);
        let mut y = inside.y + 1;
        let question = if logout.user.is_empty() {
            "Log out?".to_owned()
        } else {
            format!("Log out {}?", logout.user)
        };
        buf.set_stringn(
            inside.x + 1,
            y,
            &question,
            usize::from(inside.width - 2),
            theme.plain().add_modifier(Modifier::BOLD),
        );
        y += 2;
        if !logout.message.is_empty() {
            for line in &lines {
                if y >= inside.bottom() {
                    break;
                }
                buf.set_stringn(
                    inside.x + 1,
                    y,
                    line,
                    usize::from(inside.width - 2),
                    theme.dim(),
                );
                y += 1;
            }
            y += 1;
        }
        if let Some(left) = logout.left(self.now).filter(|_| y < inside.bottom()) {
            buf.set_stringn(
                inside.x + 1,
                y,
                format!("Logging out in {}", countdown(left)),
                usize::from(inside.width - 2),
                Theme::coloured(theme.focused),
            );
            y += 2;
        }
        crate::button::Buttons::new(&["Log out", "Stay"])
            .chosen(Some(logout.button))
            .styles(edge, theme.plain())
            .align(crate::button::Align::Right)
            .draw(
                buf,
                Rect::new(
                    inside.x,
                    inside.y,
                    inside.width.saturating_sub(2),
                    inside.height,
                ),
                inside.x,
                y.min(inside.bottom().saturating_sub(1)),
            )
    }
}

/// What says whether a name and a passphrase are right.
pub type Check = dyn Fn(&str, &str) -> bool;

/// A login as a part of a pane, with its keys: always typing; Tab or an
/// arrow the other field, Enter the password or, from it, log in. Who was let in is
/// kept for the application to take ([`LoginWidget::take_granted`]).
pub struct LoginWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    login: Login,
    check: Box<Check>,
    theme: Theme,
    at: Option<Position>,
    granted: Option<String>,
    /// The countdown last drawn, while locked out.
    shown: Option<String>,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> LoginWidget<A> {
    /// `login` in `theme`, `check` saying whether a name and passphrase
    /// are right.
    #[must_use]
    pub fn new(login: Login, check: impl Fn(&str, &str) -> bool + 'static, theme: Theme) -> Self {
        Self {
            login,
            check: Box::new(check),
            theme,
            at: None,
            granted: None,
            shown: None,
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// Its login.
    #[must_use]
    pub const fn login(&self) -> &Login {
        &self.login
    }

    /// Its login, to change.
    pub const fn login_mut(&mut self) -> &mut Login {
        &mut self.login
    }

    /// Who was let in, once: taken.
    pub const fn take_granted(&mut self) -> Option<String> {
        self.granted.take()
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("login")
            .mode(i3tui_tiles::ModeMap::new("login", "LOGIN").text())
            .bind_all(
                [
                    Bind::act("Tab", "next", "the other field"),
                    Bind::act("Down", "next", "the other field"),
                    Bind::act("Shift+Tab", "next", "the other field"),
                    Bind::act("Up", "next", "the other field"),
                    Bind::act("Backspace", "backspace", "delete before the cursor"),
                    Bind::act("Enter", "enter", "the password; from it, log in"),
                ],
                Self::key,
            )
    }

    fn key(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let login = &mut self.login;
        match act.action.as_str() {
            "type" => {
                if let Some(c) = act.text {
                    login.type_char(c);
                }
            }
            "next" => login.next(),
            "backspace" => login.backspace(),
            "enter" if login.focus() == Focus::User => login.next(),
            _ => match login.submit(Instant::now(), &self.check) {
                Attempt::Granted(user) => {
                    pane.say("logged in");
                    self.granted = Some(user);
                }
                Attempt::LockedOut { .. } => pane.say("locked out"),
                Attempt::Waiting { left } => {
                    pane.say(format!("locked out: try again in {}", countdown(left)));
                }
                Attempt::Denied { .. } | Attempt::Empty => {}
            },
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for LoginWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        let now = Instant::now();
        self.shown = self.login.locked(now).map(countdown);
        self.at = LoginView::new(&self.login, &self.theme, now)
            .focused(view.focused)
            .draw(area, buf);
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
            return self.key(act, pane);
        }
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn cursor(&self) -> Option<Position> {
        self.at
    }

    /// Locked out: once a second, as its countdown changes (or ends).
    fn stale(&self) -> bool {
        self.login.locked(Instant::now()).map(countdown) != self.shown
    }

    fn status(&self) -> Option<String> {
        self.login
            .locked(Instant::now())
            .map(|left| format!("locked out {}", countdown(left)))
    }
}

/// A logout as a part of a pane, with its keys: Tab the other button,
/// Enter, Esc to stay. Its answer is kept for the application to take
/// ([`LogoutWidget::take_answer`]), a countdown run out answering
/// [`LogoutAnswer::LogOut`].
pub struct LogoutWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    logout: Logout,
    theme: Theme,
    answer: Option<LogoutAnswer>,
    /// The countdown last drawn.
    shown: Option<String>,
    /// Where its buttons were drawn, in its own cells.
    hits: crate::button::Hits,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> LogoutWidget<A> {
    /// `logout` in `theme`.
    #[must_use]
    pub fn new(logout: Logout, theme: Theme) -> Self {
        Self {
            logout,
            theme,
            answer: None,
            shown: None,
            hits: crate::button::Hits::default(),
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// Its answer, once given: taken.
    pub const fn take_answer(&mut self) -> Option<LogoutAnswer> {
        self.answer.take()
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("logout")
            .mode(i3tui_tiles::ModeMap::new("logout", "LOGOUT"))
            .bind_all(
                [
                    Bind::act("Tab", "next", "the other button"),
                    Bind::act("Left", "next", "the other button"),
                    Bind::act("Right", "next", "the other button"),
                    Bind::act("Enter", "enter", "the button chosen"),
                    Bind::act("Esc", "stay", "stay logged in"),
                ],
                Self::key,
            )
    }

    fn key(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let answer = match act.action.as_str() {
            "next" => {
                self.logout.next_button();
                return i3tui_tiles::Outcome::Handled;
            }
            "enter" => self.logout.enter(),
            _ => self.logout.escape(),
        };
        self.answered(answer, pane)
    }

    /// `answer` given: said, kept for the application.
    fn answered(
        &mut self,
        answer: LogoutAnswer,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        pane.say(match answer {
            LogoutAnswer::LogOut => "logged out",
            LogoutAnswer::Stay => "staying",
        });
        self.logout.deadline = None;
        self.answer = Some(answer);
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for LogoutWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &i3tui_tiles::PaneView<'_>) {
        let now = Instant::now();
        if self.logout.due(now) && self.answer.is_none() {
            self.logout.deadline = None;
            self.answer = Some(LogoutAnswer::LogOut);
        }
        self.shown = self.logout.left(now).map(countdown);
        self.hits = LogoutView::new(&self.logout, &self.theme, now)
            .drawn(area, buf)
            .relative_to(Position::new(area.x, area.y));
    }

    /// A click on a button presses it.
    fn click(
        &mut self,
        at: Position,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match self.logout.click(&self.hits, at) {
            Some(answer) => self.answered(answer, pane),
            None => i3tui_tiles::Outcome::Ignored,
        }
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

    /// Counting down: once a second, as its time left changes.
    fn stale(&self) -> bool {
        self.logout.left(Instant::now()).map(countdown) != self.shown
    }
}

/// A passphrase kept as an Argon2 hash: a PHC string to store (it holds
/// its salt and parameters), checked against what is typed.
#[cfg(feature = "passphrase")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passphrase(String);

#[cfg(feature = "passphrase")]
impl Passphrase {
    /// `secret` hashed, with a new random salt.
    ///
    /// # Errors
    ///
    /// When it cannot be hashed (no randomness to be had, say).
    pub fn new(secret: &str) -> Result<Self, String> {
        use argon2::password_hash::PasswordHasher;
        argon2::Argon2::default()
            .hash_password(secret.as_bytes())
            .map(|hash| Self(hash.to_string()))
            .map_err(|error| error.to_string())
    }

    /// A hash stored before, as its PHC string.
    ///
    /// # Errors
    ///
    /// When `phc` is not a PHC string.
    pub fn from_phc(phc: &str) -> Result<Self, String> {
        argon2::password_hash::phc::PasswordHash::new(phc)
            .map(|_| Self(phc.to_owned()))
            .map_err(|error| error.to_string())
    }

    /// Its PHC string, to store.
    #[must_use]
    pub fn phc(&self) -> &str {
        &self.0
    }

    /// Whether `secret` is it (compared in constant time).
    #[must_use]
    pub fn verify(&self, secret: &str) -> bool {
        use argon2::password_hash::PasswordVerifier;
        argon2::password_hash::phc::PasswordHash::new(&self.0).is_ok_and(|hash| {
            argon2::Argon2::default()
                .verify_password(secret.as_bytes(), &hash)
                .is_ok()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(width: u16, height: u16, draw: impl FnOnce(&mut Buffer)) -> Vec<String> {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        draw(&mut buf);
        (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    fn right(user: &str, secret: &str) -> bool {
        user == "ada" && secret == "pass"
    }

    #[test]
    fn small_areas_draw_without_panicking() {
        let theme = Theme::default();
        let now = Instant::now();
        let mut locked = Login::new("Login").with_user("ada");
        for _ in 0..3 {
            locked.type_str("nope");
            let _ = locked.submit(now, right);
        }
        assert!(locked.locked(now).is_some());
        let logout = Logout::new("ada")
            .with_message("Unsaved work in two panes will be kept for you, and more words to wrap.")
            .after(Duration::from_secs(30), now);
        for width in [20, 24, 40] {
            for height in 7..14 {
                screen(width, height, |buf| {
                    let area = buf.area;
                    let _ = LoginView::new(&locked, &theme, now).draw(area, buf);
                    LogoutView::new(&logout, &theme, now).render(area, buf);
                });
            }
        }
    }

    #[test]
    fn debug_hides_the_password() {
        let mut login = Login::new("Login").with_user("ada");
        login.type_str("hunter2");
        let printed = format!("{login:?}");
        assert!(!printed.contains("hunter2"), "{printed}");
        assert!(!printed.contains("'h'"), "{printed}");
        assert!(printed.contains("<7 hidden>"), "{printed}");
    }

    #[test]
    fn tab_and_enter_go_from_the_username_to_the_password() {
        let mut login = Login::new("Login");
        assert_eq!(login.focus(), Focus::User);
        login.next();
        assert_eq!(login.focus(), Focus::Secret);
        login.next();
        assert_eq!(login.focus(), Focus::User);
    }

    #[test]
    fn an_empty_field_is_not_tried_and_the_passphrase_is_cleared_after_a_try() {
        let now = Instant::now();
        let mut login = Login::new("Sign in");
        login.type_str("ada");
        assert_eq!(
            login.submit(now, |_, _| panic!("not tried")),
            Attempt::Empty
        );
        assert_eq!(login.focus(), Focus::Secret);
        login.type_str("nope");
        assert_eq!(login.submit(now, right), Attempt::Denied { left: 2 });
        assert!(login.secret.is_empty(), "cleared");
        assert_eq!(
            login.message(),
            Some((true, "wrong username or password · 2 tries left"))
        );
        login.type_str("pass");
        assert_eq!(login.submit(now, right), Attempt::Granted("ada".to_owned()));
        assert_eq!(login.failures(), 0);
    }

    #[test]
    fn a_policy_of_waits_past_what_time_says_never_panics() {
        let policy = Policy {
            tries: 1,
            wait: Duration::MAX,
            most: Duration::MAX,
        };
        let now = Instant::now();
        let mut login = Login::new("Sign in").with_user("ada").with_policy(policy);
        login.type_str("nope");
        assert!(matches!(
            login.submit(now, right),
            Attempt::LockedOut { .. }
        ));
        let _ = Logout::new("ada").after(Duration::MAX, now);
    }

    #[test]
    fn each_lockout_lasts_twice_the_one_before_up_to_the_most() {
        let policy = Policy {
            tries: 1,
            wait: Duration::from_secs(30),
            most: Duration::from_secs(100),
        };
        let mut now = Instant::now();
        let mut login = Login::new("Sign in").with_user("ada").with_policy(policy);
        for wait in [30, 60, 100, 100] {
            login.type_str("nope");
            assert_eq!(
                login.submit(now, right),
                Attempt::LockedOut {
                    until: now + Duration::from_secs(wait)
                }
            );
            now += Duration::from_secs(wait);
            assert_eq!(login.locked(now), None, "over after {wait} s");
        }
        assert_eq!(login.lockouts(), 4);
    }

    #[test]
    fn the_form_hides_the_passphrase_and_the_lockout_counts_down() {
        let theme = Theme::default();
        let now = Instant::now();
        let mut login = Login::new("Sign in").with_user("ada");
        login.type_str("abc");
        let shown = screen(50, 12, |buf| {
            let cursor = LoginView::new(&login, &theme, now).draw(buf.area, buf);
            assert!(cursor.is_some(), "in the passphrase");
        });
        let all = shown.join("\n");
        assert!(all.contains(" Sign in "), "{all}");
        assert!(all.contains("ada"), "{all}");
        assert!(all.contains("•••") && !all.contains("abc"), "{all}");
        assert!(
            all.contains("Username") && all.contains("Password"),
            "{all}"
        );
        assert!(!all.contains("[ "), "no buttons: {all}");
        for _ in 0..3 {
            login.type_str("x");
            let _ = login.submit(now, right);
        }
        let shown = screen(50, 12, |buf| {
            let cursor = LoginView::new(&login, &theme, now + Duration::from_millis(500))
                .draw(buf.area, buf);
            assert!(cursor.is_none(), "no field");
        });
        let all = shown.join("\n");
        assert!(all.contains(" Locked out "), "{all}");
        assert!(all.contains("Try again in 0:30"), "{all}");
        assert!(all.contains("the next lasts 1:00"), "{all}");
    }

    #[test]
    fn a_wrong_try_is_said_inside_the_box_and_a_narrow_logout_keeps_its_words() {
        let theme = Theme::default();
        let now = Instant::now();
        let mut login = Login::new("Sign in").with_user("ada");
        login.type_str("x");
        let _ = login.submit(now, right);
        let (_, said) = login.message().unwrap_or_default();
        // Its start: a long one is cut at the box's edge.
        let said: String = said.chars().take(12).collect();
        let shown = screen(50, 12, |buf| {
            let _ = LoginView::new(&login, &theme, now).draw(buf.area, buf);
        });
        let row = shown.iter().position(|row| row.contains(&said));
        let edge = shown.iter().rposition(|row| row.contains('└'));
        assert!(
            row.is_some_and(|row| edge.is_some_and(|edge| row < edge)),
            "{}",
            shown.join("\n")
        );
        let logout = Logout::new("ada")
            .with_message("Your programs keep running after you log out of this one.");
        let all = screen(24, 14, |buf| {
            LogoutView::new(&logout, &theme, now).render(buf.area, buf);
        })
        .join(" ");
        for word in ["programs", "running", "after", "log", "this", "one."] {
            assert!(all.contains(word), "{word}: {all}");
        }
    }

    #[test]
    fn a_logout_counts_down_and_is_due_at_zero() {
        let theme = Theme::default();
        let now = Instant::now();
        let mut logout = Logout::new("ada")
            .with_message("Your programs keep running.")
            .after(Duration::from_secs(10), now);
        assert!(!logout.due(now));
        assert!(logout.due(now + Duration::from_secs(10)));
        assert_eq!(logout.enter(), LogoutAnswer::LogOut);
        logout.next_button();
        assert_eq!(logout.enter(), LogoutAnswer::Stay);
        assert_eq!(logout.escape(), LogoutAnswer::Stay);
        let all = screen(50, 14, |buf| {
            LogoutView::new(&logout, &theme, now).render(buf.area, buf);
        })
        .join("\n");
        for text in [
            "Log out ada?",
            "keep running",
            "Logging out in 0:10",
            "[ Log out ] [ Stay ]",
        ] {
            assert!(all.contains(text), "{text}: {all}");
        }
    }

    #[test]
    fn countdowns_round_up() {
        assert_eq!(countdown(Duration::from_millis(29_100)), "0:30");
        assert_eq!(countdown(Duration::from_secs(120)), "2:00");
        assert_eq!(countdown(Duration::ZERO), "0:00");
    }

    #[cfg(feature = "passphrase")]
    #[test]
    fn a_passphrase_is_kept_hashed_and_checked() {
        let kept = Passphrase::new("open sesame").unwrap_or_else(|error| panic!("{error}"));
        assert!(kept.phc().starts_with("$argon2"), "{}", kept.phc());
        assert!(!kept.phc().contains("open sesame"));
        let read = Passphrase::from_phc(kept.phc()).unwrap_or_else(|error| panic!("{error}"));
        assert!(read.verify("open sesame"));
        assert!(!read.verify("open sesame "));
        assert!(Passphrase::from_phc("not a hash").is_err());
    }

    /// A hash stored before (another Argon2 library's, other parameters)
    /// still reads and checks: its parameters are taken from it.
    #[cfg(feature = "passphrase")]
    #[test]
    fn a_passphrase_kept_before_still_checks() {
        let phc = "$argon2id$v=19$m=65536,t=3,p=4$PtXNCE9jMfEGmO5OaN4/lA$y1iSR9s/QjUe0XVLXIF2oMvws6glPDuFVr5TGbCHD04";
        let read = Passphrase::from_phc(phc).unwrap_or_else(|error| panic!("{error}"));
        assert!(read.verify("hunter42"));
        assert!(!read.verify("hunter43"));
    }
}
