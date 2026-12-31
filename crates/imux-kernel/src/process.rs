//! A child program and everything it starts, stopped together: it runs
//! in a process group of its own (on Unix), stopped whole by a signal to
//! the group, the error of a stop that failed given, not dropped.
//!
//! And this program's own path, found one way: a server runs for days,
//! its binary replaced under it (a rebuild, an upgrade), and asking the
//! system then gives a path that is gone (`… (deleted)` on Linux).
#![allow(clippy::disallowed_methods, reason = "the one door to process groups")]

use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Mutex, OnceLock, PoisonError};

/// This program's path, as it was when first asked: ask at startup
/// ([`program_path`] in `main`), before anything can replace it.
static PROGRAM: OnceLock<Result<PathBuf, String>> = OnceLock::new();

/// This program's path, found once and kept: for a path handed to
/// another process (a pane's command), which cannot run this process's
/// own `/proc/self/exe`. Call it first thing in `main`.
pub fn program_path() -> Result<PathBuf, String> {
    PROGRAM
        .get_or_init(|| {
            let path =
                std::env::current_exe().map_err(|err| format!("this program's path: {err}"))?;
            Ok(undeleted(path))
        })
        .clone()
}

/// `path` as it was before its file was replaced, when asked too late:
/// Linux then adds ` (deleted)`. Taken off the bytes, never a lossy copy
/// (a path need not be UTF-8), and only when the path as given is not a
/// file (one may be named so).
fn undeleted(path: PathBuf) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        if !path.exists()
            && let Some(was) = path.as_os_str().as_bytes().strip_suffix(b" (deleted)")
        {
            return PathBuf::from(std::ffi::OsStr::from_bytes(was));
        }
    }
    path
}

/// What a child of this process runs to run this program again (`imux
/// task-wrap`, a detached server): on Linux `/proc/self/exe`, the very
/// binary running even when its file was replaced or deleted since (a
/// rebuild runs no different build's half); elsewhere [`program_path`].
pub fn this_program() -> Result<PathBuf, String> {
    if cfg!(target_os = "linux") && std::path::Path::new("/proc/self/exe").exists() {
        return Ok(PathBuf::from("/proc/self/exe"));
    }
    program_path()
}

/// What is one process's alone, never inherited: taken out of every
/// environment a session starts a program with (panes, extensions,
/// services, scripts, warmups, sessions). An extension's name and token,
/// so none joins as it (or, a viewer's token, fails as one) for having
/// been started from it; `IMUX_DIE_WITH`, the starter's, so a session a
/// pane starts is not tied to the process the first one was; a
/// `YubiKey`'s PIN given a command, which a program in a pane could print.
pub const OWN_ENV: [&str; 4] = [
    "IMUX_EXTENSION",
    "IMUX_EXTENSION_TOKEN",
    "IMUX_DIE_WITH",
    "IMUX_PKCS11_PIN",
];

/// A command for `program` with none of [`OWN_ENV`]: the one way a
/// session starts a program, whatever started the session (`imux server`
/// run straight from an environment that holds them).
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    for key in OWN_ENV {
        command.env_remove(key);
    }
    command
}

/// Makes `command` start its program in a process group of its own.
pub fn own_group(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(not(unix))]
    let _ = command;
}

/// A thread running `run`: what `std::thread::spawn` makes, but where no
/// more threads are to be had an error, not a panic (which would end a
/// session with all it runs).
///
/// # Errors
///
/// When there is none to be had.
pub fn thread<T: Send + 'static>(
    run: impl FnOnce() -> T + Send + 'static,
) -> Result<std::thread::JoinHandle<T>, String> {
    std::thread::Builder::new()
        .spawn(run)
        .map_err(|err| format!("no thread to be had: {err}"))
}

/// `run` on a thread of `scope`'s, or here and now where there is none to
/// be had: what it gave, then.
///
/// # Errors
///
/// What `run` gave, done on this thread.
pub fn scoped<'scope, T: Send + 'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    run: impl FnOnce() -> T + Copy + Send + 'scope,
) -> Result<std::thread::ScopedJoinHandle<'scope, T>, T> {
    std::thread::Builder::new()
        .spawn_scoped(scope, run)
        .map_err(|_| run())
}

/// Stops `child` and what it left running in its group (a child started
/// by [`own_group`]), and waits for it: the error if the group could not
/// be stopped (one already gone is stopped).
pub fn stop_group(child: &mut Child) -> std::io::Result<()> {
    #[cfg(unix)]
    let stopped = match rustix::process::kill_process_group(
        rustix::process::Pid::from_child(child),
        rustix::process::Signal::KILL,
    ) {
        // None left in it: stopped already.
        Err(rustix::io::Errno::SRCH) => Ok(()),
        stopped => stopped.map_err(std::io::Error::from),
    };
    #[cfg(not(unix))]
    let stopped: std::io::Result<()> = Ok(());
    let _ = child.kill();
    let _ = child.wait();
    stopped
}

