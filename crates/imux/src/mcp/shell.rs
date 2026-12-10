//! `run_shell_command`: a shell command run in a pane as a person would
//! run it (typed, Return pressed), waited for until its shell says it
//! ended (OSC 133;D, as imux's shell integration hooks it), and answered
//! with its exit code, how long it took and its output: what an agent
//! needs of a command in one call, rather than typing, waiting and
//! reading in three. A shell not hooked is waited for until its output
//! settles, its exit code unknown, and said so.
//!
//! Its output is what the pane shows after the command's line that it
//! did not show before: the pane is read before the command is typed and
//! after it ends, so a line of output that repeats the command's text is
//! never taken for it, and the prompt drawn after it is left out as the
//! prompt before it looked.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::client;
use crate::proto::Control;

/// How long a shell in a pane opened for the command is given to draw
/// its first prompt, and how long that prompt must stay the same.
const PROMPT_WAIT: Duration = Duration::from_secs(5);
const PROMPT_QUIET: Duration = Duration::from_millis(300);
/// How long the output of a shell not hooked must stay the same.
const QUIET: Duration = Duration::from_millis(800);
/// After a hooked shell says the command ended, how long its next prompt
/// is given to be drawn (it says so before drawing it), and how long the
/// screen must then stay the same.
const AFTER_WAIT: Duration = Duration::from_millis(1500);
const AFTER_QUIET: Duration = Duration::from_millis(150);
/// Lines read back to find the command's output in.
const READ_BACK: usize = 5000;
/// The most lines of a prompt (drawn before and after the command, left
/// out of its output).
const PROMPT_LINES: usize = 3;

/// A terminal pane's number and its status (`pane.list`'s): the one
/// named, else the focused one.
fn pane_of(socket: &Path, pane: Option<u32>) -> Result<(u32, Value), String> {
    let panes = client::control(socket, Control::Panes)?;
    let found = panes.as_array().and_then(|panes| {
        panes.iter().find(|row| match pane {
            Some(pane) => row["pane"] == pane,
            None => row["focused"] == true,
        })
    });
    let row = found.ok_or_else(|| match pane {
        Some(pane) => format!("no pane {pane}: list_panes lists them"),
        None => "no pane has the focus: name one".to_owned(),
    })?;
    let id = row["pane"]
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .ok_or("a pane without a number")?;
    if row["kind"] != "terminal" {
        return Err(format!("pane {id} is no terminal ({})", row["kind"]));
    }
    Ok((id, row["status"].clone()))
}

/// What pane `pane` shows, with `scrollback` lines before it.
fn read(socket: &Path, pane: u32, scrollback: usize) -> Result<String, String> {
    let answer = client::control(
        socket,
        Control::Read {
            pane: Some(pane),
            scrollback,
        },
    )?;
    Ok(answer["text"].as_str().unwrap_or("").to_owned())
}

/// The command line asked for, checked: one line of text, nothing a
/// terminal would take as a key (a carriage return would run what
/// precedes it as a command of its own; a tab completes; Escape and
/// control characters edit the line).
fn command_of(args: &Value) -> Result<String, String> {
    let command = imux_kernel::params::text(args, "command")?
        .ok_or("command: the shell command line to run")?;
    let command = command.trim().to_owned();
    if command.is_empty() || command.contains('\n') {
        return Err(
            "command: one line (join commands with && or ;, or write a script and run it)"
                .to_owned(),
        );
    }
    if command.chars().any(char::is_control) {
        return Err(
            "command: no control characters (tabs, carriage returns, escapes): the terminal would take them as keys"
                .to_owned(),
        );
    }
    Ok(command)
}

