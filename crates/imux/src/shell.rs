//! What every terminal of a session shares with it: the loop's waker, the
//! programs' environment, the patterns the scripts watch output for, and
//! what the terminals tell the scripts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};

use ctm_data::waker::Waker;

/// What a terminal pane tells the session's scripts, from its reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TermEvent {
    /// Pane `id`'s program wrote a line holding a watched pattern.
    Output {
        /// The pane, as its terminal numbers it.
        id: u64,
        /// What it runs.
        program: String,
        /// The pattern.
        pattern: String,
        /// The line, its escapes taken out.
        line: String,
    },
    /// Pane `id`'s program ended.
    /// A key was pressed in feed pane `pane`.
    Key {
        /// The pane, by its number.
        pane: u32,
        /// The key, by name.
        key: String,
    },
    Exited {
        /// The pane.
        id: u64,
        /// What it ran.
        program: String,
        /// Its exit code, when known.
        code: Option<u32>,
    },
}

/// The longest unended line kept for the next read to finish.
const PARTIAL_MOST: usize = 4096;

/// The session's side of its terminals.
#[derive(Default)]
pub(crate) struct Shell {
    /// Wakes the session's loop.
    pub(crate) waker: Waker,
    /// Added to each program's environment.
    pub(crate) env: RwLock<Vec<(String, String)>>,
    /// The lines of scrollback each terminal keeps.
    pub(crate) scrollback: usize,
    /// Substrings a line of output is watched for.
    pub(crate) patterns: RwLock<Vec<String>>,
    /// What happened, for the loop to take.
    events: Mutex<Vec<TermEvent>>,
    /// The last pane number given.
    next: AtomicU64,
    /// How many times a program has retitled its pane: the session
    /// compares the panes' titles only when this has moved (a title is
    /// the only thing about a pane that changes on its own).
    pub(crate) retitled: AtomicU64,
    /// What copy mode copied, the newest first: the paste buffers.
    buffers: Mutex<Vec<String>>,
    /// Each terminal's named streams, for programs outside.
    pub(crate) streams: crate::streams::Hub,
    /// The commands extensions registered: name, the service, the
    /// method its calls go to, and its help.
    pub(crate) commands: RwLock<Vec<Registered>>,
}

/// A command an extension registered for the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Registered {
    /// The command's name: its first word.
    pub(crate) name: String,
    /// The service that registered it.
    pub(crate) service: u64,
    /// The method a run of it calls.
    pub(crate) method: String,
    /// What it does.
    pub(crate) help: String,
}

