//! `imux agents`: AI agents in imux panes, as an extension of a session's
//! kernel. It provides the `agent.*` methods: an agent (any agent CLI) is
//! spawned in a pane of its own, in a git worktree of its own, watched
//! (working, waiting for an answer, waiting for a person, done), answered,
//! stopped, and its result collected (its output, its diff). People watch
//! the agents in their panes; an orchestrating agent (Claude, through
//! `imux mcp`) drives them.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use imux_kernel::params;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::usage::{self, Usage};
use crate::{Exit, Profile, Settings, State, command, look};
use clap::Parser;
use imux_kernel::FromKernel;
use imux_kernel::ToKernel;
use imux_kernel::client::{Session, imux_program};
use imux_kernel::plain::Plain;
use imux_kernel::stream::Streams;
use imux_state::{Place, Slot};
use serde_json::{Value, json};

/// How often the agents' screens are looked at.
const LOOK: Duration = Duration::from_millis(500);
/// How much of what an agent wrote its transcript keeps: the newest.
const TRANSCRIPT_MOST: usize = 256 * 1024;
/// How long an agent's pane may take to have its transcript listening.
const CONNECT: Duration = Duration::from_secs(10);
/// How long the panes a session brought back are waited on for their
/// programs to be at their gates ([`Agents::restored`]), and how long
/// they are looked at after, as it serves: a machine busy starting them.
const AT_GATE: Duration = Duration::from_secs(3);
const AT_GATE_MOST: Duration = Duration::from_mins(2);
/// How long Ctrl+c has to end a program past its budget before its pane
/// closes, as imux dag gives a task past its timeout.
const GRACE: Duration = Duration::from_secs(5);

/// An agent's pane brought back, its program to be at its gate.
struct Gated {
    pane: u32,
    /// Its program let run; else its pane closed.
    run: bool,
    /// Its transcript listens: waited for, so it has the start.
    heard: bool,
}

/// AI agents in imux panes: an extension serving the agent.* methods.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The session [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target")]
    session: Option<String>,
    /// The settings [default: `$XDG_CONFIG_HOME/imux/agents.toml`]
    #[arg(long)]
    settings: Option<PathBuf>,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

/// An agent.
struct Agent {
    /// Its pane's title: `agent NAME`, `agent NAME on NODE`.
    title: String,
    /// The CLI's profile.
    cli: String,
    profile: Profile,
    prompt: String,
    pane: u32,
    /// Its worktree, the repository it is of, and the commit it began at.
    worktree: Option<(PathBuf, PathBuf, String)>,
    started: Instant,
    state: State,
    because: Option<String>,
    exit: Option<Exit>,
    /// The screen an answer was last given to: not answered twice.
    answered: Option<String>,
    /// When it went past its time budget: its pane is closed a grace
    /// after, if Ctrl+c has not ended its program by then.
    over_at: Option<Instant>,
    /// All it wrote, as text, from its first byte (the newest
    /// [`TRANSCRIPT_MOST`]): its result, whatever its pane's size or
    /// scrollback made of its screen.
    transcript: Arc<Mutex<Plain>>,
    /// Its CLI's session (`--session-id`), when its CLI keeps what it
    /// used ([`Profile::usage`]) here: its tokens read from there.
    session: Option<String>,
    tokens: usage::Reader,
    /// Its screen's last lines as last looked at ([`crate::last_lines`]),
    /// and since when they have read so: how long it has been still.
    /// Bytes are no measure: a CLI may draw the same screen again every
    /// second as it waits, and blink a line above (Claude Code does both).
    still: Option<(String, Instant)>,
}

/// How long `screen` has read as it does now, `still` keeping what it
/// read last and since when.
fn still_for(still: &mut Option<(String, Instant)>, screen: &str) -> Duration {
    match still {
        Some((seen, since)) if seen == screen => since.elapsed(),
        _ => {
            *still = Some((screen.to_owned(), Instant::now()));
            Duration::ZERO
        }
    }
}

/// The extension.
struct Agents {
    session: Session,
    /// The imux program, and the session's name as it is now: what the
    /// panes' streams are reached with.
    imux: PathBuf,
    target: Option<String>,
    streams: Streams,
    settings: Settings,
    known: BTreeMap<String, Agent>,
    next: u32,
    /// The record of the agents this extension spawned (see
    /// [`Agents::write_record`]), if there is a state folder and the
    /// session said its id: kept by that id, never by the session's
    /// name, which it may change and a session before it may have had
    /// (its pane numbers given again since).
    record: Option<Slot>,
    /// The tokens of the agents removed: still counted against
    /// `total_token_budget`.
    removed_tokens: u64,
    /// The panes brought back whose programs are not at their gates yet,
    /// and until when they are looked at ([`Agents::restored`]).
    gated: Vec<Gated>,
    gated_until: Instant,
}

/// The session renamed: `{"name"}`, its new name. Heard, the extension
/// goes on (its agents with it), its streams reached by the new name.
const RENAMED: &str = "session.renamed";

/// How long an agents record is kept untouched before an agents
/// extension of another session removes it: the session it was kept
/// for is gone. A session's own is written again each [`REFRESH`] while
/// it has agents, so it is never that old.
const KEPT_FOR: Duration = Duration::from_hours(7 * 24);

/// How often the record of the agents running is written again, so it
/// is never taken for one long left ([`KEPT_FOR`]).
const REFRESH: Duration = Duration::from_hours(1);

/// Why an agent stopped by its time budget failed.
const OVER_BUDGET: &str = "over its time budget";
/// Why an agent stopped by its token budget failed.
const OVER_TOKENS: &str = "over its token budget";
/// Why the agents still running when all of them together went past
/// `total_token_budget` failed.
const OVER_TOTAL: &str = "over the agents' token budget";

/// Whether an agent failed `because` a budget: it is being stopped.
fn stopped_by_budget(because: Option<&str>) -> bool {
    matches!(because, Some(OVER_BUDGET | OVER_TOKENS | OVER_TOTAL))
}

/// Tells the person that agent `name` waits for them: nobody else may
/// answer it, whatever they are looking at.
fn ask_for_person(session: &mut Session, name: &str, agent: &Agent) {
    let why = agent.because.as_deref().unwrap_or("it asks for a person");
    let _ = session.call(
        "notice.send",
        json!({ "level": "warn", "pane": agent.pane, "text": format!("{name} needs you: {why}") }),
    );
}

/// Stops agent `agent`, past a budget: Ctrl+c, its pane closed once
/// that had [`GRACE`] to end its program.
fn stop(session: &mut Session, agent: &mut Agent) {
    let pane = agent.pane;
    let over_at = *agent.over_at.get_or_insert_with(Instant::now);
    if over_at.elapsed() >= GRACE {
        let _ = session.call("pane.close", json!({ "pane": pane }));
    } else {
        let _ = session.call("pane.keys", json!({ "pane": pane, "keys": ["Ctrl+c"] }));
    }
}

/// Now, in milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The budget agent `agent` went past, if any: its time (`budget`), its
/// tokens (`token_budget`), or all the agents' tokens together
/// (`over_total`).
fn past_budget(
    agent: &Agent,
    budget: Option<Duration>,
    token_budget: Option<u64>,
    over_total: bool,
) -> Option<&'static str> {
    if budget.is_some_and(|budget| agent.started.elapsed() >= budget) {
        Some(OVER_BUDGET)
    } else if agent.session.is_some()
        && token_budget.is_some_and(|most| agent.tokens.tokens().total() >= most)
    {
        Some(OVER_TOKENS)
    } else if over_total {
        Some(OVER_TOTAL)
    } else {
        None
    }
}

/// The session `--session-id` gives in `args`, if they name one: a CLI
/// told to go on with one it had (`--resume`, `--continue`) has none
/// known, `Err`.
fn session_in(args: &[String]) -> Result<Option<String>, ()> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--session-id" => return Ok(words.next().cloned()),
            "--resume" | "-r" | "--continue" | "-c" => return Err(()),
            _ => {
                if let Some(id) = word.strip_prefix("--session-id=") {
                    return Ok(Some(id.to_owned()));
                }
                if word.starts_with("--resume=") {
                    return Err(());
                }
            }
        }
    }
    Ok(None)
}

/// `answer` typed to `agent`; not typed, given again at the next look.
fn type_answer(session: &mut Session, agent: &mut Agent, answer: &str) {
    let params = json!({ "pane": agent.pane, "text": format!("{answer}\r") });
    if session.call("pane.type", params).is_err() {
        agent.answered = None;
    }
}