/// `run_shell_command {command, session?, pane?, new_pane?, cwd?,
/// timeout_ms?, max_lines?}`.
pub(super) fn run(dir: &Path, args: &Value) -> Result<String, String> {
    use imux_kernel::params;
    let command = command_of(args)?;
    let timeout = Duration::from_millis(params::count(args, "timeout_ms")?.unwrap_or(120_000))
        .min(super::LONGEST);
    let most = params::count(args, "max_lines")?.map_or(200, super::saturate);
    let socket = super::socket(dir, args)?;
    let pane = if params::flag(args, "new_pane")? {
        Some(open(&socket, args)?)
    } else {
        crate::host::pane_number(args.get("pane"))?
    };
    let (pane, status) = pane_of(&socket, pane)?;
    let shell = &status["shell"];
    if shell["running"] == true || !status["running"].is_null() {
        return Err(format!(
            "pane {pane} runs {} already: wait_for it, or ask for new_pane",
            status["running"].as_str().unwrap_or("a command")
        ));
    }
    let hooked = shell["hooked"] == true;
    let before_ended = shell["ended"].as_u64().unwrap_or(0);
    let marks = shell["marks"].as_u64().unwrap_or(0);
    // Whatever was left typed on its line cleared first (to its end, then
    // all before it), so the command is not run joined to it.
    let cleared = crate::host::control_of(
        "pane.keys",
        &json!({ "pane": pane, "keys": ["Ctrl+e", "Ctrl+u"] }),
    )?;
    client::control(&socket, cleared)?;
    let before = read(&socket, pane, READ_BACK)?;
    let typed = crate::host::control_of(
        "pane.type",
        &json!({ "pane": pane, "text": format!("{command}\n") }),
    )?;
    client::control(&socket, typed)?;
    let since = Instant::now();
    let waited = wait(&socket, pane, (before_ended, marks), hooked, timeout)?;
    let mut answer = json!({ "pane": pane, "command": command, "done": waited.done });
    let after = if waited.done && waited.hooked {
        settled(&socket, pane, AFTER_WAIT, AFTER_QUIET)
    } else {
        read(&socket, pane, READ_BACK)
    };
    match after {
        Ok(after) => {
            let output = output_of(&before, &after, &command, waited.done && waited.hooked);
            answer["output"] = json!(super::shape::lines(&output, most));
        }
        // The command closed its pane (exit, exec): nothing to read.
        Err(why) => {
            answer["output"] = json!("");
            answer["note"] = json!(format!("its pane could not be read after it: {why}"));
        }
    }
    if waited.done && waited.hooked {
        answer["exit_code"] = waited.shell["last_exit"].clone();
        answer["duration_ms"] = waited.shell["last_ms"].clone();
    } else {
        answer["duration_ms"] = json!(u64::try_from(since.elapsed().as_millis()).unwrap_or(0));
    }
    if !waited.hooked {
        answer["note"] = json!(
            "the pane's shell does not say how its commands end (OSC 133): waited for its output to settle, so a command silent for a while may still run; its exit code is unknown (append `; echo exit=$?` to see it)"
        );
    } else if !waited.done {
        answer["note"] = json!(format!(
            "still running after {}ms: wait_for pane {pane}, read_pane, or press_keys Ctrl+c",
            timeout.as_millis()
        ));
    }
    Ok(answer.to_string())
}

/// A terminal opened for the command (in `cwd`, when given), its shell
/// given a moment to draw its first prompt: its number.
fn open(socket: &Path, args: &Value) -> Result<u32, String> {
    let mut asked = json!({});
    if let Some(cwd) = args.get("cwd") {
        asked["cwd"] = cwd.clone();
    }
    let opened = client::control(socket, crate::host::control_of("pane.open", &asked)?)?;
    let pane = opened["pane"]
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .ok_or("the pane opened has no number")?;
    settled(socket, pane, PROMPT_WAIT, PROMPT_QUIET)?;
    Ok(pane)
}

/// What pane `pane` shows (its scrollback too) once something shows and
/// it has stayed the same for `quiet`, or `longest` has passed.
fn settled(socket: &Path, pane: u32, longest: Duration, quiet: Duration) -> Result<String, String> {
    let since = Instant::now();
    let mut last = read(socket, pane, READ_BACK)?;
    let mut same = Instant::now();
    while since.elapsed() < longest {
        std::thread::sleep(super::POLL);
        let text = read(socket, pane, READ_BACK)?;
        if text.trim().is_empty() || text != last {
            last = text;
            same = Instant::now();
        } else if same.elapsed() >= quiet {
            break;
        }
    }
    Ok(last)
}

/// How a wait ended.
struct Waited {
    /// Whether the command ended within the time given.
    done: bool,
    /// Whether its shell said so (hooked).
    hooked: bool,
    /// What its shell said as it ended (`status.shell`): its exit code
    /// and time, read in the same look as its end.
    shell: Value,
}

