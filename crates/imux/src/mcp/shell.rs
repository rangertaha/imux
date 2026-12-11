//! `run_shell_command`: a shell command run in a pane as a person would
//! run it (typed, Return pressed), waited for until its shell says it
//! ended (OSC 133;D, as imux's shell integration hooks it), and answered
//! with its exit code, how long it took and its output: what an agent
//! needs of a command in one call, rather than typing, waiting and
//! reading in three. A shell not hooked is waited for until its output
//! settles, its exit code unknown, and said so.
//!
//! A hooked shell's output is the rows between its marks: from where the
//! shell said the command started (133;C) to where it said it ended
//! (133;D), as the pane counts its rows (`pane.read`'s `rows`), so
//! nothing the screen showed before is taken for it, and the rows that
//! scrolled out of the scrollback meanwhile are counted, said so. A shell
//! not hooked: what the pane shows after the command's line that it did
//! not show before, the prompt's line drawn after it left out.
//!
//! One command at a time in a pane: the pane is claimed (a lock on a file
//! beside the session's socket, the claim of any `imux mcp` of the
//! person's, let go if it dies) for as long as its command is waited on.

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
/// Lines read back to find the command's output in.
const READ_BACK: usize = 5000;
/// The most characters of output given: its end kept, said so (the
/// answer's JSON is never cut instead).
const MOST_OUTPUT: usize = 50_000;

/// Pane `pane`'s row in `pane.list` (the focused one's, for none):
/// none when there is no such pane (it closed).
fn row_of(socket: &Path, pane: Option<u32>) -> Result<Option<Value>, String> {
    let panes = client::control(socket, Control::Panes)?;
    Ok(panes.as_array().and_then(|panes| {
        panes
            .iter()
            .find(|row| match pane {
                Some(pane) => row["pane"] == pane,
                None => row["focused"] == true,
            })
            .cloned()
    }))
}

