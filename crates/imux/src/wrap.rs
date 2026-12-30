//! `imux task-wrap`: what a terminal pane runs a program through when it
//! is to wait at a gate, or have its stdout and stderr apart.
//!
//! With `--gate` it waits until something is written to its terminal's
//! `gate` stream (so what reads its streams can connect first); with
//! `--split` its program's stdout and stderr are pipes, each shown in
//! the pane (stderr in red) and written to its terminal's `stdout` and
//! `stderr` streams. It ends as its program does: with its exit code,
//! or, its program killed by a signal, killed by the same signal, so
//! that what watches the pane is told the signal, not a code.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use crate::client;

/// The session's socket and this terminal's number, from the
/// environment the pane gave.
fn here() -> Option<(PathBuf, u64)> {
    let terminal = std::env::var("IMUX_TERMINAL").ok()?.parse().ok()?;
    let (socket, _) = client::here()?;
    Some((socket, terminal))
}

/// How long the copies of a program's output may sit idle once it
/// ended before they are no longer waited for: a program it started in
/// the background, holding its pipes, keeps them open.
const DRAIN: Duration = Duration::from_millis(200);

/// Copies `from` to `shown` (wrapped in `colour`, if any, as one write)
/// and to `stream`, until `from` ends, each chunk counted in `moved`.
/// `shown` is written with `turn` held, the lock its other stream's copy
/// takes too, so the two never land inside each other's chunks (stdout
/// between red and its end).
fn tee(
    mut from: impl Read,
    turn: &Mutex<()>,
    mut shown: impl Write,
    colour: Option<(&'static [u8], &'static [u8])>,
    mut stream: Option<crate::transport::Stream>,
    moved: &AtomicU64,
) {
    let mut wrapped = Vec::new();
    let _ = imux_kernel::read::each_chunk(&mut from, 16 * 1024, |chunk| {
        let bytes = if let Some((on, off)) = colour {
            wrapped.clear();
            wrapped.extend_from_slice(on);
            wrapped.extend_from_slice(chunk);
            wrapped.extend_from_slice(off);
            &wrapped[..]
        } else {
            chunk
        };
        {
            let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = shown.write_all(bytes);
            let _ = shown.flush();
        }
        moved.fetch_add(1, Ordering::Relaxed);
        if let Some(out) = &mut stream
            && out.write_all(chunk).is_err()
        {
            stream = None;
        }
        true
    });
}

/// Waits at this terminal's gate: whether it was opened (a byte written
/// to it). Not reached, or ended unopened: said, and false.
fn opened(here: Option<&(std::path::PathBuf, u64)>) -> bool {
    let Some((socket, terminal)) = here else {
        eprintln!("imux task-wrap: the gate: not in an imux terminal");
        return false;
    };
    match client::terminal_stream(socket, *terminal, crate::streams::GATE, false) {
        Ok(mut stream) => {
            let mut opened = false;
            let _ = imux_kernel::read::each_chunk(&mut stream, 64, |_| {
                opened = true;
                false
            });
            if !opened {
                eprintln!("imux task-wrap: the gate ended unopened: not run");
            }
            opened
        }
        Err(why) => {
            eprintln!("imux task-wrap: the gate: {why}: not run");
            false
        }
    }
}

/// `command` as the person knows it: the line a shell was given (`sh -c
/// LINE`), else its words, each control character escaped.
fn line_of(command: &[String]) -> String {
    let line = match command {
        [_, flag, line] if matches!(flag.as_str(), "-c" | "/C") => line.clone(),
        words => words.join(" "),
    };
    line.chars()
        .flat_map(|c| {
            let escaped = c.is_control().then(|| c.escape_debug());
            let plain = (!c.is_control()).then_some(c);
            escaped.into_iter().flatten().chain(plain)
        })
        .collect()
}

/// Asks before `command` runs again, in a pane brought back with its
/// session (a deploy done yesterday never runs again by itself): whether
/// Enter was pressed. Its terminal's end, or Ctrl+C, is a no.
fn asked(command: &[String]) -> bool {
    let mut out = io::stdout();
    let _ = write!(
        out,
        "\x1b[1m{}\x1b[0m\r\nran here before the session was restored.\r\nEnter runs it again, Ctrl+C does not. ",
        line_of(command)
    );
    let _ = out.flush();
    let mut line = String::new();
    matches!(io::stdin().read_line(&mut line), Ok(read) if read > 0)
}

/// [`run`], once the person says so ([`asked`]). This program becomes
/// what it runs, so whether a pane asks still is told by its command
/// line (`--ask` there).
pub(crate) fn ask(split: bool, gate: bool, no_echo: bool, command: &[String]) -> ExitCode {
    if !asked(command) {
        return ExitCode::FAILURE;
    }
    #[cfg(unix)]
    if let Some((program, args)) = command.split_first() {
        use std::os::unix::process::CommandExt;
        let (program, mut next) = if split || gate || no_echo {
            let Ok(exe) = imux_kernel::process::this_program() else {
                return ExitCode::FAILURE;
            };
            let mut next = Command::new(exe);
            next.arg("task-wrap");
            for (asked, flag) in [(split, "--split"), (gate, "--gate"), (no_echo, "--no-echo")] {
                if asked {
                    next.arg(flag);
                }
            }
            next.arg("--").args(command);
            ("imux", next)
        } else {
            let mut next = Command::new(program);
            next.args(args);
            (program.as_str(), next)
        };
        let err = next.exec();
        eprintln!("imux task-wrap: {program}: {err}");
        return ExitCode::from(127);
    }
    run(split, gate, no_echo, command)
}

