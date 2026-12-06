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

fn imux_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_imux-agents")).with_file_name("imux")
}

struct Session {
    dir: PathBuf,
}

impl Session {
    fn imux(&self, args: &[&str]) -> std::process::Output {
        Command::new(imux_bin())
            .args(args)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output()
            .unwrap()
    }

    fn call(&self, method: &str, params: &str) -> Result<serde_json::Value, String> {
        let out = self.imux(&["call", "-t", "agents", method, params]);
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
        let _ = self.imux(&["kill", "-t", "agents"]);
        let _ = std::fs::remove_dir_all(&self.dir);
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
    let session = Session { dir };
    assert!(
        session
            .imux(&["new", "-s", "agents", "-d"])
            .status
            .success()
    );
    (session, repo, agent, pusher)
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
