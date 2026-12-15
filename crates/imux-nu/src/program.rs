//! The imux program each command runs, and running it.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The imux program: `IMUX_BIN`, else `imux` beside this plugin (the one
/// installed with it), else `imux` on the PATH.
pub(crate) fn imux() -> PathBuf {
    if let Some(bin) = std::env::var_os("IMUX_BIN").filter(|bin| !bin.is_empty()) {
        return PathBuf::from(bin);
    }
    let name = if cfg!(windows) { "imux.exe" } else { "imux" };
    #[expect(
        clippy::disallowed_methods,
        reason = "asked once per command, only for the folder it was installed in"
    )]
    let beside = std::env::current_exe()
        .ok()
        .and_then(|me| Some(me.parent()?.join(name)))
        .filter(|beside| beside.is_file());
    beside.unwrap_or_else(|| PathBuf::from(name))
}

std::thread_local! {
    /// The folder nu is in for the command running on this thread (its
    /// `$env.PWD`): a plugin's own process stays where it was started,
    /// whatever `cd` did since.
    static FOLDER: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// `run` with imux started in `folder` (nu's current one), for every
/// program it starts on this thread.
pub(crate) fn in_folder<T>(folder: Option<PathBuf>, run: impl FnOnce() -> T) -> T {
    let was = FOLDER.with(|kept| kept.replace(folder));
    let done = run();
    FOLDER.with(|kept| kept.replace(was));
    done
}

/// imux, started in nu's current folder: the one way the plugin starts
/// it.
pub(crate) fn command() -> Command {
    let mut command = Command::new(imux());
    if let Some(folder) = FOLDER.with(|kept| kept.borrow().clone()) {
        command.current_dir(folder);
    }
    command
}

/// `args` given to imux, `input` on its stdin when some: what it printed,
/// or why it failed (what it said on stderr, else how it ended).
pub(crate) fn run(args: &[String], input: Option<&str>) -> Result<String, String> {
    let program = imux();
    let mut child = command()
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("{}: {err}", program.display()))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        // A program that ended before reading it says why on stderr.
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|err| format!("{}: {err}", program.display()))?;
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        return Ok(said);
    }
    let why = String::from_utf8_lossy(&out.stderr);
    let why = why.trim();
    Err(if why.is_empty() {
        format!(
            "imux {}: {}",
            args.first().map_or("", String::as_str),
            out.status
        )
    } else {
        why.strip_prefix("imux: ").unwrap_or(why).to_owned()
    })
}

/// [`run`], its output read as JSON.
pub(crate) fn json(args: &[String], input: Option<&str>) -> Result<serde_json::Value, String> {
    let said = run(args, input)?;
    let said = said.trim();
    if said.is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_str(said).map_err(|err| format!("imux's answer is no JSON ({err}): {said}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imux_is_found_by_its_name_when_nothing_else_names_it() {
        if std::env::var_os("IMUX_BIN").is_none() {
            let found = imux();
            let name = found.file_name().and_then(|name| name.to_str());
            assert_eq!(name, Some(if cfg!(windows) { "imux.exe" } else { "imux" }));
        }
    }
}