/// Runs `command`, at its gate first and its streams apart as asked.
pub(crate) fn run(split: bool, gate: bool, no_echo: bool, command: &[String]) -> ExitCode {
    let Some((program, args)) = command.split_first() else {
        eprintln!("imux task-wrap: no program");
        return ExitCode::FAILURE;
    };
    // An interrupt is for the program: this waits for it to end.
    #[cfg(unix)]
    let _ = signal_hook::flag::register(
        signal_hook::consts::SIGINT,
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    // Fed by a program: its input not echoed, set before any arrives.
    #[cfg(unix)]
    if no_echo {
        let _ = Command::new("stty").arg("-echo").status();
    }
    #[cfg(not(unix))]
    let _ = no_echo;
    let here = here();
    // A gate fails closed: the program runs only once its gate is opened
    // (a byte written to it), never because the gate could not be
    // reached or ended unopened (its pane closed first, a run called off).
    if gate && !opened(here.as_ref()) {
        return ExitCode::FAILURE;
    }
    let mut child = Command::new(program);
    child.args(args);
    if split {
        child.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    let mut child = match child.spawn() {
        Ok(child) => child,
        Err(err) => {
            eprintln!("imux task-wrap: {program}: {err}");
            return ExitCode::from(127);
        }
    };
    let copies = if split {
        let stream = |name: &str| {
            here.as_ref().and_then(|(socket, terminal)| {
                client::terminal_stream(socket, *terminal, name, true).ok()
            })
        };
        copy_split(&mut child, stream)
    } else {
        Copies::default()
    };
    let status = child.wait();
    copies.drain(DRAIN);
    let Ok(status) = status else {
        return ExitCode::FAILURE;
    };
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        die_of(signal);
    }
    ExitCode::from(code_of(status))
}

/// The threads copying a program's stdout and stderr: each says on
/// `done` when its pipe ended, and counts the chunks it copied in
/// `moved`.
#[derive(Default)]
struct Copies {
    running: usize,
    done: Option<mpsc::Receiver<()>>,
    moved: Arc<AtomicU64>,
}

impl Copies {
    /// Waits for the copies to end while they copy, until none has
    /// copied anything for `idle`: those still running then are left
    /// (the process ends without them).
    fn drain(self, idle: Duration) {
        let Some(done) = self.done else {
            return;
        };
        let mut running = self.running;
        let mut seen = self.moved.load(Ordering::Relaxed);
        let mut until = Instant::now() + idle;
        while running > 0 {
            let left = until.saturating_duration_since(Instant::now());
            match done.recv_timeout(left) {
                Ok(()) => running -= 1,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let now = self.moved.load(Ordering::Relaxed);
                    if now == seen {
                        return;
                    }
                    seen = now;
                    until = Instant::now() + idle;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

/// `child`'s stdout and stderr (piped) copied to this one's own, its
/// stderr in red, and to the streams `stream` names give, each on a
/// thread of its own.
fn copy_split(
    child: &mut std::process::Child,
    stream: impl Fn(&str) -> Option<crate::transport::Stream>,
) -> Copies {
    let turn = Arc::new(Mutex::new(()));
    let moved = Arc::new(AtomicU64::new(0));
    let (tell, done) = mpsc::channel();
    let mut running = 0;
    if let Some(from) = child.stdout.take() {
        let to = stream("stdout");
        let (turn, moved, tell) = (Arc::clone(&turn), Arc::clone(&moved), tell.clone());
        std::thread::spawn(move || {
            tee(from, &turn, io::stdout(), None, to, &moved);
            let _ = tell.send(());
        });
        running += 1;
    }
    if let Some(from) = child.stderr.take() {
        let to = stream("stderr");
        let red = Some((&b"\x1b[31m"[..], &b"\x1b[0m"[..]));
        let counted = Arc::clone(&moved);
        std::thread::spawn(move || {
            tee(from, &turn, io::stderr(), red, to, &counted);
            let _ = tell.send(());
        });
        running += 1;
    }
    Copies {
        running,
        done: Some(done),
        moved,
    }
}

/// Ends this process by `signal`, the one its program was killed by:
/// all shown first, the signal's own handling put back (this one's
/// interrupt flag, an ignored or blocked signal undone) and raised,
/// this process's core limit made 0 first: a signal that dumps core
/// (`SIGSEGV`, `SIGABRT`, …) leaves its program's core, never this
/// one's beside it. Where the limit cannot be set, such a signal is not
/// raised. A signal not raised, or that does not end a process (none a
/// program dies of), comes back, and the code then says it.
#[cfg(unix)]
fn die_of(signal: i32) {
    use signal_hook::consts::signal::{
        SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGQUIT, SIGSEGV, SIGSYS, SIGTRAP, SIGXCPU, SIGXFSZ,
    };
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    let dumps = [
        SIGQUIT, SIGILL, SIGTRAP, SIGABRT, SIGBUS, SIGFPE, SIGSEGV, SIGSYS, SIGXCPU, SIGXFSZ,
    ]
    .contains(&signal);
    if !imux_kernel::process::no_core_dump() && dumps {
        return;
    }
    let _ = signal_hook::low_level::emulate_default_handler(signal);
}

/// The code a program's `status` is told as: its own, or, ended by a
/// signal (when this could not die of it too), 128 and the signal's
/// number, as a shell tells it.
fn code_of(status: std::process::ExitStatus) -> u8 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return u8::try_from(128 + signal).unwrap_or(255);
    }
    status
        .code()
        .map_or(1, |code| u8::try_from(code).unwrap_or(1))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A program that leaves one running in the background, holding its
    /// pipes: waited for, its copies not for long.
    #[test]
    fn a_split_program_ended_is_not_held_by_its_background_one() {
        let Ok(mut child) = Command::new("sh")
            .args(["-c", "sleep 5 &"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        else {
            return;
        };
        let copies = copy_split(&mut child, |_| None);
        let since = Instant::now();
        assert!(child.wait().is_ok_and(|status| status.success()));
        copies.drain(DRAIN);
        assert!(
            since.elapsed() < Duration::from_secs(2),
            "{:?}",
            since.elapsed()
        );
    }

    /// A copy still copying is waited for past the idle time, to its end.
    #[test]
    fn a_copy_still_copying_is_waited_for() {
        let moved = Arc::new(AtomicU64::new(0));
        let (tell, done) = mpsc::channel();
        let counting = Arc::clone(&moved);
        let copy = std::thread::spawn(move || {
            for _ in 0..8 {
                std::thread::sleep(Duration::from_millis(50));
                counting.fetch_add(1, Ordering::Relaxed);
            }
            let _ = tell.send(());
        });
        let copies = Copies {
            running: 1,
            done: Some(done),
            moved,
        };
        let since = Instant::now();
        copies.drain(DRAIN);
        assert!(
            since.elapsed() >= Duration::from_millis(400),
            "{:?}",
            since.elapsed()
        );
        let _ = copy.join();
    }

    /// Writes kept apart, as they came.
    struct Writes(Vec<Vec<u8>>);

    impl Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_red_chunk_is_written_whole_with_its_colour() {
        let mut shown = Writes(Vec::new());
        let turn = Mutex::new(());
        let red = Some((&b"\x1b[31m"[..], &b"\x1b[0m"[..]));
        tee(
            &b"oops"[..],
            &turn,
            &mut shown,
            red,
            None,
            &AtomicU64::new(0),
        );
        assert_eq!(shown.0, [b"\x1b[31moops\x1b[0m".to_vec()]);
    }

    #[test]
    fn a_program_killed_ends_with_128_and_its_signal() {
        // No sh: 0, which no case here is.
        let code = |script: &str| {
            Command::new("sh")
                .args(["-c", script])
                .status()
                .map_or(0, code_of)
        };
        assert_eq!(code("kill -9 $$"), 137);
        assert_eq!(code("kill -TERM $$"), 143);
        assert_eq!(code("exit 3"), 3);
    }

    /// Run alone by [`a_wrapper_dying_of_a_core_signal_leaves_no_core`]:
    /// dies of `SIGSEGV` as the wrapper does.
    #[test]
    #[ignore = "run by a_wrapper_dying_of_a_core_signal_leaves_no_core"]
    fn dies_of_segv() {
        if std::env::var_os("IMUX_WRAP_TEST_DIE").is_some() {
            die_of(signal_hook::consts::signal::SIGSEGV);
        }
    }

    #[test]
    #[expect(clippy::disallowed_methods, reason = "this test program, run again")]
    fn a_wrapper_dying_of_a_core_signal_leaves_no_core() {
        use std::os::unix::process::ExitStatusExt as _;
        let Ok(me) = std::env::current_exe() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("imux-wrap-core-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        // Cores allowed (as far as the hard limit lets), as a person's
        // `ulimit -c unlimited` would.
        let status = Command::new("sh")
            .args([
                "-c",
                "ulimit -c unlimited 2>/dev/null; exec \"$0\" --exact wrap::tests::dies_of_segv --ignored --test-threads=1 -q",
            ])
            .arg(&me)
            .env("IMUX_WRAP_TEST_DIE", "1")
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let cores: Vec<_> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(status) = status else {
            return;
        };
        assert_eq!(status.signal(), Some(signal_hook::consts::signal::SIGSEGV));
        // A core piped to a program (systemd-coredump) is told dumped
        // whatever the limit: that program heeds it.
        let piped = std::fs::read_to_string("/proc/sys/kernel/core_pattern")
            .is_ok_and(|pattern| pattern.starts_with('|'));
        assert!(piped || !status.core_dumped(), "{status:?}");
        assert!(cores.is_empty(), "{cores:?}");
    }
}