/// `answer`, the settings' to what `screen` asks, when `agent` is still to
/// be given it: once a screen, until its question is gone from it, however
/// still that is (asked again just so, it is answered again).
fn to_answer(
    settings: &Settings,
    agent: &mut Agent,
    screen: &str,
    answer: Option<String>,
) -> Option<String> {
    let asks = |agent: &Agent| look(settings, &agent.profile, screen, Duration::MAX, None).answer;
    if agent.answered.is_some() && asks(agent).is_none() {
        agent.answered = None;
    }
    let answer = answer.filter(|_| agent.answered.as_deref() != Some(screen))?;
    agent.answered = Some(screen.to_owned());
    Some(answer)
}

/// Whether `name` does for an agent: a folder's name and a branch's.
fn check_name(name: &str) -> Result<(), String> {
    let fine = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['.', '-'])
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.to_ascii_lowercase().ends_with(".lock")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if fine {
        Ok(())
    } else {
        Err(format!(
            "an agent's name is letters, digits, - _ and . (not {name:?})"
        ))
    }
}

/// `git -C dir ARGS`: its output without its last line's end, or why not.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let said = git_whole(dir, args)?;
    let line = said.strip_suffix('\n').unwrap_or(&said);
    Ok(line.strip_suffix('\r').unwrap_or(line).to_owned())
}

