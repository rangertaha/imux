//! End to end: plans run by `imux-dag` in a real session (use case U1).
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::PathBuf;
use std::process::{Command, Output};

/// The `imux` built beside this package's `imux-dag`.
fn imux_bin() -> PathBuf {
    let dag = PathBuf::from(env!("CARGO_BIN_EXE_imux-dag"));
    let imux = dag.with_file_name("imux");
    assert!(imux.is_file(), "build imux first: cargo build -p imux");
    imux
}

struct Session {
    name: String,
    dir: PathBuf,
}

impl Session {
    fn start(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-dag-e2e-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let session = Self {
            name: name.to_owned(),
            dir,
        };
        let out = session.run(&imux_bin(), &["new", "-s", name, "-d"]);
        assert!(out.status.success(), "the session starts: {out:?}");
        session
    }

    fn run(&self, program: &PathBuf, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env("IMUX_BIN", imux_bin())
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output()
            .unwrap()
    }

    /// Runs plan `text` with `imux-dag`: its output and status.
    fn plan(&self, text: &str) -> Output {
        let file = self.dir.join("plan.toml");
        std::fs::write(&file, text).unwrap();
        let dag = PathBuf::from(env!("CARGO_BIN_EXE_imux-dag"));
        self.run(&dag, &["-t", &self.name, file.to_str().unwrap()])
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.run(&imux_bin(), &["kill", "-t", &self.name]);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_plan_runs_by_dependency_and_succeeds() {
    let session = Session::start("dag-ok");
    let out = session.plan(
        r#"
        [settings]
        parallel = 2
        keep = false
        [task.a]
        run = "true"
        [task.b]
        run = "test -n \"$IMUX_DAG_TASK\""
        needs = ["a"]
        [task.c]
        run = "true"
        needs = ["a"]
        [task.d]
        run = "true"
        needs = ["b", "c"]
        "#,
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    let order: Vec<&str> = said
        .lines()
        .filter_map(|line| line.strip_prefix("start "))
        .map(|line| line.split_whitespace().next().unwrap_or_default())
        .collect();
    assert_eq!(order.first(), Some(&"a"));
    assert_eq!(order.last(), Some(&"d"));
    assert_eq!(said.matches("done  ").count(), 4, "{said}");
}

#[test]
fn failures_retry_skip_and_time_out() {
    let session = Session::start("dag-fail");
    let out = session.plan(
        r#"
        [settings]
        on_failure = "continue"
        keep = false
        [task.a]
        run = "true"
        [task.flaky]
        run = "exit 7"
        needs = ["a"]
        retry = 1
        [task.after]
        run = "true"
        needs = ["flaky"]
        [task.slow]
        run = "sleep 30"
        needs = ["a"]
        timeout = "1s"
        [task.other]
        run = "true"
        needs = ["a"]
        "#,
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "a failure fails the run: {said}");
    assert!(
        said.contains("flaky in pane") && said.contains("(attempt 2)"),
        "{said}"
    );
    assert!(said.contains("FAIL  flaky: exit 7\n"), "{said}");
    assert!(said.contains("skip  after: needs flaky"), "{said}");
    assert!(said.contains("time  slow"), "{said}");
    assert!(said.contains("done  other"), "{said}");
}
