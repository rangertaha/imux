//! End to end: a real session in a folder of its own, driven only through
//! the `imux` command line, as a person's scripts or an extension would.
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// A session started for a test, ended when dropped.
struct Session {
    name: String,
    dir: PathBuf,
}

impl Session {
    fn start(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("config/imux")).unwrap();
        let session = Self {
            name: name.to_owned(),
            dir,
        };
        let out = session.imux(&["new", "-s", name, "-d"]);
        assert!(out.status.success(), "the session starts: {out:?}");
        session
    }

    /// `imux` with the session's folders, not the person's.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux"));
        command
            .args(args)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION");
        command
    }

    fn imux(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// `imux call METHOD PARAMS` on this session: its answer.
    fn call(&self, method: &str, params: &str) -> serde_json::Value {
        let out = self.imux(&["call", "-t", &self.name, method, params]);
        assert!(out.status.success(), "{method}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Reads stream `stream` of pane `pane` into a file, in the background.
    fn follow(&self, pane: u64, stream: &str) -> (Child, PathBuf) {
        let file = self.dir.join(format!("{pane}-{stream}"));
        let child = self
            .command(&["stream", "-t", &self.name, "-p", &pane.to_string(), stream])
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&file).unwrap())
            .spawn()
            .unwrap();
        (child, file)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.imux(&["kill", "-t", &self.name]);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Waits up to five seconds for `ready`.
fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(5) {
        if ready() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("waited too long for {what}");
}

fn read(file: &Path) -> String {
    std::fs::read_to_string(file).unwrap_or_default()
}

#[test]
fn a_gated_pane_waits_and_its_streams_come_apart() {
    let session = Session::start("gate");
    let opened = session.call(
        "pane.open",
        r#"{"command":["sh","-c","echo to-out; echo to-err >&2; exit 4"],
            "split":true,"gate":true,"hold":true,"name":"task"}"#,
    );
    let pane = opened["pane"].as_u64().unwrap();
    let (mut out_reader, out) = session.follow(pane, "stdout");
    let (mut err_reader, err) = session.follow(pane, "stderr");
    // Everything listens, the gate included, before it opens.
    wait_for("the gate and the readers", || {
        let open = session.call("pane.streams", &format!(r#"{{"pane":{pane}}}"#));
        let reading = |name: &str| {
            open["open"]
                .as_array()
                .unwrap()
                .iter()
                .any(|stream| stream["stream"] == name)
        };
        reading("gate") && reading("stdout") && reading("stderr")
    });
    let exited = || {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .any(|listed| {
                listed["pane"].as_u64() == Some(pane) && listed["status"]["exited"] == true
            })
    };
    assert!(!exited(), "it waits at its gate");
    let mut gate = session
        .command(&[
            "stream",
            "--send",
            "-t",
            "gate",
            "-p",
            &pane.to_string(),
            "gate",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        gate.stdin.take().unwrap().write_all(b"go\n").unwrap();
    }
    assert!(gate.wait().unwrap().success());
    wait_for("its program to end", exited);
    wait_for("its streams", || {
        read(&out) == "to-out\n" && read(&err) == "to-err\n"
    });
    let listed = session.call("pane.list", "{}");
    let task = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["pane"].as_u64() == Some(pane))
        .unwrap();
    assert_eq!(task["title"], "task");
    assert_eq!(task["status"]["exit_code"], 4);
    let _ = out_reader.kill();
    let _ = err_reader.kill();
}

#[test]
fn keys_and_text_reach_a_pane_and_its_screen_is_read() {
    let session = Session::start("keys");
    let out = session.imux(&["send-keys", "-t", "keys", "echo imux-$((6*7))", "Enter"]);
    assert!(out.status.success());
    wait_for("the answer on screen", || {
        let shown = session.imux(&["capture", "-t", "keys"]);
        String::from_utf8_lossy(&shown.stdout).contains("imux-42")
    });
}