/// Stops `child` and its group in two steps: asked to end (`SIGTERM`, to
/// the whole group) and given `grace` to do so (a store writes what it
/// holds, a mesh node says goodbye), then stopped whole as
/// [`stop_group`] does. Blocks for up to `grace`: run it on a thread of
/// its own where a loop must not wait.
pub fn end_group(mut child: Child, grace: std::time::Duration) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let asked = rustix::process::kill_process_group(
            rustix::process::Pid::from_child(&child),
            rustix::process::Signal::TERM,
        );
        if asked.is_ok() {
            // Waits for the whole group, not its leader alone: a wrapper
            // (`sh -c 'a; b'`, a launcher script) may end at the TERM while
            // what it started is still ending in its grace.
            let group = rustix::process::Pid::from_child(&child);
            let until = std::time::Instant::now() + grace;
            while std::time::Instant::now() < until {
                let leader_gone = !matches!(child.try_wait(), Ok(None));
                if leader_gone
                    && rustix::process::test_kill_process_group(group)
                        == Err(rustix::io::Errno::SRCH)
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = grace;
    // What it left in its group (or itself, still there) goes now.
    stop_group(&mut child)
}

/// Whether process group `leader` (one [`own_group`] made) still has a
/// process in it: its leader may have ended, what it started run on.
#[must_use]
pub fn group_runs(leader: u32) -> bool {
    #[cfg(unix)]
    {
        group_of(leader).is_some_and(|group| {
            rustix::process::test_kill_process_group(group) != Err(rustix::io::Errno::SRCH)
        })
    }
    #[cfg(not(unix))]
    {
        let _ = leader;
        false
    }
}

/// Stops `child` at once, and every program it started, theirs too: for
/// one that gives each a group of its own (nushell), which a signal to
/// its group never reaches. They are asked to end (`SIGTERM`), and what
/// is left after `grace` is stopped (`SIGKILL`), on a thread of its own.
pub fn stop_tree(child: &mut Child, grace: std::time::Duration) {
    // Ended already: its number may be another's.
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    // Held where it is, so it starts no more meanwhile, and its programs
    // found before it ends: after, they are no one's.
    #[cfg(unix)]
    let _ = rustix::process::kill_process(
        rustix::process::Pid::from_child(child),
        rustix::process::Signal::STOP,
    );
    let started = started_by(child.id());
    let _ = child.kill();
    #[cfg(unix)]
    {
        let tell = |pid: u32, signal| {
            if let Some(pid) = i32::try_from(pid)
                .ok()
                .and_then(rustix::process::Pid::from_raw)
            {
                let _ = rustix::process::kill_process(pid, signal);
            }
        };
        if started.is_empty() {
            return;
        }
        for one in &started {
            tell(one.pid, rustix::process::Signal::TERM);
        }
        let ending = std::thread::Builder::new()
            .name("imux-stop-tree".to_owned())
            .spawn(move || {
                let since = std::time::Instant::now();
                while since.elapsed() < grace {
                    if still(&started).is_empty() {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                for pid in still(&started) {
                    tell(pid, rustix::process::Signal::STOP);
                    // What it started since it was asked, too.
                    for one in started_by(pid) {
                        tell(one.pid, rustix::process::Signal::KILL);
                    }
                    tell(pid, rustix::process::Signal::KILL);
                }
            });
        if let Ok(ending) = ending {
            let mut stopping = STOPPING.lock().unwrap_or_else(PoisonError::into_inner);
            stopping.retain(|ending| !ending.is_finished());
            stopping.push(ending);
        }
    }
    #[cfg(not(unix))]
    let _ = (started, grace);
}

/// The trees being stopped ([`stop_tree`]).
static STOPPING: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());

/// Waits for the trees being stopped ([`stop_tree`]) to be, each its
/// grace at most: before this program ends, which would leave them.
pub fn trees_stopped() {
    let stopping = std::mem::take(&mut *STOPPING.lock().unwrap_or_else(PoisonError::into_inner));
    for ending in stopping {
        let _ = ending.join();
    }
}

/// Those of `started` that run still: the same ones, never another of
/// the same number since.
#[cfg(unix)]
fn still(started: &[Process]) -> Vec<u32> {
    let now = processes();
    started
        .iter()
        .filter(|one| {
            now.iter()
                .any(|is| is.pid == one.pid && is.since == one.since)
        })
        .filter(|one| runs(one.pid) == Some(true))
        .map(|one| one.pid)
        .collect()
}

/// A process, as the system lists it: its parent, and when it started
/// (as the system writes it: told apart from another of its number).
struct Process {
    pid: u32,
    parent: u32,
    since: String,
}

/// Every process `pid` started, and those started, on down.
fn started_by(pid: u32) -> Vec<Process> {
    let mut rest = processes();
    let mut found: Vec<Process> = Vec::new();
    let mut parents = vec![pid];
    while let Some(parent) = parents.pop() {
        let (its, others) = rest.into_iter().partition(|one| one.parent == parent);
        rest = others;
        let its: Vec<Process> = its;
        parents.extend(its.iter().map(|one| one.pid));
        found.extend(its);
    }
    found
}

/// The processes running; none where they cannot be listed.
#[cfg(target_os = "linux")]
fn processes() -> Vec<Process> {
    let Ok(all) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    all.flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            // After the name in parentheses: the state, the parent, and
            // the start the twentieth.
            let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace();
            let parent = fields.nth(1)?.parse().ok()?;
            let since = fields.nth(17)?.to_owned();
            Some(Process { pid, parent, since })
        })
        .collect()
}

