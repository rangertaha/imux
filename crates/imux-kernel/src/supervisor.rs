//! Starts services' programs and starts them again when they end: the
//! wait before each start doubles with each end in a row, and a program
//! that ran steadily starts its count afresh. Each runs in a process
//! group of its own, stopped whole: what it started ends with it.
//!
//! A program stopped is asked to end first (`SIGTERM`) and given
//! [`GRACE`] before it is stopped whole, on a thread of its own: the
//! session's loop never waits on it, and the program is started again
//! (restarted, renamed) only once the one before it is gone.

use std::process::{Child, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const FIRST_WAIT: Duration = Duration::from_millis(500);
const MOST_WAIT: Duration = Duration::from_secs(60);
const STEADY: Duration = Duration::from_secs(30);
/// How long a program asked to end is given before it is stopped.
pub const GRACE: Duration = Duration::from_secs(2);
/// A log this big is moved to `NAME.log.1` (one before it there goes),
/// so a log never grows without end: when its program starts, and while
/// it runs (copied there and emptied in place, its program writing on
/// at the new end).
pub const LOG_CAP: u64 = 4 * 1024 * 1024;
/// Ends in a row from which a program is failing, not starting.
pub const FAILING: u32 = 2;

/// A running program's process, as [`Supervisor::stats`] tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Its process id.
    pub pid: u32,
    /// How long since it started.
    pub up: Duration,
    /// How many times it ended in a row before this start.
    pub ends: u32,
}

/// A program not running, waiting to start again, as
/// [`Supervisor::waiting`] tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// How many times it ended in a row.
    pub ends: u32,
    /// How long until it starts again (none: at the next poll, or once
    /// the one before it is gone).
    pub next: Duration,
    /// How it last ended (its exit status, or why it did not start).
    pub last: Option<String>,
}

/// The rotated log beside `log`: `NAME.log.1`.
#[must_use]
pub fn older_log(log: &std::path::Path) -> std::path::PathBuf {
    let mut older = log.as_os_str().to_owned();
    older.push(".1");
    std::path::PathBuf::from(older)
}

/// `log` moved to [`older_log`] when it has reached [`LOG_CAP`].
fn rotate(log: &std::path::Path) {
    if std::fs::metadata(log).is_ok_and(|meta| meta.len() >= LOG_CAP) {
        let _ = std::fs::rename(log, older_log(log));
    }
}

/// `log`, written now through `file` by a running program, copied to
/// [`older_log`] and emptied in place once it has reached [`LOG_CAP`]:
/// the program's file is opened to append, so it writes on at the new
/// end. What it writes between the copy and the emptying is lost.
fn rotate_running(log: &std::path::Path, file: &std::fs::File) {
    if !file.metadata().is_ok_and(|meta| meta.len() >= LOG_CAP) {
        return;
    }
    let copied = std::fs::File::open(log).and_then(|mut from| {
        let mut to = crate::dirs::private_file(&older_log(log), crate::dirs::Private::Log)?;
        std::io::copy(&mut from, &mut to)
    });
    if copied.is_ok() {
        let _ = file.set_len(0);
    }
}

/// One program kept running.
struct Kept {
    name: String,
    command: Vec<String>,
    /// Added to its environment.
    env: Vec<(String, String)>,
    /// Where its output goes: a file of its own, else nowhere.
    log: Option<std::path::PathBuf>,
    /// The log its running program writes, as it was opened: watched
    /// for [`LOG_CAP`] while it runs.
    writing: Option<(std::path::PathBuf, std::fs::File)>,
    child: Option<Child>,
    started: Instant,
    /// Ends in a row.
    ends: u32,
    /// When it may start next.
    next: Instant,
    /// How it last ended.
    last: Option<String>,
}

/// The programs a session keeps running. The environment every program
/// is given is the session's, as it is when the program starts (passed
/// to each [`Supervisor::poll`]), never a copy kept here to go stale (a
/// session renamed).
#[derive(Default)]
pub struct Supervisor {
    kept: Vec<Kept>,
    /// Programs asked to end, by name, each on the thread that stops it:
    /// one of that name starts only once it is gone.
    ending: Vec<(String, JoinHandle<()>)>,
}

/// `child` asked to end, and stopped once [`GRACE`] is over, on a thread
/// of its own (stopped here when no thread can be had).
fn end(name: &str, child: Child) -> Option<(String, JoinHandle<()>)> {
    let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(child)));
    let theirs = std::sync::Arc::clone(&slot);
    let spawned = std::thread::Builder::new()
        .name(format!("end {name}"))
        .spawn(move || {
            let child = theirs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(child) = child {
                let _ = crate::process::end_group(child, GRACE);
            }
        });
    if let Ok(thread) = spawned {
        return Some((name.to_owned(), thread));
    }
    let child = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if let Some(mut child) = child {
        let _ = crate::process::stop_group(&mut child);
    }
    None
}

