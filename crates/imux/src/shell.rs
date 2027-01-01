//! What every terminal of a session shares with it: the loop's waker, the
//! programs' environment, the patterns the scripts watch output for, and
//! what the terminals tell the scripts.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};

use i3tui_data::waker::Waker;
use imux_kernel::plain::Plain;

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
        /// The cause in effect as it was pressed: a script's chain when
        /// one typed it ([`crate::script::cause_now`]), none a person's.
        cause: Option<crate::script::Chain>,
    },
    /// A pane's component asks the FDC3 agent: a table's row picked
    /// broadcasts its context, an action raises its intent.
    Fdc3 {
        /// The pane, by its number.
        pane: u32,
        /// The method (`fdc3.broadcast`, `fdc3.raise`).
        method: &'static str,
        /// Its parameters, the pane's own given by the session.
        params: serde_json::Value,
    },
    Exited {
        /// The pane.
        id: u64,
        /// What it ran.
        program: String,
        /// Its exit code, when known.
        code: Option<u32>,
        /// The signal that ended it, as the system names it (`Killed`).
        signal: Option<String>,
    },
    /// Something pane `id` runs failed: a command its shell said ended
    /// non-zero, or its program by its exit.
    Failed {
        /// The pane, as its terminal numbers it.
        id: u64,
        /// What it runs.
        program: String,
        /// The exit status.
        code: u32,
        /// Who told: `shell` or `exit`.
        from: String,
    },
    /// A build ended well in pane `id`'s shell ([`crate::warmup`]).
    Built {
        /// The pane, as its terminal numbers it.
        id: u64,
        /// Its command line.
        line: String,
    },
    /// Pane `id`'s program, or its shell of a long command, has a notice
    /// for the person.
    Notice {
        /// The pane, as its terminal numbers it.
        id: u64,
        /// How much it asks for attention.
        level: i3tui_tiles::Level,
        /// Its title, when it has one.
        title: Option<String>,
        /// What it says.
        text: String,
        /// Who told: `osc` or `shell`.
        from: String,
    },
}

/// The longest unended line kept for the next read to finish.
const PARTIAL_MOST: usize = 4096;

/// The most lines holding one pattern that wait for the loop at once:
/// one script call each, a turn. A program writing such lines faster
/// (`yes error`) has the rest counted and skipped, so it neither grows
/// the queue without bound nor holds the session in its scripts.
pub(crate) const WATCHED_MOST: usize = 64;

/// The most notices one terminal has waiting for the loop at once. A
/// program printing OSC 9 or 777 faster (a loop of them) has the rest
/// counted and told as one notice, "(and N more)", when the loop takes
/// them: the queue never grows without bound, nor a turn's work.
pub(crate) const NOTICES_MOST: usize = 16;

/// One terminal's notices waiting for the loop, and those left out.
#[derive(Debug, Default)]
struct NoticesWaiting {
    /// How many wait.
    waiting: usize,
    /// How many were left out, past [`NOTICES_MOST`].
    dropped: u64,
}

