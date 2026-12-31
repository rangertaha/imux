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

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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

/// The panes this process holds claimed for its own commands: each
/// one's session (its claims' place) and number.
static CLAIMED: Mutex<Vec<(Claims, u32)>> = Mutex::new(Vec::new());

/// The panes claimed here, locked.
fn claimed() -> std::sync::MutexGuard<'static, Vec<(Claims, u32)>> {
    CLAIMED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What the claim files on a session's panes are named for: its
/// server's process, `.imux-PID.mcp-pane-` (the pane's number after),
/// so a rename of the session (its socket's name) never lifts a claim.
/// Named with a dot first, as no session's file is.
pub(crate) fn claims_prefix(server: u32) -> String {
    format!(".imux-{server}.mcp-pane-")
}

/// Where the claims on the panes of one session are: files in its
/// socket's folder, named for its server ([`claims_prefix`]), or for its
/// socket where the server does not say its process (an older build).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Claims {
    folder: PathBuf,
    prefix: String,
}

impl Claims {
    /// The claims of the session at `socket`, as its server says what it
    /// is: none when it cannot be asked (not running, or not answering),
    /// where nothing written reaches it either.
    fn of(socket: &Path) -> Option<Self> {
        let folder = socket.parent()?.to_owned();
        let prefix = match client::info(socket) {
            Ok(info) if info.pid != 0 => claims_prefix(info.pid),
            Ok(_) => format!("{}.mcp-pane-", socket.file_name()?.to_string_lossy()),
            Err(_) => return None,
        };
        Some(Self { folder, prefix })
    }

    /// The claims of the session at `socket`, which must answer.
    fn at(socket: &Path) -> Result<Self, String> {
        Self::of(socket).ok_or_else(|| "the session did not say what it is".to_owned())
    }

    /// The file pane `pane` is claimed by: locked by its claimer, which
    /// writes its process id in it.
    fn path(&self, pane: u32) -> PathBuf {
        self.folder.join(format!("{}{pane}", self.prefix))
    }

    /// Whether pane `pane` is claimed by this process.
    fn ours(&self, pane: u32) -> bool {
        claimed().iter().any(|(at, id)| at == self && *id == pane)
    }
}

/// Who holds the claim file at `path`, as said in a refusal.
fn owner(path: &Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .map_or_else(
            || "another agent's `imux mcp`".to_owned(),
            |pid| format!("another agent's `imux mcp` (process {pid})"),
        )
}

/// Whether `file` is still the one at `path`: a claim let go removes its
/// file, so one locked after that is no claim.
#[cfg(unix)]
fn still_there(file: &std::fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (file.metadata(), std::fs::metadata(path)) {
        (Ok(held), Ok(named)) => held.dev() == named.dev() && held.ino() == named.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn still_there(_: &std::fs::File, path: &Path) -> bool {
    path.exists()
}

/// Pane `pane` of a session claimed for one command: held until dropped
/// (or the process ends), its file removed as it is let go.
struct Claim {
    file: std::fs::File,
    path: PathBuf,
    claims: Claims,
    pane: u32,
}

/// Claims pane `pane` of the session whose claims are `claims`, or says
/// who has it: this agent (its own command still waited on), or another
/// `imux mcp`.
fn claim(claims: &Claims, pane: u32) -> Result<Claim, String> {
    // Held while claiming: two calls of this agent's never both take it.
    let mut ours = claimed();
    if ours.iter().any(|(at, id)| at == claims && *id == pane) {
        return Err(format!(
            "pane {pane} still runs this agent's command (or its shell still reads its line): wait for it, or ask for new_pane"
        ));
    }
    let path = claims.path(pane);
    let failed = |err: &dyn std::fmt::Display| format!("pane {pane} could not be claimed: {err}");
    // A file locked just as its claimer let it go and removed it is no
    // claim: taken again, from the file there now.
    for _ in 0..8 {
        let mut file = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::Append)
            .map_err(|err| failed(&err))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!(
                    "pane {pane} runs a command of {}: wait for it, or ask for new_pane",
                    owner(&path)
                ));
            }
            Err(std::fs::TryLockError::Error(err)) => return Err(failed(&err)),
        }
        if !still_there(&file, &path) {
            continue;
        }
        let _ = file.set_len(0);
        let _ = writeln!(file, "{}", std::process::id());
        ours.push((claims.clone(), pane));
        return Ok(Claim {
            file,
            path,
            claims: claims.clone(),
            pane,
        });
    }
    Err(failed(&"its claim file keeps changing"))
}

impl Drop for Claim {
    fn drop(&mut self) {
        claimed().retain(|(at, id)| !(*at == self.claims && *id == self.pane));
        // Removed while still locked: whoever opened it meanwhile finds
        // it gone once it has the lock, and claims anew.
        let _ = std::fs::remove_file(&self.path);
        let _ = self.file.unlock();
    }
}

/// Refused when pane `pane` (of the session whose claims are `claims`)
/// is claimed by another agent's `imux mcp` for its command: typing into
/// it would be taken for that command's, or end it. This agent's own
/// claim lets it type (an answer the command asks for).
fn unclaimed(claims: &Claims, pane: u32) -> Result<(), String> {
    if claims.ours(pane) {
        return Ok(());
    }
    let path = claims.path(pane);
    let Ok(file) = std::fs::File::open(&path) else {
        return Ok(());
    };
    match file.try_lock_shared() {
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "pane {pane} is claimed by {} for a command run_shell_command waits on: wait for it to end, or use another pane",
            owner(&path)
        )),
        _ => Ok(()),
    }
}

/// A terminal pane's commands (`pane.run`, `pane send`) that type into
/// it, paste, or forget what it showed.
const PANE_WRITES: [&str; 5] = ["send", "key", "paste", "buffers", "clear"];

/// Whether pane command `line` (`send echo hi`) writes to its pane.
fn pane_line_writes(line: &str) -> bool {
    let word = line.split_whitespace().next().unwrap_or_default();
    PANE_WRITES.contains(&word)
}

/// Whether `part`, one command of a line, is more than one word. The
/// session reads a part of one word as a pane's own command first
/// (`define zz …`), or a quitting word (`q`, `qa`): what it runs is
/// known only there, never by reading the part here.
fn several_words(part: &str) -> bool {
    part.split_whitespace().nth(1).is_some()
}

