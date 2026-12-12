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
use std::sync::{Arc, Mutex, PoisonError};

use crate::client;

/// The session's socket and this terminal's number, from the
/// environment the pane gave.
fn here() -> Option<(PathBuf, u64)> {
    let socket = std::env::var_os("IMUX").map(PathBuf::from)?;
    let terminal = std::env::var("IMUX_TERMINAL").ok()?.parse().ok()?;
    Some((socket, terminal))
}

/// Copies `from` to `shown` (wrapped in `colour`, if any) and to
/// `stream`, until `from` ends.
fn tee(
    mut from: impl Read,
    shown: &Mutex<dyn Write + Send>,
    colour: Option<(&'static [u8], &'static [u8])>,
    mut stream: Option<crate::transport::Stream>,
) {
    let _ = imux_kernel::read::each_chunk(&mut from, 16 * 1024, |chunk| {
        {
            let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((on, _)) = colour {
                let _ = shown.write_all(on);
            }
            let _ = shown.write_all(chunk);
            if let Some((_, off)) = colour {
                let _ = shown.write_all(off);
            }
            let _ = shown.flush();
        }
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
    let mut copies = Vec::new();
    if split {
        let stream = |name: &str| {
            here.as_ref().and_then(|(socket, terminal)| {
                client::terminal_stream(socket, *terminal, name, true).ok()
            })
        };
        let out: Arc<Mutex<dyn Write + Send>> = Arc::new(Mutex::new(io::stdout()));
        let err: Arc<Mutex<dyn Write + Send>> = Arc::new(Mutex::new(io::stderr()));
        if let Some(from) = child.stdout.take() {
            let to = stream("stdout");
            copies.push(std::thread::spawn(move || tee(from, &*out, None, to)));
        }
        if let Some(from) = child.stderr.take() {
            let to = stream("stderr");
            copies.push(std::thread::spawn(move || {
                tee(from, &*err, Some((b"\x1b[31m", b"\x1b[0m")), to);
            }));
        }
    }
    let status = child.wait();
    for copy in copies {
        let _ = copy.join();
    }
    let Ok(status) = status else {
        return ExitCode::FAILURE;
    };
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        die_of(signal);
    }
    ExitCode::from(code_of(status))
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