/// How long the store's commands, read for an iterm's Up, are kept
/// before they are read again.
const RECALL_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// The session's side of its terminals.
#[derive(Default)]
pub(crate) struct Shell {
    /// The terminals opened from now on are given their place's size at
    /// once ([`Self::hold_new`]): a client is there to say how big it is.
    pub(crate) sizes_new: AtomicBool,
    /// A terminal was opened, its size not that of its place yet.
    unsized_new: AtomicBool,
    /// Their programs, stopped until they have it.
    held_new: Mutex<Vec<u32>>,
    /// The scrollbacks to open in the editor.
    edits: Mutex<Vec<Edit>>,
    /// Wakes the session's loop.
    pub(crate) waker: Waker,
    /// What the person typed and pasted into the terminals, and the
    /// commands their shells ran ([`crate::typed`]).
    typed: std::sync::Mutex<crate::typed::History>,
    /// The config's `editor`, when it names one.
    editor: RwLock<Option<String>>,
    /// The commands every session ran, as the store keeps them, the
    /// newest first, and when they were asked for: where an iterm's Up
    /// goes past this session's. None until an iterm first wants them.
    recalled: std::sync::Mutex<Option<(std::time::Instant, Vec<String>)>>,
    /// The chat ([`crate::chat`]).
    chat: std::sync::Mutex<crate::chat::Chat>,
    /// What speculation saved and wasted ([`crate::speculate`]).
    pub(crate) speculation: std::sync::Mutex<crate::speculate::Stats>,
    /// `find` is a likely next action: its lines made early, the next
    /// turn ([`crate::prefetch`]).
    pub(crate) find_likely: std::sync::atomic::AtomicBool,
    /// How many channels panes are open ([`crate::fdc3_pane`]): with
    /// none, the session fills none.
    pub(crate) channel_views: std::sync::atomic::AtomicUsize,
    /// Added to each program's environment.
    pub(crate) env: RwLock<Vec<(String, String)>>,
    /// The lines of scrollback each terminal opened from now on keeps
    /// (`set $scrollback`, read again at a reload).
    pub(crate) scrollback: std::sync::atomic::AtomicUsize,
    /// Shells left as they are, not hooked to say how each command
    /// ended (`shell-integration off`).
    pub(crate) plain_shells: std::sync::atomic::AtomicBool,
    /// An iterm's box is the shell's own line editor, not imux's, from
    /// the config's `iterm_editor shell` (for the iterms opened since).
    pub(crate) iterm_shell_editor: std::sync::atomic::AtomicBool,
    /// Substrings a line of output is watched for.
    pub(crate) patterns: RwLock<Vec<String>>,
    /// What happened, for the loop to take.
    events: Mutex<Vec<TermEvent>>,
    /// Each terminal's notices waiting in `events`, and those left out
    /// ([`NOTICES_MOST`]): locked only with `events` held.
    notices: Mutex<HashMap<u64, NoticesWaiting>>,
    /// The lines holding each pattern left out, past [`WATCHED_MOST`]
    /// waiting at once ([`Shell::take_skipped`]).
    skipped: Mutex<HashMap<String, u64>>,
    /// The terminals whose program hears of the focus (`CSI ? 1004 h`),
    /// each with where it hears it and what it was told last.
    focus: Mutex<HashMap<u64, (crate::streams::Writer, Option<bool>)>>,
    /// The last pane number given.
    next: AtomicU64,
    /// How many times a program has retitled its pane: the session
    /// compares the panes' titles only when this has moved (a title is
    /// the only thing about a pane that changes on its own).
    pub(crate) retitled: AtomicU64,
    /// How many tutor panes there are: none, and nothing is looked at.
    pub(crate) tutors: AtomicU64,
    /// What copy mode copied, the newest first: the paste buffers.
    buffers: Mutex<Vec<String>>,
    /// The line that puts the pane copied from back in the tiling.
    tiles: Mutex<Option<String>>,
    /// The copy mode searches typed, the oldest first: one history for
    /// every pane, as vim's `/` keeps one.
    searches: Mutex<Vec<String>>,
    /// Each terminal's named streams, for programs outside.
    pub(crate) streams: crate::streams::Hub,
    /// What caused what each terminal does: the one place a terminal's
    /// cause is kept ([`crate::term::Causes`]).
    pub(crate) causes: crate::term::Causes,
    /// The commands extensions registered: name, the service, the
    /// method its calls go to, and its help.
    pub(crate) commands: RwLock<Vec<Registered>>,
    /// The threads that end closed panes' programs
    /// ([`crate::term::Terminal`]'s drop).
    hanging_up: Mutex<Vec<std::thread::JoinHandle<()>>>,
    not_started: std::sync::Mutex<Option<String>>,
    /// Files the session made for a pane to come (copy mode's `E`: the
    /// scrollback for `$EDITOR`), by a token the pane is opened with: it
    /// takes its file and owns it, removed when it goes. A token comes
    /// only from here, never from what a pane saved, so nothing else can
    /// name a file to be removed; one never taken goes with the session.
    scratch: Mutex<HashMap<u64, Scratch>>,
}

impl Shell {
    /// The session's socket as it is now, a rename since told.
    pub(crate) fn socket(&self) -> Option<std::path::PathBuf> {
        let env = self
            .env
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        env.iter()
            .find(|(key, _)| key == "IMUX")
            .map(|(_, value)| value.into())
    }