/// `line` run by the system's shell: `sh -c` (`cmd /C` on Windows).
pub(crate) fn script(line: &str) -> Vec<String> {
    let (shell, flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    vec![shell.to_owned(), flag.to_owned(), line.to_owned()]
}

/// The directory process `pid` is in now, where the system tells:
/// `/proc` on Linux, `lsof` on macOS and the BSDs; none on Windows.
pub(crate) fn cwd_of(pid: u32) -> Option<std::path::PathBuf> {
    if let Ok(cwd) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
        return Some(cwd);
    }
    if cfg!(any(windows, target_os = "linux", target_os = "android")) {
        return None;
    }
    let out = std::process::Command::new("lsof")
        .args(["-a", "-d", "cwd", "-Fn", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| line.strip_prefix('n'))
        .map(std::path::PathBuf::from)
}

/// How many paste buffers a session keeps.
const BUFFERS: usize = 50;

impl Shell {
    /// A shell waking the loop with `waker`, giving programs `env`, its
    /// terminals keeping `scrollback` lines.
    pub(crate) fn new(waker: Waker, env: Vec<(String, String)>, scrollback: usize) -> Self {
        Self {
            waker,
            env: RwLock::new(env),
            scrollback,
            ..Self::default()
        }
    }

    /// A number for a new pane.
    pub(crate) fn next_id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Keeps `text` as the newest paste buffer.
    pub(crate) fn keep(&self, text: String) {
        let mut buffers = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        buffers.retain(|kept| *kept != text);
        buffers.insert(0, text);
        buffers.truncate(BUFFERS);
    }

    /// The paste buffers, the newest first.
    pub(crate) fn buffers(&self) -> Vec<String> {
        self.buffers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Paste buffer `n` (0 the newest), if there is one: only it copied.
    pub(crate) fn buffer(&self, n: usize) -> Option<String> {
        self.buffers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(n)
            .cloned()
    }

    /// Takes the events waiting.
    pub(crate) fn take_events(&self) -> Vec<TermEvent> {
        std::mem::take(&mut self.events.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Tells the loop of `event`.
    pub(crate) fn push(&self, event: TermEvent) {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
        self.waker.wake();
    }

    /// Watches output for `pattern` too.
    pub(crate) fn watch(&self, pattern: String) {
        // The empty text is in every line: never a pattern.
        if pattern.trim().is_empty() {
            return;
        }
        let mut patterns = self
            .patterns
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if !patterns.contains(&pattern) {
            patterns.push(pattern);
        }
    }

    /// Tells the scripts of the lines in `bytes`, pane `id`'s output,
    /// that hold a watched pattern. `partial` is the pane's own line
    /// unended at its last read (its reader keeps it: no session-wide
    /// lock a chunk), finished by this one: a line or a character cut
    /// between two reads is matched once it ends, one past
    /// [`PARTIAL_MOST`] unended as it stands. Whole lines read at once
    /// are matched where they lie, not copied.
    pub(crate) fn scan(&self, id: u64, program: &str, partial: &mut Vec<u8>, bytes: &[u8]) {
        let patterns = self.patterns.read().unwrap_or_else(PoisonError::into_inner);
        if patterns.is_empty() {
            return;
        }
        let ended = bytes
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |at| at + 1);
        let (lines, rest) = bytes.split_at(ended);
        let mut found = Vec::new();
        let mut watch = |text: &[u8]| {
            let text = plain(&String::from_utf8_lossy(text));
            for line in text.lines() {
                for pattern in patterns
                    .iter()
                    .filter(|pattern| line.contains(pattern.as_str()))
                {
                    found.push(TermEvent::Output {
                        id,
                        program: program.to_owned(),
                        pattern: pattern.clone(),
                        line: line.trim_end().to_owned(),
                    });
                }
            }
        };
        if !lines.is_empty() {
            if partial.is_empty() {
                watch(lines);
            } else {
                partial.extend_from_slice(lines);
                watch(partial);
                partial.clear();
            }
        }
        partial.extend_from_slice(rest);
        if partial.len() > PARTIAL_MOST {
            watch(partial);
            partial.clear();
        }
        drop(patterns);
        if found.is_empty() {
            return;
        }
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(found);
    }
}

/// The view's items in every pane's `MENU` menu: hide the pane from this
/// view, and the panes and views; each shows the key bound to it.
pub(crate) fn view_menu() -> Vec<(String, Vec<ctm::MenuEntry>)> {
    vec![(
        "View".to_owned(),
        vec![
            // Out of this view: it runs on, findable ($mod+Shift+i).
            host_entry("Hide from my view", "hide"),
            host_entry("Panes and views", "panes"),
        ],
    )]
}

/// The session's items in the workspace menu: detach, and end the
/// session; each shows the key bound to it.
pub(crate) fn session_menu() -> Vec<(String, Vec<ctm::MenuEntry>)> {
    vec![(
        "Session".to_owned(),
        vec![
            host_entry("Detach", "detach"),
            host_entry("Kill session", "kill-session"),
        ],
    )]
}

/// A menu item running `:host LINE`.
fn host_entry(label: &str, line: &str) -> ctm::MenuEntry {
    ctm::MenuEntry {
        label: label.to_owned(),
        key: String::new(),
        action: format!(":host {line}"),
    }
}

/// `text` with its escape sequences and control characters taken out.
pub(crate) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI: to its final byte.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // A string (OSC, DCS, APC, PM, SOS: a title, graphics
                // data): to its end, ST (or BEL, as programs end OSC).
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                // Intermediate bytes, then one final (`ESC ( B`, a
                // character set; `ESC # 8`).
                Some(' '..='/') => {
                    while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
                    chars.next();
                }
                // One byte (`ESC 7`, `ESC =`), or none at the end.
                _ => {}
            },
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// What `send` types for `text`: `\n` as Return, `\t`, `\e` (Escape),
/// `\s` (a space) and `\\`, so a line survives the command line's words.
pub(crate) fn unescape(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let c = if c == '\\' {
            match chars.next() {
                Some('n' | 'r') => '\r',
                Some('t') => '\t',
                Some('e') => '\x1b',
                Some('s') => ' ',
                Some(other) => other,
                None => '\\',
            }
        } else {
            c
        };
        let mut buf = [0; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }
    out
}

/// `text` as one word that `send` types back ([`unescape`]): a newline
/// as Return.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\x1b' => out.push_str("\\e"),
            ' ' => out.push_str("\\s"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_survive_the_command_line() {
        for text in ["ls -la\n", "a  b\tc", "back\\slash", "\x1b:wq\n"] {
            let escaped = escape(text);
            let words: Vec<&str> = escaped.split_whitespace().collect();
            assert_eq!(words.len(), 1, "{text:?} is one word");
            let typed = unescape(&words.join(" "));
            assert_eq!(typed, text.replace('\n', "\r").into_bytes());
        }
    }

    #[test]
    fn plain_text_has_no_escapes() {
        assert_eq!(plain("\x1b[1;31merror\x1b[0m: no"), "error: no");
        assert_eq!(plain("\x1b]0;title\x07ok\r\n"), "ok\n");
        assert_eq!(plain("\x1b(Berror\n"), "error\n");
        assert_eq!(plain("\x1b_Gf=100;AAAA\x1b\\done"), "done");
        assert_eq!(plain("\x1bPq#0;2;0\x1b\\ok\x1b7"), "ok");
    }

    #[test]
    fn a_watched_line_cut_between_reads_is_told_once_it_ends() {
        let shell = Shell::default();
        shell.watch("build ok".to_owned());
        shell.watch("é".to_owned());
        let (mut one, mut two) = (Vec::new(), Vec::new());
        shell.scan(1, "sh", &mut one, b"build");
        shell.scan(2, "sh", &mut two, b"other pane\n");
        assert_eq!(shell.take_events(), Vec::new());
        shell.scan(1, "sh", &mut one, b" ok\n");
        shell.scan(1, "sh", &mut one, &[b'x', 0xc3]);
        shell.scan(1, "sh", &mut one, &[0xa9, b'\n']);
        // An unended line too long to wait for, matched as it stands.
        shell.scan(1, "sh", &mut one, b"build ok");
        shell.scan(1, "sh", &mut one, &[b'.'; PARTIAL_MOST]);
        let lines: Vec<String> = shell
            .take_events()
            .into_iter()
            .filter_map(|event| match event {
                TermEvent::Output { line, .. } => Some(line),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [
                "build ok",
                "xé",
                &format!("build ok{}", ".".repeat(PARTIAL_MOST))
            ]
        );
        assert_eq!(one, Vec::<u8>::new());
    }

    #[test]
    fn watched_lines_are_told() {
        let shell = Shell::default();
        let mut partial = Vec::new();
        shell.scan(1, "sh", &mut partial, b"error: nothing watched\n");
        assert_eq!(shell.take_events(), Vec::new());
        shell.watch("error".to_owned());
        shell.scan(
            1,
            "sh",
            &mut partial,
            b"ok\n\x1b[31merror\x1b[0m: disk full\r\n",
        );
        assert_eq!(
            shell.take_events(),
            [TermEvent::Output {
                id: 1,
                program: "sh".to_owned(),
                pattern: "error".to_owned(),
                line: "error: disk full".to_owned(),
            }]
        );
    }
}