/// A terminal pane's number and its status (`pane.list`'s): the one
/// named, else the focused one.
fn pane_of(socket: &Path, pane: Option<u32>) -> Result<(u32, Value), String> {
    let row = row_of(socket, pane)?.ok_or_else(|| match pane {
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

/// Pane `pane` of the session at `socket` claimed for one command: held
/// until dropped (or the process ends).
struct Claim(std::fs::File);

/// Claims pane `pane`, or says who has it.
fn claim(socket: &Path, pane: u32) -> Result<Claim, String> {
    let mut name = socket.as_os_str().to_owned();
    name.push(format!(".mcp-pane-{pane}"));
    let path = std::path::PathBuf::from(name);
    let file = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::Append)
        .map_err(|err| format!("pane {pane} could not be claimed: {err}"))?;
    match file.try_lock() {
        Ok(()) => Ok(Claim(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "pane {pane} runs another agent's command: wait for it, or ask for new_pane"
        )),
        Err(std::fs::TryLockError::Error(err)) => {
            Err(format!("pane {pane} could not be claimed: {err}"))
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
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
    let (pane, _) = pane_of(&socket, pane)?;
    let _claim = claim(&socket, pane)?;
    // Looked at once claimed: no other agent's command starts after.
    let (pane, status) = pane_of(&socket, Some(pane))?;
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
    let waited = match wait(&socket, pane, (before_ended, marks), hooked, timeout) {
        // The client cancelled: the command it asked for interrupted.
        Err(why) if why == super::CANCELLED => {
            let interrupt =
                crate::host::control_of("pane.keys", &json!({ "pane": pane, "keys": ["Ctrl+c"] }))?;
            let _ = client::control(&socket, interrupt);
            return Err(why);
        }
        waited => waited?,
    };
    let mut answer = json!({ "pane": pane, "command": command, "done": waited.done });
    let mut notes = Vec::new();
    // Between the marks when they make a span; else what the pane added.
    let marked = if waited.done && waited.hooked && !waited.closed {
        between_marks(&socket, pane, &waited.shell).transpose()
    } else {
        None
    };
    let output = if waited.closed {
        Err("it closed".to_owned())
    } else {
        marked.unwrap_or_else(|| {
            read(&socket, pane, READ_BACK)
                .map(|after| (output_of(&before, &after, &command, waited.done), 0))
        })
    };
    match output {
        Ok((output, lost)) => {
            if lost > 0 {
                notes.push(format!(
                    "its first {lost} lines scrolled out of the pane's scrollback: they are lost (send the output to a file to keep it whole)"
                ));
            }
            answer["output"] = json!(cut_output(&super::shape::lines(&output, most)));
        }
        // The command closed its pane (exit, exec): nothing to read.
        Err(_) if waited.closed => {
            answer["output"] = json!("");
            notes.push(format!(
                "pane {pane} closed: the command ended its shell (exit, or exec of a program that ended); its output went with it"
            ));
        }
        Err(why) => {
            answer["output"] = json!("");
            notes.push(format!("its pane could not be read after it: {why}"));
        }
    }
    if waited.done && waited.hooked {
        answer["exit_code"] = waited.shell["last_exit"].clone();
        answer["duration_ms"] = waited.shell["last_ms"].clone();
    } else {
        answer["duration_ms"] = json!(u64::try_from(since.elapsed().as_millis()).unwrap_or(0));
    }
    if !waited.done {
        notes.push(format!(
            "still running after {}ms: wait_for pane {pane}, read_pane, or press_keys Ctrl+c",
            timeout.as_millis()
        ));
    } else if !waited.hooked && !waited.closed {
        notes.push(
            "the pane's shell does not say how its commands end (OSC 133): waited until it ran nothing and its output settled; its exit code is unknown (append `; echo exit=$?` to see it)".to_owned()
        );
    }
    if !notes.is_empty() {
        answer["note"] = json!(notes.join("; "));
    }
    Ok(answer.to_string())
}

/// The output a hooked shell's command wrote: the rows between its marks
/// (`shell.output_rows`, as its end was seen), once the next prompt is
/// drawn; and how many of them are no longer kept. None when the marks
/// make no span (one missing, its end before its start: the screen was
/// cleared or scrolled oddly between them): what the pane added is read
/// instead.
fn between_marks(socket: &Path, pane: u32, shell: &Value) -> Result<Option<(String, u64)>, String> {
    let rows = &shell["output_rows"];
    if !spans(rows) {
        return Ok(None);
    }
    let asked = crate::host::control_of("pane.read", &json!({ "pane": pane, "rows": rows }))?;
    let answer = client::control(socket, asked)?;
    Ok(Some((
        answer["text"].as_str().unwrap_or("").trim_end().to_owned(),
        answer["lost"].as_u64().unwrap_or(0),
    )))
}

/// Whether `rows` (`shell.output_rows`) make a span: both said, the end
/// not before the start.
fn spans(rows: &Value) -> bool {
    matches!((rows[0].as_u64(), rows[1].as_u64()), (Some(from), Some(to)) if from <= to)
}

/// `output` cut to [`MOST_OUTPUT`] characters, its end kept, said so.
fn cut_output(output: &str) -> String {
    let count = output.chars().count();
    if count <= MOST_OUTPUT {
        return output.to_owned();
    }
    let kept: String = output.chars().skip(count - MOST_OUTPUT).collect();
    format!(
        "[{} earlier characters cut: send the output to a file and read what you need]\n{kept}",
        count - MOST_OUTPUT
    )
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
        if super::cancelled() {
            return Err(super::CANCELLED.to_owned());
        }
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
    /// Whether its pane closed meanwhile (`exit`): done, nothing to read.
    closed: bool,
    /// What its shell said as it ended (`status.shell`): its exit code
    /// and time, read in the same look as its end.
    shell: Value,
}

/// Waits for the command typed into pane `pane` to end: until its shell
/// says one more ended than `before.0`; a shell writing no mark since
/// `before.1` (not hooked), until its screen stays the same for
/// [`QUIET`]. A shell `hooked` as the command started is waited on for
/// its signed end alone: a mark a program prints (`read`'s prompt, a
/// file shown) never makes it be waited on as one not hooked. Its pane
/// closing (`exit`) ends the wait, done.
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
        let Some(row) = row_of(socket, Some(pane))? else {
            return Ok(Waited {
                done: true,
                hooked: false,
                closed: true,
                shell: Value::Null,
            });
        };
        let status = &row["status"];
        let shell = status["shell"].clone();
        // Hooked as it started, or says so now (a shell not hooked that
        // writes marks of its own).
        let marked =
            hooked || shell["hooked"] == true || shell["marks"].as_u64().unwrap_or(0) > marks;
        if shell["ended"].as_u64().unwrap_or(0) > before {
            return Ok(Waited {
                done: true,
                hooked: true,
                closed: false,
                shell,
            });
        }
        if !marked {
            let text = read(socket, pane, 0)?;
            // A program of the shell's still running is never done,
            // however quiet (`sleep`).
            if text != last || !status["running"].is_null() {
                last = text;
                same = Instant::now();
            } else if same.elapsed() >= QUIET {
                return Ok(Waited {
                    done: true,
                    hooked: false,
                    closed: false,
                    shell,
                });
            }
        }
        if super::cancelled() {
            return Err(super::CANCELLED.to_owned());
        }
        if since.elapsed() >= timeout {
            return Ok(Waited {
                done: false,
                hooked: marked,
                closed: false,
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
/// drawn after it when it `ended` ([`prompt_lines`]).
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
    if ended {
        output = &output[..output.len() - prompt_lines(&before, output)];
    }
    output.join("\n")
}

/// How many of the last lines of `output` are the prompt drawn after
/// it: the most that also end `before` (the prompt the command was typed
/// at: none for an empty one, two for one of two lines). More than one
/// only where the lines above the prompt's last sat above it each time:
/// above an earlier command's line in `before`, when it shows one; else
/// output the same as the last command's would be taken for a prompt.
fn prompt_lines(before: &[&str], output: &[&str]) -> usize {
    let most = output.len().min(before.len());
    let same = (1..=most)
        .take_while(|&k| output[output.len() - k] == before[before.len() - k])
        .last()
        .unwrap_or(0);
    let Some((&last, earlier)) = before.split_last() else {
        return same;
    };
    if same <= 1 || last.is_empty() {
        return same;
    }
    // Earlier command lines: those led by the prompt's last line.
    let lines: Vec<usize> = (0..earlier.len())
        .filter(|&at| earlier[at].starts_with(last))
        .collect();
    if lines.is_empty() {
        return same;
    }
    (2..=same)
        .rev()
        .find(|&k| {
            let upper = &before[before.len() - k..before.len() - 1];
            lines
                .iter()
                .any(|&at| at >= k - 1 && earlier[at - (k - 1)..at] == *upper)
        })
        .unwrap_or(1)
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
        // The same output again is output, never taken for the prompt.
        let before = "$ printf 'one\\ntwo\\n'\none\ntwo\n$";
        let after = format!("{before} printf 'one\\ntwo\\n'\none\ntwo\n$");
        assert_eq!(
            output_of(before, &after, "printf 'one\\ntwo\\n'", true),
            "one\ntwo"
        );
        // A command wrapped onto a second line.
        let before = "x\n$";
        let after = "x\n$ echo aaaaaaaa\nbbbb\naaaaaaaabbbb\n$";
        assert_eq!(
            output_of(before, after, "echo aaaaaaaabbbb", true),
            "aaaaaaaabbbb"
        );
    }

    #[test]
    fn the_prompt_left_out_is_as_many_lines_as_it_is() {
        // An empty prompt: no line of it, all the output kept.
        let before = "x\n";
        let after = "x\necho one; echo two\none\ntwo\n";
        assert_eq!(
            output_of(before, after, "echo one; echo two", true),
            "one\ntwo"
        );
        assert_eq!(
            output_of("x\n", "x\nseq 3\n1\n2\n3\n", "seq 3", true),
            "1\n2\n3"
        );
        // A prompt of two lines: both left out, in a new pane and later.
        let before = "ctx-line\n$";
        let after = "ctx-line\n$ echo one\none\nctx-line\n$";
        assert_eq!(output_of(before, after, "echo one", true), "one");
        let before = "ctx-line\n$ ls\nold\nctx-line\n$";
        let after = format!("{before} echo one\none\nctx-line\n$");
        assert_eq!(output_of(before, &after, "echo one", true), "one");
        let after = format!("{before} true\nctx-line\n$");
        assert_eq!(output_of(before, &after, "true", true), "");
    }

    #[test]
    fn marks_out_of_order_are_no_span() {
        assert!(spans(&json!([3, 5])));
        assert!(spans(&json!([4, 4, 2])));
        assert!(!spans(&json!([4, null])));
        assert!(!spans(&json!([9, 2])));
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