impl Supervisor {
    /// Keeps program `command` running as service `name`, from the next
    /// [`Supervisor::poll`]: with `env` added to its environment, its
    /// output (stdout and stderr) appended to `log`.
    pub fn add(
        &mut self,
        name: &str,
        command: Vec<String>,
        env: Vec<(String, String)>,
        log: Option<std::path::PathBuf>,
    ) {
        self.remove(name);
        self.kept.push(Kept {
            name: name.to_owned(),
            command,
            env,
            log,
            writing: None,
            child: None,
            started: Instant::now(),
            ends: 0,
            next: Instant::now(),
            last: None,
        });
    }

    /// The names of the programs kept.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.kept.iter().map(|kept| kept.name.clone()).collect()
    }

    /// Program `name`'s output goes to `log` from its next start (its
    /// session renamed, the file moved under it).
    pub fn set_log(&mut self, name: &str, log: &std::path::Path) {
        for kept in self.kept.iter_mut().filter(|kept| kept.name == name) {
            kept.log = Some(log.to_path_buf());
            // One running writes on to the file moved: rotated there.
            if let Some((writing, _)) = &mut kept.writing {
                *writing = log.to_path_buf();
            }
        }
    }

    /// Every program ended and started again at the next poll, at once
    /// (no wait counted against it), with the session's environment as it
    /// is then: for a session renamed, whose programs took its old name
    /// (`IMUX`, `IMUX_SESSION`) at their start and would go on calling a
    /// session no longer there, or another of that name.
    pub fn restart_all(&mut self) {
        let now = Instant::now();
        for kept in &mut self.kept {
            if let Some(child) = kept.child.take() {
                self.ending.extend(end(&kept.name, child));
            }
            kept.ends = 0;
            kept.next = now;
        }
    }

    /// Whether program `name` is running now.
    #[must_use]
    pub fn running(&self, name: &str) -> bool {
        self.kept
            .iter()
            .any(|kept| kept.name == name && kept.child.is_some())
    }

    /// Program `name`'s process as it is now: its id, how long since it
    /// started, and how many times it ended in a row. None while it
    /// waits to start again, or is not kept.
    #[must_use]
    pub fn stats(&self, name: &str) -> Option<Stats> {
        let kept = self.kept.iter().find(|kept| kept.name == name)?;
        Some(Stats {
            pid: kept.child.as_ref()?.id(),
            up: kept.started.elapsed(),
            ends: kept.ends,
        })
    }

    /// Program `name` while it waits to start (again): how many times it
    /// ended in a row, when it starts next, how it last ended. None while
    /// it runs, or is not kept.
    #[must_use]
    pub fn waiting(&self, name: &str) -> Option<Waiting> {
        let kept = self.kept.iter().find(|kept| kept.name == name)?;
        if kept.child.is_some() {
            return None;
        }
        Some(Waiting {
            ends: kept.ends,
            next: kept.next.saturating_duration_since(Instant::now()),
            last: kept.last.clone(),
        })
    }

    /// Whether program `name` is failing: it ended [`FAILING`] times in
    /// a row or more, and has not run steadily since.
    #[must_use]
    pub fn failing(&self, name: &str) -> bool {
        self.kept.iter().any(|kept| {
            kept.name == name
                && kept.ends >= FAILING
                && (kept.child.is_none() || kept.started.elapsed() < STEADY)
        })
    }

    /// Stops keeping program `name`, ending it (asked first, stopped once
    /// [`GRACE`] is over, never waited on here).
    pub fn remove(&mut self, name: &str) {
        let mut ended = Vec::new();
        self.kept.retain_mut(|kept| {
            if kept.name != name {
                return true;
            }
            if let Some(child) = kept.child.take() {
                ended.extend(end(&kept.name, child));
            }
            false
        });
        self.ending.extend(ended);
    }

    /// Starts what is due, with `env` (the session's, as it is now) added
    /// to each one's environment, and notes what ended: what happened,
    /// said.
    pub fn poll(&mut self, now: Instant, env: &[(String, String)]) -> Vec<String> {
        let mut said = Vec::new();
        self.ending.retain(|(_, thread)| !thread.is_finished());
        for kept in &mut self.kept {
            if let Some(child) = &mut kept.child
                && let Ok(Some(status)) = child.try_wait()
            {
                // What it left running in its group ended with it: a
                // program started again never leaves another behind.
                let _ = crate::process::stop_group(child);
                kept.child = None;
                if kept.started.elapsed() >= STEADY {
                    kept.ends = 0;
                }
                let wait = FIRST_WAIT
                    .saturating_mul(1 << kept.ends.min(16))
                    .min(MOST_WAIT);
                kept.ends += 1;
                kept.next = now + wait;
                kept.last = Some(status.to_string());
                said.push(format!(
                    "service {} ended ({status}); started again in {:.1}s",
                    kept.name,
                    wait.as_secs_f32()
                ));
            }
            if kept.child.is_some()
                && let Some((log, file)) = &kept.writing
            {
                rotate_running(log, file);
            }
            // The one before it, still ending: not two at once (a
            // database one holds, a port).
            let before = self.ending.iter().any(|(name, _)| *name == kept.name);
            if kept.child.is_none() && kept.next <= now && !before {
                let Some((program, args)) = kept.command.split_first() else {
                    continue;
                };
                if let Some(log) = &kept.log {
                    rotate(log);
                }
                // What an extension says may be anything: its owner's alone.
                // A log it cannot have is said, never output lost unsaid.
                kept.writing = None;
                let logged = kept.log.as_ref().map(|log| {
                    crate::dirs::private_file(log, crate::dirs::Private::Append)
                        .and_then(|file| Ok((file.try_clone()?, file.try_clone()?, file)))
                        .map_err(|err| format!("{}: {err}", log.display()))
                        .map(|files| (log.clone(), files))
                });
                let (out, err) = match logged {
                    Some(Ok((log, (watched, out, err)))) => {
                        kept.writing = Some((log, watched));
                        (Stdio::from(out), Stdio::from(err))
                    }
                    Some(Err(why)) => {
                        said.push(format!(
                            "service {}: its log is refused ({why}); its output goes nowhere",
                            kept.name
                        ));
                        (Stdio::null(), Stdio::null())
                    }
                    None => (Stdio::null(), Stdio::null()),
                };
                // In a group of its own: stopping it stops all it started.
                let mut command = crate::process::command(program);
                crate::process::own_group(&mut command);
                let started = command
                    .args(args)
                    // The pane the server was started from is not its.
                    .env_remove("IMUX_TERMINAL")
                    .envs(env.iter().map(|(key, value)| (key, value)))
                    .envs(kept.env.iter().map(|(key, value)| (key, value)))
                    .stdin(Stdio::null())
                    .stdout(out)
                    .stderr(err)
                    .spawn();
                match started {
                    Ok(child) => {
                        kept.child = Some(child);
                        kept.started = now;
                    }
                    Err(err) => {
                        kept.ends += 1;
                        kept.next = now + MOST_WAIT;
                        kept.last = Some(format!("not started: {err}"));
                        said.push(format!("service {}: {program}: {err}", kept.name));
                    }
                }
            }
        }
        said
    }
}

