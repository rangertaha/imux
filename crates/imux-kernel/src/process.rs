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
use std::sync::OnceLock;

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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt as _;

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
