//! Telling the desktop: a notice no one attached is looking at, sent
//! as the desktop's own notification (`notify-send`, `osascript` on
//! macOS). At most one each few seconds: those between are counted, and
//! the next says how many more there were.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The least time between two told.
const EVERY: Duration = Duration::from_secs(3);

/// The desktop, as the session tells it.
#[derive(Default)]
pub(crate) struct Desktop {
    /// When it was last told.
    told: Option<Instant>,
    /// How many were held back since.
    held: usize,
}

impl Desktop {
    /// Tells the desktop of a notice at `level`, unless one was told
    /// just now.
    pub(crate) fn tell(&mut self, level: i3tui_tiles::Level, title: &str, text: &str) {
        if self.told.is_some_and(|told| told.elapsed() < EVERY) {
            self.held += 1;
            return;
        }
        self.told = Some(Instant::now());
        let text = match std::mem::take(&mut self.held) {
            0 => text.to_owned(),
            held => format!("{text} (and {held} more)"),
        };
        send(level, title, &text);
    }
}

/// Sends it, waited for on a thread of its own: a desktop slow to
/// answer never holds the session.
fn send(level: i3tui_tiles::Level, title: &str, text: &str) {
    let mut command = if cfg!(target_os = "macos") {
        let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let mut command = Command::new("osascript");
        command.arg("-e").arg(format!(
            "display notification \"{}\" with title \"{}\"",
            quote(text),
            quote(title)
        ));
        command
    } else {
        let urgency = match level {
            i3tui_tiles::Level::Info => "normal",
            i3tui_tiles::Level::Warn | i3tui_tiles::Level::Error => "critical",
        };
        // The body is markup to many desktops: what anyone wrote (a
        // peer's chat, a program's output) shown as its text, never as
        // links or formatting.
        let plain = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let mut command = Command::new("notify-send");
        command
            .args(["--app-name=imux", "--urgency", urgency, "--"])
            .arg(title)
            .arg(plain);
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // No desktop to tell (no notify-send, no session bus): nothing said.
    if let Ok(mut child) = command.spawn() {
        let _ = imux_kernel::process::thread(move || {
            let _ = child.wait();
        });
    }
}