/// Whether i3tui's `command` only moves the focus, arranges the layout or
/// scrolls: never types into a pane, closes one, or ends the session.
fn harmless(command: &i3tui_tiles::Command) -> bool {
    use i3tui_tiles::{Command, ErrorsArg};
    match command {
        Command::Focus(_)
        | Command::Move(_)
        | Command::MoveToWorkspace(_)
        | Command::Workspace(_)
        | Command::Split(_)
        | Command::Layout(_)
        | Command::Resize(..)
        | Command::ResizeEven
        | Command::FloatingToggle
        | Command::FullscreenToggle
        | Command::Scroll(..)
        | Command::Tab(_)
        | Command::Explode(_)
        | Command::Numbers(_)
        | Command::Matches(_)
        | Command::Rank { .. }
        | Command::Errors(ErrorsArg::Next | ErrorsArg::Previous) => true,
        Command::Chain(commands) => commands.iter().all(harmless),
        _ => false,
    }
}

/// Whether every command of command line `line` is [`harmless`], read
/// as the session reads it (cut where it cuts it, each part of more than
/// one word, so no pane's own command or host's one-word command is
/// taken for i3tui's). Anything else (`pane send`, `kill`, `exit`, `qa`,
/// `host …`, a name defined, a line not read here) may write to any
/// pane or end the session.
fn harmless_line(line: &str) -> bool {
    let parts = i3tui_tiles::command::parts(line);
    !parts.is_empty()
        && parts.iter().all(|part| {
            several_words(part)
                && part
                    .parse::<i3tui_tiles::Command>()
                    .is_ok_and(|c| harmless(&c))
        })
}

/// The panes something asked of the session writes to or closes.
#[derive(Debug, Default, PartialEq, Eq)]
struct Writes {
    /// Each pane, none for the focused one.
    panes: Vec<Option<u32>>,
    /// Any pane, or the session itself: a command line not known to be
    /// harmless, an action triggered.
    any: bool,
}

/// Methods not read here (a service's, or the host's that come to no
/// request of their own) known to write to no pane and end nothing: an
/// agent opened in a pane of its own, agents read; the bar's text, a key
/// bound or a command added (run only when the person runs them).
const WRITES_NOTHING: [&str; 7] = [
    "agent.spawn",
    "agent.list",
    "agent.read",
    "agent.result",
    "bar.set",
    "keys.bind",
    "command.register",
];

/// What `control` writes to or closes, added to `writes`: nothing for
/// what only reads or moves the focus. One list for every tool: a call by
/// method name, a command line, a tool's own.
fn written(control: &Control, writes: &mut Writes) {
    match control {
        Control::Type { pane, .. } | Control::Keys { pane, .. } | Control::Replay { pane, .. } => {
            writes.panes.push(*pane);
        }
        Control::Close { pane } | Control::Resize { pane, .. } => {
            writes.panes.push(Some(*pane));
        }
        Control::Pane { pane, line } if pane_line_writes(line) => writes.panes.push(*pane),
        // One word: a pane's own command (`define`), a quitting word.
        Control::Pane { line, .. } if !several_words(line) => writes.any = true,
        Control::Call { method, params } => match crate::host::control_of(method, params) {
            Ok(control) => written(&control, writes),
            // A service's method (`agent.answer` types into its agent's
            // pane, `agent.remove` closes it), or one not read here: what
            // it does is the service's, so any pane, unless it only reads
            // (a viewer's) or is known to write to none.
            Err(_) => {
                if !(control.reads_only() || WRITES_NOTHING.contains(&method.as_str())) {
                    writes.any = true;
                }
            }
        },
        Control::Command(line) if !harmless_line(line) => writes.any = true,
        // An action's steps run any command, type into any pane. A rename
        // moves the socket every claimer's command is waited on through;
        // a service started or stopped opens or closes its panes, a
        // reload restarts the scripts, which type into any.
        Control::Trigger { .. }
        | Control::Rename(_)
        | Control::Run { .. }
        | Control::Reload
        | Control::ReloadConfig => {
            writes.any = true;
        }
        _ => {}
    }
}

/// Refused when any pane of the session at `socket` is claimed by
/// another agent's `imux mcp` for its command: for what may write to any
/// pane or end the session (a command line not known to be harmless, an
/// action, `kill_session`).
pub(super) fn no_claim(socket: &Path) -> Result<(), String> {
    Claims::of(socket).map_or(Ok(()), |claims| none_claimed(&claims))
}

/// Refused when any pane is claimed in `claims` by another agent's.
fn none_claimed(claims: &Claims) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(&claims.folder) else {
        return Ok(());
    };
    let mut panes: Vec<u32> = entries
        .filter_map(|entry| {
            let name = entry.ok()?.file_name();
            name.to_str()?.strip_prefix(&claims.prefix)?.parse().ok()
        })
        .collect();
    panes.sort_unstable();
    for pane in panes {
        if claims.ours(pane) {
            continue;
        }
        let path = claims.path(pane);
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        if let Err(std::fs::TryLockError::WouldBlock) = file.try_lock_shared() {
            return Err(format!(
                "pane {pane} is claimed by {} for a command run_shell_command waits on, and this may write to any pane, end the session or rename it: wait for it to end (focus, move, split, layout, resize, scroll and workspace commands, and what only reads, are let be)",
                owner(&path)
            ));
        }
    }
    Ok(())
}

/// Refused when `control` writes to (types, presses, pastes, runs a
/// pane's writing command) or closes a pane another agent's `imux mcp`
/// claimed for its command ([`unclaimed`]): by every tool, by any name
/// (`type_text`, `call_method` `pane.type`, `run_command` `pane send`).
/// What may write to any pane, end the session or rename it (a command
/// line not known to be harmless, whatever the focus or a name defined
/// makes of it; an action; a service's method) is refused while any
/// pane is claimed ([`none_claimed`]). A session that cannot be asked
/// what it is takes nothing written either.
///
/// A write to the focused pane (none named) is pinned to the pane checked:
/// `control` names it after, so the focus moving between the check and
/// the write (the person, another agent) never sends it into a pane
/// another agent claimed.
pub(super) fn may_write(socket: &Path, control: &mut Control) -> Result<(), String> {
    let mut writes = Writes::default();
    written(control, &mut writes);
    if !writes.any && writes.panes.is_empty() {
        return Ok(());
    }
    let Some(claims) = Claims::of(socket) else {
        return Ok(());
    };
    // The focused pane, for none named: read once.
    let mut focused = None;
    if writes.panes.contains(&None) {
        focused = match row_of(socket, None)?.and_then(|row| row["pane"].as_u64()) {
            Some(pane) => Some(u32::try_from(pane).map_err(|_| "a pane without a number")?),
            None => None,
        };
    }
    let panes: Vec<u32> = writes
        .panes
        .iter()
        .filter_map(|pane| pane.or(focused))
        .collect();
    writes_allowed(&claims, writes.any, &panes)?;
    if let Some(focused) = focused {
        pin(control, focused);
    }
    Ok(())
}

