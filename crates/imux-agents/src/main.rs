//! `imux-agents`: AI agents in imux panes, as an extension of a session's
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
use std::time::{Duration, Instant};

use clap::Parser;
use imux_agents::{Exit, Profile, Settings, State, command, look};
use imux_kernel::FromKernel;
use imux_kernel::ToKernel;
use imux_kernel::client::{Session, imux_program};
use serde_json::{Value, json};

/// How often the agents' screens are looked at.
const LOOK: Duration = Duration::from_millis(500);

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
}

/// The extension.
struct Agents {
    session: Session,
    settings: Settings,
    known: BTreeMap<String, Agent>,
    next: u32,
}

/// Why an agent stopped by its time budget failed.
const OVER_BUDGET: &str = "over its time budget";

/// Whether `name` does for an agent: a folder's name and a branch's.
fn check_name(name: &str) -> Result<(), String> {
    let fine = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['.', '-'])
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

/// `git -C dir ARGS`: its output, or why not.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|err| format!("git: {err}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
    } else {
        Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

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
    fn spawn(&mut self, params: &Value) -> Result<Value, String> {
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
        let prompt = params::text(params, "prompt")?.unwrap_or_default();
        let (cli, profile) = self.profile_of(params)?;
        let mut run = command(&profile, &prompt);
        run.extend(params::words(params, "args")?);
        if run.is_empty() {
            return Err("nothing to run".to_owned());
        }
        let named = params::text(params, "name")?;
        if let Some(name) = &named {
            check_name(name)?;
        }
        self.next += 1;
        let mut name = named
            .clone()
            .unwrap_or_else(|| format!("{cli}-{}", self.next));
        if self.known.contains_key(&name) {
            return Err(format!("there is an agent {name} already"));
        }
        // On another server: over ssh, from the fleet's inventory, in the
        // folder named there (no worktree: that is the server's).
        let node = params::text(params, "node")?;
        let given_cwd = params::text(params, "cwd")?;
        let remote = node.is_some();
        if let Some(node) = &node {
            let fleet = imux_fleet::load_default()?;
            run = fleet.remote(node, &run, given_cwd.as_deref())?;
        }
        let cwd = given_cwd.filter(|_| !remote).map_or_else(
            || std::env::current_dir().unwrap_or_default(),
            PathBuf::from,
        );
        // Asked for, a worktree that cannot be made is an error, not the
        // agent run in the person's own checkout; by the settings, only
        // where there is a repository.
        let asked = params::maybe(params, "worktree")?;
        let wanted = !remote
            && asked.unwrap_or(self.settings.worktrees)
            && (asked.is_some() || git(&cwd, &["rev-parse", "--show-toplevel"]).is_ok());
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
                        self.next += 1;
                        name = format!("{cli}-{}", self.next);
                    }
                    Err(err) => return Err(format!("no worktree for {name}: {err}")),
                }
            }
        } else {
            None
        };
        let dir = worktree.as_ref().map_or(cwd, |(path, _, _)| path.clone());
        let opened = self.session.call(
            "pane.open",
            json!({
                "command": run,
                "cwd": dir.display().to_string(),
                "name": format!("agent {name}{}", node.as_deref().map_or_else(String::new, |node| format!(" on {node}"))),
                "hold": true,
                "env": { "IMUX_AGENT": name },
            }),
        );
        let opened = match opened {
            Ok(opened) => opened,
            Err(err) => {
                // Nothing runs in it: it goes.
                if let Some((path, repo, _)) = &worktree {
                    Self::drop_worktree(repo, path, &name);
                }
                return Err(err);
            }
        };
        let pane = opened["pane"]
            .as_u64()
            .and_then(|pane| u32::try_from(pane).ok())
            .ok_or("pane.open gave no pane")?;
        self.known.insert(
            name.clone(),
            Agent {
                cli,
                profile,
                prompt,
                pane,
                worktree: worktree.clone(),
                started: Instant::now(),
                state: State::Working,
                because: None,
                exit: None,
                answered: None,
            },
        );
        let _ = self
            .session
            .publish("agent.spawned", json!({ "agent": name, "pane": pane }));
        self.bar();
        Ok(json!({
            "agent": name,
            "pane": pane,
            "worktree": worktree.map(|(path, _, _)| path.display().to_string()),
        }))
    }

    /// A worktree for agent `name` of the repository `cwd` is in: its
    /// path, the repository, the commit it begins at.
    fn worktree(cwd: &Path, name: &str) -> Result<(PathBuf, PathBuf, String), String> {
        let repo = PathBuf::from(git(cwd, &["rev-parse", "--show-toplevel"])?);
        let base = git(&repo, &["rev-parse", "HEAD"])?;
        let folder = repo.file_name().map_or_else(
            || "repo".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let path = worktrees_dir()?.join(folder).join(name);
        let branch = format!("imux/agent/{name}");
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                &path.display().to_string(),
                "HEAD",
            ],
        )?;
        Ok((path, repo, base))
    }

    /// Takes away agent `name`'s worktree at `path` of `repo`, and its
    /// branch, as far as it can.
    fn drop_worktree(repo: &Path, path: &Path, name: &str) {
        let _ = git(
            repo,
            &["worktree", "remove", "--force", &path.display().to_string()],
        );
        let _ = git(repo, &["branch", "-D", &format!("imux/agent/{name}")]);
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
        })
    }

    /// Answers call `method` with `params` from a caller of `role`.
    fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "agent.spawn" => self.spawn(params),
            "agent.list" => Ok(Value::Array(
                self.known
                    .iter()
                    .map(|(name, agent)| Self::about(name, agent))
                    .collect(),
            )),
            "agent.read" => {
                let (_, agent) = self.agent(params)?;
                let pane = agent.pane;
                let scrollback = params::count(params, "scrollback")?.unwrap_or(200);
                self.session.call(
                    "pane.read",
                    json!({ "pane": pane, "scrollback": scrollback }),
                )
            }
            "agent.answer" => {
                let (name, agent) = self.agent(params)?;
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
                self.session
                    .call("pane.type", json!({ "pane": pane, "text": text }))?;
                Ok(json!({ "agent": name }))
            }
            "agent.stop" => {
                let (name, agent) = self.agent(params)?;
                let pane = agent.pane;
                self.session
                    .call("pane.keys", json!({ "pane": pane, "keys": ["Ctrl+c"] }))?;
                Ok(json!({ "agent": name }))
            }
            "agent.result" => {
                let (name, agent) = self.agent(params)?;
                let pane = agent.pane;
                let about = Self::about(&name, agent);
                let changes = agent.worktree.as_ref().map(|(path, _, base)| {
                    json!({
                        "status": git(path, &["status", "--porcelain"]).unwrap_or_default(),
                        "stat": git(path, &["diff", "--stat", base]).unwrap_or_default(),
                        "diff": git(path, &["diff", base]).map(|diff| truncate(&diff, 200_000)).unwrap_or_default(),
                    })
                });
                let output = self
                    .session
                    .call("pane.read", json!({ "pane": pane, "scrollback": 100 }))
                    .map(|read| read["text"].clone())
                    .unwrap_or_default();
                Ok(json!({ "agent": about, "output": output, "changes": changes }))
            }
            "agent.remove" => {
                // Every parameter read before anything is taken away.
                let delete = params::flag(params, "delete_worktree")?;
                let (name, agent) = self.agent(params)?;
                let pane = agent.pane;
                let worktree = agent.worktree.clone();
                let _ = self.session.call("pane.close", json!({ "pane": pane }));
                // Forgotten whatever the clean-up finds: a worktree gone
                // already (deleted by hand) is told, never an agent left
                // that cannot be removed.
                self.known.remove(&name);
                self.bar();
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
                let spawned = self.spawn(&json!({ "prompt": prompt }))?;
                Ok(Value::from(format!(
                    "agent {} in pane {}",
                    spawned["agent"], spawned["pane"]
                )))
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
        let budget = self.settings.budget().ok().flatten();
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
            let quiet = Duration::from_millis(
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
            let seen = look(&self.settings, &agent.profile, &screen, quiet, exit);
            agent.exit = exit;
            // Past its budget: a failure, told once, and stopped: Ctrl+c
            // each look until its program ends (some CLIs want two), still
            // counted as running until then.
            let over = agent.because.as_deref() == Some(OVER_BUDGET);
            if over
                || (exit.is_none()
                    && budget.is_some_and(|budget| agent.started.elapsed() >= budget))
            {
                if exit.is_none() {
                    let _ = self
                        .session
                        .call("pane.keys", json!({ "pane": pane, "keys": ["Ctrl+c"] }));
                }
                if !over {
                    agent.state = State::Failed;
                    agent.because = Some(OVER_BUDGET.to_owned());
                    changed = true;
                    let _ = self.session.publish(
                        "agent.failed",
                        json!({ "agent": name, "pane": pane, "because": OVER_BUDGET }),
                    );
                }
                continue;
            }
            // Answered by the settings, once a screen.
            if let Some(answer) = &seen.answer
                && agent.answered.as_deref() != Some(screen.as_str())
            {
                agent.answered = Some(screen.clone());
                let _ = self.session.call(
                    "pane.type",
                    json!({ "pane": pane, "text": format!("{answer}\r") }),
                );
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
            }
        }
        if changed {
            self.bar();
        }
    }

    /// The bar's segment: how many agents are in each state.
    fn bar(&mut self) {
        let mut counts: BTreeMap<State, usize> = BTreeMap::new();
        for agent in self.known.values() {
            *counts.entry(agent.state).or_default() += 1;
        }
        let text = if counts.is_empty() {
            String::new()
        } else {
            let parts: Vec<String> = counts
                .iter()
                .map(|(state, n)| match state {
                    State::NeedsPerson => format!("{n} NEED YOU"),
                    state => format!("{n} {}", state.name()),
                })
                .collect();
            format!("agents: {}", parts.join(", "))
        };
        let _ = self
            .session
            .call("bar.set", json!({ "segment": "agents", "text": text }));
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
        self.session.send(&ToKernel::Provide {
            methods: methods.iter().map(|&method| method.to_owned()).collect(),
        })?;
        self.session.call(
            "command.register",
            json!({ "name": "agent", "help": "starts an AI agent on a prompt: agent PROMPT" }),
        )?;
        let mut looked = Instant::now();
        loop {
            match self.session.next(LOOK) {
                Some(FromKernel::Call {
                    id, method, params, ..
                }) => {
                    let result = self.call(&method, &params);
                    self.session.send(&ToKernel::Reply { id, result })?;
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
                self.watch();
            }
        }
    }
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    let run = || -> Result<(), String> {
        let settings = settings(cli.settings.as_ref())?;
        let target = cli
            .session
            .clone()
            .or_else(|| std::env::var("IMUX_SESSION").ok());
        let session = Session::join(
            &imux_program(cli.imux.clone()),
            target.as_deref(),
            "agents",
            &[],
        )?;
        let mut agents = Agents {
            session,
            settings,
            known: BTreeMap::new(),
            next: 0,
        };
        agents.serve()
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("imux-agents: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agents_name_is_a_folders_and_a_branchs() {
        for good in ["claude-1", "fix_tests", "v2.1"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
        for bad in ["", "a b", "../x", "a/b", ".hidden", "-x", "x.lock", "a..b"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }
}
