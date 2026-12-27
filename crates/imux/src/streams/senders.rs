//! Who writes a pane's lines: each process connected to a table's
//! `feed` stream (`imux stream --send -p N feed`), known by its socket's
//! peer, and what is found of it: the script it is run by (the first of
//! its parents that is not imux, and the file that one runs), and the
//! pane it runs in (`IMUX_TERMINAL` in its environment). A table's menu
//! lists them (its Input tab); the pane is focused, the script edited,
//! from there.

use std::path::{Path, PathBuf};

/// How far up its parents a writer is followed for its script.
const MOST_PARENTS: usize = 8;

/// A process writing a pane's lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sender {
    /// The writer's own process (an `imux stream`).
    pub(crate) pid: u32,
    /// Its name: its script's file name, or its program's.
    pub(crate) name: String,
    /// The process found running it, when other than the writer.
    pub(crate) by: Option<u32>,
    /// The script that process runs, when it runs a file.
    pub(crate) script: Option<PathBuf>,
    /// The terminal it runs in, when it runs in one of the session's.
    pub(crate) terminal: Option<u64>,
}

impl Sender {
    /// What is found of process `pid`, by `/proc` where there is one;
    /// its number alone elsewhere.
    pub(crate) fn of(pid: u32) -> Self {
        let terminal = environ_of(pid, "IMUX_TERMINAL").and_then(|id| id.parse().ok());
        let mut found = Self {
            pid,
            name: format!("process {pid}"),
            by: None,
            script: None,
            terminal,
        };
        let mut at = pid;
        for _ in 0..MOST_PARENTS {
            let Some(args) = args_of(at) else {
                break;
            };
            let program = args.first().map(|arg| file_name(Path::new(arg)));
            if program.as_deref() != Some("imux") {
                found.by = Some(at);
                found.script = cwd_of(at).and_then(|cwd| script_in(&args, &cwd));
                found.name = found
                    .script
                    .as_deref()
                    .map(file_name)
                    .or(program)
                    .unwrap_or_else(|| format!("process {at}"));
                break;
            }
            match parent_of(at) {
                Some(parent) if parent > 1 => at = parent,
                _ => break,
            }
        }
        found
    }
}

/// `path`'s last part.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The file a command line runs: its first word after the program that
/// names a file (`python3 -u market.py quotes=110`: market.py), from
/// `cwd`; else none.
fn script_in(args: &[String], cwd: &Path) -> Option<PathBuf> {
    args.iter()
        .skip(1)
        .filter(|arg| !arg.starts_with('-') && !arg.contains('='))
        .map(|arg| cwd.join(arg))
        .find(|path| path.is_file())
}

/// Process `pid`'s command line.
fn args_of(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> = raw
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

/// Process `pid`'s directory.
fn cwd_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// Process `pid`'s parent: the field after its state in `/proc/PID/stat`
/// (after the last `)`, its program's name being anything).
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// Variable `name` in process `pid`'s environment.
pub(crate) fn environ_of(pid: u32, name: &str) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    raw.split(|byte| *byte == 0).find_map(|pair| {
        let pair = String::from_utf8_lossy(pair);
        pair.strip_prefix(name)?
            .strip_prefix('=')
            .map(ToOwned::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_s_script_is_its_first_word_naming_a_file() {
        let dir = std::env::temp_dir().join(format!("imux-senders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(()) = imux_kernel::dirs::private_dir(&dir) else {
            panic!("a dir made");
        };
        let Ok(_) = imux_kernel::dirs::private_file(
            &dir.join("market.py"),
            imux_kernel::dirs::Private::New,
        ) else {
            panic!("a file made");
        };
        let args: Vec<String> = ["python3", "-u", "quotes=110", "market.py", "more"]
            .map(ToOwned::to_owned)
            .to_vec();
        assert_eq!(script_in(&args, &dir), Some(dir.join("market.py")));
        assert_eq!(script_in(&args[..3], &dir), None, "no file named");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_process_is_found_by_its_number() {
        let found = Sender::of(std::process::id());
        assert_eq!(found.by, Some(std::process::id()), "not imux: itself");
        assert_ne!(found.name, "");
    }
}