/// [`git`], its output as it is: a patch's last lines may be blank ones.
fn git_whole(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|err| format!("git: {err}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Whether the repository at `dir` has a commit checked out.
fn has_commit(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok()
}

/// `git diff` as a patch, whatever the person's settings make of it for
/// their own eyes.
const DIFF: [&str; 10] = [
    "-c",
    "diff.context=3",
    "diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--submodule=short",
    "--no-relative",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
];

/// Where agents' worktrees are kept: beside imux's saved layouts.
fn worktrees_dir() -> Result<PathBuf, String> {
    // Never a shared folder (`/tmp`) when there is no state folder: the
    // worktrees hold the repository's code.
    let dir = imux_kernel::dirs::state_home()
        .ok_or("no state folder for worktrees: set XDG_STATE_HOME or HOME")?
        .join("imux/worktrees");
    imux_kernel::dirs::private_dir(&dir).map_err(|err| err.to_string())?;
    Ok(dir)
}

/// The settings: the file named, else the config folder's, else none.
fn settings(named: Option<&PathBuf>) -> Result<Settings, String> {
    let path = named.cloned().or_else(|| {
        let config = imux_kernel::dirs::config_home()?;
        Some(config.join("imux/agents.toml")).filter(|path| path.is_file())
    });
    match path {
        Some(path) => std::fs::read_to_string(&path)
            .map_err(|err| format!("{}: {err}", path.display()))
            .and_then(|text| {
                Settings::read(&text).map_err(|err| format!("{}: {err}", path.display()))
            }),
        None => Ok(Settings::default()),
    }
}

impl Agents {
    /// What `spawn` runs, and its name: the command it was given (with
    /// the text it shows when it waits for an answer, if given), else the
    /// profile of the CLI named, claude by default.
    fn profile_of(&self, params: &Value) -> Result<(String, Profile), String> {
        // Named as asked; a command of its own, `command`; else claude.
        let command = params::words(params, "command")?;
        let given = params
            .get("command")
            .is_some_and(|command| !command.is_null());
        let cli = params::text(params, "cli")?
            .unwrap_or_else(|| if given { "command" } else { "claude" }.to_owned());
        // An agent is named after its CLI when not named (`claude-3`):
        // the CLI's name is held to the rule for names, so every name
        // made from it keeps it too.
        check_name(&cli).map_err(|err| format!("\"cli\": {err}"))?;
        if cli.len() > 58 {
            return Err(format!("\"cli\": {cli:?} is too long for a name"));
        }
        let profile = if given {
            // A command of its own: run as given, `{prompt}` replaced, with
            // the text it shows when it waits for an answer, if given.
            Profile {
                command,
                waiting: params::words(params, "waiting")?,
                working: Vec::new(),
                usage: None,
            }
        } else {
            self.settings.profile(&cli).ok_or_else(|| {
                format!("no agent CLI {cli}: claude, codex, aider, gemini, or a command")
            })?
        };
        Ok((cli, profile))
    }

    /// `agent.spawn`: an agent in a pane (and a worktree) of its own.
    #[expect(clippy::too_many_lines, reason = "one spawn, step by step")]
    fn spawn(&mut self, params: &Value) -> Result<Spawned, String> {
        let running = self
            .known
            .values()
            .filter(|agent| agent.exit.is_none())
            .count();
        if running >= self.settings.max_agents {
            return Err(format!(
                "{running} agents run already (max_agents = {})",
                self.settings.max_agents
            ));
        }
        if let Some(most) = self.settings.total_token_budget {
            let used = self.total_tokens();
            if used >= most {
                return Err(format!(
                    "the agents used {used} tokens (total_token_budget = {most})"
                ));
            }
        }
        let prompt = params::text(params, "prompt")?.unwrap_or_default();
        let (cli, profile) = self.profile_of(params)?;
        let mut args = params::words(params, "args")?;
        // Its CLI's session named, so what it used is read from its own
        // file: the caller's, else one made here (on another server:
        // none, its files are there).
        let session = match (profile.usage, params::text(params, "node")?.is_some()) {
            (Some(Usage::Claude), false) => match session_in(&args) {
                Ok(Some(id)) => Some(id),
                Ok(None) => {
                    let id = usage::new_session();
                    args.splice(0..0, ["--session-id".to_owned(), id.clone()]);
                    Some(id)
                }
                Err(()) => None,
            },
            _ => None,
        };
        let mut run = command(&profile, &prompt, &args);
        let unprompted = crate::drops(&profile, &prompt);
        if run.is_empty() {
            return Err("nothing to run".to_owned());
        }
        crate::check_words(&run, &prompt)?;
        let named = params::text(params, "name")?;
        if let Some(name) = &named {
            check_name(name)?;
        }
        let mut name = named.clone().unwrap_or_else(|| self.free_name(&cli));
        if self.known.contains_key(&name) {
            return Err(format!("there is an agent {name} already"));
        }
        // On another server: over ssh, from the fleet's inventory, in the
        // folder named there (no worktree: that is the server's).
        let node = params::text(params, "node")?;
        let given_cwd = params::text(params, "cwd")?;
        let remote = node.is_some();
        // Asked for, a worktree that cannot be made is an error, never the
        // agent run in a checkout others share.
        let asked = params::maybe(params, "worktree")?;
        if remote && asked == Some(true) {
            return Err(
                "no worktree is made on a node: leave worktree out, or give a cwd there that is this agent's alone"
                    .to_owned(),
            );
        }
        if let Some(node) = &node {
            let (fleet, _) = imux_fleet::load_in(&mut self.session)?;
            run = fleet.remote(node, &run, given_cwd.as_deref())?;
            crate::check_words(&run, &prompt)?;
        }
        let cwd = given_cwd.filter(|_| !remote).map_or_else(
            || std::env::current_dir().unwrap_or_default(),
            PathBuf::from,
        );
        // By the settings, only where there is a repository.
        let wanted = !remote
            && asked.unwrap_or(self.settings.worktrees)
            && (asked.is_some()
                || (git(&cwd, &["rev-parse", "--show-toplevel"]).is_ok() && has_commit(&cwd)));
        let worktree = if wanted {
            loop {
                match Self::worktree(&cwd, &name) {
                    Ok(made) => break Some(made),
                    // A name of its own choosing, left from an earlier run
                    // (its branch kept): the next number.
                    Err(err)
                        if named.is_none()
                            && err.contains("already exists")
                            && self.next < 1000 =>
                    {
                        name = self.free_name(&cli);
                    }
                    Err(err) => return Err(format!("no worktree for {name}: {err}")),
                }
            }
        } else {
            None
        };
        let dir = match &worktree {
            Some((path, _, _)) => Self::same_folder(&cwd, path),
            None => cwd,
        };
        let label = format!(
            "agent {name}{}",
            node.as_deref()
                .map_or_else(String::new, |node| format!(" on {node}"))
        );
        let (pane, transcript) = match self.open(&run, &dir, &label, &name) {
            Ok(opened) => opened,
            Err(err) => {
                // Nothing runs: its worktree goes.
                let left = worktree
                    .as_ref()
                    .and_then(|(path, repo, _)| Self::drop_worktree(repo, path, &name));
                return Err(err + &left.unwrap_or_default());
            }
        };
        // The name claimed where it is final: one taken meanwhile is
        // refused, never written over (its agent left unwatched).
        let std::collections::btree_map::Entry::Vacant(vacant) = self.known.entry(name.clone())
        else {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
            let left = worktree
                .as_ref()
                .and_then(|(path, repo, _)| Self::drop_worktree(repo, path, &name));
            return Err(format!(
                "there is an agent {name} already{}",
                left.unwrap_or_default()
            ));
        };
        vacant.insert(Agent {
            title: label,
            cli,
            profile,
            prompt,
            pane,
            worktree: worktree.clone(),
            started: Instant::now(),
            over_at: None,
            state: State::Working,
            because: None,
            exit: None,
            answered: None,
            transcript,
            session,
            tokens: usage::Reader::default(),
            still: None,
        });
        self.write_record();
        let _ = self
            .session
            .publish("agent.spawned", json!({ "agent": name, "pane": pane }));
        Ok(Spawned {
            agent: name,
            pane,
            worktree: worktree.map(|(path, _, _)| path.display().to_string()),
            unprompted,
        })
    }

    /// The next name of CLI `cli`'s own choosing (`claude-3`) that no
    /// agent has: every name made for an agent comes from here.
    fn free_name(&mut self, cli: &str) -> String {
        loop {
            self.next += 1;
            let name = format!("{cli}-{}", self.next);
            if !self.known.contains_key(&name) {
                return name;
            }
        }
    }

    /// Pane `pane` closed; with `wait`, its program ended too.
    fn close(&mut self, pane: u32, wait: bool) {
        let program = if wait { self.program_of(pane) } else { None };
        let _ = self.session.call("pane.close", json!({ "pane": pane }));
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(4)
            && program.is_some_and(|pid| imux_kernel::process::runs(pid) == Some(true))
        {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The process pane `pane` runs, while it does.
    fn program_of(&mut self, pane: u32) -> Option<u32> {
        let panes = self.session.call("pane.list", json!({})).ok()?;
        let found = panes.as_array()?.iter().find(|it| it["pane"] == pane)?;
        let status = &found["status"];
        if status["exited"] == true {
            return None;
        }
        u32::try_from(status["pid"].as_u64()?).ok()
    }

    /// `agent.answer`: `text` typed to an agent waiting for an answer,
    /// weighed on the screen it goes to.
    fn answer(&mut self, params: &Value) -> Result<Value, String> {
        let (name, agent) = self.agent(params)?;
        // Its pane may be a person's by now, or close at a key.
        if agent.exit.is_some() {
            return Err(format!("{name} has ended: nothing waits for an answer"));
        }
        if agent.state == State::NeedsPerson {
            return Err(format!(
                "{name} waits for a person ({}): answer it in pane {}",
                agent.because.clone().unwrap_or_default(),
                agent.pane
            ));
        }
        let pane = agent.pane;
        let mut text = params::text(params, "text")?.unwrap_or_default();
        if params::flag_or(params, "enter", true)? {
            text.push('\r');
        }
        // Weighed on the screen it goes to, not the one last looked
        // at (up to a look ago): what changed since may be a person's.
        let screen = self.session.call("pane.read", json!({ "pane": pane }))?;
        if let Some(when) =
            crate::needs_person(&self.settings, screen["text"].as_str().unwrap_or_default())
        {
            return Err(format!(
                "{name} waits for a person ({when}): answer it in pane {pane}"
            ));
        }
        self.session
            .call("pane.type", json!({ "pane": pane, "text": text }))?;
        Ok(json!({ "agent": name }))
    }

    /// Opens agent `name`'s pane running `run` in `dir`, titled `label`:
    /// at its gate, its transcript reading its output, then the gate
    /// opened, so the transcript holds all it writes from its first byte.
    /// One step failing closes the pane: nothing is left running.
    fn open(
        &mut self,
        run: &[String],
        dir: &Path,
        label: &str,
        name: &str,
    ) -> Result<(u32, Arc<Mutex<Plain>>), String> {
        let opened = self.session.call(
            "pane.open",
            json!({
                "command": run,
                "cwd": dir.display().to_string(),
                "name": label,
                "hold": true,
                "gate": true,
                // Brought back by its session, it waits at its gate still:
                // this extension opens it, or closes it (the agent ended).
                "restore_gated": true,
                "keeper": "agents",
                "env": { "IMUX_AGENT": name },
            }),
        )?;
        let pane = opened["pane"]
            .as_u64()
            .and_then(|pane| u32::try_from(pane).ok())
            .ok_or("pane.open gave no pane")?;
        let transcript = Arc::new(Mutex::new(Plain::default()));
        let mut started = self.start_reading(pane, &transcript);
        // The session renamed as it opened, before this heard so: again,
        // by its name now.
        if started.is_err() && self.follow_name() {
            started = self.start_reading(pane, &transcript);
        }
        if let Err(err) = started {
            let _ = self.session.call("pane.close", json!({ "pane": pane }));
            return Err(err);
        }
        Ok((pane, transcript))
    }

    /// Pane `pane`'s transcript reading, then its gate opened.
    fn start_reading(&mut self, pane: u32, transcript: &Arc<Mutex<Plain>>) -> Result<(), String> {
        self.transcribe(pane, transcript)?;
        Streams::wait_for(&mut self.session, pane, &["output", "gate"], CONNECT)?;
        self.streams.open_gate(pane)
    }

    /// The streams reached by the session's name now (`session` of
    /// `session.metrics`): whether it changed.
    fn follow_name(&mut self) -> bool {
        let Ok(metrics) = self.session.call("session.metrics", json!({})) else {
            return false;
        };
        let Some(name) = metrics["session"].as_str().filter(|name| !name.is_empty()) else {
            return false;
        };
        if self.target.as_deref() == Some(name) {
            return false;
        }
        self.renamed(name.to_owned());
        true
    }

    /// The session is named `name` now: its streams reached by it.
    fn renamed(&mut self, name: String) {
        self.streams = Streams::new(&self.imux, Some(&name));
        self.target = Some(name);
    }

    /// Keeps what pane `pane` writes in `transcript`, as text, on a
    /// thread of its own till the pane's output ends.
    fn transcribe(&self, pane: u32, transcript: &Arc<Mutex<Plain>>) -> Result<(), String> {
        let mut reading = self.streams.read(pane, "output:wait")?;
        let transcript = Arc::clone(transcript);
        imux_kernel::process::thread(move || {
            let _ = reading.wait_open();
            let _ = imux_kernel::read::each_chunk(&mut reading.out, 16 * 1024, |chunk| {
                let mut text = transcript.lock().unwrap_or_else(PoisonError::into_inner);
                text.feed(chunk);
                text.keep_last(TRANSCRIPT_MOST);
                true
            });
            let _ = reading.child.wait();
        })
        .map(drop)
    }

    /// A worktree for agent `name` of the repository `cwd` is in: its
    /// path, the repository, the commit it begins at.
    fn worktree(cwd: &Path, name: &str) -> Result<(PathBuf, PathBuf, String), String> {
        let repo = PathBuf::from(git(cwd, &["rev-parse", "--show-toplevel"])?);
        if !has_commit(&repo) {
            return Err(format!("{} has no commit yet to begin at", repo.display()));
        }
        let base = git(&repo, &["rev-parse", "HEAD"])?;
        let folder = repo.file_name().map_or_else(
            || "repo".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let folder = worktrees_dir()?.join(folder);
        imux_kernel::dirs::private_dir(&folder)
            .map_err(|err| format!("{}: {err}", folder.display()))?;
        let path = folder.join(name);
        // The folder made here claims the name: one spawn alone gets it, in
        // whatever session, so what is cleaned up is never another's.
        #[expect(
            clippy::disallowed_methods,
            reason = "in a private folder; git makes what is in it"
        )]
        std::fs::create_dir(&path).map_err(|err| match err.kind() {
            std::io::ErrorKind::AlreadyExists => format!("{} already exists", path.display()),
            _ => format!("{}: {err}", path.display()),
        })?;
        let branch = format!("imux/agent/{name}");
        let head = format!("refs/heads/{branch}");
        // The branch made here too, or the name is another's (a spawn from
        // another worktree of this repository): never theirs taken away.
        let mut ours = false;
        let made = if git(&repo, &["rev-parse", "--verify", "--quiet", &head]).is_ok() {
            Err(format!("a branch named {branch} already exists"))
        } else {
            git(&repo, &["branch", "--no-track", &branch, "HEAD"]).and_then(|_| {
                ours = true;
                let at = path.display().to_string();
                git(&repo, &["worktree", "add", &at, &branch])
            })
        };
        if let Err(why) = made {
            // What a checkout cut short left (its branch stays) would have
            // the name refused from then on.
            let left = ours
                .then(|| Self::drop_worktree(&repo, &path, name))
                .flatten();
            let _ = std::fs::remove_dir(&path);
            return Err(why + &left.unwrap_or_default());
        }
        Ok((path, repo, base))
    }

    /// The folder of `worktree` that `cwd` is of its repository, made when
    /// nothing in it is committed.
    fn same_folder(cwd: &Path, worktree: &Path) -> PathBuf {
        let within = git(cwd, &["rev-parse", "--show-prefix"]).unwrap_or_default();
        let folder = worktree.join(within);
        if folder.is_dir() || imux_kernel::dirs::own_dir(&folder).is_ok() {
            folder
        } else {
            worktree.to_owned()
        }
    }

    /// Takes away agent `name`'s worktree at `path` of `repo`, and its
    /// branch, as far as it can: what is left, to be said after why it was
    /// taken away.
    fn drop_worktree(repo: &Path, path: &Path, name: &str) -> Option<String> {
        let at = path.display().to_string();
        let branch = format!("imux/agent/{name}");
        let folder = git(repo, &["worktree", "remove", "--force", &at]);
        let gone = git(repo, &["branch", "-D", &branch]);
        let mut left = Vec::new();
        if folder.is_err() && path.exists() {
            left.push(format!("its worktree {at}"));
        }
        if gone.is_err_and(|why| !why.contains("not found")) {
            left.push(format!("its branch {branch}"));
        }
        (!left.is_empty()).then(|| format!(" (left in {}: {})", repo.display(), left.join(", ")))
    }

    /// The agent named in `params`.
    fn agent(&self, params: &Value) -> Result<(String, &Agent), String> {
        let name = params::text(params, "agent")?.ok_or("which agent? (\"agent\")")?;
        let name = name.as_str();
        self.known
            .get(name)
            .map(|agent| (name.to_owned(), agent))
            .ok_or_else(|| format!("no agent {name}"))
    }

    /// An agent as `agent.list` shows it.
    fn about(name: &str, agent: &Agent) -> Value {
        json!({
            "agent": name,
            "cli": agent.cli,
            "pane": agent.pane,
            "state": agent.state.name(),
            "because": agent.because,
            "prompt": agent.prompt,
            "worktree": agent.worktree.as_ref().map(|(path, _, _)| path.display().to_string()),
            "running_s": agent.started.elapsed().as_secs(),
            "exit_code": agent.exit.and_then(|Exit(code)| code),
            "tokens": agent.session.as_ref().map(|_| agent.tokens.tokens().to_value()),
        })
    }

    /// Reads on what each agent's CLI says it used: an ended one's once
    /// more, then never again.
    fn read_tokens(&mut self) {
        let Some(dir) = usage::claude_dir() else {
            return;
        };
        for agent in self.known.values_mut() {
            let Some(session) = &agent.session else {
                continue;
            };
            if agent.exit.is_some() {
                // Ended: read once more, then never again (one that
                // never wrote a file is not looked for on every tick).
                if !agent.tokens.closed() {
                    agent.tokens.close(&dir, session);
                }
            } else {
                agent.tokens.update(&dir, session);
            }
        }
    }

    /// Whether all the agents together went past `total_token_budget`,
    /// their CLIs' files read on first: read only when a token budget
    /// holds them.
    fn over_total(&mut self) -> bool {
        if self.settings.token_budget.is_none() && self.settings.total_token_budget.is_none() {
            return false;
        }
        self.read_tokens();
        self.settings
            .total_token_budget
            .is_some_and(|most| self.total_tokens() >= most)
    }

    /// The tokens all the agents used, as last read: those removed too.
    fn total_tokens(&self) -> u64 {
        self.known
            .values()
            .map(|agent| agent.tokens.tokens().total())
            .fold(self.removed_tokens, u64::saturating_add)
    }

    /// Answers call `method` with `params` from a caller of `role`.
    fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "agent.spawn" => self.spawn(params).map(|spawned| spawned.to_value()),
            "agent.list" => Ok(Value::Array({
                self.read_tokens();

                self.known
                    .iter()
                    .map(|(name, agent)| Self::about(name, agent))
                    .collect::<Vec<_>>()
            })),
            "agent.read" => {
                let (_, agent) = self.agent(params)?;
                let pane = agent.pane;
                let scrollback = params::count(params, "scrollback")?.unwrap_or(200);
                self.session.call(
                    "pane.read",
                    json!({ "pane": pane, "scrollback": scrollback }),
                )
            }
            "agent.answer" => self.answer(params),
            "agent.stop" => {
                let (name, agent) = self.agent(params)?;
                let pane = agent.pane;
                // Ended already: as asked, and its pane left as it is.
                if agent.exit.is_some() {
                    return Ok(json!({ "agent": name }));
                }
                self.session
                    .call("pane.keys", json!({ "pane": pane, "keys": ["Ctrl+c"] }))?;
                // Not at its gate yet: never let run.
                for gated in self.gated.iter_mut().filter(|gated| gated.pane == pane) {
                    gated.run = false;
                }
                Ok(json!({ "agent": name }))
            }
            "agent.result" => {
                self.read_tokens();
                let (name, agent) = self.agent(params)?;
                let about = Self::about(&name, agent);
                let changes = agent.worktree.as_ref().map(|(path, _, base)| {
                    let read = || -> Result<Value, String> {
                        Ok(json!({
                            "status": git(path, &["status", "--porcelain", "--untracked-files=normal"])?,
                            "stat": git(path, &[&DIFF[..], &["--stat", base]].concat())?,
                            "diff": truncate(&git_whole(path, &[&DIFF[..], &[base]].concat())?, 200_000),
                        }))
                    };
                    // Not known is said, never taken for none.
                    read().unwrap_or_else(|why| json!({ "error": why }))
                });
                // All it wrote, not its screen: a narrow pane or a short
                // scrollback cuts nothing from it.
                let output = agent
                    .transcript
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .text();
                Ok(json!({ "agent": about, "output": output, "changes": changes }))
            }
            "agent.remove" => {
                // Every parameter read before anything is taken away.
                let delete = params::flag(params, "delete_worktree")?;
                let (name, _) = self.agent(params)?;
                // Forgotten whatever the clean-up finds: a worktree gone
                // already (deleted by hand) is told, never an agent left
                // that cannot be removed.
                let Some(mut agent) = self.known.remove(&name) else {
                    return Err(format!("no agent {name}"));
                };
                let pane = agent.pane;
                let worktree = agent.worktree.clone();
                // Read before it is counted: what it used since the last
                // read (none, with no budget set) counts all the same.
                let used = match (usage::claude_dir(), &agent.session) {
                    (Some(dir), Some(session)) => agent.tokens.close(&dir, session),
                    _ => agent.tokens.tokens(),
                }
                .total();
                self.removed_tokens = self.removed_tokens.saturating_add(used);
                // Ended before its folder goes, or it would write it again.
                self.close(pane, delete);
                self.gated.retain(|gated| gated.pane != pane);
                self.write_record();
                let mut warning = None;
                if delete && let Some((path, repo, _)) = &worktree {
                    let removed = git(
                        repo,
                        &["worktree", "remove", "--force", &path.display().to_string()],
                    );
                    if let Err(err) = removed {
                        warning = Some(format!("its worktree: {err}"));
                        // Git's own record of it, if the folder went.
                        let _ = git(repo, &["worktree", "prune"]);
                    }
                    // Its branch too: the name can be used again.
                    let _ = git(repo, &["branch", "-D", &format!("imux/agent/{name}")]);
                }
                if let Some(warning) = warning {
                    return Ok(json!({ "agent": name, "warning": warning }));
                }
                Ok(json!({ "agent": name }))
            }
            "command.agent" => {
                let prompt = params::text(params, "args")?.unwrap_or_default();
                let prompt = prompt.as_str();
                if prompt.is_empty() {
                    return Ok(Value::from("agent PROMPT: starts a claude agent on PROMPT"));
                }
                // In the folder of the pane it was typed in.
                let spawned = self.spawn(&json!({ "prompt": prompt, "cwd": params["cwd"] }))?;
                Ok(Value::from(spawned.to_string()))
            }
            _ => Err(format!("no method {method}")),
        }
    }

    /// Looks at every agent still running: its state, answers it by the
    /// settings, stops it past its budget, and tells of changes.
    fn watch(&mut self) {
        // None running: nothing to look at, no call made.
        if self.known.values().all(|agent| agent.exit.is_some()) {
            return;
        }
        let Ok(panes) = self.session.call("pane.list", json!({})) else {
            return;
        };
        let (budget, token_budget) = (
            self.settings.budget().ok().flatten(),
            self.settings.token_budget,
        );
        let over_total = self.over_total();
        let names: Vec<String> = self.known.keys().cloned().collect();
        let mut changed = false;
        for name in names {
            let Some(agent) = self.known.get(&name) else {
                continue;
            };
            if agent.exit.is_some() {
                continue;
            }
            let pane = agent.pane;
            let status = panes
                .as_array()
                .into_iter()
                .flatten()
                .find(|listed| listed["pane"].as_u64() == Some(u64::from(pane)))
                .map(|listed| listed["status"].clone());
            let exit = match &status {
                // Its pane closed: it ended, unknown how.
                None => Some(Exit(None)),
                Some(status) if status["exited"] == true => Some(Exit(
                    status["exit_code"]
                        .as_u64()
                        .and_then(|code| u32::try_from(code).ok()),
                )),
                Some(_) => None,
            };
            let written = Duration::from_millis(
                status
                    .as_ref()
                    .and_then(|status| status["idle_ms"].as_u64())
                    .unwrap_or(0),
            );
            let screen = self
                .session
                .call("pane.read", json!({ "pane": pane }))
                .map(|read| read["text"].as_str().unwrap_or_default().to_owned())
                .unwrap_or_default();
            let Some(agent) = self.known.get_mut(&name) else {
                continue;
            };
            // Quiet: nothing written, or what it wrote left the lines a
            // look reads as they were (drawn again, a blink above them).
            let read: Vec<&str> = crate::last_lines(&screen).collect();
            let quiet = written.max(still_for(&mut agent.still, &read.join("\n")));
            let seen = look(&self.settings, &agent.profile, &screen, quiet, exit);
            changed |= exit.is_some();
            agent.exit = exit;
            // Past its budget: a failure, told once, and stopped: Ctrl+c
            // each look until its program ends (some CLIs want two), its
            // pane closed a grace after if none ends it (a shell takes
            // Ctrl+c as a new line), still counted as running until then.
            let over = stopped_by_budget(agent.because.as_deref());
            // One waiting at its gate has used none of its time (nor is
            // it counted on one running since before, those two minutes).
            let waits = self.gated.iter().any(|gated| gated.pane == pane);
            let budget = budget.filter(|_| !waits);
            let past = (exit.is_none() && !over)
                .then(|| past_budget(agent, budget, token_budget, over_total))
                .flatten();
            if over || past.is_some() {
                if exit.is_none() {
                    stop(&mut self.session, agent);
                }
                if let Some(because) = past {
                    agent.state = State::Failed;
                    agent.because = Some(because.to_owned());
                    changed = true;
                    let _ = self.session.publish(
                        "agent.failed",
                        json!({ "agent": name, "pane": pane, "because": because }),
                    );
                }
                continue;
            }
            let answer = to_answer(&self.settings, agent, &screen, seen.answer.clone());
            if let Some(answer) = answer {
                type_answer(&mut self.session, agent, &answer);
                continue;
            }
            if seen.state != agent.state {
                agent.state = seen.state;
                agent.because = seen.because;
                changed = true;
                let _ = self.session.publish(
                    &format!("agent.{}", seen.state.name()),
                    json!({ "agent": name, "pane": pane, "because": agent.because }),
                );
                if seen.state == State::NeedsPerson {
                    ask_for_person(&mut self.session, &name, agent);
                }
            }
        }
        // Recorded as it changes: an agent that ended is never run again
        // by the session brought back after a crash.
        if changed {
            self.write_record();
        }
    }

    /// Keeps the record of the agents this extension spawned (each one's
    /// pane, title, profile, prompt, worktree, state and, once it ended,
    /// how), written whole each time one is spawned, removed, changes
    /// state or ends: what a later agents extension takes on
    /// ([`Agents::adopt`]), and nothing else.
    fn write_record(&self) {
        let Some(record) = &self.record else {
            return;
        };
        // No agents, and none removed that used tokens: no record (a
        // session that never spawns one leaves none).
        if self.known.is_empty() && self.removed_tokens == 0 {
            if let Err(err) = record.forget() {
                imux_kernel::complain!("imux agents: their record: {err}");
            }
            return;
        }
        let agents: Vec<Value> = self
            .known
            .iter()
            .map(|(name, agent)| {
                json!({
                    "agent": name,
                    "pane": agent.pane,
                    "title": agent.title,
                    "cli": agent.cli,
                    "command": agent.profile.command,
                    "waiting": agent.profile.waiting,
                    "working": agent.profile.working,
                    "usage": agent.profile.usage.map(|_| "claude"),
                    "session": agent.session,
                    "prompt": agent.prompt,
                    "worktree": agent.worktree.as_ref().map(|(path, repo, base)| {
                        json!([path.display().to_string(), repo.display().to_string(), base])
                    }),
                    "state": agent.state.name(),
                    "because": agent.because,
                    "ended": agent.exit.is_some(),
                    "started_ms": now_ms().saturating_sub(
                        u64::try_from(agent.started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    ),
                    "exit_code": agent.exit.and_then(|Exit(code)| code),
                    "tokens": agent.tokens.tokens().total(),
                })
            })
            .collect();
        // What removed agents used: `total_token_budget` counts it after
        // a restart too.
        let text = json!({ "agents": agents, "removed_tokens": self.removed_tokens }).to_string();
        if let Err(err) = record.keep(&text) {
            imux_kernel::complain!("imux agents: their record: {err}");
        }
    }

    /// The session's panes, asked for again while it is slow to answer.
    fn panes_listed(&mut self) -> Result<Value, String> {
        let mut panes = self.session.call("pane.list", json!({}));
        for _ in 0..4 {
            if panes.is_err() {
                std::thread::sleep(Duration::from_secs(2));
                panes = self.session.call("pane.list", json!({}));
            }
        }
        panes
    }

    /// The panes `gated` let run or closed: waited for a moment here, and
    /// those not ready by then looked at as it serves.
    fn let_run(&mut self, gated: Vec<Gated>) {
        self.gated = gated;
        self.gated_until = Instant::now() + AT_GATE_MOST;
        let since = Instant::now();
        self.restored();
        while !self.gated.is_empty() && since.elapsed() < AT_GATE {
            std::thread::sleep(Duration::from_millis(20));
            self.restored();
        }
    }

    /// The panes among `listed` the saved layout brought back of agents
    /// removed since it was saved: no record names them, and nothing else
    /// would close them.
    fn forgotten(&self, listed: &[Value]) -> Vec<Gated> {
        listed
            .iter()
            .filter(|listed| {
                listed["status"]["gate_keeper"] == "agents" && listed["status"]["exited"] == false
            })
            .filter_map(|listed| u32::try_from(listed["pane"].as_u64()?).ok())
            .filter(|pane| self.known.values().all(|agent| agent.pane != *pane))
            .map(|pane| Gated {
                pane,
                run: false,
                heard: false,
            })
            .collect()
    }

    /// Takes on the agents an earlier agents extension of this session
    /// left (stopped, killed): those its record names whose pane is
    /// still there, the same pane (its number and its title as
    /// recorded, a terminal). A pane only titled as an agent's is never
    /// taken. Each is listed, watched and counted against `max_agents`
    /// as it was, with its profile, prompt and worktree; its transcript
    /// holds what it writes from now.
    fn adopt(&mut self) {
        let record = match self.record.as_ref().map(read_record) {
            Some(Some(record)) => record,
            // One that cannot be read (a locked keychain), or set aside, is
            // never written over: these agents are kept by no record.
            Some(None) => {
                self.record = None;
                Value::Null
            }
            None => Value::Null,
        };
        let panes = match self.panes_listed() {
            Ok(panes) => panes,
            // Which of them are there still is not known: their record is
            // left as it is, for when this starts again.
            Err(err) => {
                imux_kernel::complain!("imux agents: the agents left are not taken on: {err}");
                self.record = None;
                return;
            }
        };
        let listed: Vec<Value> = panes.as_array().cloned().unwrap_or_default();
        let mut gated = Vec::new();
        self.removed_tokens = self
            .removed_tokens
            .saturating_add(record["removed_tokens"].as_u64().unwrap_or(0));
        let taken = recorded(&record, &listed);
        // The agents not taken (their panes gone) are forgotten, but what
        // they used is counted, as a removed agent's is: read once more
        // when a token budget is set, else as recorded.
        let dir = (self.settings.token_budget.is_some()
            || self.settings.total_token_budget.is_some())
        .then(usage::claude_dir)
        .flatten();
        for agent in record["agents"].as_array().into_iter().flatten() {
            let name = agent["agent"].as_str().unwrap_or_default();
            if self.known.contains_key(name) || taken.iter().any(|left| left.name == name) {
                continue;
            }
            let recorded = agent["tokens"].as_u64().unwrap_or(0);
            let read = match (&dir, agent["session"].as_str()) {
                (Some(dir), Some(session)) => usage::Reader::default().close(dir, session).total(),
                _ => 0,
            };
            self.removed_tokens = self.removed_tokens.saturating_add(recorded.max(read));
        }
        for left in taken {
            if self.known.contains_key(&left.name) {
                continue;
            }
            // Named `CLI-N`: its numbers not given again.
            if let Some(number) = left
                .name
                .rsplit_once('-')
                .and_then(|(_, n)| n.parse::<u32>().ok())
            {
                self.next = self.next.max(number);
            }
            let transcript = Arc::new(Mutex::new(Plain::default()));
            let mut heard = false;
            if left.ended {
                // Ended before: a pane of it brought back is never let run.
                if left.here {
                    gated.push(Gated {
                        pane: left.pane,
                        run: false,
                        heard,
                    });
                }
            } else if left.exit.is_none() {
                // With no transcript it runs all the same.
                heard = self.transcribe(left.pane, &transcript).is_ok();
                gated.push(Gated {
                    pane: left.pane,
                    run: true,
                    heard,
                });
            }
            // Past its budget as this ended: failed, and still to be ended.
            let state = left.state.unwrap_or(match left.exit {
                None if stopped_by_budget(left.because.as_deref()) => State::Failed,
                None => State::Working,
                Some(Exit(Some(0))) => State::Done,
                Some(_) => State::Failed,
            });
            self.known.insert(
                left.name,
                Agent {
                    title: left.title,
                    cli: left.cli,
                    profile: left.profile,
                    prompt: left.prompt,
                    pane: left.pane,
                    worktree: left.worktree,
                    started: left.started,
                    state,
                    because: left.because,
                    exit: left.exit,
                    answered: None,
                    over_at: None,
                    transcript,
                    session: left.session,
                    tokens: usage::Reader::default(),
                    still: None,
                },
            );
        }
        if self.record.is_some() {
            gated.extend(self.forgotten(&listed));
        }
        self.let_run(gated);
        // What was not taken (its pane gone) is forgotten.
        self.write_record();
    }

    /// The agents' panes taken on that the session brought back from its
    /// saved layout, each `(pane, run)`: a pane brought back waits at its
    /// gate, as it was opened (its program runs only when what opened it
    /// says). One whose agent still runs (`run`) is let run, its
    /// transcript reading already, as [`Agents::open`] does; one whose
    /// agent ended is closed, never run again. One not at its gate yet is
    /// looked at again, and past [`AT_GATE_MOST`] (its program let run
    /// before: this extension started again in a live session) left as it
    /// is. One that runs anew has its time budget anew.
    fn restored(&mut self) {
        let left = self.gated_until.saturating_duration_since(Instant::now());
        for gated in std::mem::take(&mut self.gated) {
            // A transcript that does not come is not waited for to the end.
            let wanted: &[&str] = if gated.run && gated.heard && left > AT_GATE_MOST / 2 {
                &["output", "gate"]
            } else {
                &["gate"]
            };
            let pane = gated.pane;
            let open = self.reading(pane, wanted);
            let done = open
                && if gated.run {
                    self.streams.open_gate(pane).is_ok()
                } else {
                    self.session
                        .call("pane.close", json!({ "pane": pane }))
                        .is_ok()
                };
            if !done {
                // The gate is found by the session's name, which may be new.
                if open {
                    self.follow_name();
                }
                if !left.is_zero() {
                    self.gated.push(gated);
                }
            } else if gated.run {
                for agent in self.known.values_mut().filter(|agent| agent.pane == pane) {
                    agent.started = Instant::now();
                }
            }
        }
    }

    /// Whether every stream in `wanted` of pane `pane` has a reader: its
    /// gate one only while its program waits there.
    fn reading(&mut self, pane: u32, wanted: &[&str]) -> bool {
        self.session
            .call("pane.streams", json!({ "pane": pane }))
            .is_ok_and(|open| {
                let reading: Vec<&str> = open["open"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|stream| stream["stream"].as_str())
                    .collect();
                wanted.iter().all(|stream| reading.contains(stream))
            })
    }

    /// Serves calls and watches the agents until the session ends.
    fn serve(&mut self) -> Result<(), String> {
        let methods = [
            "agent.spawn",
            "agent.list",
            "agent.read",
            "agent.answer",
            "agent.stop",
            "agent.result",
            "agent.remove",
            "command.agent",
        ];
        // Reading the agents a viewer may; starting, answering, stopping
        // and removing them needs an operator (the kernel refuses less).
        self.session.send(&ToKernel::Provide {
            methods: methods.iter().map(|&method| method.to_owned()).collect(),
            roles: ["agent.list", "agent.read", "agent.result"]
                .into_iter()
                .map(|method| (method.to_owned(), imux_kernel::Role::Viewer))
                .collect(),
        })?;
        self.session.call(
            "command.register",
            json!({ "name": "agent", "help": "starts an AI agent on a prompt: agent PROMPT" }),
        )?;
        self.adopt();
        let mut looked = Instant::now();
        let mut refreshed = Instant::now();
        loop {
            match self.session.next(LOOK) {
                Some(FromKernel::Call {
                    id, method, params, ..
                }) => {
                    let result = self.call(&method, &params);
                    self.session.send(&ToKernel::Reply { id, result })?;
                }
                Some(FromKernel::Event { topic, data }) if topic == RENAMED => {
                    if let Some(name) = data["name"].as_str().filter(|name| !name.is_empty()) {
                        self.renamed(name.to_owned());
                    }
                }
                Some(_) => {}
                None => {
                    if self.session.gone() {
                        return Err("the session ended".to_owned());
                    }
                }
            }
            if looked.elapsed() >= LOOK {
                looked = Instant::now();
                self.restored();
                self.watch();
            }
            if refreshed.elapsed() >= REFRESH {
                refreshed = Instant::now();
                self.write_record();
            }
        }
    }
}

/// The kind of text a session's record of its agents is kept as.
const RECORDS: &str = "agents";

/// Where the agents spawned in the session of id `id` ([`session_id`])
/// are recorded: in imux's own database (`agents/ID.json` in the state
/// folder with no keychain).
fn record_in(place: &Place, id: &str) -> Slot {
    place.slot(RECORDS, id, &format!("agents/{id}.json"))
}

/// The record of session `id`'s agents deleted: the session ended on
/// purpose, or its layout was forgotten.
pub fn forget_record(place: &Place, id: &str) -> Result<(), String> {
    record_in(place, id).forget()
}

/// Removes the records but `own`'s (other sessions' agents, and those set
/// aside unreadable) not written in [`KEPT_FOR`]: the sessions they were
/// kept for are gone. A session's record goes only when its records may
/// ([`imux_kernel::kept::may_forget`]): never one a saved layout names,
/// whose agents' panes, brought back gated, would wait for it however old,
/// nor a live session's.
fn sweep_records(place: &Place, own: &str) {
    let state = place.folder();
    let since = |at_ms| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH + Duration::from_millis(at_ms))
            .unwrap_or_default()
    };
    // Asked of a keychain that is locked: another time.
    for (id, at_ms) in place.names(RECORDS).unwrap_or_default() {
        if id != own && since(at_ms) >= KEPT_FOR && imux_kernel::kept::may_forget(state, &id, false)
        {
            let _ = forget_record(place, &id);
        }
    }
    let Ok(entries) = std::fs::read_dir(state.join("agents")) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let name = path.file_name().and_then(|name| name.to_str());
        // In the database now, and the person's to delete.
        if path.extension().is_some_and(|ext| ext == "moved") {
            continue;
        }
        // A file of this user's, never a link followed.
        let old = std::fs::symlink_metadata(&path).is_ok_and(|meta| {
            meta.is_file()
                && meta
                    .modified()
                    .is_ok_and(|at| at.elapsed().is_ok_and(|since| since >= KEPT_FOR))
        });
        // One set aside (`ID.json.…`) is read by nothing: age is enough.
        let forgettable = name
            .and_then(|name| name.strip_suffix(".json"))
            .is_none_or(|id| id != own && imux_kernel::kept::may_forget(state, id, false));
        if old && forgettable {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The session's id (`session_id` of `session.metrics`): random, given
/// as it started, kept through renames. None from a build that does not
/// say (its agents then kept by no record), or one not plainly an id.
fn session_id(session: &mut Session) -> Option<String> {
    let mut metrics = session.call("session.metrics", json!({}));
    // Asked for again while it is slow to answer: busy starting.
    for _ in 0..4 {
        if metrics.is_ok() || session.gone() {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        metrics = session.call("session.metrics", json!({}));
    }
    let metrics = metrics
        .map_err(|err| imux_kernel::complain!("imux agents: which session this is: {err}"))
        .ok()?;
    let id = metrics["session_id"].as_str()?;
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| id.to_owned())
}

/// The agents' record: nothing when there is none. A file that does not
/// read (or is not a record) is set aside ([`imux_kernel::dirs::set_unreadable_aside`]), and said so,
/// never written over: none when it could not be set aside, or the
/// database gives none back (a locked keychain).
fn read_record(record: &Slot) -> Option<Value> {
    let is_record = |text: &str| {
        let record = serde_json::from_str::<Value>(text).map_err(|err| err.to_string())?;
        if record["agents"].is_array() {
            Ok(())
        } else {
            Err("not a record of agents".to_owned())
        }
    };
    let read = || {
        let text = record.read_as(is_record)?;
        Ok(text.map_or(Value::Null, |text| {
            serde_json::from_str(&text).unwrap_or_default()
        }))
    };
    let why = match read() {
        Ok(record) => return Some(record),
        Err(why) => why,
    };
    let path = record.file();
    if !path.exists() {
        imux_kernel::complain!(
            "imux agents: their record: {why}: kept by none until started again"
        );
        return None;
    }
    match imux_kernel::dirs::set_unreadable_aside(path) {
        Ok(aside) => {
            imux_kernel::complain!(
                "imux agents: {}: {why}: set aside as {}",
                path.display(),
                aside.display()
            );
            read()
                .map_err(|why: String| imux_kernel::complain!("imux agents: their record: {why}"))
                .ok()
        }
        Err(moved) => {
            imux_kernel::complain!(
                "imux agents: {}: {why}; not set aside ({moved}): not written over",
                path.display()
            );
            None
        }
    }
}

/// An agent a record names, its pane found as it was left.
#[derive(Debug, PartialEq, Eq)]
struct Recorded {
    name: String,
    pane: u32,
    title: String,
    cli: String,
    profile: Profile,
    prompt: String,
    worktree: Option<(PathBuf, PathBuf, String)>,
    /// How its program ended, if it has: as the record says, else as
    /// its pane shows.
    exit: Option<Exit>,
    /// The record says it ended: never run again.
    ended: bool,
    /// When it started, as far as this program can tell time back.
    started: Instant,
    /// Its state and why, as recorded when it ended.
    state: Option<State>,
    because: Option<String>,
    /// Its pane is there still (one that ended may have had it closed).
    here: bool,
    /// Its CLI's session, its tokens read from there.
    session: Option<String>,
}

/// The agents `record` names whose panes `listed` (`pane.list`) still
/// holds as they were: the pane of the number recorded, a terminal, of
/// the title recorded. The record is this session's own: it is kept by
/// the session's id ([`record_in`]).
fn recorded(record: &Value, listed: &[Value]) -> Vec<Recorded> {
    let words = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|word| word.as_str().map(str::to_owned))
            .collect()
    };
    let mut found = Vec::new();
    for agent in record["agents"].as_array().into_iter().flatten() {
        let (Some(name), Some(pane), Some(title), Some(cli)) = (
            agent["agent"].as_str(),
            agent["pane"]
                .as_u64()
                .and_then(|pane| u32::try_from(pane).ok()),
            agent["title"].as_str(),
            agent["cli"].as_str(),
        ) else {
            continue;
        };
        if check_name(name).is_err() {
            continue;
        }
        let listed = listed.iter().find(|listed| {
            listed["pane"].as_u64() == Some(u64::from(pane))
                && listed["kind"] == "terminal"
                && listed["title"].as_str() == Some(title)
        });
        // One that ended is kept, its pane there or not: its end is the
        // record's, never a pane's brought back that has not run it.
        let ended = agent["ended"] == true;
        let started = agent["started_ms"]
            .as_u64()
            .map(|at| Duration::from_millis(now_ms().saturating_sub(at)))
            .and_then(|ago| Instant::now().checked_sub(ago))
            .unwrap_or_else(Instant::now);
        if listed.is_none() && !ended {
            continue;
        }
        let code = |value: &Value| value.as_u64().and_then(|code| u32::try_from(code).ok());
        let exit = if ended {
            Some(Exit(code(&agent["exit_code"])))
        } else {
            listed
                .map(|listed| &listed["status"])
                .filter(|status| status["exited"] == true)
                .map(|status| Exit(code(&status["exit_code"])))
        };
        let state = ended.then(|| match agent["state"].as_str() {
            Some("done") => State::Done,
            _ => State::Failed,
        });
        let worktree = match words(&agent["worktree"])[..] {
            [ref path, ref repo, ref base] => {
                Some((PathBuf::from(path), PathBuf::from(repo), base.clone()))
            }
            _ => None,
        };
        found.push(Recorded {
            name: name.to_owned(),
            pane,
            title: title.to_owned(),
            cli: cli.to_owned(),
            profile: Profile {
                command: words(&agent["command"]),
                waiting: words(&agent["waiting"]),
                working: words(&agent["working"]),
                usage: (agent["usage"] == "claude").then_some(Usage::Claude),
            },
            prompt: agent["prompt"].as_str().unwrap_or_default().to_owned(),
            worktree,
            exit,
            ended,
            started,
            state,
            because: agent["because"].as_str().map(str::to_owned),
            here: listed.is_some(),
            session: agent["session"].as_str().map(str::to_owned),
        });
    }
    found
}