/// `control`'s write to the focused pane, none named, made one to pane
/// `pane`.
fn pin(control: &mut Control, to: u32) {
    match control {
        Control::Type { pane, .. }
        | Control::Keys { pane, .. }
        | Control::Replay { pane, .. }
        | Control::Pane { pane, .. } => {
            pane.get_or_insert(to);
        }
        Control::Call { method, params } => {
            let reads_a_pane = crate::host::control_of(method, params).is_ok_and(|read| {
                matches!(
                    read,
                    Control::Type { pane: None, .. }
                        | Control::Keys { pane: None, .. }
                        | Control::Replay { pane: None, .. }
                        | Control::Pane { pane: None, .. }
                )
            });
            if reads_a_pane && let Some(params) = params.as_object_mut() {
                params.insert("pane".to_owned(), to.into());
            }
        }
        _ => {}
    }
}

/// Refused when `any` pane is written to while one is claimed by another
/// agent's, or one of `panes` is.
fn writes_allowed(claims: &Claims, any: bool, panes: &[u32]) -> Result<(), String> {
    if any {
        none_claimed(claims)?;
    }
    for pane in panes {
        unclaimed(claims, *pane)?;
    }
    Ok(())
}

/// The pane `run_shell_command` runs in: one opened for it (closed again
/// on every way out before its command is typed, an error or a cancel:
/// never one left for each try), or the one named.
fn pane_for(socket: &Path, args: &Value) -> Result<(Option<Opened>, Option<u32>), String> {
    if imux_kernel::params::flag(args, "new_pane")? {
        let made = open(socket, args)?;
        let pane = made.pane;
        return Ok((Some(made), Some(pane)));
    }
    // Never run in another folder than the one asked for.
    if imux_kernel::params::text(args, "cwd")?.is_some_and(|cwd| !cwd.is_empty()) {
        return Err(
            "\"cwd\" is where a new pane starts: ask for new_pane, or cd in the command".to_owned(),
        );
    }
    Ok((None, crate::host::pane_number(args.get("pane"))?))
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
    let (opened, pane) = pane_for(&socket, args)?;
    let (pane, _) = pane_of(&socket, pane)?;
    let held = claim(&Claims::at(&socket)?, pane)?;
    let at = super::At::of(&socket);
    // Looked at once claimed: no other agent's command starts after.
    let (pane, status) = pane_of(&socket, Some(pane))?;
    let shell = &status["shell"];
    if shell["running"] == true || !status["running"].is_null() {
        return Err(format!(
            "pane {pane} runs {} already: wait_for it, or ask for new_pane",
            status["running"].as_str().unwrap_or("a command")
        ));
    }
    // Hooked as it starts: its marks signed by imux's hooks. A shell not
    // given them is taken at its word only for a command it says started
    // after this one was typed ([`said_ended`]): a mark a file held, shown
    // before (`cat`), says nothing of this command.
    let hooked = shell["hooked"] == true && shell["signed"] == true;
    let before_ended = shell["ended"].as_u64().unwrap_or(0);
    let said_before = Before::of(shell);
    // Whatever was left typed on its line cleared first (to its end, then
    // all before it), so the command is not run joined to it.
    press(&socket, pane, &["Ctrl+e", "Ctrl+u"])?;
    let before = read(&socket, pane, READ_BACK)?;
    let typed = Typed {
        before: before.as_str(),
        command: command.as_str(),
        done: false,
        alternate: shell["alternate"] == true,
    };
    let line = crate::host::control_of(
        "pane.type",
        &json!({ "pane": pane, "text": line_of(&command, status["bracketed_paste"] == true) }),
    )?;
    client::control(&socket, line)?;
    // Typed: the pane is the command's now, its output to read.
    if let Some(opened) = opened {
        opened.keep();
    }
    let since = Instant::now();
    let waited = wait(&at, pane, said_before, hooked, timeout, typed);
    // Renamed as it was waited for, it is read where it is.
    let socket = at.now();
    let waited = match waited {
        // The client cancelled: the command it asked for interrupted.
        Err(why) if why == super::CANCELLED => {
            let _ = press(&socket, pane, &["Ctrl+c"]);
            return Err(why);
        }
        waited => waited?,
    };
    let mut answer = json!({ "pane": pane, "command": command, "done": waited.done });
    let mut notes = Vec::new();
    let record = ended_record(&waited, before_ended, &mut notes);
    if record
        .as_ref()
        .is_some_and(|record| record["unsaid"] == true)
    {
        ended_unsaid(&socket, pane, &mut notes)?;
    }
    let typed = Typed {
        done: waited.done,
        ..typed
    };
    let output = if waited.closed {
        Err("it closed".to_owned())
    } else {
        output(&socket, pane, record.as_ref(), typed, &mut notes)
    };
    answer["output"] = json!(said_output(output, waited.closed, pane, most, &mut notes));
    if waited.done && waited.hooked {
        let record = record.unwrap_or(Value::Null);
        answer["exit_code"] = record["exit_code"].clone();
        answer["duration_ms"] = record["ms"].clone();
    } else {
        answer["duration_ms"] = json!(u64::try_from(since.elapsed().as_millis()).unwrap_or(0));
    }
    // A hooked shell that never said the command started is still
    // reading its line (a long one, typed into a slow editor): the pane
    // kept claimed until it starts, so the next command is not typed
    // into the line behind it.
    let unread = !waited.done
        && waited.hooked
        && waited.shell["started"].as_u64().unwrap_or(0) <= said_before.started;
    if unread {
        notes.push(format!(
            "its shell has not yet read the whole line after {}ms (it never said the command started): pane {pane} stays claimed until it starts or a new prompt is drawn; wait_for pane {pane}, read_pane, or press_keys Ctrl+c",
            timeout.as_millis()
        ));
        linger(at, pane, held, said_before.started, &shell["prompt_row"]);
    } else if !waited.done {
        notes.push(format!(
            "still running after {}ms: wait_for pane {pane}, read_pane, or press_keys Ctrl+c",
            timeout.as_millis()
        ));
    } else if hooked && !waited.hooked && !waited.closed {
        notes.push("its shell ran nothing: a line it could not read (a syntax error), or only a comment; it says no exit code".to_owned());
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

/// The output a command's answer gives of what was read after it
/// (`output`, and how many of its lines were lost), cut to its last
/// `most` lines; empty, noted, when its pane `closed` or could not be
/// read.
fn said_output(
    output: Result<(String, u64), String>,
    closed: bool,
    pane: u32,
    most: usize,
    notes: &mut Vec<String>,
) -> String {
    match output {
        Ok((output, lost)) => {
            if lost > 0 {
                notes.push(format!(
                    "its first {lost} lines scrolled out of the pane's scrollback: they are lost (send the output to a file to keep it whole)"
                ));
            }
            cut_output(&super::shape::lines(&output, most))
        }
        // The command closed its pane (exit, exec): nothing to read.
        Err(_) if closed => {
            notes.push(format!(
                "pane {pane} closed: the command ended its shell (exit, or exec of a program that ended); its output went with it"
            ));
            String::new()
        }
        Err(why) => {
            notes.push(format!("its pane could not be read after it: {why}"));
            String::new()
        }
    }
}

/// What typing `command` sends its pane: the line and Return; pasted
/// whole (bracketed) where the program reading it asked for that
/// (`bracketed`: zsh, bash from 5.1), so a long line is read as one
/// paste, never key by key by a line editor slower than its typing.
fn line_of(command: &str, bracketed: bool) -> String {
    if bracketed {
        format!("\x1b[200~{command}\x1b[201~\n")
    } else {
        format!("{command}\n")
    }
}

/// The longest a pane is kept claimed for a line its shell has not yet
/// read ([`linger`]).
const UNREAD_WAIT: Duration = Duration::from_secs(300);

/// Pane `pane`'s `claim` kept, on a thread of its own, until its shell
/// says a command started after `started` had, it draws a prompt other
/// than the one at `prompt_row` (the line given up: Ctrl+c), the pane
/// closes or the session stops answering, or [`UNREAD_WAIT`] passes:
/// until then another command (this agent's or another's) is refused it
/// as one running there is. With no thread to be had, let go at once.
fn linger(at: super::At, pane: u32, claim: Claim, started: u64, prompt_row: &Value) {
    let prompt_row = prompt_row.clone();
    let _ = std::thread::Builder::new()
        .name("imux-mcp-unread".to_owned())
        .spawn(move || {
            let _claim = claim;
            let since = Instant::now();
            while since.elapsed() < UNREAD_WAIT {
                std::thread::sleep(super::POLL);
                let Ok(Some(row)) = at.ask(|socket| row_of(socket, Some(pane))) else {
                    return;
                };
                if !still_unread(&row["status"]["shell"], started, &prompt_row) {
                    return;
                }
            }
        });
}

/// Whether a pane's shell (`shell`, its status) still reads the line
/// typed after `started` commands had started, at the prompt that began
/// at `prompt_row`: no command said started since, and that prompt still
/// the one shown.
fn still_unread(shell: &Value, started: u64, prompt_row: &Value) -> bool {
    shell["hooked"] == true
        && shell["started"].as_u64().unwrap_or(0) <= started
        && shell["prompt_row"] == *prompt_row
}

/// A command as it was typed: what its pane showed `before` (on the
/// `alternate` screen or not), the `command`, and whether it is `done`.
#[derive(Clone, Copy)]
struct Typed<'a> {
    before: &'a str,
    command: &'a str,
    done: bool,
    alternate: bool,
}

/// The output of a command `typed` into pane `pane`, its shell's
/// `record` of it when it said it ended: between its marks when they
/// make a span, else what the pane added. Ended on the alternate screen,
/// what it wrote there is in no row of the main screen's: what that
/// screen shows is, after what it wrote on the main one before; noted
/// when its first lines scrolled off it, which keeps none.
fn output(
    socket: &Path,
    pane: u32,
    record: Option<&Value>,
    typed: Typed<'_>,
    notes: &mut Vec<String>,
) -> Result<(String, u64), String> {
    let marked = match record {
        Some(record) => between_marks(socket, pane, &record["output_rows"])?,
        None => None,
    };
    let alternate = record.map_or(typed.alternate, |record| record["alternate"] == true);
    if alternate || marked.is_none() {
        let after = read(socket, pane, READ_BACK)?;
        if alternate && scrolled_off(typed, &after) {
            notes.push("the alternate screen it ran on keeps no scrollback, and its first lines are no longer on it (scrolled off its top, or cleared): they are lost (send the output to a file to keep it whole)".to_owned());
        }
        let shown = output_of(typed.before, &after, typed.command, typed.done);
        if record.is_some_and(|record| record["alternate"] == true) {
            notes.push("it ended on the alternate screen (a full-screen program left open): its output is what that screen shows".to_owned());
            return Ok(with_shown(marked.unwrap_or_default(), &shown));
        }
        if marked.is_none() {
            return Ok((shown, 0));
        }
    }
    Ok(marked.unwrap_or_default())
}

/// Whether a command `typed` on the alternate screen, which shows
/// `after` it, wrote past the screen's bottom: its own line is no longer
/// shown, scrolled off the top with its first lines. (One the alternate
/// screen was opened by shows no line of it: not known.)
fn scrolled_off(typed: Typed<'_>, after: &str) -> bool {
    let squashed = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
    typed.alternate && !squashed(after).contains(&squashed(typed.command))
}

/// The command waited on in pane `pane` ended with its shell never
/// saying so (`exec bash`, a prompt drawn first): noted, its exit code
/// unknown; the shell in its place given a moment to draw its prompt, so
/// the next command's output is not taken for it.
fn ended_unsaid(socket: &Path, pane: u32, notes: &mut Vec<String>) -> Result<(), String> {
    notes.push("its shell never said how it ended: the shell was replaced (exec), a new prompt came first, or (a shell imux did not hook) it went quiet with its shell idle; its exit code is unknown".to_owned());
    settled(socket, pane, PROMPT_WAIT, PROMPT_QUIET).map(|_| ())
}

/// Keys `keys` pressed in pane `pane`.
fn press(socket: &Path, pane: u32, keys: &[&str]) -> Result<(), String> {
    let asked = crate::host::control_of("pane.keys", &json!({ "pane": pane, "keys": keys }))?;
    client::control(socket, asked).map(|_| ())
}

/// The record of the command waited on (`before` had ended before it)
/// when its shell said it ended: its own, by its number, so another
/// ending right after it (typed ahead, typed by another) is never taken
/// for it; noted when it is no longer kept, or others ended after it.
fn ended_record(waited: &Waited, before: u64, notes: &mut Vec<String>) -> Option<Value> {
    if !(waited.done && waited.hooked && !waited.closed) {
        return None;
    }
    let record = own_record(&waited.shell, before);
    let after = waited.shell["ended"]
        .as_u64()
        .unwrap_or(0)
        .saturating_sub(before + 1);
    if record.is_none() {
        notes.push("another command ran in the pane right after it: its exit code is not known, and its output may hold the other's".to_owned());
    } else if after > 0 {
        notes.push(format!(
            "{after} more command(s) ended in the pane right after it (typed ahead): not in this answer"
        ));
    }
    record
}

/// The record of the command that ended after `before` had (`ended`
/// `before + 1` in `shell.recent`): none when the pane no longer keeps
/// it (more ended after it than it keeps).
fn own_record(shell: &Value, before: u64) -> Option<Value> {
    shell["recent"]
        .as_array()?
        .iter()
        .find(|record| record["ended"].as_u64() == Some(before + 1))
        .cloned()
}

/// The output a hooked shell's command wrote: the rows between its marks
/// (`rows`, its record's `output_rows`), once the next prompt is drawn;
/// and how many of them are no longer kept. None when the marks make no
/// span (one missing, its end before its start: the screen was cleared
/// or scrolled oddly between them): what the pane added is read instead.
fn between_marks(socket: &Path, pane: u32, rows: &Value) -> Result<Option<(String, u64)>, String> {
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

/// A command's output that ended on the alternate screen: what it wrote
/// on the main screen before (`main`, between its marks, and how many
/// of its rows are lost), then what the alternate screen `shown` shows of
/// it.
fn with_shown((main, lost): (String, u64), shown: &str) -> (String, u64) {
    let text = match (main.is_empty(), shown.is_empty()) {
        (true, _) => shown.to_owned(),
        (false, true) => main,
        (false, false) => format!("{main}\n{shown}"),
    };
    (text, lost)
}

/// Whether `rows` (`shell.output_rows`) make a span: both said, the end
/// not before the start.
fn spans(rows: &Value) -> bool {
    matches!((rows[0].as_u64(), rows[1].as_u64()), (Some(from), Some(to)) if from <= to)
}

/// `output` cut to [`MOST_OUTPUT`] characters as JSON writes them (a
/// quote in two), so the answer is never cut again: its end kept, from a
/// line's start (where one is), said so.
fn cut_output(output: &str) -> String {
    let size: usize = output.chars().map(super::shape::written).sum();
    if size <= MOST_OUTPUT {
        return output.to_owned();
    }
    // Room for the note too.
    let over = size - MOST_OUTPUT + 100;
    let (mut gone, mut at) = (0, output.len());
    for (index, c) in output.char_indices() {
        if gone >= over {
            at = index;
            break;
        }
        gone += super::shape::written(c);
    }
    // From the next line's start, when one is near.
    let kept = match output[at..].find('\n') {
        Some(end) if end < 4096 && at > 0 && !output[..at].ends_with('\n') => {
            &output[at + end + 1..]
        }
        _ => &output[at..],
    };
    let cut = output.chars().count() - kept.chars().count();
    format!(
        "[{cut} earlier characters cut: send the output to a file and read what you need]\n{kept}"
    )
}

/// A terminal opened for the command (in `cwd`, when given), its shell
/// given a moment to draw its first prompt: its number.
fn open(socket: &Path, args: &Value) -> Result<Opened, String> {
    let mut asked = json!({});
    if let Some(cwd) = args.get("cwd") {
        asked["cwd"] = cwd.clone();
    }
    let opened = client::control(socket, crate::host::control_of("pane.open", &asked)?)?;
    let pane = opened["pane"]
        .as_u64()
        .and_then(|id| u32::try_from(id).ok())
        .ok_or("the pane opened has no number")?;
    let opened = Opened {
        socket: socket.to_owned(),
        pane,
        kept: false,
    };
    // What its files print before their commands end is no prompt.
    let since = Instant::now();
    loop {
        let left = PROMPT_WAIT.saturating_sub(since.elapsed());
        settled(socket, pane, left, PROMPT_QUIET)?;
        let (_, status) = pane_of(socket, Some(pane))?;
        let idle = status["running"].is_null() && status["shell"]["running"] != true;
        if idle || since.elapsed() >= PROMPT_WAIT {
            return Ok(opened);
        }
        std::thread::sleep(super::POLL);
    }
}

/// A pane opened for a command: closed when dropped, unless kept.
struct Opened {
    socket: std::path::PathBuf,
    pane: u32,
    kept: bool,
}

impl Opened {
    /// Kept open: its command typed.
    fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        if !self.kept {
            let _ = client::control(&self.socket, Control::Close { pane: self.pane });
        }
    }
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

/// What a pane's shell had said before a command was typed into it: how
/// many commands it said ended, and started.
#[derive(Clone, Copy)]
struct Before {
    ended: u64,
    started: u64,
    /// Where the prompt it is typed at began: none, not said.
    prompt_row: Option<u64>,
}

impl Before {
    /// What pane status `shell` says.
    fn of(shell: &Value) -> Self {
        Self {
            ended: shell["ended"].as_u64().unwrap_or(0),
            started: shell["started"].as_u64().unwrap_or(0),
            prompt_row: shell["prompt_row"].as_u64(),
        }
    }
}

/// Whether pane status `shell` says the command typed after `before` was
/// said: its shell `hooked` as it was typed (its marks signed), or one
/// said started since (a shell of its own integration, a remote's).
/// Then whether it said it ended: one more ended than before.
fn said_ended(shell: &Value, before: Before, hooked: bool) -> (bool, bool) {
    let marked = hooked || shell["started"].as_u64().unwrap_or(0) > before.started;
    let ended = marked && shell["ended"].as_u64().unwrap_or(0) > before.ended;
    (marked, ended)
}

/// Waits for the command typed into pane `pane` to end: until its shell
/// says one more ended than `before`; a shell that says nothing of it
/// (not hooked, and no command said started since it was typed: a mark
/// a file shown held, a program's `printf` of one, says nothing), until
/// its screen stays the same for [`QUIET`] with the prompt it was
/// `typed` at drawn again as its last line ([`prompt_back`]): a quiet
/// screen alone is no end (`read v` waiting, a builtin's busy loop, a
/// program that is no shell reading what is typed). A shell `hooked` as
/// the command started is waited on for its signed end alone: a mark a
/// program prints (`read`'s prompt, a file shown) never makes it be
/// waited on as one not hooked. Its pane closing (`exit`) ends the
/// wait, done.
fn wait(
    at: &super::At,
    pane: u32,
    before: Before,
    hooked: bool,
    timeout: Duration,
    typed: Typed<'_>,
) -> Result<Waited, String> {
    let prompt = lines_of(typed.before).last().copied().unwrap_or("");
    let since = Instant::now();
    let mut drawn: Option<(Value, Instant)> = None;
    let mut last = String::new();
    let mut same = Instant::now();
    loop {
        let Some(row) = at.ask(|socket| row_of(socket, Some(pane)))? else {
            return Ok(Waited {
                done: true,
                hooked: false,
                closed: true,
                shell: Value::Null,
            });
        };
        let status = &row["status"];
        let shell = status["shell"].clone();
        let (marked, ended) = said_ended(&shell, before, hooked);
        if ended {
            return Ok(Waited {
                done: true,
                hooked: true,
                closed: false,
                shell,
            });
        }
        // A new prompt that stays, nothing started: it ran nothing.
        let row = &shell["prompt_row"];
        let new = hooked
            && before
                .prompt_row
                .is_some_and(|was| row.as_u64().is_some_and(|now| now != was))
            && shell["started"].as_u64().unwrap_or(0) <= before.started
            && status["running"].is_null();
        drawn = drawn
            .filter(|(at, _)| new && at == row)
            .or_else(|| new.then(|| (row.clone(), Instant::now())));
        if drawn.as_ref().is_some_and(|(_, at)| at.elapsed() >= QUIET) {
            return Ok(Waited {
                done: true,
                hooked: false,
                closed: false,
                shell,
            });
        }
        if !marked {
            let text = at.ask(|socket| read(socket, pane, 0))?;
            // A program of the shell's still running is never done,
            // however quiet (`sleep`).
            if text != last || !status["running"].is_null() {
                last = text;
                same = Instant::now();
            } else if same.elapsed() >= QUIET
                && prompt_back(
                    prompt,
                    lines_of(&text).last().copied().unwrap_or(""),
                    typed.command,
                )
            {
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
    if !ended {
        return output.join("\n");
    }
    let drawn = prompt_lines(&before, output);
    output = &output[..output.len() - drawn];
    let mut output = output.join("\n");
    // Output that did not end its last line has the prompt drawn after
    // it on that line (`printf 'a\nb'`: `b$`): the prompt cut from it.
    let prompt = before.last().map_or("", |line| line.trim());
    if drawn == 0 && !prompt.is_empty() && output.trim_end().ends_with(prompt) {
        let kept = output.trim_end().len() - prompt.len();
        output.truncate(kept);
        output.truncate(output.trim_end().len());
    }
    output
}

/// Whether the prompt a command was typed at (`prompt`, the last line
/// its pane showed before, trimmed) is drawn again as the pane's last
/// line `shown` (trimmed), so the shell (not hooked: it says nothing)
/// reads its next command: the same text at that line's end (after
/// output that did not end its line, too); or, the prompt's text changed
/// (`cd` to a folder it names), one ending with the same mark (`$`, `#`,
/// `%`, `>`) on a line that is not the command's own (`command`, typed
/// after the prompt). None for an empty prompt: nothing to know it by.
fn prompt_back(prompt: &str, shown: &str, command: &str) -> bool {
    let (prompt, shown) = (prompt.trim(), shown.trim());
    let Some(mark) = prompt.chars().last() else {
        return false;
    };
    if shown.ends_with(prompt) && !shown.ends_with(command) {
        return true;
    }
    matches!(mark, '$' | '#' | '%' | '>') && shown.ends_with(mark) && !shown.ends_with(command)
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

    /// Output that did not end its line has the next prompt drawn on it:
    /// the prompt cut, the output kept.
    #[test]
    fn a_prompt_drawn_after_output_with_no_line_end_is_cut() {
        let before = "$ ls\nold\n$ ";
        let after = "$ ls\nold\n$ printf 'a\\nb'\na\nb$ \n";
        assert_eq!(output_of(before, after, "printf 'a\\nb'", true), "a\nb");
        // Output ending with the prompt's mark, its line ended: kept.
        let after = "$ ls\nold\n$ echo 5$\n5$\n$ \n";
        assert_eq!(output_of(before, after, "echo 5$", true), "5$");
        // Still running: nothing taken for a prompt.
        let after = "$ ls\nold\n$ printf 'a$'\na$";
        assert_eq!(output_of(before, after, "printf 'a$'", false), "a$");
    }

    /// A shell not hooked is done only once the prompt it was typed at is
    /// drawn again: never while its line is the last (`read v`, a busy
    /// loop, a program that is no shell).
    #[test]
    fn a_shell_not_hooked_is_done_only_at_its_prompt_again() {
        let command = "read v; echo got=$v";
        assert!(!prompt_back("$", "$ read v; echo got=$v", command));
        assert!(!prompt_back("$", "", command));
        assert!(prompt_back("$", "$", command));
        assert!(prompt_back("$", "b$", "printf 'a\\nb'"));
        // A prompt that names its folder, after `cd`.
        assert!(prompt_back("me@h:~$", "me@h:/tmp$", "cd /tmp"));
        assert!(!prompt_back("me@h:~$", "me@h:~$ cd /tmp", "cd /tmp"));
        // No prompt to know it by: never.
        assert!(!prompt_back("", "anything", "wc -c"));
        // A line that is not the prompt's, in a pane running no shell.
        assert!(!prompt_back("hello", "wc -c", "wc -c"));
    }

    /// A line goes whole as a bracketed paste where its shell asked for
    /// that; typed otherwise.
    #[test]
    fn a_line_is_pasted_where_the_shell_takes_pastes() {
        assert_eq!(line_of("ls -l", true), "\x1b[200~ls -l\x1b[201~\n");
        assert_eq!(line_of("ls -l", false), "ls -l\n");
    }

    /// A line still read by its shell keeps its pane claimed until a
    /// command starts, a new prompt is drawn, or the shell is no longer
    /// hooked.
    #[test]
    fn a_line_still_read_keeps_its_pane_until_it_starts() {
        let at = json!(40);
        let reading = json!({ "hooked": true, "started": 5, "prompt_row": 40 });
        assert!(still_unread(&reading, 5, &at));
        let started = json!({ "hooked": true, "started": 6, "prompt_row": null });
        assert!(!still_unread(&started, 5, &at));
        let given_up = json!({ "hooked": true, "started": 5, "prompt_row": 42 });
        assert!(!still_unread(&given_up, 5, &at));
        let gone = json!({ "hooked": false, "started": 5, "prompt_row": 40 });
        assert!(!still_unread(&gone, 5, &at));
    }

    /// A shell imux did not hook is taken at its word only for a command
    /// it said started after this one was typed: a mark a file held,
    /// shown before (`cat`), or one in the command's own output that says
    /// only an end, never makes the call wait on marks.
    #[test]
    fn a_shell_not_hooked_is_waited_on_by_marks_only_once_it_said_a_start() {
        let before = Before {
            ended: 3,
            started: 2,
            prompt_row: None,
        };
        // A stray end: "hooked" by it, but nothing said started.
        let stray = json!({ "hooked": true, "signed": false, "ended": 4, "started": 2 });
        assert_eq!(said_ended(&stray, before, false), (false, false));
        // Its own integration said this command started, then ended.
        let started = json!({ "hooked": true, "signed": false, "ended": 3, "started": 3 });
        assert_eq!(said_ended(&started, before, false), (true, false));
        let ended = json!({ "hooked": true, "signed": false, "ended": 4, "started": 3 });
        assert_eq!(said_ended(&ended, before, false), (true, true));
        // A shell imux hooked as it was typed: its signed end alone.
        let signed = json!({ "hooked": true, "signed": true, "ended": 4, "started": 2 });
        assert_eq!(said_ended(&signed, before, true), (true, true));
    }

    /// The command waited on is found by its number among those ended,
    /// never the one ended after it; none when no longer kept.
    #[test]
    fn a_command_s_own_record_is_its_own() {
        let shell = json!({ "ended": 8, "recent": [
            { "ended": 7, "exit_code": 5, "ms": 1003, "output_rows": [3, 4] },
            { "ended": 8, "exit_code": 0, "ms": 0, "output_rows": [5, 6] },
        ]});
        assert_eq!(
            own_record(&shell, 6).map(|r| r["exit_code"].clone()),
            Some(json!(5))
        );
        assert!(own_record(&shell, 2).is_none());
        let waited = Waited {
            done: true,
            hooked: true,
            closed: false,
            shell,
        };
        let mut notes = Vec::new();
        let record = ended_record(&waited, 6, &mut notes);
        assert_eq!(record.map(|r| r["ms"].clone()), Some(json!(1003)));
        assert!(notes[0].contains("1 more command"), "{notes:?}");
        let mut notes = Vec::new();
        assert!(ended_record(&waited, 1, &mut notes).is_none());
        assert!(notes[0].contains("not known"), "{notes:?}");
    }

    /// Output too long is cut once, in the characters JSON writes it in
    /// (a quote two), from a line's start, the count right.
    #[test]
    fn long_output_is_cut_once_with_the_count_right() {
        use std::fmt::Write as _;
        let quotes = "\"".repeat(70_000);
        let cut = cut_output(&quotes);
        let kept = cut.split_once('\n').map_or("", |(_, kept)| kept);
        let size: usize = kept.chars().map(super::super::shape::written).sum();
        assert!(size <= MOST_OUTPUT, "{size}");
        assert!(
            cut.starts_with(&format!(
                "[{} earlier characters cut: send the output to a file",
                70_000 - kept.len()
            )),
            "{}",
            &cut[..80]
        );
        let line = "x".repeat(303);
        let mut lines = String::new();
        for n in 0..400 {
            let _ = writeln!(lines, "{n:03}{line}");
        }
        let cut = cut_output(&lines);
        let kept = cut.split_once('\n').map_or("", |(_, kept)| kept);
        assert!(
            kept.len().is_multiple_of(307) && lines.ends_with(kept),
            "a whole line first: {}",
            &kept[..20]
        );
        assert_eq!(cut_output("short"), "short");
    }

    /// The claims of a session served from `dir`, its server's process
    /// 4243 (none runs: the files are all there is).
    fn claims_in(dir: &Path) -> Claims {
        Claims {
            folder: dir.to_owned(),
            prefix: claims_prefix(4243),
        }
    }

    /// Whether refusal `why` names process 4242's claim. Windows locks
    /// the whole claim file, even against reading: who holds it is not
    /// read there, only that another agent does.
    fn by_4242(why: &str) -> bool {
        why.contains(if cfg!(windows) {
            "another agent"
        } else {
            "process 4242"
        })
    }

    /// What `may_write` says of `control`, its panes named.
    fn checked(claims: &Claims, control: &Control) -> Result<(), String> {
        let mut writes = Writes::default();
        written(control, &mut writes);
        let panes: Vec<u32> = writes.panes.iter().flatten().copied().collect();
        writes_allowed(claims, writes.any, &panes)
    }

    /// A claim is named for the session's server, never its name: what a
    /// rename changes leaves it where every agent looks.
    #[test]
    fn a_claim_is_named_for_the_server_not_the_session_s_name() {
        let claims = claims_in(Path::new("/run/imux"));
        assert_eq!(
            claims.path(3),
            PathBuf::from("/run/imux/.imux-4243.mcp-pane-3")
        );
        assert!(!crate::paths::valid_name(".imux-4243"), "no session's name");
    }

    /// A pane claimed: again by this agent, said to be its own command;
    /// its file gone once let go; another's claim refuses typing.
    #[test]
    fn a_claim_is_said_as_whose_it_is_and_cleaned_up() {
        let dir = std::env::temp_dir().join(format!("imux-claim-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let socket = claims_in(&dir);
        let held = claim(&socket, 3);
        assert!(held.is_ok(), "{:?}", held.as_ref().err());
        let again = claim(&socket, 3);
        assert!(again.is_err_and(|why| why.contains("this agent's command")));
        assert!(unclaimed(&socket, 3).is_ok(), "its own may type");
        drop(held);
        assert!(!socket.path(3).exists(), "its file removed");
        // Another agent's (a lock taken outside this agent's claims).
        let path = socket.path(4);
        assert!(std::fs::write(&path, "4242\n").is_ok());
        let Ok(other) = std::fs::File::open(&path) else {
            panic!("the claim file opens");
        };
        assert!(other.lock().is_ok());
        assert!(unclaimed(&socket, 4).is_err_and(|why| by_4242(&why)));
        assert!(claim(&socket, 4).is_err_and(|why| why.contains("another agent")));
        assert!(other.unlock().is_ok());
        assert!(unclaimed(&socket, 4).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another agent's claimed pane is refused writing by every way: a
    /// method called by name, a pane's command, a command line; focus
    /// and reading are let be.
    #[test]
    fn every_way_of_writing_to_a_claimed_pane_is_refused() {
        let dir = std::env::temp_dir().join(format!("imux-writes-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let socket = claims_in(&dir);
        let path = socket.path(4);
        assert!(std::fs::write(&path, "4242\n").is_ok());
        let Ok(other) = std::fs::File::open(&path) else {
            panic!("the claim file opens");
        };
        assert!(other.lock().is_ok());
        let call = |method: &str, params: Value| Control::Call {
            method: method.to_owned(),
            params,
        };
        for refused in [
            call("pane.type", json!({"pane": 4, "text": "echo INJ\n"})),
            call("pane.keys", json!({"pane": 4, "keys": ["Ctrl+c"]})),
            call("pane.run", json!({"pane": 4, "line": "send echo INJ"})),
            call("pane.run", json!({"pane": 4, "line": "clear"})),
            call("pane.close", json!({"pane": 4})),
            call("input.replay", json!({"pane": 4, "id": 1})),
            Control::Close { pane: 4 },
        ] {
            assert!(
                checked(&socket, &refused).is_err_and(|why| by_4242(&why)),
                "{refused:?}"
            );
        }
        for let_be in [
            call("pane.run", json!({"pane": 4, "line": "scroll up"})),
            call("pane.focus", json!({"pane": 4})),
            call("pane.read", json!({"pane": 4})),
            call("pane.type", json!({"pane": 5, "text": "x"})),
            call("agent.list", json!({})),
            call("agent.spawn", json!({"cli": "claude"})),
            call("notice.list", json!({})),
            call("session.metrics", json!({})),
        ] {
            assert!(checked(&socket, &let_be).is_ok(), "{let_be:?}");
        }
        // A command line, an action: refused while any pane is claimed,
        // whatever the focus, unless it only moves, arranges or scrolls.
        for refused in [
            "focus left; pane send echo INJ1",
            "host input put \"echo INJ3\"",
            "input put \"echo INJ3\"",
            "define zz pane send echo DEF",
            "zz",
            "qa",
            "exit",
            "kill",
            "close workspace",
            "split v; kill",
            "pane key Ctrl+c",
            "scroll",
            "no such command here",
        ] {
            let line = Control::Command(refused.to_owned());
            assert!(
                checked(&socket, &line).is_err_and(|why| by_4242(&why)),
                "{refused}"
            );
            let called = call("command.run", json!({ "line": refused }));
            assert!(checked(&socket, &called).is_err(), "{refused}");
        }
        for refused in [
            call("action.trigger", json!({"name": "deploy"})),
            // A rename moves the socket the claimer waits through.
            call("session.rename", json!({"name": "u"})),
            Control::Rename("u".to_owned()),
            // A service stopped closes its panes; a service's method may
            // type into any (an agent answered, removed).
            Control::Run {
                name: "agents".to_owned(),
                on: Some(false),
            },
            call("agent.answer", json!({"agent": "a", "text": "y"})),
            call("agent.remove", json!({"agent": "a"})),
            call("some.service.method", json!({})),
            call("pane.run", json!({"pane": 5, "line": "zz"})),
            call("pane.run", json!({"pane": 5, "line": "qa"})),
        ] {
            assert!(checked(&socket, &refused).is_err(), "{refused:?}");
        }
        for let_be in [
            "focus left",
            "split v",
            "workspace 2",
            "layout tabbed; focus right",
            "resize grow width",
            "scroll up 3",
        ] {
            let line = Control::Command(let_be.to_owned());
            assert!(checked(&socket, &line).is_ok(), "{let_be}");
        }
        assert!(other.unlock().is_ok());
        // No claim: as before, the person's session is the agent's to run.
        for line in ["qa", "host input put x", "pane send x"] {
            assert!(checked(&socket, &Control::Command(line.to_owned())).is_ok());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A command ended on the alternate screen: what that screen shows,
    /// after what it wrote on the main one; never the main screen's rows
    /// from before it, as the marks (counted on the main screen) are
    /// none of its there.
    #[test]
    fn output_ended_on_the_alternate_screen_is_what_it_shows() {
        // What the pane showed before (the main screen, earlier commands'
        // output), then the alternate screen: its text, the prompt drawn
        // after it left out.
        let before = "$ ls\nold\n$ make\nbuilt\n$";
        let shown = output_of(before, "INALT\n$", "printf '\\e[?1049h'; echo INALT", true);
        assert_eq!(shown, "INALT");
        assert_eq!(
            with_shown((String::new(), 0), &shown),
            ("INALT".to_owned(), 0)
        );
        assert_eq!(
            with_shown(("pre".to_owned(), 1), "INALT"),
            ("pre\nINALT".to_owned(), 1)
        );
        assert_eq!(with_shown(("pre".to_owned(), 0), ""), ("pre".to_owned(), 0));
        // The next command on the still alternate screen: what it added.
        let before = "INALT\n$";
        let after = "INALT\n$ echo x\nx\n$";
        assert_eq!(output_of(before, after, "echo x", true), "x");
    }

    /// On the alternate screen, which keeps no scrollback, output that
    /// took the command's own line off the top is said to have lost its
    /// first lines; output that fits, or a command on the main screen
    /// (its scrollback counted apart), is not.
    #[test]
    fn output_scrolled_off_the_alternate_screen_is_said_lost() {
        let typed = |alternate| Typed {
            before: "INALT\n$",
            command: "seq 1 100",
            done: true,
            alternate,
        };
        let after: Vec<String> = (59..=100).map(|n| n.to_string()).collect();
        let after = format!("{}\n$", after.join("\n"));
        assert!(scrolled_off(typed(true), &after));
        assert!(!scrolled_off(typed(false), &after));
        assert!(!scrolled_off(typed(true), "INALT\n$ seq 1 100\n1\n2\n$"));
        // A command wrapped onto a second line still shows.
        assert!(!scrolled_off(typed(true), "$ seq 1 1\n00\n1\n$"));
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