/// The processes running; none where they cannot be listed.
#[cfg(not(target_os = "linux"))]
fn processes() -> Vec<Process> {
    let Ok(listed) = Command::new("ps")
        .args(["-axo", "pid=,ppid=,lstart="])
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_ascii_whitespace();
            Some(Process {
                pid: words.next()?.parse().ok()?,
                parent: words.next()?.parse().ok()?,
                since: words.collect::<Vec<_>>().join(" "),
            })
        })
        .collect()
}

/// Whether process `pid` runs: one that ended and waits to be reaped (a
/// zombie, on Linux) has ended. `None` where this cannot be told (not
/// Unix), and for a `pid` no process can have (0, or past `i32`).
#[must_use]
pub fn runs(pid: u32) -> Option<bool> {
    #[cfg(unix)]
    {
        let pid = rustix::process::Pid::from_raw(i32::try_from(pid).ok()?)?;
        if rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH) {
            return Some(false);
        }
        // Its state, the field after the name in parentheses (which may
        // hold anything, spaces and parentheses too: read after the last).
        #[cfg(target_os = "linux")]
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero()))
            && let Some((_, after)) = stat.rsplit_once(')')
            && matches!(after.trim_start().chars().next(), Some('Z' | 'X'))
        {
            return Some(false);
        }
        Some(true)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

/// Ends process group `leader` whose leader was waited for already (no
/// [`Child`] left to end), as [`end_group`] does: asked to end
/// (`SIGTERM`), given `grace`, then what is left stopped (`SIGKILL`).
/// Blocks for up to `grace`.
pub fn end_group_of(leader: u32, grace: std::time::Duration) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let Some(group) = group_of(leader) else {
            return Ok(());
        };
        let gone =
            || rustix::process::test_kill_process_group(group) == Err(rustix::io::Errno::SRCH);
        if rustix::process::kill_process_group(group, rustix::process::Signal::TERM).is_ok() {
            let until = std::time::Instant::now() + grace;
            while std::time::Instant::now() < until && !gone() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        match rustix::process::kill_process_group(group, rustix::process::Signal::KILL) {
            Err(rustix::io::Errno::SRCH) => Ok(()),
            stopped => stopped.map_err(std::io::Error::from),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (leader, grace);
        Ok(())
    }
}

/// Process group `leader`'s id, when it is one (never 0: this process's
/// own group).
#[cfg(unix)]
fn group_of(leader: u32) -> Option<rustix::process::Pid> {
    i32::try_from(leader)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
}

/// Hangs up process group `leader` (a pane's program, which leads its
/// own), as closing its terminal would: what it started there ends with
/// it, what was made to outlive a hang-up (`nohup`) runs on.
pub fn hang_up_group(leader: u32) {
    #[cfg(unix)]
    if let Some(pid) = i32::try_from(leader)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::HUP);
    }
    #[cfg(not(unix))]
    let _ = leader;
}