/// `text`, at most `most` bytes of it, cut at a character.
fn truncate(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_owned();
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… ({} more bytes)", &text[..end], text.len() - end)
}

/// `imux agents ARGS` (`args` its words, the first the program's name).
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = Cli::parse_from(args);
    let run = || -> Result<(), String> {
        let settings = settings(cli.settings.as_ref())?;
        let target = cli.session.clone();
        let imux = imux_program(cli.imux.clone());
        let mut session = Session::join(&imux, target.as_deref(), "agents", &[RENAMED])?;
        let record = session_id(&mut session)
            .zip(Place::here())
            .map(|(id, place)| {
                sweep_records(&place, &id);
                record_in(&place, &id)
            });
        let mut agents = Agents {
            session,
            streams: Streams::new(&imux, target.as_deref()),
            imux,
            target,
            settings,
            known: BTreeMap::new(),
            next: 0,
            record,
            removed_tokens: 0,
            gated: Vec::new(),
            gated_until: Instant::now(),
        };
        // The fleet's sources are asked for an agent on a node.
        imux_fleet::end_with_sources()?;
        let served = agents.serve();
        imux_fleet::stop_sources();
        served
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            imux_kernel::complain!("imux agents: {err}");
            ExitCode::FAILURE
        }
    }
}

/// An agent spawned, as `agent.spawn` answers and `:agent` says it:
/// read as itself, never back out of the JSON it is sent as (a name
/// shown in that JSON's quotes).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spawned {
    /// Its name.
    agent: String,
    /// Its pane.
    pane: u32,
    /// Its worktree's folder, if it has one.
    worktree: Option<String>,
    /// Its command has no `{prompt}`, and it was started without the one
    /// given.
    unprompted: bool,
}

