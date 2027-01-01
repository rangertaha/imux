//! End to end (use case U4): agents in a session's panes, spawned in
//! worktrees, watched, answered, their results collected.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::{Path, PathBuf};
use std::process::Command;

use imux_kernel::keychain::Keychain;
use imux_state::Place;

fn imux_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_imux-agents")).with_file_name("imux")
}

struct Session {
    dir: PathBuf,
    /// Its name now.
    name: String,
}

impl Session {
    fn imux(&self, args: &[&str]) -> std::process::Output {
        Command::new(imux_bin())
            .args(args)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            // Claude Code's files: the test's own, never the person's.
            .env("CLAUDE_CONFIG_DIR", self.dir.join("claude"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output()
            .unwrap()
    }

    fn call(&self, method: &str, params: &str) -> Result<serde_json::Value, String> {
        let out = self.imux(&["call", "-t", &self.name, method, params]);
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Waits up to ten seconds for agent `name` to be in `state`.
    fn wait_for(&self, name: &str, state: &str) {
        for _ in 0..200 {
            if let Ok(agents) = self.call("agent.list", "{}")
                && agents.as_array().is_some_and(|agents| {
                    agents
                        .iter()
                        .any(|a| a["agent"] == name && a["state"] == state)
                })
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!(
            "agent {name} never {state}: {:?}",
            self.call("agent.list", "{}")
        );
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.imux(&["kill", "-t", &self.name]);
        kill_left(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Every process started with folder `dir`'s `IMUX_DIR` (a session's
/// server whose `imux kill` failed, the programs in its panes), killed:
/// never a server left running over a folder deleted.
fn kill_left(dir: &Path) {
    let mark = format!("IMUX_DIR={}", dir.join("run").display());
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        let started_here = std::fs::read(entry.path().join("environ"))
            .is_ok_and(|environ| environ.split(|b| *b == 0).any(|var| var == mark.as_bytes()));
        if started_here && pid != std::process::id() {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
        }
    }
}

fn script(dir: &Path, name: &str, text: &str) -> String {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.display().to_string()
}

/// A session with the agents extension, a git repository, and two
/// agent scripts: one that asks to edit, one that wants to push.
fn setup() -> (Session, PathBuf, String, String) {
    setup_as("agents", "")
}

/// A session in a folder of its own (`name` in its name), the agents' settings
/// `settings`.
fn setup_as(name: &str, settings: &str) -> (Session, PathBuf, String, String) {
    let dir = std::env::temp_dir().join(format!("imux-{name}-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(dir.join("config/imux/extensions")).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("notes.txt"), "base\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-qm",
        "init",
    ]);
    let agent = script(
        &dir,
        "agent.sh",
        "#!/bin/sh\necho \"on: $1\"\nsleep 0.3\nprintf 'Do you want to make this edit? (y/n) '\nread a\n[ \"$a\" = y ] && echo edited >> notes.txt\n",
    );
    let pusher = script(
        &dir,
        "pusher.sh",
        "#!/bin/sh\nprintf 'run git push origin main? '\nread a\n",
    );
    std::fs::write(
        dir.join("config/imux/extensions/agents.toml"),
        format!(
            "command = [{}]\nrole = \"operator\"\n",
            serde_json::Value::from(env!("CARGO_BIN_EXE_imux-agents"))
        ),
    )
    .unwrap();
    std::fs::write(dir.join("config/imux/agents.toml"), settings).unwrap();
    let session = Session {
        dir,
        name: "agents".to_owned(),
    };
    assert!(
        session
            .imux(&["new", "-s", "agents", "-d"])
            .status
            .success()
    );
    (session, repo, agent, pusher)
}

#[test]
#[cfg(unix)]
fn a_name_whose_worktree_could_not_be_made_is_free_again() {
    use std::os::unix::fs::PermissionsExt as _;
    if Command::new("git").arg("--version").output().is_err() {
        return;
    }
    let (session, repo, agent, _) = setup_as("again", "");
    // The checkout done, but failed by the repository's own hook.
    let hook = repo.join(".git/hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho no-room >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let spawn = || {
        let asked = serde_json::json!({
            "prompt": "x", "command": [agent, "{prompt}"],
            "cwd": repo.display().to_string(), "name": "again",
        });
        session.call("agent.spawn", &asked.to_string())
    };
    let refused = (0..100)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            spawn().err().filter(|why| why.contains("no-room"))
        })
        .unwrap();
    assert!(refused.contains("no-room"), "{refused}");
    std::fs::remove_file(&hook).unwrap();
    let spawned = spawn();
    assert!(spawned.is_ok(), "{spawned:?}");
}

#[test]
fn an_agent_works_in_its_worktree_waits_is_answered_and_its_diff_is_kept() {
    if Command::new("git").arg("--version").output().is_err() {
        return;
    }
    let (session, repo, agent, pusher) = setup();
    // The extension joins as the session starts.
    let mut spawned = Err(String::new());
    for _ in 0..100 {
        spawned = session.call(
            "agent.spawn",
            &serde_json::json!({
                "prompt": "tidy", "command": [agent, "{prompt}"],
                "cwd": repo.display().to_string(), "name": "tidy",
            })
            .to_string(),
        );
        if spawned.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let spawned = spawned.unwrap();
    assert!(spawned["worktree"].as_str().unwrap().ends_with("tidy"));
    session.wait_for("tidy", "waiting");
    session
        .call("agent.answer", r#"{"agent":"tidy","text":"y"}"#)
        .unwrap();
    session.wait_for("tidy", "done");
    // Ended, it takes no answer, and is stopped already.
    let refused = session
        .call("agent.answer", r#"{"agent":"tidy","text":"y"}"#)
        .unwrap_err();
    assert!(refused.contains("has ended"), "{refused}");
    session.call("agent.stop", r#"{"agent":"tidy"}"#).unwrap();
    let result = session.call("agent.result", r#"{"agent":"tidy"}"#).unwrap();
    assert!(
        result["changes"]["diff"]
            .as_str()
            .unwrap()
            .contains("+edited"),
        "{result}"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("notes.txt")).unwrap(),
        "base\n",
        "the worktree, not the repo"
    );
    // What only a person may answer is not answered for them.
    session
        .call(
            "agent.spawn",
            &serde_json::json!({
                "prompt": "ship", "command": [pusher], "name": "ship", "worktree": false,
                "cwd": repo.display().to_string(),
            })
            .to_string(),
        )
        .unwrap();
    session.wait_for("ship", "needs-person");
    let told = session.call("notice.list", "{}").unwrap();
    assert!(
        told["notices"].as_array().unwrap().iter().any(|notice| {
            notice["level"] == "warn"
                && notice["text"]
                    .as_str()
                    .unwrap()
                    .starts_with("ship needs you: ")
        }),
        "{told}"
    );
    // A worktree on a node is none: refused, never left out unsaid.
    let refused = session
        .call(
            "agent.spawn",
            r#"{"prompt":"x","command":["true"],"node":"web1","worktree":true}"#,
        )
        .unwrap_err();
    assert!(
        refused.contains("no worktree is made on a node"),
        "{refused}"
    );
    let refused = session
        .call("agent.answer", r#"{"agent":"ship","text":"y"}"#)
        .unwrap_err();
    assert!(refused.contains("waits for a person"), "{refused}");
}

#[test]
fn an_agent_past_its_budget_that_ignores_ctrl_c_has_its_pane_closed() {
    let (session, repo, _, _) = setup_as("budget", "time_budget = \"1s\"\n");
    let mut spawned = Err(String::new());
    for _ in 0..100 {
        spawned = session.call(
            "agent.spawn",
            &serde_json::json!({
                "prompt": "stay",
                "command": ["sh", "-c", "trap '' INT; sleep 60"],
                "cwd": repo.display().to_string(), "name": "stay",
            })
            .to_string(),
        );
        if spawned.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let pane = spawned.unwrap()["pane"].as_u64().unwrap();
    session.wait_for("stay", "failed");
    // Ctrl+c a grace long, then its pane closed: no slot held for ever.
    let gone = (0..300).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        session.call("pane.list", "{}").is_ok_and(|panes| {
            !panes
                .as_array()
                .into_iter()
                .flatten()
                .any(|listed| listed["pane"].as_u64() == Some(pane))
        })
    });
    assert!(gone, "its pane closed");
}

/// A CLI that keeps its session as Claude Code does: two replies of 600
/// tokens each, written to the session file `--session-id` names, then
/// it stays, deaf to Ctrl+c.
fn token_spender(dir: &Path) -> String {
    script(
        dir,
        "spender.sh",
        "#!/bin/sh\n[ \"$1\" = --session-id ] || exit 3\nf=\"$CLAUDE_CONFIG_DIR/projects/p/$2.jsonl\"\nmkdir -p \"${f%/*}\"\nfor id in m1 m2; do\n  printf '{\"type\":\"assistant\",\"message\":{\"id\":\"%s\",\"usage\":{\"input_tokens\":100,\"output_tokens\":500}}}\\n' $id >> \"$f\"\n  sleep 2\ndone\ntrap '' INT\nsleep 60\n",
    )
}

/// The settings for a CLI `spender` read as Claude Code is, `budgets`
/// added.
fn spender_settings(spender: &str, budgets: &str) -> String {
    format!(
        "{budgets}[profile.spender]\ncommand = [{}, \"{{prompt}}\"]\nusage = \"claude\"\n",
        serde_json::Value::from(spender)
    )
}

/// Agent `name`'s entry in `agent.list`.
fn listed(session: &Session, name: &str) -> serde_json::Value {
    session
        .call("agent.list", "{}")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["agent"] == name)
        .cloned()
        .unwrap()
}

#[test]
fn an_agent_past_its_token_budget_is_stopped_its_tokens_read_from_its_cli() {
    let dir = std::env::temp_dir().join(format!("imux-tokens-spender-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let spender = token_spender(&dir);
    let (session, repo, _, _) = setup_as(
        "tokens",
        &spender_settings(&spender, "token_budget = 1000\n"),
    );
    spawn(
        &session,
        &serde_json::json!({
            "cli": "spender", "prompt": "go", "name": "spends",
            "cwd": repo.display().to_string(), "worktree": false,
        }),
    )
    .unwrap();
    session.wait_for("spends", "failed");
    let agent = listed(&session, "spends");
    assert_eq!(agent["because"], "over its token budget", "{agent}");
    assert_eq!(agent["tokens"]["total"], 1200, "{agent}");
    assert_eq!(agent["tokens"]["output"], 1000, "{agent}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn past_the_agents_token_budget_every_agent_stops_and_no_more_start() {
    let dir = std::env::temp_dir().join(format!("imux-total-spender-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let spender = token_spender(&dir);
    let (session, repo, _, _) = setup_as(
        "total",
        &spender_settings(&spender, "total_token_budget = 1000\n"),
    );
    let params = |name: &str| {
        serde_json::json!({
            "cli": "spender", "prompt": "go", "name": name,
            "cwd": repo.display().to_string(), "worktree": false,
        })
    };
    spawn(&session, &params("first")).unwrap();
    // One that uses none: stopped too, the budget being all of theirs.
    spawn(
        &session,
        &serde_json::json!({
            "command": ["sh", "-c", "trap '' INT; sleep 60"], "prompt": "p",
            "name": "idle", "cwd": repo.display().to_string(), "worktree": false,
        }),
    )
    .unwrap();
    session.wait_for("first", "failed");
    session.wait_for("idle", "failed");
    assert_eq!(
        listed(&session, "idle")["because"],
        "over the agents' token budget"
    );
    let refused = spawn(&session, &params("second")).unwrap_err();
    assert!(refused.contains("total_token_budget = 1000"), "{refused}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Spawns an agent with `params`, tried until the extension serves.
fn spawn(session: &Session, params: &serde_json::Value) -> Result<serde_json::Value, String> {
    for _ in 0..100 {
        match session.call("agent.spawn", &params.to_string()) {
            Err(err) if err.contains("no method") || err.contains("no agents") => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            done => return done,
        }
    }
    Err("the agents extension never served".to_owned())
}

#[test]
fn agents_left_running_by_the_last_extension_are_taken_on_and_counted() {
    let (session, repo, _, _) = setup_as("adopt", "max_agents = 1\n");
    let cwd = repo.display().to_string();
    spawn(
        &session,
        &serde_json::json!({
            "prompt": "stay", "command": ["sleep", "60"], "cwd": cwd,
            "name": "stay", "worktree": false,
        }),
    )
    .unwrap();
    // A pane of the person's own, only titled as an agent's.
    session
        .call(
            "pane.open",
            r#"{"command": ["sleep", "300"], "name": "agent bob"}"#,
        )
        .unwrap();
    // The extension stopped and started again: the agent still runs.
    assert!(
        session
            .imux(&["agents", "stop", "-t", "agents"])
            .status
            .success()
    );
    assert!(
        session
            .imux(&["agents", "start", "-t", "agents"])
            .status
            .success()
    );
    session.wait_for("stay", "working");
    // Taken on as it was spawned (its prompt kept); the person's pane is
    // never taken for an agent, nor stopped as one.
    let listed = session.call("agent.list", "{}").unwrap();
    let names: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|agent| agent["agent"].as_str())
        .collect();
    assert_eq!(names, ["stay"], "{listed}");
    assert_eq!(listed[0]["prompt"], "stay");
    assert!(
        session
            .call("agent.stop", r#"{"agent": "bob"}"#)
            .unwrap_err()
            .contains("no agent bob")
    );
    let refused = spawn(
        &session,
        &serde_json::json!({
            "prompt": "more", "command": ["sleep", "60"], "cwd": cwd,
            "name": "more", "worktree": false,
        }),
    )
    .unwrap_err();
    assert!(refused.contains("max_agents = 1"), "{refused}");
}

#[test]
fn agents_are_taken_on_after_the_session_is_renamed() {
    let (mut session, repo, _, _) = setup_as("renamed", "");
    let cwd = repo.display().to_string();
    spawn(
        &session,
        &serde_json::json!({
            "prompt": "stay", "command": ["sleep", "60"], "cwd": cwd,
            "name": "stay", "worktree": false,
        }),
    )
    .unwrap();
    let out = session.imux(&["rename", "-t", "agents", "agents.b"]);
    assert!(out.status.success(), "{out:?}");
    session.name = "agents.b".to_owned();
    // The extension goes on, told the new name: an agent spawned now has
    // its gate opened by it.
    let marker = repo.join("after-rename");
    spawn(
        &session,
        &serde_json::json!({
            "prompt": "after", "command": ["touch", marker.display().to_string()],
            "cwd": cwd, "name": "after", "worktree": false,
        }),
    )
    .unwrap();
    session.wait_for("after", "done");
    assert!(marker.exists());
    // Started again by hand: the agent is still its own, and still is
    // once more.
    for _ in 0..2 {
        assert!(
            session
                .imux(&["agents", "stop", "-t", "agents.b"])
                .status
                .success()
        );
        assert!(
            session
                .imux(&["agents", "start", "-t", "agents.b"])
                .status
                .success()
        );
        session.wait_for("stay", "working");
    }
}

#[test]
fn a_prompt_past_what_one_argument_may_be_is_refused_at_once() {
    let (session, repo, agent, _) = setup_as("long", "");
    // Given on stdin: on a command line it is too long for `imux call`.
    let params = serde_json::json!({
        "prompt": "x".repeat(200 * 1024), "command": [agent, "{prompt}"],
        "cwd": repo.display().to_string(), "worktree": false,
    });
    let mut refused = String::new();
    for _ in 0..100 {
        use std::io::Write as _;
        let mut child = Command::new(imux_bin())
            .args(["call", "-t", "agents", "agent.spawn", "-"])
            .env("IMUX_DIR", session.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", session.dir.join("state"))
            .env(
                "IMUX_KEYCHAIN_DIR",
                session.dir.join("state").join("keychain"),
            )
            .env("XDG_CONFIG_HOME", session.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(params.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(!out.status.success(), "refused");
        refused = String::from_utf8_lossy(&out.stderr).into_owned();
        if !refused.contains("no method") && !refused.contains("no agents") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(refused.contains("the prompt is 204800 bytes"), "{refused}");
    assert_eq!(
        session.call("agent.list", "{}").unwrap(),
        serde_json::json!([]),
        "nothing started"
    );
}

/// The texts of `kind` in the session's database.
fn kept(session: &Session, kind: &'static str) -> Vec<String> {
    let place = Place::of(&session.dir.join("state/imux"), |state| {
        Some(Keychain::Folder(state.parent()?.join("keychain")))
    });
    let names = place.names(kind).unwrap();
    let read = |(name, _): (String, u64)| place.slot(kind, &name, "none").read().unwrap();
    names.into_iter().filter_map(read).collect()
}

/// The agents records the session's extension keeps.
fn records(session: &Session) -> Vec<String> {
    let folder = session.dir.join("state/imux/agents");
    let files = std::fs::read_dir(folder).map_or(0, Iterator::count);
    assert_eq!(files, 0, "in the database alone");
    kept(session, "agents")
}

/// Whether the session's saved layout has `text` in it.
fn saved_with(session: &Session, text: &str) -> bool {
    kept(session, "layout")
        .iter()
        .any(|saved| saved.contains(text))
}

#[test]
fn an_agents_record_is_kept_only_while_there_are_agents() {
    let (session, repo, _, _) = setup_as("record", "");
    for _ in 0..100 {
        if session.call("agent.list", "{}").is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(
        records(&session),
        Vec::<String>::new(),
        "none spawned: none"
    );
    spawn(
        &session,
        &serde_json::json!({
            "prompt": "stay", "command": ["sleep", "60"], "cwd": repo.display().to_string(),
            "name": "stay", "worktree": false,
        }),
    )
    .unwrap();
    assert_eq!(records(&session).len(), 1);
    session
        .call("agent.remove", r#"{"agent": "stay"}"#)
        .unwrap();
    assert_eq!(
        records(&session),
        Vec::<String>::new(),
        "the last removed: none"
    );
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn an_agent_is_taken_on_after_its_session_crashed_and_came_back() {
    let (session, repo, _, _) = setup_as("crash", "");
    let ran = repo.join("ran");
    spawn(
        &session,
        &serde_json::json!({
            "prompt": "stay", "cwd": repo.display().to_string(), "name": "stay",
            "command": ["sh", "-c", format!("echo ran >> '{}'; sleep 60", ran.display())],
            "worktree": false,
        }),
    )
    .unwrap();
    session.wait_for("stay", "working");
    for _ in 0..200 {
        if saved_with(&session, "stay") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // The server killed: the parent of its first pane's shell.
    let panes = session.call("pane.list", "{}").unwrap();
    let shell = panes
        .as_array()
        .unwrap()
        .iter()
        .find(|pane| pane["pane"] == 1)
        .and_then(|pane| pane["status"]["pid"].as_u64())
        .unwrap();
    let stat = std::fs::read_to_string(format!("/proc/{shell}/stat")).unwrap();
    let server = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(1))
        .unwrap()
        .to_owned();
    assert!(
        Command::new("kill")
            .args(["-9", &server])
            .status()
            .unwrap()
            .success()
    );
    for _ in 0..200 {
        if session.call("pane.list", "{}").is_err() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // Brought back from its layout: the same session to its agents
    // extension, which takes the agent on and lets its pane run.
    assert!(
        session
            .imux(&["new", "-s", "agents", "-d"])
            .status
            .success()
    );
    session.wait_for("stay", "working");
    for _ in 0..200 {
        if std::fs::read_to_string(&ran).is_ok_and(|text| text == "ran\nran\n") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(
        std::fs::read_to_string(&ran).unwrap(),
        "ran\nran\n",
        "run again, as a pane brought back is"
    );
}

/// Kills session `session`'s server, as a crash would (the parent of
/// its first pane's shell), and waits for it to be gone.
fn crash(session: &Session) {
    let panes = session.call("pane.list", "{}").unwrap();
    let shell = panes
        .as_array()
        .unwrap()
        .iter()
        .find(|pane| pane["pane"] == 1)
        .and_then(|pane| pane["status"]["pid"].as_u64())
        .unwrap();
    let stat = std::fs::read_to_string(format!("/proc/{shell}/stat")).unwrap();
    let server = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(1))
        .unwrap()
        .to_owned();
    assert!(
        Command::new("kill")
            .args(["-9", &server])
            .status()
            .unwrap()
            .success()
    );
    for _ in 0..200 {
        if session.call("pane.list", "{}").is_err() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn an_agent_that_ended_is_never_run_again_after_a_crash() {
    let (session, repo, _, _) = setup_as("ended", "");
    let log = repo.join("agentlog");
    spawn(
        &session,
        &serde_json::json!({
            "prompt": "once", "cwd": repo.display().to_string(), "name": "once",
            "command": ["sh", "-c", format!("date >> '{}'", log.display())],
            "worktree": false,
        }),
    )
    .unwrap();
    session.wait_for("once", "done");
    // Its end recorded, and the layout saved with its pane.
    let ended = || {
        records(&session)
            .iter()
            .any(|record| record.contains("\"ended\":true"))
    };
    for _ in 0..200 {
        if ended() && saved_with(&session, "agent once") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(ended(), "its end recorded");
    crash(&session);
    assert!(
        session
            .imux(&["new", "-s", "agents", "-d"])
            .status
            .success()
    );
    session.wait_for("once", "done");
    // Long enough for a pane let run to have run.
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(
        std::fs::read_to_string(&log).unwrap().lines().count(),
        1,
        "run once, never again"
    );
    session.wait_for("once", "done");
}
