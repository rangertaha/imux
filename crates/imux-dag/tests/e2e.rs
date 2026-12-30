//! End to end: plans run by `imux-dag` in a real session (use case U1).
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::PathBuf;
use std::process::{Command, Output};

use imux_kernel::keychain::Keychain;
use imux_state::Place;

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

/// Writes a config into session folder `dir` that switches dag on: it
/// is off by default.
fn dag_on(dir: &std::path::Path) {
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::write(dir.join("config/imux/config"), "service dag on\n").unwrap();
}

impl Session {
    fn start(name: &str) -> Self {
        Self::started(name, true)
    }

    /// A session as a config without `service dag on` leaves it: dag off.
    fn start_off(name: &str) -> Self {
        Self::started(name, false)
    }

    fn started(name: &str, on: bool) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-dag-e2e-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        if on {
            dag_on(&dir);
        }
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
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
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
        kill_left(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Every process started with folder `dir`'s `IMUX_DIR` (a session's
/// server whose `imux kill` failed, the programs in its panes), killed:
/// never a server left running over a folder deleted.
fn kill_left(dir: &std::path::Path) {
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
fn dag_switched_off_by_default_runs_nothing_and_says_how_to_switch_it_on() {
    let session = Session::start_off("dag-off");
    let mark = session.dir.join("ran");
    let out = session.plan(&format!("[task.a]\nrun = \"touch '{}'\"\n", mark.display()));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(said.contains("service dag on"), "{said}");
    assert!(!mark.exists(), "no task ran");
    // Started from the command line, or enabled: refused, or said.
    let out = session.run(&imux_bin(), &["dag", "start", "-t", "dag-off"]);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("service dag on"),
        "{out:?}"
    );
    // Switched on in the config, read again: it runs.
    dag_on(&session.dir);
    let out = session.run(&imux_bin(), &["reload", "-t", "dag-off"]);
    assert!(out.status.success(), "{out:?}");
    let out = session.plan(&format!(
        "[settings]\nkeep = false\n[task.a]\nrun = \"touch '{}'\"\n",
        mark.display()
    ));
    assert!(out.status.success(), "{out:?}");
    assert!(mark.exists(), "the task ran");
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

/// A task that cannot start: what needs it is said to be skipped, as
/// after one that ran and failed.
#[test]
fn what_needs_a_task_that_cannot_start_is_said_skipped() {
    let session = Session::start("dag-unstarted");
    let out = session.plan(
        r#"
        [settings]
        on_failure = "continue"
        keep = false
        [task.a]
        run = "true"
        cwd = "/no/such/folder"
        [task.b]
        run = "true"
        needs = ["a"]
        [task.c]
        run = "true"
        needs = ["b"]
        "#,
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("FAIL  a: not started"), "{said}");
    for name in ["b", "c"] {
        assert!(said.contains(&format!("skip  {name}: needs a")), "{said}");
    }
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
fn a_reader_fed_by_two_keeps_its_input_open_while_one_is_tried_again() {
    let session = Session::start("dag-retry-pair");
    let marker = session.dir.join("tried");
    let out = session.plan(&format!(
        r#"
        [task.a]
        run = "if [ -e {marker} ]; then echo a-again; else touch {marker}; echo a-first; exit 1; fi"
        retry = 1
        [task.b]
        run = "sleep 3; echo b-late"
        [task.consume]
        run = "sed s/^/got-/"
        timeout = "30s"
        [[pipe]]
        from = "a.stdout"
        to = "consume.input"
        eof = true
        [[pipe]]
        from = "b.stdout"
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
    let told = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}\n{told}");
    // a's second run over, b still running: the reader's input stays
    // open, so what b writes after reaches it, and b's end ends it.
    let got: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("got-"))
        .collect();
    assert!(got.contains(&"got-b-late"), "{said}");
    assert!(got.contains(&"got-a-again"), "{said}");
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
fn a_reader_tried_again_is_given_more_than_the_pipes_hold_and_its_end() {
    let session = Session::start("dag-retry-much");
    let marker = session.dir.join("read");
    let out = session.plan(&format!(
        r#"
        [task.produce]
        run = "seq 800000"
        [task.consume]
        run = "if [ -e {marker} ]; then echo got-$(wc -l); else touch {marker}; cat >/dev/null; exit 1; fi"
        retry = 1
        timeout = "60s"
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
    let piped: Vec<String> = said
        .lines()
        .filter(|line| line.starts_with("got-"))
        .map(|line| line.split_whitespace().collect::<String>())
        .collect();
    assert_eq!(piped, ["got-800000"], "{said}");
}

#[test]
fn a_reader_that_read_nothing_is_given_all_of_it_when_tried_again() {
    let session = Session::start("dag-retry-unread");
    let marker = session.dir.join("tried");
    let out = session.plan(&format!(
        r#"
        [task.produce]
        run = "seq 800000"
        [task.consume]
        run = "if [ -e {marker} ]; then echo got-$(wc -l); else touch {marker}; sleep 1; exit 1; fi"
        retry = 1
        timeout = "60s"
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
    let piped: Vec<String> = said
        .lines()
        .filter(|line| line.starts_with("got-"))
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(piped, ["got-800000"], "{said}");
}

/// A plan whose reader fails once, after `first`, and counts what it is
/// given when tried again: what the run said, and whether it went well.
#[cfg(target_os = "linux")]
fn counted_again(name: &str, produce: &str, first: &str) -> (String, bool) {
    let session = Session::start(name);
    let marker = session.dir.join("tried");
    let out = session.plan(&format!(
        r#"
        [task.produce]
        run = "{produce}"
        [task.consume]
        run = "if [ -e {marker} ]; then echo got-$(wc -l); else touch {marker}; {first}; exit 1; fi"
        retry = 1
        timeout = "90s"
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
    let said = [out.stdout, out.stderr].concat();
    (
        String::from_utf8_lossy(&said).into_owned(),
        out.status.success(),
    )
}

#[test]
#[cfg(target_os = "linux")]
fn a_reader_tried_again_early_is_given_all_however_much() {
    // 24 MB, past what is kept, most of it after the second try.
    let produce = "seq 1000000 1100000; sleep 3; seq 1000000 3900000";
    let (said, well) = counted_again("dag-retry-early", produce, "sleep 1");
    assert!(well, "{said}");
    assert!(said.contains("got-3000002"), "{said}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_reader_tried_again_too_late_to_be_given_all_fails_the_run() {
    let produce = "seq 1000000 3900000; sleep 1";
    let (said, well) = counted_again("dag-retry-late", produce, "wc -l >/dev/null");
    assert!(!well, "{said}");
    assert!(said.contains("carried more than 16 MiB"), "{said}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_slow_reader_is_given_every_line_of_a_fast_writer() {
    let session = Session::start("dag-slow-reader");
    let out = session.plan(
        r#"
        [task.produce]
        run = "seq 1000000 1900000 | sed -u ''"
        [task.consume]
        run = "sleep 8; echo got-$(wc -l)"
        timeout = "90s"
        [[pipe]]
        from = "produce.stdout"
        to = "consume.input"
        eof = true
        [[pipe]]
        from = "consume.output"
        to = "-"
        match = "got-"
        "#,
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("got-900001"), "{said}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_pipe_into_a_full_disk_is_said_and_fails_the_run() {
    let session = Session::start("dag-full");
    let out = session.plan(
        r#"
        [task.produce]
        run = "echo kept"
        [[pipe]]
        from = "produce.stdout"
        to = "file:/dev/full"
        "#,
    );
    assert!(!out.status.success(), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("/dev/full: No space left"), "{said}");
}

#[test]
fn a_reader_tried_again_through_a_pipe_written_twice_is_given_it_twice_as_it_ran() {
    let session = Session::start("dag-retry-twice");
    let marker = session.dir.join("read");
    let pipe = "[[pipe]]\nfrom = \"produce.stdout\"\nto = \"consume.input\"\neof = true\n";
    let out = session.plan(&format!(
        r#"
        [task.produce]
        run = "seq 2"
        [task.consume]
        run = "if [ -e {marker} ]; then sed s/^/got-/; else touch {marker}; cat >/dev/null; exit 1; fi"
        retry = 1
        timeout = "20s"
{pipe}{pipe}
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
    assert_eq!(piped, ["got-1", "got-1", "got-2", "got-2"], "{said}");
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
        .env("IMUX_DIE_WITH", std::process::id().to_string())
        .env("XDG_STATE_HOME", session.dir.join("state"))
        .env(
            "IMUX_KEYCHAIN_DIR",
            session.dir.join("state").join("keychain"),
        )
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
        .env("IMUX_DIE_WITH", std::process::id().to_string())
        .env("XDG_STATE_HOME", session.dir.join("state"))
        .env(
            "IMUX_KEYCHAIN_DIR",
            session.dir.join("state").join("keychain"),
        )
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

impl Session {
    /// A client attached at 100 by 30, as a terminal would: the tiling
    /// sized, so a pane may find no room. What it is sent is read and
    /// let go of, for as long as the test runs.
    fn attach(&self) {
        use std::io::{Read as _, Write as _};
        let mut client = std::os::unix::net::UnixStream::connect(
            self.dir.join("run").join(format!("{}.sock", self.name)),
        )
        .unwrap();
        let attach = br#"{"Attach":{"cols":100,"rows":30}}"#;
        let mut frame = vec![1];
        frame.extend_from_slice(&u32::try_from(attach.len()).unwrap().to_be_bytes());
        frame.extend_from_slice(attach);
        client.write_all(&frame).unwrap();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while matches!(client.read(&mut buffer), Ok(read) if read > 0) {}
        });
        wait_for("the client attached", || {
            let views = self.run(&imux_bin(), &["views", "-t", &self.name]);
            String::from_utf8_lossy(&views.stdout).contains("1 attached")
        });
    }

    /// `imux call` in the session: its answer, or why not.
    fn call(&self, method: &str, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let out = self.run(
            &imux_bin(),
            &["call", "-t", &self.name, method, &params.to_string()],
        );
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// `imux-dag --serve` started for the session, and waited for.
    fn serve(&self) -> std::process::Child {
        self.serve_dying_at("")
    }

    /// A dag extension that stops itself, as a kill would, at `point`
    /// of its first task's start (none when empty): debug builds only.
    fn serve_dying_at(&self, point: &str) -> std::process::Child {
        let dag = PathBuf::from(env!("CARGO_BIN_EXE_imux-dag"));
        let child = Command::new(dag)
            .args(["--serve", "-t", &self.name])
            .env("IMUX_DAG_TEST_DIE_AT", point)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env("IMUX_BIN", imux_bin())
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        wait_for("the dag extension serves", || {
            self.call("command.dag", &serde_json::json!({ "args": "" }))
                .is_err_and(|err| err.contains("which plan"))
        });
        child
    }

    /// The session's panes.
    fn panes(&self) -> Vec<serde_json::Value> {
        self.call("pane.list", &serde_json::json!({}))
            .unwrap()
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
}

/// Waits, ten seconds at most, for `done`.
fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("{what}: not in time");
}

#[test]
fn more_tasks_than_cards_fit_all_run_their_panes_kept() {
    use std::fmt::Write as _;
    let session = Session::start("dag-room");
    session.attach();
    // keep and cards, as by default: every finished task's pane stays.
    let mut plan = String::from("[task.t0]\nrun = \"true\"\n");
    for n in 1..80 {
        let _ = write!(
            plan,
            "[task.t{n}]\nrun = \"true\"\nneeds = [\"t{}\"]\n",
            n - 1
        );
    }
    let out = session.plan(&plan);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert_eq!(said.matches("done  ").count(), 80, "{said}");
}

#[test]
fn a_served_plans_paths_are_taken_from_its_folder() {
    let session = Session::start("dag-paths");
    let plans = session.dir.join("plans");
    std::fs::create_dir_all(plans.join("sub")).unwrap();
    std::fs::write(
        plans.join("p.toml"),
        "[settings]\nkeep = false\n[task.a]\nrun = \"pwd; echo here\"\ncwd = \"sub\"\n\
         [[pipe]]\nfrom = \"a.stdout\"\nto = \"file:log.txt\"\n",
    )
    .unwrap();
    let mut serving = session.serve();
    // Named from a pane in the plans' folder, as `:dag p.toml` there.
    session
        .call(
            "command.dag",
            &serde_json::json!({ "args": "p.toml", "cwd": plans.display().to_string() }),
        )
        .unwrap();
    let log = plans.join("log.txt");
    wait_for("the task wrote its folder", || {
        std::fs::read_to_string(&log).is_ok_and(|text| text.contains("here"))
    });
    let _ = serving.kill();
    let _ = serving.wait();
    let text = std::fs::read_to_string(&log).unwrap();
    let here = std::fs::canonicalize(plans.join("sub")).unwrap();
    assert!(text.contains(&here.display().to_string()), "{text}");
}

#[test]
fn a_run_its_extension_left_is_ended_by_the_next() {
    use std::io::BufRead as _;
    let session = Session::start("dag-left");
    let plan = session.dir.join("slow.toml");
    std::fs::write(
        &plan,
        "[task.slow]\nrun = \"sleep 60\"\n[task.after]\nrun = \"true\"\nneeds = [\"slow\"]\n",
    )
    .unwrap();
    let mut serving = session.serve();
    session
        .call(
            "command.dag",
            &serde_json::json!({ "args": plan.display().to_string() }),
        )
        .unwrap();
    let running = |session: &Session| {
        session
            .panes()
            .iter()
            .any(|pane| pane["title"] == "slow" && pane["status"]["exited"] == false)
    };
    wait_for("the slow task runs", || running(&session));
    // The extension killed mid-run: nothing of it tells the run's end.
    serving.kill().unwrap();
    serving.wait().unwrap();
    let mut command = Command::new(imux_bin());
    command
        .args([
            "subscribe",
            "-t",
            "dag-left",
            "--ready",
            "-n",
            "1",
            "dag.run",
        ])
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
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut subscriber = command.spawn().unwrap();
    let mut said = String::new();
    std::io::BufReader::new(subscriber.stderr.take().unwrap())
        .read_line(&mut said)
        .unwrap();
    assert_eq!(said, "ready\n");
    // The next one ends it: its task stopped, the run told failed.
    let mut next = session.serve();
    wait_for("the task left running is stopped", || !running(&session));
    let ended = subscriber.wait_with_output().unwrap();
    let _ = next.kill();
    let _ = next.wait();
    let ended = String::from_utf8_lossy(&ended.stdout);
    assert!(
        ended.contains("failed") && ended.contains("ended mid-run"),
        "{ended}"
    );
}

#[test]
fn a_question_its_extension_left_is_closed_by_the_next() {
    let session = Session::start("dag-asked");
    let plan = session.dir.join("ask.toml");
    std::fs::write(
        &plan,
        "[task.deploy]\nrun = \"true\"\napprove = \"Deploy?\"\n",
    )
    .unwrap();
    let mut serving = session.serve();
    session
        .call(
            "command.dag",
            &serde_json::json!({ "args": plan.display().to_string() }),
        )
        .unwrap();
    let asked = |session: &Session| {
        session
            .panes()
            .iter()
            .any(|pane| pane["title"] == "approve deploy")
    };
    wait_for("the question is asked", || asked(&session));
    // Recorded just after it is shown.
    std::thread::sleep(std::time::Duration::from_millis(500));
    serving.kill().unwrap();
    serving.wait().unwrap();
    assert!(asked(&session), "still shown, no one left to hear it");
    let mut next = session.serve();
    wait_for("the question is taken away", || !asked(&session));
    let _ = next.kill();
    let _ = next.wait();
}

#[test]
#[cfg(debug_assertions)]
fn a_task_s_program_never_runs_in_a_pane_its_run_s_record_does_not_name() {
    // Killed as its task's pane is given (not yet recorded), and once
    // recorded (its gate not yet opened): either way the program has not
    // run, and the next dag extension closes the pane.
    for point in ["opened", "recorded"] {
        let session = Session::start(&format!("dag-die-{point}"));
        let marker = session.dir.join("ran");
        let plan = session.dir.join("slow.toml");
        std::fs::write(
            &plan,
            format!(
                "[task.slow]\nrun = \"touch '{}'; sleep 60\"\n",
                marker.display()
            ),
        )
        .unwrap();
        let mut dying = session.serve_dying_at(point);
        session
            .call(
                "command.dag",
                &serde_json::json!({ "args": plan.display().to_string() }),
            )
            .unwrap();
        wait_for("the extension stops", || {
            dying.try_wait().is_ok_and(|ended| ended.is_some())
        });
        let waiting = |session: &Session| {
            session
                .panes()
                .iter()
                .any(|pane| pane["title"] == "slow" && pane["status"]["exited"] == false)
        };
        assert!(waiting(&session), "{point}: its pane is open, at its gate");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!marker.exists(), "{point}: its program never ran");
        let mut next = session.serve();
        wait_for("the pane left is closed", || !waiting(&session));
        let _ = next.kill();
        let _ = next.wait();
        assert!(!marker.exists(), "{point}: nor ran as it closed");
    }
}

#[test]
fn a_run_left_before_the_session_was_renamed_is_ended_by_the_next_extension() {
    let mut session = Session::start("dag-ren1");
    let plan = session.dir.join("slow.toml");
    std::fs::write(&plan, "[task.slow]\nrun = \"sleep 60\"\n").unwrap();
    let mut serving = session.serve();
    session
        .call(
            "command.dag",
            &serde_json::json!({ "args": plan.display().to_string() }),
        )
        .unwrap();
    let running = |session: &Session| {
        session
            .panes()
            .iter()
            .any(|pane| pane["title"] == "slow" && pane["status"]["exited"] == false)
    };
    wait_for("the slow task runs", || running(&session));
    serving.kill().unwrap();
    serving.wait().unwrap();
    let out = session.run(&imux_bin(), &["rename", "-t", "dag-ren1", "dag-ren2"]);
    assert!(out.status.success(), "{out:?}");
    session.name = "dag-ren2".to_owned();
    // The next extension, the session's new name its own: the run left
    // under the old one ended all the same.
    let mut next = session.serve();
    wait_for("the task left running is stopped", || !running(&session));
    let _ = next.kill();
    let _ = next.wait();
}

#[test]
fn a_run_left_by_a_session_gone_never_closes_another_sessions_pane() {
    let first = Session::start("dag-gone1");
    let plan = first.dir.join("build.toml");
    std::fs::write(&plan, "[task.build]\nrun = \"sleep 60\"\n").unwrap();
    let mut serving = first.serve();
    first
        .call(
            "command.dag",
            &serde_json::json!({ "args": plan.display().to_string() }),
        )
        .unwrap();
    let build = |session: &Session| {
        session
            .panes()
            .iter()
            .find(|pane| pane["title"] == "build" && pane["status"]["exited"] == false)
            .and_then(|pane| pane["pane"].as_u64())
    };
    wait_for("the build task runs", || build(&first).is_some());
    let number = build(&first).unwrap();
    // The dag extension killed, then its session: the run's record left.
    serving.kill().unwrap();
    serving.wait().unwrap();
    let out = first.run(&imux_bin(), &["kill", "-t", "dag-gone1"]);
    assert!(out.status.success(), "{out:?}");
    // Another session, the person's own pane of that number named
    // `build`, as pane numbers start again in each session.
    let second = Session {
        name: "dag-gone2".to_owned(),
        dir: first.dir.clone(),
    };
    let out = second.run(&imux_bin(), &["new", "-s", "dag-gone2", "-d"]);
    assert!(out.status.success(), "{out:?}");
    let mut opened = 1;
    while opened < number {
        let name = if opened + 1 == number {
            "build"
        } else {
            "other"
        };
        let pane = second
            .call(
                "pane.open",
                &serde_json::json!({ "command": ["sleep", "60"], "name": name }),
            )
            .unwrap();
        opened = pane["pane"].as_u64().unwrap();
    }
    assert_eq!(build(&second), Some(number), "{:?}", second.panes());
    // Its dag extension leaves the person's pane alone.
    let mut next = second.serve();
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(build(&second), Some(number), "{:?}", second.panes());
    let _ = next.kill();
    let _ = next.wait();
}

#[test]
fn a_gated_task_killed_is_said_killed_and_its_summary_says_why() {
    let session = Session::start("dag-killed");
    // `pk` is split (a pipe reads its stdout): its pane runs it through
    // imux's wrapper, which dies of the signal its program died of.
    let out = session.plan(
        r#"
        [settings]
        on_failure = "continue"
        [task.pk]
        run = "kill -9 $$"
        [task.plain]
        run = "kill -9 $$"
        [[pipe]]
        from = "pk.stdout"
        to = "-"
        "#,
    );
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{said}");
    // The system's name for the signal: "Killed", or "Killed: 9" (macOS).
    assert!(said.contains("FAIL  pk: killed (Killed"), "{said}");
    assert!(said.contains("FAIL  plain: killed (Killed"), "{said}");
    let summary: Vec<&str> = said
        .lines()
        .filter(|line| line.starts_with("pk ") || line.starts_with("plain "))
        .collect();
    assert_eq!(summary.len(), 2, "{said}");
    for line in summary {
        assert!(line.contains("failed (killed (Killed"), "{said}");
    }
}

impl Session {
    /// A session whose dag extension it keeps running itself (as one
    /// enabled is), waited for.
    fn start_served(name: &str) -> Self {
        Self::served(name, true)
    }

    /// One with no keychain: its layout and its runs' records are files.
    fn start_served_in_files(name: &str) -> Self {
        Self::served(name, false)
    }

    fn served(name: &str, keychain: bool) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-dag-e2e-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        if !keychain {
            std::fs::create_dir_all(dir.join("state/keychain")).unwrap();
            std::fs::write(dir.join("state/keychain/NONE"), "").unwrap();
        }
        std::fs::create_dir_all(dir.join("config/imux/extensions")).unwrap();
        dag_on(&dir);
        std::fs::write(
            dir.join("config/imux/extensions/dag.toml"),
            format!(
                "command = [{}, \"--serve\"]\nrole = \"operator\"\n",
                serde_json::Value::from(env!("CARGO_BIN_EXE_imux-dag"))
            ),
        )
        .unwrap();
        let session = Self {
            name: name.to_owned(),
            dir,
        };
        session.begin();
        session
    }

    /// `imux new -s NAME -d`, its dag extension waited for.
    fn begin(&self) {
        let out = self.run(&imux_bin(), &["new", "-s", &self.name, "-d"]);
        assert!(out.status.success(), "the session starts: {out:?}");
        wait_for("the dag extension serves", || {
            self.call("command.dag", &serde_json::json!({ "args": "" }))
                .is_err_and(|err| err.contains("which plan"))
        });
    }

    /// `:dag FILE` for plan `text`, written to `file` in its folder.
    fn dag(&self, file: &str, text: &str) {
        let plan = self.dir.join(file);
        std::fs::write(&plan, text).unwrap();
        self.call(
            "command.dag",
            &serde_json::json!({ "args": plan.display().to_string() }),
        )
        .unwrap();
    }

    /// The texts of `kind` in its database.
    fn kept(&self, kind: &'static str) -> Vec<String> {
        let place = Place::of(&self.dir.join("state/imux"), |state| {
            Some(Keychain::Folder(state.parent()?.join("keychain")))
        });
        let read = |(name, _): (String, u64)| place.slot(kind, &name, "none").read().unwrap();
        let names = place.names(kind).unwrap();
        names.into_iter().filter_map(read).collect()
    }

    /// Whether a pane titled `title` runs.
    fn runs(&self, title: &str) -> bool {
        self.panes()
            .iter()
            .any(|pane| pane["title"] == title && pane["status"]["exited"] == false)
    }
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn a_run_cut_off_by_a_crash_is_ended_as_the_session_comes_back_never_run_again() {
    let session = Session::start_served("dag-crash");
    let ran = session.dir.join("ran");
    session.dag(
        "slow.toml",
        &format!(
            "[task.slow]\nrun = \"echo ran >> '{}'; sleep 60\"\n",
            ran.display()
        ),
    );
    wait_for("the slow task runs", || {
        session.runs("slow") && ran.exists()
    });
    // Its layout saved with the task's pane in it.
    wait_for("the layout is saved", || {
        session
            .kept("layout")
            .iter()
            .any(|text| text.contains("slow"))
    });
    let records = session.kept("dag");
    assert!(
        records.len() == 1 && records[0].contains("slow"),
        "its record, in the database: {records:?}"
    );
    // The server killed (no time to save or end anything): the parent of
    // its first pane's shell.
    let shell = session
        .panes()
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
    wait_for("the session is gone", || {
        session.call("pane.list", &serde_json::json!({})).is_err()
    });
    // Brought back from its layout: the same session to its dag
    // extension, which ends the run it finds left.
    session.begin();
    wait_for("the task's pane is closed", || !session.runs("slow"));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(
        std::fs::read_to_string(&ran).unwrap(),
        "ran\n",
        "its program never ran again"
    );
}

#[test]
fn a_run_goes_on_through_a_rename_and_runs_after_it_reach_the_new_name() {
    let mut session = Session::start_served("dag-ren3");
    // A session that has run no plan keeps no runs folder.
    let runs = session.dir.join("state/imux/dag/runs");
    assert!(
        std::fs::read_dir(&runs).map_or(true, |mut dir| dir.next().is_none()),
        "no folder before a run"
    );
    let said = session.dir.join("said");
    session.dag(
        "short.toml",
        &format!(
            "[task.short]\nrun = \"sleep 2; echo short >> '{}'\"\n",
            said.display()
        ),
    );
    wait_for("the short task runs", || session.runs("short"));
    let out = session.run(&imux_bin(), &["rename", "-t", "dag-ren3", "dag-ren4"]);
    assert!(out.status.success(), "{out:?}");
    session.name = "dag-ren4".to_owned();
    wait_for("the task finishes", || {
        std::fs::read_to_string(&said).is_ok_and(|text| text == "short\n")
    });
    wait_for("its pane says it ended well", || {
        session
            .panes()
            .iter()
            .any(|pane| pane["title"] == "short" && pane["status"]["exit_code"] == 0)
    });
    // A run begun after: its pane's gate reached by the new name.
    session.dag(
        "after.toml",
        &format!(
            "[task.after]\nrun = \"echo after >> '{}'\"\n",
            said.display()
        ),
    );
    wait_for("the run after the rename runs", || {
        std::fs::read_to_string(&said).is_ok_and(|text| text == "short\nafter\n")
    });
}

#[test]
fn a_layout_copied_and_started_takes_an_id_of_its_own_never_the_runs_of_the_first() {
    let session = Session::start_served_in_files("dag-twin");
    session.dag("slow.toml", "[task.slow]\nrun = \"sleep 60\"\n");
    wait_for("the slow task runs", || session.runs("slow"));
    let state = session.dir.join("state/imux");
    let saved = state.join("dag-twin.json");
    wait_for("the layout is saved", || {
        std::fs::read_to_string(&saved).is_ok_and(|text| text.contains("slow"))
    });
    std::fs::copy(&saved, state.join("dag-copy.json")).unwrap();
    let out = session.run(&imux_bin(), &["new", "-s", "dag-copy", "-d"]);
    assert!(out.status.success(), "{out:?}");
    let id = |name: &str| {
        let out = session.run(&imux_bin(), &["call", "-t", name, "session.metrics", "{}"]);
        assert!(out.status.success(), "{out:?}");
        let metrics: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        metrics["session_id"].as_str().unwrap().to_owned()
    };
    let (first, copy) = (id("dag-twin"), id("dag-copy"));
    assert_ne!(first, copy, "the copy's id is its own");
    let runs = state.join("dag/runs").join(&first);
    assert!(runs.is_dir());
    let out = session.run(&imux_bin(), &["kill", "-t", "dag-copy"]);
    assert!(out.status.success(), "{out:?}");
    assert!(runs.is_dir(), "the first's runs kept");
    assert!(session.runs("slow"), "its task runs still");
}

#[test]
fn a_kept_task_pane_brought_back_by_its_session_never_waits_at_its_gate() {
    let session = Session::start_served("dag-kept");
    let ran = session.dir.join("ran");
    session.dag(
        "hello.toml",
        &format!(
            "[settings]\nkeep = true\n[task.hello]\nrun = \"echo hello >> '{}'\"\n",
            ran.display()
        ),
    );
    wait_for("its pane says it ended well", || {
        session
            .panes()
            .iter()
            .any(|pane| pane["title"] == "hello" && pane["status"]["exit_code"] == 0)
    });
    wait_for("the run is over, its record kept with the pane", || {
        let records = session.kept("dag");
        records.len() == 1 && records[0].contains("\"over\":true")
    });
    let out = session.run(&imux_bin(), &["kill", "--keep", "-t", "dag-kept"]);
    assert!(out.status.success(), "{out:?}");
    session.begin();
    // Its record leads the dag extension to it, at its gate: closed, its
    // task never run again.
    let gone = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        !session.panes().iter().any(|pane| pane["title"] == "hello")
    });
    assert!(gone, "not at its gate for ever: {:?}", session.panes());
    wait_for("the record goes with the pane", || {
        session.kept("dag").is_empty()
    });
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "hello\n");
}

#[test]
fn a_session_killed_mid_run_leaves_no_run_folder() {
    let session = Session::start_served("dag-gone");
    session.dag("slow.toml", "[task.slow]\nrun = \"sleep 60\"\n");
    wait_for("the slow task runs", || session.runs("slow"));
    let out = session.run(
        &imux_bin(),
        &["call", "-t", "dag-gone", "session.metrics", "{}"],
    );
    let metrics: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let id = metrics["session_id"].as_str().unwrap().to_owned();
    let runs = session.dir.join("state/imux/dag/runs").join(id);
    assert!(runs.is_dir());
    let out = session.run(&imux_bin(), &["kill", "-t", "dag-gone"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!runs.exists(), "forgotten with its session");
    assert_eq!(session.kept("dag"), Vec::<String>::new());
}

/// The session's notices: each one's level and text.
fn notices(session: &Session) -> Vec<(String, String)> {
    let listed = session
        .call("notice.list", &serde_json::json!({}))
        .unwrap_or_default();
    listed["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|notice| {
            let said = |key: &str| notice[key].as_str().unwrap_or_default().to_owned();
            (said("level"), said("text"))
        })
        .collect()
}

#[test]
fn a_served_run_s_end_is_a_notice_and_a_plan_refused_fails_the_line_that_ran_it() {
    let session = Session::start("dag-told");
    let mut serving = session.serve();
    let write = |name: &str, text: &str| {
        let path = session.dir.join(name);
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    };
    let run = |path: &str| session.run(&imux_bin(), &["run", "-t", "dag-told", "dag", path]);
    let good = write("good.toml", "[task.a]\nrun = \"true\"\n");
    let bad = write("bad.toml", "[task.a]\nrun = \"exit 3\"\n");
    let out = run(&good);
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("running"),
        "{out:?}"
    );
    assert!(run(&bad).status.success(), "it began");
    wait_for("both ends are notices", || {
        let told = notices(&session);
        let has = |level: &str, end: &str| {
            told.iter()
                .any(|(at, text)| at == level && text.starts_with("dag: ") && text.ends_with(end))
        };
        has("info", "good.toml done") && has("error", "bad.toml FAILED")
    });
    let out = run(&session.dir.join("none.toml").display().to_string());
    assert!(!out.status.success(), "no such plan: {out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("none.toml"),
        "{out:?}"
    );
    let _ = serving.kill();
    let _ = serving.wait();
}

/// `plan` run by `imux-dag` in a process group of its own, as a shell
/// runs a program at a terminal, once its tasks have written `begun`.
fn at_a_terminal(session: &Session, plan: &str, begun: &std::path::Path) -> std::process::Child {
    use std::os::unix::process::CommandExt as _;
    let file = session.dir.join("plan.toml");
    std::fs::write(&file, plan).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_imux-dag"))
        .args(["-t", &session.name])
        .arg(&file)
        .env("IMUX_DIR", session.dir.join("run"))
        .env("XDG_STATE_HOME", session.dir.join("state"))
        .env(
            "IMUX_KEYCHAIN_DIR",
            session.dir.join("state").join("keychain"),
        )
        .env("XDG_CONFIG_HOME", session.dir.join("config"))
        .env("IMUX_BIN", imux_bin())
        .env_remove("IMUX")
        .env_remove("IMUX_SESSION")
        .stdout(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    wait_for("the task runs", || begun.exists());
    child
}

/// Ctrl+C, as the terminal sends it: to the whole group.
fn interrupt(child: &std::process::Child) {
    let group = format!("-{}", child.id());
    let sent = Command::new("kill").args(["-INT", "--", &group]).status();
    assert!(sent.unwrap().success());
}

#[test]
fn ctrl_c_on_a_plan_stops_its_tasks_and_starts_no_more() {
    let session = Session::start("dag-int");
    let (begun, after) = (session.dir.join("begun"), session.dir.join("after"));
    let child = at_a_terminal(
        &session,
        &format!(
            "[settings]\nkeep = false\n[task.slow]\nrun = \"touch '{}'; sleep 61.3\"\nretry = 3\n\
             [task.next]\nrun = \"touch '{}'\"\nneeds = [\"slow\"]\n",
            begun.display(),
            after.display()
        ),
        &begun,
    );
    interrupt(&child);
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(said.contains("stopped"), "{said}");
    assert_eq!(
        said.matches("FAIL  slow").count(),
        1,
        "not tried again: {said}"
    );
    assert!(!after.exists(), "{said}");
    wait_for("its pane is gone", || session.panes().len() == 1);
}

#[test]
fn a_second_ctrl_c_closes_the_panes_of_tasks_that_ignore_the_first() {
    let session = Session::start("dag-int2");
    let begun = session.dir.join("begun");
    let child = at_a_terminal(
        &session,
        &format!(
            "[task.stubborn]\nrun = \"trap '' INT; touch '{}'; sleep 62.7\"\n",
            begun.display()
        ),
        &begun,
    );
    interrupt(&child);
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert_eq!(session.panes().len(), 2, "given its time first");
    let since = std::time::Instant::now();
    interrupt(&child);
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(since.elapsed() < std::time::Duration::from_secs(4));
    assert_eq!(session.panes().len(), 1);
}

#[test]
fn a_task_whose_neighbour_s_pane_closed_still_opens() {
    let session = Session::start("dag-beside");
    let out = session.plan(
        "[settings]\nkeep = false\n[task.a]\nrun = \"true\"\n\
         [task.b]\nrun = \"sleep 0.5\"\nneeds = [\"a\"]\n[task.c]\nrun = \"true\"\nneeds = [\"b\"]\n",
    );
    assert!(out.status.success(), "{out:?}");
}

/// A plan told to stop: what its tasks write as they end still goes
/// through their pipes.
#[test]
fn ctrl_c_on_a_plan_keeps_what_its_tasks_write_as_they_end() {
    let session = Session::start("dag-last");
    let begun = session.dir.join("begun");
    let child = at_a_terminal(
        &session,
        &format!(
            "[task.a]\nrun = \"trap 'echo last-words; exit 1' INT; touch '{}'; while :; do sleep 0.1; done\"\n\
             [[pipe]]\nfrom = \"a.stdout\"\nto = \"-\"\n",
            begun.display()
        ),
        &begun,
    );
    interrupt(&child);
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.lines().any(|line| line == "last-words"), "{said}");
}

/// Told to stop while a person is asked: nobody refused it.
#[test]
fn ctrl_c_on_a_plan_skips_a_task_waiting_for_approval() {
    let session = Session::start("dag-unasked");
    let begun = session.dir.join("begun");
    let child = at_a_terminal(
        &session,
        &format!(
            "[task.a]\nrun = \"touch '{}'; sleep 63.1\"\n[task.b]\nrun = \"true\"\napprove = \"Sure?\"\n",
            begun.display()
        ),
        &begun,
    );
    wait_for("it is asked", || session.panes().len() == 3);
    interrupt(&child);
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("stopped"), "{said}");
    assert!(!said.contains("refused"), "{said}");
}

/// Started ignoring hangups, as `nohup` starts it, a plan runs on.
#[cfg(target_os = "linux")]
#[test]
fn a_plan_started_with_hangups_ignored_outlives_one() {
    let session = Session::start("dag-nohup");
    let (begun, file) = (session.dir.join("begun"), session.dir.join("plan.toml"));
    std::fs::write(
        &file,
        format!("[task.a]\nrun = \"touch '{}'; sleep 1\"\n", begun.display()),
    )
    .unwrap();
    let child = Command::new("nohup")
        .arg(env!("CARGO_BIN_EXE_imux-dag"))
        .args(["-t", &session.name])
        .arg(&file)
        .env("IMUX_DIR", session.dir.join("run"))
        .env("XDG_STATE_HOME", session.dir.join("state"))
        .env(
            "IMUX_KEYCHAIN_DIR",
            session.dir.join("state").join("keychain"),
        )
        .env("XDG_CONFIG_HOME", session.dir.join("config"))
        .env("IMUX_BIN", imux_bin())
        .env_remove("IMUX")
        .env_remove("IMUX_SESSION")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("the task runs", || begun.exists());
    let sent = Command::new("kill")
        .args(["-HUP", &child.id().to_string()])
        .status();
    assert!(sent.unwrap().success());
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
}