/// Said of an agent started without its prompt.
const UNPROMPTED: &str = "its command has no {prompt}: it was started without the prompt";

impl Spawned {
    /// As `agent.spawn` answers.
    fn to_value(&self) -> Value {
        let mut value =
            json!({ "agent": self.agent, "pane": self.pane, "worktree": self.worktree });
        if self.unprompted {
            value["warning"] = json!(UNPROMPTED);
        }
        value
    }
}

impl std::fmt::Display for Spawned {
    /// As `:agent` says it: `agent claude-1 in pane 3`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "agent {} in pane {}", self.agent, self.pane)?;
        if self.unprompted {
            write!(f, " ({UNPROMPTED})")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A CLI that redraws the same screen as it waits is still; a
    /// spinner's turn is not.
    #[test]
    fn a_screen_drawn_again_the_same_is_still_and_a_changed_one_is_not() {
        let mut still = None;
        assert_eq!(still_for(&mut still, "Do you want?"), Duration::ZERO);
        std::thread::sleep(Duration::from_millis(30));
        assert!(still_for(&mut still, "Do you want?") >= Duration::from_millis(30));
        assert_eq!(
            still_for(&mut still, "✻ Baking…"),
            Duration::ZERO,
            "changed"
        );
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(
            still_for(&mut still, "✽ Baking…"),
            Duration::ZERO,
            "the spinner turned"
        );
    }

    #[test]
    fn an_agents_name_is_a_folders_and_a_branchs() {
        for good in ["claude-1", "fix_tests", "v2.1"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
        for bad in [
            "", "a b", "../x", "a/b", ".hidden", "-x", "x.lock", "a..b", "x.",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_agent_recorded_as_ended_stays_ended_whatever_its_pane_shows() {
        let record = json!({
            "agents": [{
                "agent": "done1", "pane": 4, "title": "agent done1", "cli": "command",
                "command": [], "waiting": [], "prompt": "p",
                "state": "done", "ended": true, "exit_code": 0,
            }, {
                "agent": "closed", "pane": 5, "title": "agent closed", "cli": "command",
                "command": [], "waiting": [], "prompt": "p",
                "state": "failed", "because": "over its time budget", "ended": true,
                "exit_code": null,
            }, {
                "agent": "runs", "pane": 6, "title": "agent runs", "cli": "command",
                "command": [], "waiting": [], "prompt": "p",
                "state": "working", "ended": false, "exit_code": null,
                "started_ms": now_ms() - 1500,
            }],
        });
        // Brought back: its pane a wrapper at its gate, not exited.
        let pane = |pane: u32, title: &str| json!({ "pane": pane, "kind": "terminal", "title": title, "status": { "exited": false } });
        let listed = [pane(4, "agent done1"), pane(6, "agent runs")];
        let found = recorded(&record, &listed);
        assert_eq!(found.len(), 3, "{found:?}");
        let done = &found[0];
        assert!(done.ended && done.here);
        assert_eq!(
            done.exit,
            Some(Exit(Some(0))),
            "the record's, not the pane's"
        );
        assert_eq!(done.state, Some(State::Done));
        let closed = &found[1];
        assert!(closed.ended && !closed.here, "kept, its pane gone");
        assert_eq!(closed.state, Some(State::Failed));
        assert_eq!(closed.because.as_deref(), Some("over its time budget"));
        let runs = &found[2];
        assert!(!runs.ended && runs.exit.is_none() && runs.state.is_none());
        // Its time goes on from when it began.
        assert!(runs.started.elapsed() >= Duration::from_millis(1500));
    }

    #[test]
    fn only_the_panes_an_agents_record_names_are_taken_on() {
        let record = json!({
            "agents": [{
                "agent": "bob", "pane": 4, "title": "agent bob", "cli": "command",
                "command": ["mytool", "{prompt}"], "waiting": ["Proceed?"],
                "prompt": "fix it", "worktree": ["/w/bob", "/repo", "abc"],
            }, {
                "agent": "gone", "pane": 5, "title": "agent gone", "cli": "claude",
                "command": [], "waiting": [], "prompt": "",
            }],
        });
        let pane = |pane: u32, title: &str| json!({ "pane": pane, "kind": "terminal", "title": title, "status": {} });
        // A pane only titled as an agent's, never recorded: not taken.
        let listed = [pane(4, "agent bob"), pane(7, "agent eve")];
        let found = recorded(&record, &listed);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].name, "bob");
        assert_eq!(found[0].pane, 4);
        assert_eq!(found[0].profile.waiting, ["Proceed?"], "its profile kept");
        assert_eq!(found[0].profile.command, ["mytool", "{prompt}"]);
        assert_eq!(found[0].prompt, "fix it");
        assert_eq!(
            found[0].worktree,
            Some(("/w/bob".into(), "/repo".into(), "abc".to_owned()))
        );
        // Its pane's number given to another pane, or renamed: not taken.
        assert_eq!(recorded(&record, &[pane(4, "agent bobby")]), []);
        assert_eq!(recorded(&record, &[pane(9, "agent bob")]), []);
        // No record: none.
        assert_eq!(recorded(&Value::Null, &listed), []);
    }

    #[test]
    fn a_record_that_does_not_read_is_set_aside_never_written_over() {
        let dir = std::env::temp_dir().join(format!("imux-agents-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let record = record_in(&Place::files(&dir), "abc");
        let (path, dir) = (record.file().to_owned(), dir.join("agents"));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        // None yet: nothing, nothing set aside.
        assert_eq!(read_record(&record), Some(Value::Null));
        // Each set aside under a name of its own: a second never
        // written over the first.
        let bads = [
            ("{not json", "abc.json.unreadable"),
            (r#"{"something": "else"}"#, "abc.json.unreadable-2"),
            ("[]", "abc.json.unreadable-3"),
        ];
        for (bad, _) in bads {
            assert!(std::fs::write(&path, bad).is_ok());
            assert_eq!(read_record(&record), Some(Value::Null), "{bad}");
            assert!(!path.exists(), "{bad}: moved away");
        }
        for (bad, aside) in bads {
            assert_eq!(
                std::fs::read_to_string(dir.join(aside)).ok().as_deref(),
                Some(bad),
                "kept as it was"
            );
        }
        let good = json!({ "agents": [] });
        assert!(std::fs::write(&path, good.to_string()).is_ok());
        assert_eq!(read_record(&record), Some(good));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_agent_says_the_name_bare() {
        let spawned = Spawned {
            agent: "claude-1".to_owned(),
            pane: 3,
            worktree: None,
            unprompted: false,
        };
        assert_eq!(spawned.to_string(), "agent claude-1 in pane 3");
        assert_eq!(
            spawned.to_value(),
            json!({ "agent": "claude-1", "pane": 3, "worktree": null })
        );
        let spawned = Spawned {
            unprompted: true,
            ..spawned
        };
        assert_eq!(spawned.to_value()["warning"], UNPROMPTED);
        assert!(spawned.to_string().ends_with("without the prompt)"));
    }
    #[test]
    fn other_sessions_records_long_left_are_removed() {
        let state = std::env::temp_dir().join(format!("imux-agents-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let dir = state.join("agents");
        assert!(std::fs::create_dir_all(&dir).is_ok());
        assert!(std::fs::create_dir_all(state.join("ids")).is_ok());
        // A saved layout names session `named`; session `live` runs.
        assert!(std::fs::write(state.join("g4.json"), r#"{"id":"named"}"#).is_ok());
        let live = std::fs::File::create(state.join("ids/live.lock"));
        let live = live.unwrap_or_else(|err| panic!("{err}"));
        assert!(live.try_lock().is_ok());
        let week = std::time::SystemTime::now() - Duration::from_hours(8 * 24);
        for name in [
            "own.json",
            "old.json",
            "old.json.unreadable",
            "old.json.moved",
            "new.json",
            "named.json",
            "live.json",
        ] {
            assert!(std::fs::write(dir.join(name), "{}").is_ok());
            if name != "new.json" {
                let file = std::fs::File::options().write(true).open(dir.join(name));
                assert!(file.and_then(|file| file.set_modified(week)).is_ok());
            }
        }
        sweep_records(&Place::files(&state), "own");
        assert!(dir.join("own.json").exists(), "this session's");
        assert!(dir.join("new.json").exists(), "written lately");
        assert!(!dir.join("old.json").exists());
        assert!(!dir.join("old.json.unreadable").exists());
        assert!(dir.join("old.json.moved").exists(), "the person's");
        assert!(dir.join("named.json").exists(), "a saved layout names it");
        assert!(dir.join("live.json").exists(), "its session runs");
        drop(live);
        let _ = std::fs::remove_dir_all(&state);
    }
}