/// Kills process `pid`, a child of this process not yet waited for.
pub fn kill_child(pid: u32) {
    #[cfg(unix)]
    if let Some(pid) = group_of(pid) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Makes this process leave no core file, whatever signal ends it: for
/// one that dies of its program's signal (`imux task-wrap`), its core no
/// one's. Whether it was done.
#[must_use]
pub fn no_core_dump() -> bool {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, getrlimit, setrlimit};
        let mut limit = getrlimit(Resource::Core);
        limit.current = Some(0);
        setrlimit(Resource::Core, limit).is_ok()
    }
    #[cfg(not(unix))]
    false
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt as _;

    #[test]
    fn a_tree_is_stopped_whatever_groups_its_programs_are_in() {
        // Its own program in a group of its own (`set -m`), as nushell's.
        let Ok(mut child) = Command::new("sh")
            .args(["-c", "set -m; sleep 61 & echo $!; wait"])
            .stdout(std::process::Stdio::piped())
            .spawn()
        else {
            return;
        };
        let mut said = String::new();
        if let Some(out) = child.stdout.take() {
            let mut out = std::io::BufReader::new(out);
            let _ = std::io::BufRead::read_line(&mut out, &mut said);
        }
        let Ok(pid) = said.trim().parse::<u32>() else {
            panic!("its program's number: {said:?}");
        };
        assert_eq!(runs(pid), Some(true));
        stop_tree(&mut child, std::time::Duration::from_millis(200));
        let _ = child.wait();
        let since = std::time::Instant::now();
        while runs(pid) == Some(true) && since.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(runs(pid), Some(false), "its program too");
    }

    #[test]
    fn a_process_runs_until_it_ends_unreaped_or_not() {
        assert_eq!(runs(std::process::id()), Some(true));
        assert_eq!(runs(0), None, "no process has 0");
        assert_eq!(runs(u32::MAX), None);
        let Ok(mut child) = Command::new("true").spawn() else {
            return;
        };
        let pid = child.id();
        // Ended, not yet waited for: a zombie, ended all the same.
        let since = std::time::Instant::now();
        while runs(pid) == Some(true) && since.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if cfg!(target_os = "linux") {
            assert_eq!(runs(pid), Some(false), "a zombie has ended");
        }
        let _ = child.wait();
        assert_eq!(runs(pid), Some(false));
    }

    #[test]
    fn a_group_asked_to_end_ends_within_its_grace_or_is_stopped() {
        use std::time::{Duration, Instant};
        // One that ends when asked: well within its grace.
        let mut command = Command::new("sleep");
        command.arg("30");
        own_group(&mut command);
        let Ok(child) = command.spawn() else { return };
        let since = Instant::now();
        assert!(end_group(child, Duration::from_secs(5)).is_ok());
        assert!(
            since.elapsed() < Duration::from_secs(4),
            "ended at the TERM"
        );
        // One that will not: stopped once its grace is over.
        let mut command = Command::new("sh");
        command.args(["-c", "trap '' TERM; sleep 30"]);
        own_group(&mut command);
        let Ok(child) = command.spawn() else { return };
        std::thread::sleep(Duration::from_millis(200));
        let since = Instant::now();
        assert!(end_group(child, Duration::from_millis(300)).is_ok());
        let took = since.elapsed();
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_secs(5),
            "{took:?}"
        );
    }

    #[test]
    fn a_group_whose_leader_ends_first_still_has_its_grace() {
        use std::time::Duration;
        let mark = std::env::temp_dir().join(format!("imux-grace-{}", std::process::id()));
        let _ = std::fs::remove_file(&mark);
        // The leader ends at the TERM; its child takes 0.3 s to end.
        let mut command = Command::new("sh");
        command.args([
            "-c",
            &format!(
                "sh -c 'trap \"sleep 0.3; touch {}; exit\" TERM; while :; do sleep 0.05; done' & wait",
                mark.display()
            ),
        ]);
        own_group(&mut command);
        let Ok(child) = command.spawn() else { return };
        std::thread::sleep(Duration::from_millis(200));
        let _ = end_group(child, Duration::from_secs(3));
        let ended = mark.exists();
        let _ = std::fs::remove_file(&mark);
        assert!(ended, "the leader's child was killed inside its grace");
    }

    #[test]
    fn a_group_whose_leader_was_waited_for_is_ended_by_its_id() {
        use std::io::Read as _;
        use std::time::Duration;
        let mut command = Command::new("sh");
        command
            .args(["-c", "sleep 30 & exit 0"])
            .stdout(std::process::Stdio::piped());
        own_group(&mut command);
        let Ok(mut child) = command.spawn() else {
            return;
        };
        let leader = child.id();
        let _ = child.wait();
        assert!(group_runs(leader), "its sleep runs on");
        assert!(end_group_of(leader, Duration::from_secs(2)).is_ok());
        // Its sleep held the pipe: it closes as the sleep ends.
        let Some(mut out) = child.stdout.take() else {
            panic!("piped");
        };
        let (to, from) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = to.send(out.read_to_end(&mut Vec::new()).is_ok());
        });
        assert_eq!(from.recv_timeout(Duration::from_secs(5)), Ok(true), "ended");
    }

    #[test]
    fn a_replaced_binarys_path_is_the_one_it_was_at_bytes_and_all() {
        let gone = PathBuf::from(std::ffi::OsStr::from_bytes(b"/nowhere/im\xffux (deleted)"));
        assert_eq!(undeleted(gone).as_os_str().as_bytes(), b"/nowhere/im\xffux");
        // A file named so is that file.
        let named = std::env::temp_dir().join(format!("imux-{} (deleted)", std::process::id()));
        let _ = std::fs::write(&named, b"");
        assert_eq!(undeleted(named.clone()), named);
        let _ = std::fs::remove_file(&named);
    }
}