impl Drop for Supervisor {
    /// Every program asked to end at once, and each given [`GRACE`]
    /// together (the session is ending: it waits that long at most).
    fn drop(&mut self) {
        for kept in &mut self.kept {
            if let Some(child) = kept.child.take() {
                self.ending.extend(end(&kept.name, child));
            }
        }
        for (_, thread) in self.ending.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_ends_is_started_again_later() {
        let mut supervisor = Supervisor::default();
        supervisor.add("quick", vec!["true".to_owned()], Vec::new(), None);
        let now = Instant::now();
        assert!(supervisor.poll(now, &[]).is_empty(), "started");
        // Its end, however long a busy machine takes to run `true`.
        let mut said = Vec::new();
        for _ in 0..500 {
            std::thread::sleep(Duration::from_millis(10));
            said = supervisor.poll(Instant::now(), &[]);
            if !said.is_empty() {
                break;
            }
        }
        assert!(
            said.first()
                .is_some_and(|line| line.contains("service quick ended")),
            "{said:?}"
        );
        assert!(supervisor.poll(Instant::now(), &[]).is_empty(), "waiting");
        assert_eq!(supervisor.names(), ["quick"]);
    }

    #[test]
    fn restarting_all_starts_each_again_at_once_with_the_environment_then() {
        let mut supervisor = Supervisor::default();
        let command = vec!["sleep".to_owned(), "30".to_owned()];
        supervisor.add("long", command, Vec::new(), None);
        let _ = supervisor.poll(Instant::now(), &[]);
        let pid = |supervisor: &Supervisor| supervisor.kept[0].child.as_ref().map(Child::id);
        let first = pid(&supervisor);
        assert!(first.is_some(), "started");
        supervisor.restart_all();
        assert!(!supervisor.running("long"), "ended");
        // Started again once the one before it is gone (asked to end, it
        // goes at once), never beside it.
        let env = [("IMUX_SESSION".to_owned(), "b".to_owned())];
        let mut again = None;
        for _ in 0..300 {
            let _ = supervisor.poll(Instant::now(), &env);
            again = pid(&supervisor);
            if again.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(again.is_some() && again != first, "started again");
        supervisor.remove("long");
    }

    #[test]
    fn a_program_ending_again_and_again_is_failing_with_how_it_ended() {
        let mut supervisor = Supervisor::default();
        let command = vec!["sh".to_owned(), "-c".to_owned(), "exit 3".to_owned()];
        supervisor.add("broken", command, Vec::new(), None);
        assert_eq!(
            supervisor.waiting("broken").map(|waiting| waiting.ends),
            Some(0),
            "waiting for its first start"
        );
        assert!(!supervisor.failing("broken"));
        let since = Instant::now();
        while supervisor
            .waiting("broken")
            .is_none_or(|waiting| waiting.ends < FAILING)
        {
            assert!(
                since.elapsed() < Duration::from_secs(20),
                "never ended twice"
            );
            let _ = supervisor.poll(Instant::now(), &[]);
            std::thread::sleep(Duration::from_millis(10));
        }
        let waiting = supervisor
            .waiting("broken")
            .unwrap_or_else(|| unreachable!());
        assert!(
            waiting
                .last
                .as_deref()
                .is_some_and(|last| last.contains('3')),
            "{waiting:?}"
        );
        assert!(waiting.next > Duration::ZERO, "{waiting:?}");
        assert!(supervisor.failing("broken"));
    }

    #[test]
    fn a_running_programs_log_is_rotated_at_its_cap() {
        let mut log = std::env::temp_dir().join(format!("imux-sup-{}+run.log", std::process::id()));
        let moved = log.with_extension("moved");
        let _ = std::fs::remove_file(&log);
        let _ = std::fs::remove_file(older_log(&log));
        let mut supervisor = Supervisor::default();
        // Writes past the cap, then a mark once the poll below has had
        // its chance, then waits.
        let cap = LOG_CAP / 1024 + 1;
        // In bytes: macOS's head takes no `k`.
        let bytes = cap * 1024;
        let script = format!(
            "head -c {bytes} /dev/zero; while [ ! -e '{0}.go' ]; do sleep 0.02; done; echo after; sleep 30",
            log.display()
        );
        let command = vec!["sh".to_owned(), "-c".to_owned(), script];
        supervisor.add("chatty", command, Vec::new(), Some(log.clone()));
        let _ = supervisor.poll(Instant::now(), &[]);
        let since = Instant::now();
        while std::fs::metadata(&log).map_or(0, |meta| meta.len()) < cap * 1024
            && since.elapsed() < Duration::from_secs(10)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Its session renamed meanwhile: rotated where the file is now.
        let _ = std::fs::rename(&log, &moved);
        supervisor.set_log("chatty", &moved);
        let started = std::mem::replace(&mut log, moved);
        let _ = supervisor.poll(Instant::now(), &[]);
        let _ = std::fs::write(format!("{}.go", started.display()), b"");
        let since = Instant::now();
        while std::fs::metadata(&log).map_or(0, |meta| meta.len()) == 0
            && since.elapsed() < Duration::from_secs(10)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        let older = std::fs::metadata(older_log(&log)).map_or(0, |meta| meta.len());
        let now = std::fs::read(&log).unwrap_or_default();
        drop(supervisor);
        let _ = std::fs::remove_file(&log);
        let _ = std::fs::remove_file(older_log(&log));
        let _ = std::fs::remove_file(format!("{}.go", started.display()));
        assert!(older >= LOG_CAP, "copied aside: {older}");
        assert_eq!(now, b"after\n", "emptied, written on at its new end");
    }

    #[test]
    fn stopping_one_never_waits_on_it_and_its_log_is_rotated_at_its_cap() {
        let log = std::env::temp_dir().join(format!("imux-sup-{}+x.log", std::process::id()));
        let _ = std::fs::write(&log, vec![b'x'; usize::try_from(LOG_CAP).unwrap_or(0)]);
        let mut supervisor = Supervisor::default();
        // One that will not end when asked: stopped after its grace,
        // not by this thread.
        let command = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "trap '' TERM; echo hi; sleep 30".to_owned(),
        ];
        supervisor.add("stubborn", command, Vec::new(), Some(log.clone()));
        let _ = supervisor.poll(Instant::now(), &[]);
        assert!(supervisor.running("stubborn"));
        assert_eq!(
            std::fs::metadata(older_log(&log))
                .map(|meta| meta.len())
                .ok(),
            Some(LOG_CAP),
            "the full log moved aside"
        );
        std::thread::sleep(Duration::from_millis(200));
        let since = Instant::now();
        supervisor.remove("stubborn");
        assert!(
            since.elapsed() < Duration::from_millis(500),
            "not waited on"
        );
        drop(supervisor);
        let _ = std::fs::remove_file(&log);
        let _ = std::fs::remove_file(older_log(&log));
    }
}