/// Waits for the command typed into pane `pane` to end: until its shell
/// says one more ended than `before.0`; a shell writing no mark since
/// `before.1` (not hooked), until its screen stays the same for
/// [`QUIET`].
fn wait(
    socket: &Path,
    pane: u32,
    (before, marks): (u64, u64),
    hooked: bool,
    timeout: Duration,
) -> Result<Waited, String> {
    let since = Instant::now();
    let mut last = String::new();
    let mut same = Instant::now();
    loop {
        let (_, status) = pane_of(socket, Some(pane))?;
        let shell = status["shell"].clone();
        let marked = hooked || shell["marks"].as_u64().unwrap_or(0) > marks;
        if shell["ended"].as_u64().unwrap_or(0) > before {
            return Ok(Waited {
                done: true,
                hooked: true,
                shell,
            });
        }
        if !marked {
            let text = read(socket, pane, 0)?;
            if text != last {
                last = text;
                same = Instant::now();
            } else if same.elapsed() >= QUIET {
                return Ok(Waited {
                    done: true,
                    hooked: false,
                    shell,
                });
            }
        }
        if since.elapsed() >= timeout {
            return Ok(Waited {
                done: false,
                hooked: marked,
                shell,
            });
        }
        std::thread::sleep(super::POLL);
    }
}

/// The lines of `text`, their ends trimmed, the blank ones under the
/// last left out.
fn lines_of(text: &str) -> Vec<&str> {
    text.trim_end().lines().map(str::trim_end).collect()
}

/// The output of `command` in what a pane showed `after` it, given what
/// it showed `before` it was typed: the lines after the command's own
/// (its prompt's line, and those it wrapped onto), without the prompt
/// drawn after it when it `ended` (as many lines as matched the prompt
/// before it, at most [`PROMPT_LINES`]; else its last line).
fn output_of(before: &str, after: &str, command: &str, ended: bool) -> String {
    let before = lines_of(before);
    let after = lines_of(after);
    let start = before.len().saturating_sub(1);
    // The pane as it was, but for the prompt's line: the command's line
    // starts where the prompt was.
    let kept = after.len() > start && after[..start] == before[..start];
    let from = if kept {
        // Its line, and those it wrapped onto, until the command shows.
        let mut joined = String::new();
        let mut end = start;
        for (at, line) in after.iter().enumerate().skip(start) {
            joined.push_str(line);
            end = at;
            if joined.contains(command) {
                break;
            }
        }
        if joined.contains(command) {
            end + 1
        } else {
            start + 1
        }
    } else {
        // Scrolled past what was read, or the screen cleared: the last
        // line showing the command, the nearest to the end.
        after
            .iter()
            .rposition(|line| line.contains(command))
            .map_or(0, |at| at + 1)
    };
    let mut output: &[&str] = after.get(from..).unwrap_or(&[]);
    if ended && !output.is_empty() {
        let prompt = &before[before.len().saturating_sub(PROMPT_LINES)..];
        let drawn = (1..=PROMPT_LINES.min(output.len()).min(prompt.len()))
            .rev()
            .find(|&count| output[output.len() - count..] == prompt[prompt.len() - count..])
            .unwrap_or(1);
        output = &output[..output.len() - drawn];
    }
    output.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_s_output_is_what_it_added_without_the_next_prompt() {
        let before = "$ ls\nold\n$ ";
        let after = "$ ls\nold\n$ make\nmake: *** [x] Error 1\nmake\n$ \n\n";
        // A line of output repeating the command is output, not its echo.
        assert_eq!(
            output_of(before, after, "make", true),
            "make: *** [x] Error 1\nmake"
        );
        // Still running: no prompt after it yet.
        assert_eq!(
            output_of("$ ", "$ make\nbuilding\n", "make", false),
            "building"
        );
        // A prompt of two lines, left out whole.
        let before = "~/p on main\n❯";
        let after = "~/p on main\n❯ echo a; echo b\na\nb\n~/p on main\n❯";
        assert_eq!(output_of(before, after, "echo a; echo b", true), "a\nb");
        // A command wrapped onto a second line.
        let before = "x\n$";
        let after = "x\n$ echo aaaaaaaa\nbbbb\naaaaaaaabbbb\n$";
        assert_eq!(
            output_of(before, after, "echo aaaaaaaabbbb", true),
            "aaaaaaaabbbb"
        );
    }

    #[test]
    fn one_line_without_keys_is_asked_for() {
        let said = |command: &str| command_of(&json!({ "command": command }));
        assert!(said("a\nb").is_err_and(|why| why.contains("one line")));
        assert!(said("true\rrm -rf x").is_err_and(|why| why.contains("control")));
        assert!(said("a\tb").is_err_and(|why| why.contains("control")));
        assert!(said("printf 'a\\nb'").is_ok(), "a backslash is text");
        assert!(command_of(&json!({})).is_err());
    }
}
