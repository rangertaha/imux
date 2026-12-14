//! A log tailer, a small app on ctm-app: files followed as they grow, a
//! pane each, their lines by level, filtered, up to a million each.
//!
//! `make example NAME=tail FILES="/var/log/syslog app.log"`; with none, a demo
//! log written as it runs. In a pane: `e` `w` `i` `d` `t` show or hide a
//! level, `/` a filter (Esc clears it), `k` holds, `G` follows again.
//! `$mod+h j k l` between panes; `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "../support/mod.rs"]
mod support;

use std::borrow::Cow;
use std::cell::RefCell;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ctm::widget::Widget as _;
use ctm::{Act, Component, Keymaps, Outcome, PaneCtx, PaneView, Theme};
use ctm_widgets::logview::{Log, LogWidget, MILLION};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use support::{Demo, Registry};

/// How often a file is looked at for more.
const POLL: Duration = Duration::from_millis(200);

/// How many of a file's last lines are read as it opens.
const LAST: usize = 10_000;

/// A file followed: lines read and not yet shown.
type Inbox = Arc<Mutex<Vec<String>>>;

thread_local! {
    /// The files to follow, each its inbox, made as the app starts.
    static FILES: RefCell<Vec<(PathBuf, Inbox)>> = const { RefCell::new(Vec::new()) };
}

/// Follows `path` on a thread of its own: its last lines, then each new
/// one as it is written; read again from its start when it shrinks (it
/// was rotated or emptied).
fn follow(path: PathBuf, inbox: Inbox) {
    std::thread::spawn(move || {
        let mut offset = 0_u64;
        // The unended line's bytes: a character cut across two reads is
        // read whole, never as two halves replaced.
        let mut partial: Vec<u8> = Vec::new();
        let mut first = true;
        loop {
            if let Ok(mut file) = std::fs::File::open(&path) {
                let size = file.metadata().map_or(0, |meta| meta.len());
                if size < offset {
                    offset = 0;
                    partial.clear();
                }
                if size > offset && file.seek(SeekFrom::Start(offset)).is_ok() {
                    let mut bytes = Vec::new();
                    if file.take(size - offset).read_to_end(&mut bytes).is_ok() {
                        offset = size;
                        partial.extend_from_slice(&bytes);
                        let mut lines: Vec<String> = partial
                            .split(|byte| *byte == b'\n')
                            .map(|line| String::from_utf8_lossy(line).into_owned())
                            .collect();
                        lines.pop();
                        let ended = partial.iter().rposition(|byte| *byte == b'\n');
                        partial.drain(..ended.map_or(0, |at| at + 1));
                        if first {
                            let skip = lines.len().saturating_sub(LAST);
                            lines.drain(..skip);
                        }
                        inbox
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .extend(lines);
                    }
                }
                // Its last lines taken once it is there: a file made
                // later starts at its last lines too.
                first = false;
            }
            std::thread::sleep(POLL);
        }
    });
}

/// Writes a demo log as it runs, a line every few tenths of a second.
fn demo_log() -> PathBuf {
    let path = std::env::temp_dir().join(format!("ctm-tail-demo-{}.log", std::process::id()));
    let writing = path.clone();
    std::thread::spawn(move || {
        use std::io::Write as _;
        let says = [
            "INFO order placed",
            "DEBUG cache hit",
            "WARN slow query: 2.4 s",
            "INFO user signed in",
            "ERROR payment refused by the gateway",
            "TRACE token refreshed",
        ];
        let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&writing)
        else {
            return;
        };
        for n in 0..u64::MAX {
            // Each line as a service writes it: its time, its level, what.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let clock = format!(
                "{:02}:{:02}:{:02}",
                now / 3600 % 24,
                now / 60 % 60,
                now % 60
            );
            let _ = writeln!(
                file,
                "{clock} {} #{n}",
                says[usize::try_from(n % 6).unwrap_or(0)]
            );
            std::thread::sleep(Duration::from_millis(150 + (n * 37) % 400));
        }
    });
    path
}

/// A file's pane: its log, fed from its inbox as it draws.
struct Tail {
    path: PathBuf,
    inbox: Inbox,
    log: LogWidget,
}

impl Component for Tail {
    fn title(&self) -> Cow<'_, str> {
        Cow::Owned(
            self.path
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        )
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let lines = std::mem::take(&mut *self.inbox.lock().unwrap_or_else(PoisonError::into_inner));
        for line in lines {
            self.log.log_mut().push_line(&line);
        }
        self.log.render(area, buf, pane);
    }

    fn keymaps(&self) -> Keymaps {
        self.log.keymaps()
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.log.act(act, pane)
    }

    fn status(&self) -> Option<String> {
        self.log.status()
    }

    fn animating(&self) -> bool {
        true
    }
}

/// The next file not yet given a pane, as a pane.
fn next_tail() -> Box<dyn Component> {
    let (path, inbox) = FILES.with(|files| {
        let mut files = files.borrow_mut();
        if files.is_empty() {
            (PathBuf::from("(none)"), Inbox::default())
        } else {
            files.remove(0)
        }
    });
    Box::new(Tail {
        path,
        inbox,
        log: LogWidget::new(Log::new(MILLION), Theme::default()),
    })
}

fn main() {
    let mut paths: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    if paths.is_empty() {
        paths = std::env::var("FILES")
            .unwrap_or_default()
            .split_whitespace()
            .map(PathBuf::from)
            .collect();
    }
    if paths.is_empty() {
        paths.push(demo_log());
    }
    let count = paths.len();
    for path in paths {
        let inbox = Inbox::default();
        follow(path.clone(), Arc::clone(&inbox));
        FILES.with(|files| files.borrow_mut().push((path, inbox)));
    }
    let registry = Registry::new(vec![("tail", "Tail", |_| next_tail())]);
    let mut demo = Demo::new(
        registry,
        "",
        "tail: e w i d t levels · / filter · k holds · G follows · Alt+h j k l · :q",
    );
    for _ in 0..count {
        demo.command("open tail");
    }
    demo.run();
}
