//! `imux task-wrap`: what a terminal pane runs a program through when it
//! is to wait at a gate, or have its stdout and stderr apart.
//!
//! With `--gate` it waits until something is written to its terminal's
//! `gate` stream (so what reads its streams can connect first); with
//! `--split` its program's stdout and stderr are pipes, each shown in
//! the pane (stderr in red) and written to its terminal's `stdout` and
//! `stderr` streams. It ends as its program does, with its exit code.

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
    let mut buf = vec![0; 16 * 1024];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        {
            let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((on, _)) = colour {
                let _ = shown.write_all(on);
            }
            let _ = shown.write_all(&buf[..n]);
            if let Some((_, off)) = colour {
                let _ = shown.write_all(off);
            }
            let _ = shown.flush();
        }
        if let Some(out) = &mut stream
            && out.write_all(&buf[..n]).is_err()
        {
            stream = None;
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
    if gate && let Some((socket, terminal)) = &here {
        match client::terminal_stream(socket, *terminal, "gate", false) {
            // Waits for the first byte written to it, or its end.
            Ok(mut stream) => {
                let _ = stream.read(&mut [0; 64]);
            }
            Err(why) => eprintln!("imux task-wrap: the gate: {why}"),
        }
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
    match status.map(|status| status.code()) {
        Ok(Some(code)) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        // Ended by a signal.
        Ok(None) => ExitCode::from(130),
        Err(_) => ExitCode::FAILURE,
    }
}
