//! End to end: plans run by `imux-dag` in a real session (use case U1).
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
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

#[test]
fn a_pipeline_streams_stdout_through_a_filter_and_stderr_apart() {
    let session = Session::start("dag-pipes");
    let warnings = session.dir.join("warnings.log");
    let out = session.plan(&format!(
        r#"
        [task.produce]
        run = "for i in $(seq 1 30); do echo line-$i; done; echo careful >&2"
        [task.filter]
        run = "grep 7"
        [[pipe]]
        from = "produce.stdout"
        to = "filter.input"
        eof = true
        [[pipe]]
        from = "filter.output"
        to = "-"
        match = "line-"
        [[pipe]]
        from = "produce.stderr"
        to = "file:{}"
        "#,
        warnings.display()
    ));
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    let piped: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("line-"))
        .collect();
    assert_eq!(piped, ["line-7", "line-17", "line-27"], "{said}");
    assert_eq!(
        std::fs::read_to_string(&warnings).unwrap_or_default(),
        "careful\n"
    );
}

#[test]
fn a_source_tried_again_keeps_its_readers_input_open() {
    let session = Session::start("dag-retry-pipe");
    let marker = session.dir.join("tried");
    let out = session.plan(&format!(
        r#"
        [task.produce]
        run = "if [ -e {marker} ]; then echo line-again; else touch {marker}; echo line-first; exit 1; fi"
        retry = 1
        [task.filter]
        run = "grep line-"
        [[pipe]]
        from = "produce.stdout"
        to = "filter.input"
        eof = true
        [[pipe]]
        from = "filter.output"
        to = "-"
        match = "line-"
        "#,
        marker = marker.display()
    ));
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    // The first run's failure did not end the filter's input: what the
    // second run wrote reached it, and its end ended the filter.
    let piped: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("line-"))
        .collect();
    assert_eq!(piped, ["line-first", "line-again"], "{said}");
}

#[test]
fn a_reader_tried_again_after_its_source_ended_is_given_its_input_again() {
    let session = Session::start("dag-retry-reader");
    let marker = session.dir.join("read");
    let out = session.plan(&format!(
        r#"
        [task.produce]
        run = "seq 3"
        [task.consume]
        run = "if [ -e {marker} ]; then sed s/^/got-/; else touch {marker}; cat >/dev/null; exit 1; fi"
        retry = 1
        timeout = "20s"
        [[pipe]]
        from = "produce.stdout"
        to = "consume.input"
        eof = true
        [[pipe]]
        from = "consume.output"
        to = "-"
        match = "got-"
        "#,
        marker = marker.display()
    ));
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    // Its second run had all the source wrote, and its end.
    let piped: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("got-"))
        .collect();
    assert_eq!(piped, ["got-1", "got-2", "got-3"], "{said}");
}

#[test]
fn a_reader_tried_again_through_two_filtered_pipes_is_given_each_line_once() {
    let session = Session::start("dag-retry-two");
    let marker = session.dir.join("read");
    let out = session.plan(&format!(
        r#"
        [task.produce]
        run = "printf 'a1\\nb1\\n'"
        [task.consume]
        run = "if [ -e {marker} ]; then sed s/^/got-/; else touch {marker}; cat >/dev/null; exit 1; fi"
        retry = 1
        timeout = "20s"
        [[pipe]]
        from = "produce.stdout"
        to = "consume.input"
        match = "a"
        eof = true
        [[pipe]]
        from = "produce.stdout"
        to = "consume.input"
        match = "b"
        eof = true
        [[pipe]]
        from = "consume.output"
        to = "-"
        match = "got-"
        "#,
        marker = marker.display()
    ));
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    let mut piped: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("got-"))
        .collect();
    piped.sort_unstable();
    assert_eq!(piped, ["got-a1", "got-b1"], "{said}");
}

#[test]
fn an_approval_gate_waits_for_a_person() {
    let session = Session::start("dag-approve");
    let file = session.dir.join("plan.toml");
    std::fs::write(
        &file,
        "[settings]\nkeep = false\n[task.deploy]\nrun = \"true\"\napprove = \"Deploy?\"\n[task.after]\nrun = \"true\"\nneeds = [\"deploy\"]\n",
    )
    .unwrap();
    let dag = PathBuf::from(env!("CARGO_BIN_EXE_imux-dag"));
    let child = Command::new(&dag)
        .args(["-t", &session.name, file.to_str().unwrap()])
        .env("IMUX_DIR", session.dir.join("run"))
        .env("XDG_STATE_HOME", session.dir.join("state"))
        .env("XDG_CONFIG_HOME", session.dir.join("config"))
        .env("IMUX_BIN", imux_bin())
        .env_remove("IMUX")
        .env_remove("IMUX_SESSION")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // The question is put in a pane of its own; a person answers yes.
    let mut asked = None;
    for _ in 0..100 {
        let listed = session.run(&imux_bin(), &["panes", "-t", &session.name, "--json"]);
        let panes: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap_or_default();
        asked = panes.as_array().and_then(|panes| {
            panes
                .iter()
                .find(|pane| {
                    pane["title"]
                        .as_str()
                        .is_some_and(|title| title.starts_with("approve"))
                })
                .and_then(|pane| pane["pane"].as_u64())
        });
        if asked.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let pane = asked.unwrap().to_string();
    let typed = session.run(
        &imux_bin(),
        &["send-keys", "-t", &session.name, "-p", &pane, "y"],
    );
    assert!(typed.status.success(), "{typed:?}");
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("ok    deploy: approved") && said.contains("done  after"),
        "{said}"
    );
}

#[test]
fn every_run_s_end_reaches_a_subscriber() {
    use std::io::BufRead as _;
    let session = Session::start("dag-ends");
    let file = session.dir.join("ends");
    let mut command = Command::new(imux_bin());
    command
        .args([
            "subscribe",
            "-t",
            "dag-ends",
            "--ready",
            "-n",
            "6",
            "dag.run",
        ])
        .env("IMUX_DIR", session.dir.join("run"))
        .env("XDG_STATE_HOME", session.dir.join("state"))
        .env("XDG_CONFIG_HOME", session.dir.join("config"))
        .env_remove("IMUX")
        .env_remove("IMUX_SESSION")
        .stdin(std::process::Stdio::null())
        .stdout(std::fs::File::create(&file).unwrap())
        .stderr(std::process::Stdio::piped());
    let mut subscriber = command.spawn().unwrap();
    let mut said = String::new();
    std::io::BufReader::new(subscriber.stderr.take().unwrap())
        .read_line(&mut said)
        .unwrap();
    assert_eq!(said, "ready\n");
    // Each run's last word (its end) is sent as the plan's process goes:
    // never lost with it.
    for _ in 0..3 {
        let _ = session.plan(
            r#"
            [settings]
            keep = false
            [task.a]
            run = "true"
            [task.b]
            run = "false"
            needs = ["a"]
            "#,
        );
    }
    let ended = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        matches!(subscriber.try_wait(), Ok(Some(_)))
    });
    let _ = subscriber.kill();
    let ends = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(ended, "three runs, each its start and end: {ends}");
    assert_eq!(ends.matches("failed").count(), 3, "{ends}");
}
