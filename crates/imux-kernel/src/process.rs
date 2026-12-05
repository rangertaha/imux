//! A child program and everything it starts, stopped together: it runs
//! in a process group of its own (on Unix), stopped whole by a signal to
//! the group, the error of a stop that failed given, not dropped.
#![allow(clippy::disallowed_methods, reason = "the one door to process groups")]

use std::process::{Child, Command};

/// Makes `command` start its program in a process group of its own.
pub fn own_group(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(not(unix))]
    let _ = command;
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