    /// Why a pane's program was not started last, taken; `why` kept in
    /// its place, for who asked for the pane.
    pub(crate) fn not_started(&self, why: Option<String>) -> Option<String> {
        let mut kept = self
            .not_started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::replace(&mut *kept, why)
    }

    /// `thread` ends a closed pane's program.
    pub(crate) fn hangs_up(&self, thread: std::thread::JoinHandle<()>) {
        let mut all = self
            .hanging_up
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        all.retain(|thread| !thread.is_finished());
        all.push(thread);
    }

    /// Waits for the closed panes' programs to have ended, or been killed.
    pub(crate) fn hung_up(&self) {
        let all = std::mem::take(
            &mut *self
                .hanging_up
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for thread in all {
            let _ = thread.join();
        }
    }
}

/// What a program held is told.
#[derive(Clone, Copy)]
enum Held {
    Stop,
    GoOn,
}

/// Program `pid` told `what`; false where it cannot be.
#[cfg(unix)]
fn signalled(pid: u32, what: Held) -> bool {
    use rustix::process::{Pid, Signal, kill_process};
    let signal = match what {
        Held::Stop => Signal::STOP,
        Held::GoOn => Signal::CONT,
    };
    i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .is_some_and(|pid| kill_process(pid, signal).is_ok())
}

#[cfg(not(unix))]
const fn signalled(_: u32, _: Held) -> bool {
    false
}

/// A pane's scrollback to open in the editor: the file it was written to
/// (`shown`), the token its pane takes that by, and the pane's name.
#[derive(Debug)]
pub(crate) struct Edit {
    pub(crate) shown: String,
    pub(crate) owns: u64,
    pub(crate) name: String,
}

impl Edit {
    /// The saved state of the pane that runs `editor` on it.
    pub(crate) fn saved(self, editor: &str) -> serde_json::Value {
        let command = if cfg!(windows) {
            script(&format!("{editor} \"{}\"", self.shown))
        } else {
            let mut command = script(&format!("{editor} \"$1\""));
            command.extend(["sh".to_owned(), self.shown]);
            command
        };
        serde_json::json!({ "command": command, "owns": self.owns, "name": self.name })
    }
}

/// A file a pane owns: removed when it is dropped, however its pane
/// went (its program killed, its spawn failed).
#[derive(Debug)]
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    /// File `path`, just made by its owner: removed when this is dropped.
    pub(crate) const fn made(path: PathBuf) -> Self {
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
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
        // One deleted is told as ` (deleted)` after its path: its path
        // still, which whoever starts something there finds is none.
        let gone = cwd.to_str().and_then(|cwd| cwd.strip_suffix(" (deleted)"));
        return Some(match gone {
            Some(gone) if !cwd.exists() => gone.into(),
            _ => cwd,
        });
    }
    if cfg!(any(windows, target_os = "linux", target_os = "android")) {
        return None;
    }
    let out = std::process::Command::new("lsof")
        .args(["-a", "-d", "cwd", "-Fn", "-p", &pid.to_string()])
        // Its paths as they are, not escaped as in the C locale.
        .env("LC_ALL", "en_US.UTF-8")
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
            scrollback: std::sync::atomic::AtomicUsize::new(scrollback),
            ..Self::default()
        }
    }

    /// The commands every session ran that the store keeps, the newest
    /// first, as last read; none before they were.
    pub(crate) fn recalled(&self) -> Vec<String> {
        self.recalled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map_or_else(Vec::new, |(_, commands)| commands.clone())
    }

    /// Whether the store's commands are to be read again (never read, or
    /// read [`RECALL_EVERY`] ago): true once, marked asked as it says so.
    pub(crate) fn recall_due(&self) -> bool {
        let mut recalled = self
            .recalled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = std::time::Instant::now();
        match recalled.as_mut() {
            Some((asked, _)) if now.duration_since(*asked) < RECALL_EVERY => false,
            Some((asked, _)) => {
                *asked = now;
                true
            }
            None => {
                *recalled = Some((now, Vec::new()));
                true
            }
        }
    }

    /// The store's commands, read: `commands`, the newest first.
    pub(crate) fn set_recalled(&self, commands: Vec<String>) {
        let mut recalled = self
            .recalled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let asked = recalled
            .as_ref()
            .map_or_else(std::time::Instant::now, |(asked, _)| *asked);
        *recalled = Some((asked, commands));
    }

    /// The config's `editor`, kept for the panes that open one.
    pub(crate) fn set_editor(&self, editor: Option<&str>) {
        let mut kept = self
            .editor
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if kept.as_deref() != editor {
            *kept = editor.map(str::to_owned);
        }
    }

    /// The editor to open: the config's, else `$VISUAL`, else `$EDITOR`,
    /// else the first of nvim, vim, vi and nano on the path (notepad on
    /// Windows).
    pub(crate) fn editor(&self) -> String {
        let named = self
            .editor
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        // Each one empty is no editor named: the next is asked.
        let given = |editor: Option<String>| editor.filter(|editor| !editor.trim().is_empty());
        given(named)
            .or_else(|| given(std::env::var("VISUAL").ok()))
            .or_else(|| given(std::env::var("EDITOR").ok()))
            .unwrap_or_else(|| {
                if cfg!(windows) {
                    return "notepad".to_owned();
                }
                let path = std::env::var_os("PATH").unwrap_or_default();
                ["nvim", "vim", "vi", "nano"]
                    .into_iter()
                    .find(|name| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
                    .unwrap_or("vi")
                    .to_owned()
            })
    }

    /// The chat.
    pub(crate) fn chat(&self) -> std::sync::MutexGuard<'_, crate::chat::Chat> {
        self.chat
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The input history.
    pub(crate) fn typed(&self) -> std::sync::MutexGuard<'_, crate::typed::History> {
        self.typed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A number for a new pane.
    pub(crate) fn next_id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Terminal `id`'s program hears of the focus from now on, at
    /// `writer`; none, it does no more.
    pub(crate) fn hears_focus(&self, id: u64, writer: Option<&crate::streams::Writer>) {
        let mut focus = self.focus.lock().unwrap_or_else(PoisonError::into_inner);
        match writer {
            Some(writer) => {
                focus.entry(id).or_insert_with(|| (writer.clone(), None));
            }
            None => {
                focus.remove(&id);
            }
        }
    }

    /// Whether a program hears of the focus.
    pub(crate) fn focus_heard(&self) -> bool {
        let focus = self.focus.lock().unwrap_or_else(PoisonError::into_inner);
        !focus.is_empty()
    }

    /// Tells each program that hears of it whether its terminal has the
    /// focus, one of `focused`, when that is news.
    pub(crate) fn tell_focus(&self, focused: &[u64]) {
        let mut news = Vec::new();
        {
            let mut focus = self.focus.lock().unwrap_or_else(PoisonError::into_inner);
            for (id, (writer, told)) in focus.iter_mut() {
                let now = focused.contains(id);
                if told.replace(now) != Some(now) {
                    news.push((writer.clone(), now));
                }
            }
        }
        for (writer, now) in news {
            use std::io::Write as _;
            let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
            // One that takes no input misses it, as it would a key.
            let said: &[u8] = if now { b"\x1b[I" } else { b"\x1b[O" };
            let _ = writer.write_all(said).and_then(|()| writer.flush());
        }
    }

    /// Program `pid`, just started in a terminal not of its place's size
    /// yet, stopped until it is ([`Self::go_on_new`]): one that asks how
    /// big it is as it starts is never told another size.
    pub(crate) fn hold_new(&self, pid: Option<u32>) {
        if !self.sizes_new.load(Ordering::Relaxed) {
            return;
        }
        self.unsized_new.store(true, Ordering::Relaxed);
        if let Some(pid) = pid.filter(|pid| signalled(*pid, Held::Stop)) {
            let mut held = self.held_new.lock().unwrap_or_else(PoisonError::into_inner);
            held.push(pid);
        }
    }

    /// Whether a terminal was opened since this was last asked, to be
    /// given its place's size.
    pub(crate) fn opened_new(&self) -> bool {
        self.unsized_new.swap(false, Ordering::Relaxed)
    }

    /// The programs held ([`Self::hold_new`]) go on.
    pub(crate) fn go_on_new(&self) {
        let mut held = self.held_new.lock().unwrap_or_else(PoisonError::into_inner);
        for pid in held.drain(..) {
            signalled(pid, Held::GoOn);
        }
    }

    /// Holds `edit` for the session to open.
    pub(crate) fn hold_edit(&self, edit: Edit) {
        self.edits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(edit);
    }

    /// The edit held whose pane takes its file by token `owns`.
    pub(crate) fn take_edit(&self, owns: u64) -> Option<Edit> {
        let mut edits = self.edits.lock().unwrap_or_else(PoisonError::into_inner);
        let at = edits.iter().position(|edit| edit.owns == owns)?;
        Some(edits.remove(at))
    }

    /// Holds file `path`, made for a pane to come: the token that pane
    /// takes it by ([`Self::take_scratch`]).
    pub(crate) fn hold_scratch(&self, scratch: Scratch) -> u64 {
        // A token no one guesses: it travels in the pane's spawn, where
        // a request or a layout could name one, so only the one handed
        // out takes the file (never another pane's, by its number).
        let token = {
            use std::hash::{BuildHasher as _, Hasher as _};
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(self.next_id());
            hasher.finish()
        };
        self.scratch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(token, scratch);
        token
    }

    /// Removes the files held for panes that never came (no room): one
    /// that opens takes its own at once.
    pub(crate) fn drop_scratch(&self) {
        let mut held = self.scratch.lock().unwrap_or_else(PoisonError::into_inner);
        let gone = std::mem::take(&mut *held);
        drop(held);
        drop(gone);
    }

    /// The file held by `token`, once: its owner's from now on.
    pub(crate) fn take_scratch(&self, token: u64) -> Option<Scratch> {
        self.scratch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&token)
    }

    /// Keeps `text` as the newest paste buffer.
    pub(crate) fn keep(&self, text: String) {
        let mut buffers = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        buffers.retain(|kept| *kept != text);
        buffers.insert(0, text);
        buffers.truncate(BUFFERS);
    }

    /// The pane copied from goes back in the tiling once what it copied
    /// is on the clipboard, when `back` says so: an outcome is one thing.
    pub(crate) fn tile_after_copy(&self, back: i3tui_tiles::Outcome) {
        if let i3tui_tiles::Outcome::Host(line) = back {
            *self.tiles.lock().unwrap_or_else(PoisonError::into_inner) = Some(line);
        }
    }

    /// The line that puts the pane just copied from back in the tiling.
    pub(crate) fn takes_tiling(&self) -> Option<String> {
        let mut tiles = self.tiles.lock().unwrap_or_else(PoisonError::into_inner);
        tiles.take()
    }

    /// The copy mode searches typed, the oldest first.
    pub(crate) fn searches(&self) -> Vec<String> {
        self.searches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// A copy mode search typed, kept last in their history, once.
    pub(crate) fn searched(&self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let mut searches = self.searches.lock().unwrap_or_else(PoisonError::into_inner);
        searches.retain(|old| old != text);
        searches.push(text.to_owned());
        if searches.len() > 100 {
            searches.remove(0);
        }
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

    /// Takes the events waiting: a terminal's notices left out past
    /// [`NOTICES_MOST`] told last, as one notice of how many.
    pub(crate) fn take_events(&self) -> Vec<TermEvent> {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        let mut taken = std::mem::take(&mut *events);
        let notices =
            std::mem::take(&mut *self.notices.lock().unwrap_or_else(PoisonError::into_inner));
        drop(events);
        let mut dropped: Vec<(u64, NoticesWaiting)> = notices
            .into_iter()
            .filter(|(_, notices)| notices.dropped > 0)
            .collect();
        dropped.sort_by_key(|(id, _)| *id);
        for (id, notices) in dropped {
            taken.push(TermEvent::Notice {
                id,
                level: i3tui_tiles::Level::Info,
                title: None,
                text: format!(
                    "(and {} more notice{} from this pane, not kept)",
                    notices.dropped,
                    if notices.dropped == 1 { "" } else { "s" }
                ),
                from: "osc".to_owned(),
            });
        }
        taken
    }

    /// Tells the loop of `event`. A notice a program printed (OSC 9 or
    /// 777, always told as info: neither says how urgent it is) past the
    /// [`NOTICES_MOST`] of its terminal waiting is counted, not queued.
    /// The session's own notices (a long command done or failed) are
    /// never left out.
    pub(crate) fn push(&self, event: TermEvent) {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        if let TermEvent::Notice { id, from, .. } = &event
            && from == "osc"
        {
            let mut notices = self.notices.lock().unwrap_or_else(PoisonError::into_inner);
            let waiting = notices.entry(*id).or_default();
            if waiting.waiting >= NOTICES_MOST {
                waiting.dropped += 1;
                // Those waiting woke the loop already.
                return;
            }
            waiting.waiting += 1;
        }
        events.push(event);
        drop(events);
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

    /// Watches output for nothing: the scripts run again (`:reload`)
    /// and watch what they watch now. The lines waiting go too.
    pub(crate) fn unwatch(&self) {
        self.patterns
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|event| !matches!(event, TermEvent::Output { .. }));
        self.skipped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// The lines holding each pattern skipped since last asked, past
    /// [`WATCHED_MOST`] waiting at once: by pattern.
    pub(crate) fn take_skipped(&self) -> Vec<(String, u64)> {
        let mut skipped: Vec<(String, u64)> =
            std::mem::take(&mut *self.skipped.lock().unwrap_or_else(PoisonError::into_inner))
                .into_iter()
                .collect();
        skipped.sort();
        skipped
    }

    /// Tells the scripts of the lines in `bytes`, pane `id`'s output,
    /// that hold a watched pattern. `text` is the pane's own reader of
    /// its output as text (its reader thread keeps it: no session-wide
    /// lock a chunk), so an escape, a character or a line cut between
    /// two reads is read whole; a line is matched once it ends, one past
    /// [`PARTIAL_MOST`] unended as it stands.
    pub(crate) fn scan(&self, id: u64, program: &str, text: &mut Plain, bytes: &[u8]) {
        let patterns = self.patterns.read().unwrap_or_else(PoisonError::into_inner);
        if patterns.is_empty() {
            // Nothing watched: read from a fresh start when something is.
            if text.unended() > 0 || !text.ended().is_empty() {
                *text = Plain::default();
            }
            return;
        }
        text.feed(bytes);
        if text.unended() > PARTIAL_MOST {
            text.end_line();
        }
        let mut found = Vec::new();
        for line in text.ended().lines() {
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
        drop(patterns);
        text.take(usize::MAX);
        if found.is_empty() {
            return;
        }
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        // How many lines of each pattern wait already: past the most,
        // counted, not queued.
        let mut waiting: HashMap<String, usize> = HashMap::new();
        for event in events.iter() {
            if let TermEvent::Output { pattern, .. } = event {
                *waiting.entry(pattern.clone()).or_default() += 1;
            }
        }
        let mut skipped: HashMap<String, u64> = HashMap::new();
        for event in found {
            let TermEvent::Output { pattern, .. } = &event else {
                continue;
            };
            let count = waiting.entry(pattern.clone()).or_default();
            if *count < WATCHED_MOST {
                *count += 1;
                events.push(event);
            } else {
                *skipped.entry(pattern.clone()).or_default() += 1;
            }
        }
        drop(events);
        if !skipped.is_empty() {
            let mut told = self.skipped.lock().unwrap_or_else(PoisonError::into_inner);
            for (pattern, n) in skipped {
                *told.entry(pattern).or_default() += n;
            }
        }
    }
}

/// The view's items in every pane's `MENU` menu: hide the pane from this
/// view, and the panes and views; each shows the key bound to it.
pub(crate) fn view_menu() -> Vec<(String, Vec<i3tui_tiles::MenuEntry>)> {
    vec![(
        "View".to_owned(),
        vec![
            // Out of this view: it runs on, findable ($mod+Shift+i).
            host_entry("Hide from my view", "hide"),
            host_entry("Panes and views", "panes"),
        ],
    )]
}

/// The session's items in the menu: detach, choose a session, and end
/// this one; each shows the key bound to it.
pub(crate) fn session_menu() -> Vec<(String, Vec<i3tui_tiles::MenuEntry>)> {
    vec![(
        "Session".to_owned(),
        vec![
            host_entry("Detach", "detach"),
            host_entry("Sessions", "sessions"),
            host_entry("Services", "services"),
            host_entry("Kill session", "kill-session"),
        ],
    )]
}

/// A menu item running `:host LINE`.
fn host_entry(label: &str, line: &str) -> i3tui_tiles::MenuEntry {
    i3tui_tiles::MenuEntry {
        label: label.to_owned(),
        key: String::new(),
        action: format!(":host {line}"),
    }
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
                // `\u{3000}`: a character the command line would split on
                // or a terminal act on, by its code.
                Some('u') => {
                    let rest = chars.as_str();
                    match rest
                        .strip_prefix('{')
                        .and_then(|inner| inner.split_once('}'))
                        .and_then(|(hex, after)| {
                            let c = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)?;
                            Some((c, after))
                        }) {
                        Some((c, after)) => {
                            chars = after.chars();
                            c
                        }
                        None => 'u',
                    }
                }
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

/// Whether the command line would take `c` apart from its word, or a
/// terminal act on it: the one test [`escape`] writes by, the same
/// Unicode whitespace the command line splits its words on.
fn separates(c: char) -> bool {
    c.is_whitespace() || c.is_control()
}

/// `text` as one word that `send` types back ([`unescape`]): a newline
/// as Return, and every character [`separates`] says the command line
/// would split on or a terminal act on written by its code (`\u{3000}`).
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\x1b' => out.push_str("\\e"),
            ' ' => out.push_str("\\s"),
            c if separates(c) => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stores_commands_are_asked_for_once_until_they_are_due_again() {
        let shell = Shell::default();
        assert!(
            shell.recalled().is_empty(),
            "none before an iterm wants them"
        );
        assert!(shell.recall_due(), "the first Up asks");
        assert!(!shell.recall_due(), "asked: not again meanwhile");
        shell.set_recalled(vec!["cargo test".to_owned(), "ls".to_owned()]);
        assert_eq!(shell.recalled(), ["cargo test", "ls"]);
        assert!(!shell.recall_due(), "read: kept a while");
        // A while later, asked again; what was read kept meanwhile.
        if let Some((asked, _)) = shell
            .recalled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            *asked -= RECALL_EVERY;
        }
        assert!(shell.recall_due());
        assert_eq!(shell.recalled(), ["cargo test", "ls"]);
    }

    #[test]
    fn a_copy_search_is_kept_last_once() {
        let shell = Shell::default();
        for text in ["error", "warn", "", "error"] {
            shell.searched(text);
        }
        assert_eq!(shell.searches(), ["warn", "error"]);
    }

    #[test]
    fn every_character_escaped_survives_the_command_line_s_words() {
        // Each character, alone and between letters, through the words
        // the command line splits and joins, and back.
        for code in 0..=0x10_ffff_u32 {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            if c == '\r' {
                continue; // read back as Return, as \n is
            }
            let text = format!("a{c}b");
            let escaped = escape(&text);
            let words: Vec<&str> = escaped.split_whitespace().collect();
            assert_eq!(words.len(), 1, "U+{code:04X} split the word");
            let want = if c == '\n' { "a\rb".to_owned() } else { text };
            assert_eq!(unescape(&words.join(" ")), want.as_bytes(), "U+{code:04X}");
        }
    }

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
    fn an_escape_cut_between_reads_leaves_no_text_in_a_watched_line() {
        let shell = Shell::default();
        shell.watch("error".to_owned());
        let mut text = Plain::default();
        shell.scan(1, "sh", &mut text, b"\x1b[1;");
        shell.scan(1, "sh", &mut text, b"31merror\x1b[0m: no\r\n");
        let lines: Vec<String> = shell
            .take_events()
            .into_iter()
            .filter_map(|event| match event {
                TermEvent::Output { line, .. } => Some(line),
                _ => None,
            })
            .collect();
        assert_eq!(lines, ["error: no"]);
    }

    #[test]
    fn a_watched_line_cut_between_reads_is_told_once_it_ends() {
        let shell = Shell::default();
        shell.watch("build ok".to_owned());
        shell.watch("é".to_owned());
        let (mut one, mut two) = (Plain::default(), Plain::default());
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
        assert_eq!((one.ended(), one.unended()), ("", 0));
    }

    #[test]
    fn a_flood_of_watched_lines_waits_no_more_than_the_most_and_counts_the_rest() {
        let shell = Shell::default();
        let mut partial = Plain::default();
        shell.watch("FLOODX".to_owned());
        shell.watch("other".to_owned());
        let flood = "FLOODX\n".repeat(WATCHED_MOST * 10);
        shell.scan(1, "yes", &mut partial, flood.as_bytes());
        shell.scan(1, "yes", &mut partial, flood.as_bytes());
        shell.scan(1, "sh", &mut partial, b"other\n");
        let events = shell.take_events();
        assert_eq!(events.len(), WATCHED_MOST + 1);
        let skipped = u64::try_from(WATCHED_MOST * 20 - WATCHED_MOST).unwrap_or(u64::MAX);
        assert_eq!(shell.take_skipped(), [("FLOODX".to_owned(), skipped)]);
        assert_eq!(shell.take_skipped(), []);
        // Taken, the next turn's lines wait again.
        shell.scan(1, "yes", &mut partial, b"FLOODX\n");
        assert_eq!(shell.take_events().len(), 1);
        // Unwatched (a reload): nothing waits, nothing is matched.
        shell.scan(1, "yes", &mut partial, b"FLOODX\n");
        shell.unwatch();
        assert_eq!(shell.take_events(), Vec::new());
        shell.scan(1, "yes", &mut partial, b"FLOODX\n");
        assert_eq!(shell.take_events(), Vec::new());
    }

    #[test]
    fn a_flood_of_notices_waits_no_more_than_the_most_and_tells_the_rest_as_one() {
        let shell = Shell::default();
        let notice = |id: u64, level: i3tui_tiles::Level| TermEvent::Notice {
            id,
            level,
            title: None,
            text: "flood".to_owned(),
            from: "osc".to_owned(),
        };
        for _ in 0..WATCHED_MOST * 10 {
            shell.push(notice(1, i3tui_tiles::Level::Info));
        }
        shell.push(notice(2, i3tui_tiles::Level::Info));
        let events = shell.take_events();
        // Terminal 1's most, terminal 2's one, and one telling the rest.
        assert_eq!(events.len(), NOTICES_MOST + 2);
        let left = WATCHED_MOST * 10 - NOTICES_MOST;
        assert_eq!(
            events.last(),
            Some(&TermEvent::Notice {
                id: 1,
                level: i3tui_tiles::Level::Info,
                title: None,
                text: format!("(and {left} more notices from this pane, not kept)"),
                from: "osc".to_owned(),
            })
        );
        // Taken, the next turn's wait again, counted anew.
        shell.push(notice(1, i3tui_tiles::Level::Info));
        assert_eq!(shell.take_events(), [notice(1, i3tui_tiles::Level::Info)]);
        assert_eq!(shell.take_events(), Vec::new());
    }

    #[test]
    fn the_session_s_own_notices_are_never_left_out() {
        let shell = Shell::default();
        let notice = |level: i3tui_tiles::Level, text: &str, from: &str| TermEvent::Notice {
            id: 1,
            level,
            title: None,
            text: text.to_owned(),
            from: from.to_owned(),
        };
        for _ in 0..NOTICES_MOST * 4 {
            shell.push(notice(i3tui_tiles::Level::Info, "flood", "osc"));
        }
        shell.push(notice(
            i3tui_tiles::Level::Error,
            "failed (2) after 12s",
            "shell",
        ));
        let events = shell.take_events();
        // The program's most, the session's own past them, and the rest
        // told as one.
        assert_eq!(events.len(), NOTICES_MOST + 2, "{events:?}");
        assert!(events.contains(&notice(
            i3tui_tiles::Level::Error,
            "failed (2) after 12s",
            "shell"
        )));
        let left = NOTICES_MOST * 4 - NOTICES_MOST;
        assert_eq!(
            events.last(),
            Some(&notice(
                i3tui_tiles::Level::Info,
                &format!("(and {left} more notices from this pane, not kept)"),
                "osc"
            ))
        );
    }

    #[test]
    fn watched_lines_are_told() {
        let shell = Shell::default();
        let mut partial = Plain::default();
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
