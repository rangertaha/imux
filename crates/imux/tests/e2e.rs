//! End to end: a real session in a folder of its own, driven only through
//! the `imux` command line, as a person's scripts or an extension would.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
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
        Self::started(name, true)
    }

    /// One with no keychain, as on a server: its layout is a file.
    fn start_with_no_keychain(name: &str) -> Self {
        Self::started(name, false)
    }

    fn started(name: &str, keychain: bool) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        if !keychain {
            std::fs::create_dir_all(dir.join("state/keychain")).unwrap();
            std::fs::write(dir.join("state/keychain/NONE"), "").unwrap();
        }
        std::fs::create_dir_all(dir.join("config/imux")).unwrap();
        let session = Self {
            name: name.to_owned(),
            dir,
        };
        let out = session.imux(&["new", "-s", name, "-d"]);
        assert!(out.status.success(), "the session starts: {out:?}");
        session
    }

    /// `imux` with the session's folders, not the person's: its home
    /// too, so a login shell it starts reads none of the person's files
    /// (a stray line in `~/.profile` is output a test never typed).
    fn command(&self, args: &[&str]) -> Command {
        let home = self.dir.join("home");
        let _ = std::fs::create_dir_all(&home);
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux"));
        command
            .args(args)
            .env("HOME", home)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            // Never the desktop-wide FDC3 agent of whoever runs the
            // tests: one a test binds there, if any.
            .env("I3TUI_FDC3_SOCKET", self.dir.join("fdc3.sock"))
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

/// The first bash on the PATH, as a shell's path: a bash of today
/// where the system's own is old (macOS's 3.2, which hooks no shell).
fn bash() -> std::path::PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("bash"))
        .find(|bash| bash.is_file())
        .unwrap_or_else(|| "/bin/bash".into())
}

/// Waits up to five seconds for `ready`.
fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let since = Instant::now();
    // Long enough for a shell started with the person's rc while the
    // other tests start theirs: it returns as soon as it holds.
    while since.elapsed() < Duration::from_secs(20) {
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

#[test]
fn messages_published_from_a_pane_reach_a_subscriber() {
    let session = Session::start("pubsub");
    let file = session.dir.join("room");
    let mut subscriber = session
        .command(&[
            "subscribe",
            "-t",
            "pubsub",
            "--topic",
            "--ready",
            "-n",
            "2",
            "room.*",
        ])
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&file).unwrap())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // --ready: once it says so, what is published is heard.
    let mut said = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(subscriber.stderr.take().unwrap()),
        &mut said,
    )
    .unwrap();
    assert_eq!(said, "ready\n");
    // A program in a pane publishes: the pane's session is its own.
    let imux = env!("CARGO_BIN_EXE_imux");
    let out = session.imux(&[
        "send-keys",
        "-t",
        "pubsub",
        &format!("{imux} pub room.talk hello from a pane"),
        "Enter",
    ]);
    assert!(out.status.success());
    wait_for("the pane's message", || read(&file).contains("hello"));
    let out = session.imux(&["pub", "-t", "pubsub", "--json", "room.talk", r#"{"n":7}"#]);
    assert!(out.status.success(), "{out:?}");
    assert!(subscriber.wait().unwrap().success(), "two came: it ends");
    assert_eq!(
        read(&file),
        "room.talk hello from a pane\nroom.talk {\"n\":7}\n"
    );
    let out = session.imux(&["pub", "-t", "pubsub", "pane.opened", "x"]);
    assert!(
        !out.status.success(),
        "the session's own topics are its own"
    );
}

/// A service through `imux service`: it says `lines`, then reads what the
/// kernel says for a moment.
fn service_says(session: &Session, lines: &[&str]) -> Vec<serde_json::Value> {
    use std::io::{BufRead as _, Write as _};
    let mut child = session
        .command(&["service", "-t", &session.name, "probe"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for line in lines {
        writeln!(input, "{line}").unwrap();
    }
    let output = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(output)
            .lines()
            .map_while(Result::ok)
        {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut said = Vec::new();
    while let Ok(line) = rx.recv_timeout(Duration::from_millis(700)) {
        said.push(serde_json::from_str(&line).unwrap());
    }
    drop(input);
    let _ = child.kill();
    let _ = child.wait();
    said
}

#[test]
fn contract_a_service_is_welcomed_and_calls_the_host() {
    let session = Session::start("contract");
    let said = service_says(
        &session,
        &[
            r#"{"hello":{"name":"probe","protocol":0,"capabilities":["test"]}}"#,
            r#"{"call":{"id":7,"method":"pane.list","params":{}}}"#,
            r#"{"call":{"id":8,"method":"no.such.method","params":{}}}"#,
        ],
    );
    let welcome = &said[0]["welcome"];
    assert_eq!(welcome["session"], "contract");
    assert_eq!(welcome["protocol"], 0);
    assert_eq!(welcome["role"], "admin", "its owner's socket");
    let reply = |id: u64| {
        said.iter()
            .find(|message| message["reply"]["id"] == id)
            .unwrap()["reply"]["result"]
            .clone()
    };
    assert!(
        reply(7)["Ok"]
            .as_array()
            .is_some_and(|panes| !panes.is_empty())
    );
    assert!(reply(8)["Err"].as_str().unwrap().contains("no method"));
    let api = session.imux(&["call", "--list"]);
    assert!(String::from_utf8_lossy(&api.stdout).contains("pane.read"));
}

#[test]
fn contract_a_feed_pane_shows_what_is_written_to_it() {
    let session = Session::start("feed");
    let opened = session.call("pane.open", r#"{"kind":"feed","name":"dashboard"}"#);
    let pane = opened["pane"].as_u64().unwrap();
    let mut feed = session
        .command(&[
            "stream",
            "--send",
            "-t",
            "feed",
            "-p",
            &pane.to_string(),
            "feed",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        feed.stdin
            .take()
            .unwrap()
            .write_all(b"\x1b[1mBUILD OK\x1b[0m\r\nsecond line")
            .unwrap();
    }
    assert!(feed.wait().unwrap().success());
    wait_for("the feed drawn", || {
        let shown = session.call("pane.read", &format!(r#"{{"pane":{pane}}}"#));
        let text = shown["text"].as_str().unwrap_or_default();
        text.starts_with("BUILD OK\n") && text.contains("second line")
    });
    let listed = session.call("pane.list", "{}");
    let status = &listed
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["pane"].as_u64() == Some(pane))
        .unwrap()["status"];
    assert_eq!(status["kind"], "feed");
    assert!(
        status["cols"].as_u64().unwrap_or(0) > 0,
        "its size, for the extension"
    );
    assert_eq!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .find(|listed| listed["pane"].as_u64() == Some(pane))
            .unwrap()["title"],
        "dashboard"
    );
}

#[test]
fn contract_an_extension_registers_a_command_its_runs_call() {
    let session = Session::start("commands");
    // Once the probe has registered it, its command is run.
    let runner = {
        let command = {
            let mut command = session.command(&["cmd", "-t", "commands", "greet", "world"]);
            command.stdout(Stdio::null());
            command
        };
        std::thread::spawn(move || {
            let mut command = command;
            let since = Instant::now();
            loop {
                let out = command.output().unwrap();
                let said = String::from_utf8_lossy(&out.stderr).into_owned();
                if !said.contains("no command") || since.elapsed() > Duration::from_secs(10) {
                    return (out.status.success(), said);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    };
    let said = service_says(
        &session,
        &[
            r#"{"provide":{"methods":["command.greet"]}}"#,
            r#"{"call":{"id":1,"method":"command.register","params":{"name":"greet","help":"says hello"}}}"#,
            r#"{"call":{"id":2,"method":"bar.set","params":{"segment":"build","text":"build: ok"}}}"#,
            r#"{"call":{"id":3,"method":"command.register","params":{"name":"detach"}}}"#,
            r#"{"call":{"id":4,"method":"bar.set","params":{"segment":"mode","text":"x"}}}"#,
        ],
    );
    // The probe ends with the command unanswered: the line that ran it is
    // told so, never that it went well.
    let (well, why) = runner.join().unwrap();
    assert!(!well && why.contains("went"), "{why}");
    let reply = |id: u64| {
        said.iter()
            .find(|message| message["reply"]["id"] == id)
            .unwrap()["reply"]["result"]
            .clone()
    };
    assert_eq!(reply(1)["Ok"]["method"], "command.greet");
    assert!(reply(2)["Ok"].is_object());
    assert!(reply(3)["Err"].as_str().unwrap().contains("imux's own"));
    // A segment named as i3tui's own is refused, as a script's is.
    assert!(
        reply(4)["Err"].as_str().unwrap().contains("i3tui's own"),
        "{}",
        reply(4)
    );
    let call = said
        .iter()
        .find(|message| message["call"]["method"] == "command.greet")
        .unwrap();
    assert_eq!(call["call"]["params"]["args"], "world");
}

/// An extension switched is, in every session running, and costs none of
/// them its scripts or the programs they started.
#[test]
fn an_extension_switched_leaves_every_session_s_scripts_running() {
    let session = with_plugin(
        "switched",
        r#"pub fn main() {
    imux::spawn(#{ command: ["sh", "-c", "echo $$ >> spawned; exec sleep 300"] });
}
"#,
    );
    let config = session.dir.join("config/imux");
    std::fs::create_dir_all(config.join("extensions")).unwrap();
    std::fs::write(
        config.join("extensions/idle.toml"),
        "description = \"idle\"\ncommand = [\"sleep\", \"300\"]\n",
    )
    .unwrap();
    let other = session.imux(&["new", "-s", "switched-too", "-d"]);
    assert!(other.status.success(), "{other:?}");
    let ran = config.join("plugins/spawned");
    let programs = || -> Vec<String> { read(&ran).lines().map(str::to_owned).collect() };
    wait_for("each session's program", || programs().len() == 2);
    let disabled = session.imux(&["ext", "disable", "-t", "switched", "idle"]);
    assert!(disabled.status.success(), "{disabled:?}");
    assert!(disabled.stderr.is_empty(), "{disabled:?}");
    std::thread::sleep(Duration::from_millis(500));
    let programs = programs();
    assert_eq!(programs.len(), 2, "the scripts were run again");
    for pid in &programs {
        assert!(Path::new("/proc").join(pid).exists(), "{pid} runs on");
    }
    let there = session.imux(&["call", "-t", "switched-too", "kernel.services", "{}"]);
    let there: serde_json::Value = serde_json::from_slice(&there.stdout).unwrap();
    assert!(
        there["extensions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|found| found["name"] == "idle" && found["started"] == false),
        "{there}"
    );
    let ended = session.imux(&["kill", "-t", "switched-too"]);
    assert!(ended.status.success(), "{ended:?}");
}

#[test]
fn contract_an_extension_runs_from_its_manifest_with_its_role() {
    let session_name = "ext";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{session_name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let extensions = dir.join("config/imux/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    let out = dir.join("probe.out");
    let script = format!(
        "{{ printf '%s\\n' '{{\"publish\":{{\"topic\":\"probe.said\",\"data\":1}}}}'; sleep 2; }} | '{}' service probe > '{}'",
        env!("CARGO_BIN_EXE_imux"),
        out.display()
    );
    std::fs::write(
        extensions.join("probe.toml"),
        format!(
            "description = \"a probe\"\nrole = \"viewer\"\ncommand = [\"sh\", \"-c\", {}]\n",
            serde_json::Value::from(script)
        ),
    )
    .unwrap();
    // And a config's one-line form, no manifest of its own.
    std::fs::write(
        dir.join("config/imux/config"),
        "exec-service sleeper sleep 300\n",
    )
    .unwrap();
    // The session reads the manifest as it starts.
    let session = {
        let session = Session {
            name: session_name.to_owned(),
            dir,
        };
        let started = session.imux(&["new", "-s", session_name, "-d"]);
        assert!(started.status.success(), "{started:?}");
        session
    };
    wait_for("the probe's welcome and refusal", || {
        read(&out).lines().count() >= 2
    });
    let said: Vec<serde_json::Value> = read(&out)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(said[0]["welcome"]["role"], "viewer", "its manifest's role");
    assert!(
        said[1]["refused"]["message"]
            .as_str()
            .unwrap()
            .contains("operator")
    );
    let listed = session.imux(&["ext", "list", "-t", session_name]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains("probe: a probe [viewer, autostart]"),
        "{listed}"
    );
    // Every extension in one list, the config's too; one switched in the
    // config is not switched by a manifest it does not have.
    assert!(
        listed.contains("sleeper: an exec-service line [admin, autostart]"),
        "{listed}"
    );
    // One not running is said, not listed as if it had none.
    let gone = session.imux(&["ext", "list", "-t", "gone"]);
    assert!(!gone.status.success(), "{gone:?}");
    assert!(
        String::from_utf8_lossy(&gone.stderr).contains("no session gone"),
        "{gone:?}"
    );
    let refused = session.imux(&["ext", "disable", "-t", session_name, "sleeper"]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("exec-service line of the config"),
        "{refused:?}"
    );
    let disabled = session.imux(&["ext", "disable", "-t", session_name, "probe"]);
    assert!(disabled.status.success(), "{disabled:?}");
    let services = session.call("kernel.services", "{}");
    let names: Vec<&serde_json::Value> = services["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|found| found["started"] == true)
        .map(|found| &found["name"])
        .collect();
    assert_eq!(names, ["sleeper"], "probe stopped on disable");
    // Every one known is listed, imux's own among them, started or not.
    assert!(
        services["extensions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|found| found["name"] == "mesh" && found["started"] == false),
        "{services}"
    );
}

#[test]
fn views_a_hidden_pane_runs_on_and_comes_back() {
    let session = Session::start("views");
    let opened = session.call("pane.open", r#"{"command":["sleep","300"]}"#);
    let pane = opened["pane"].as_u64().unwrap();
    let views_of = |session: &Session| {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .find(|listed| listed["pane"].as_u64() == Some(pane))
            .unwrap()["views"]
            .clone()
    };
    assert_eq!(
        views_of(&session).as_array().unwrap().len(),
        1,
        "in the session's view"
    );
    let hidden = session.imux(&["cmd", "-t", "views", "hide"]);
    assert!(hidden.status.success(), "{hidden:?}");
    assert_eq!(
        views_of(&session),
        serde_json::json!([]),
        "shown nowhere, still open"
    );
    session.call("pane.focus", &format!(r#"{{"pane":{pane}}}"#));
    assert_eq!(
        views_of(&session).as_array().unwrap().len(),
        1,
        "brought back"
    );
    let views = session.imux(&["views", "-t", "views"]);
    let views = String::from_utf8_lossy(&views.stdout);
    assert!(views.contains("0 attached"), "{views}");
    // An answer to an ask no one made follows no one.
    let answered = session.imux(&["cmd", "-t", "views", "view", "answer", "1", "yes"]);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&answered.stdout),
        String::from_utf8_lossy(&answered.stderr)
    );
    assert!(said.contains("asks nothing"), "{said}");
}

#[test]
fn proof_an_example_extension_draws_its_feed_pane() {
    if Command::new("python3").arg("--version").output().is_err() {
        return;
    }
    let name = "board";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let extensions = dir.join("config/imux/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/extensions/board.py");
    std::fs::write(
        extensions.join("board.toml"),
        format!(
            "command = [\"python3\", {}]\n",
            serde_json::Value::from(script.display().to_string())
        ),
    )
    .unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    assert!(session.imux(&["new", "-s", name, "-d"]).status.success());
    wait_for("the board", || {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .filter(|listed| listed["title"] == "board")
            .any(|listed| {
                let read = session.call("pane.read", &format!(r#"{{"pane":{}}}"#, listed["pane"]));
                read["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("imux panes")
            })
    });
}

#[test]
fn modes_chained_commands_exec_and_an_extensions_own_mode() {
    let session = Session::start("modes");
    let run = |line: &str| {
        let out = session.imux(&["run", "-t", "modes", line]);
        assert!(out.status.success(), "{line}: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let panes = || session.call("pane.list", "{}").as_array().unwrap().len();
    // Two commands chained, each an exec (its `;` quoted, its own).
    run(r#"exec "echo exec-ran; sleep 30"; exec "sleep 31""#);
    wait_for("two panes more", || panes() == 3);
    wait_for("the first exec's output", || {
        session
            .imux(&["capture", "-t", "modes", "-p", "2"])
            .stdout
            .windows(8)
            .any(|w| w == b"exec-ran")
    });
    // An extension binds a key in a mode of its own: the mode is there.
    // None yet: the call fails, saying so.
    let none = session.imux(&["run", "-t", "modes", "mode launch"]);
    assert!(!none.status.success(), "{none:?}");
    assert!(String::from_utf8_lossy(&none.stderr).contains("No mode launch"));
    let said = service_says(
        &session,
        &[
            r#"{"call":{"id":1,"method":"keys.bind","params":{"keys":"x","command":"exec sleep 5; mode default","mode":"launch"}}}"#,
        ],
    );
    let reply = said
        .iter()
        .find(|message| message["reply"]["id"] == 1)
        .unwrap();
    assert!(reply["reply"]["result"]["Ok"].is_object(), "{reply}");
    assert!(!run("mode launch").contains("No mode"));
}

#[test]
fn a_pane_opened_with_a_size_has_it_until_it_is_drawn() {
    let session = Session::start("sized");
    let opened = session.call(
        "pane.open",
        r#"{"command":["sh","-c","stty size; sleep 30"],"size":[40,132]}"#,
    );
    let pane = opened["pane"].to_string();
    wait_for("its size, as its program reads it", || {
        let shown = session.imux(&["capture", "-t", "sized", "-p", &pane]);
        String::from_utf8_lossy(&shown.stdout).contains("40 132")
    });
}

#[test]
fn a_pane_no_client_draws_is_resized_and_its_program_told() {
    let session = Session::start("resized");
    let opened = session.call(
        "pane.open",
        r#"{"command":["sh","-c","trap 'stty size' WINCH; stty size; while :; do sleep 0.1; done"],"size":[24,80]}"#,
    );
    let pane = opened["pane"].to_string();
    let shows = |text: &str| {
        let shown = session.imux(&["capture", "-t", "resized", "-p", &pane]);
        String::from_utf8_lossy(&shown.stdout).contains(text)
    };
    wait_for("its first size", || shows("24 80"));
    let sized = session.call(
        "pane.resize",
        &format!(r#"{{"pane":{pane},"size":[30,100]}}"#),
    );
    assert_eq!(sized["sized"], true, "{sized}");
    wait_for("its new size, as its program reads it", || shows("30 100"));
    let out = session.imux(&[
        "call",
        "-t",
        "resized",
        "pane.resize",
        &format!(r#"{{"pane":{pane},"size":[0,100]}}"#),
    ]);
    assert!(!out.status.success(), "a size of nought: {out:?}");
}

#[test]
fn a_client_that_never_reads_is_let_go_and_the_session_runs_on() {
    use std::io::Write as _;
    let session = Session::start("slow");
    // A client that attaches and then reads nothing: its frames pile up.
    let mut client =
        std::os::unix::net::UnixStream::connect(session.dir.join("run/slow.sock")).unwrap();
    let attach = br#"{"Attach":{"cols":120,"rows":40}}"#;
    let mut frame = vec![1];
    frame.extend_from_slice(&u32::try_from(attach.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(attach);
    client.write_all(&frame).unwrap();
    let attached = |count: &str| {
        let views = session.imux(&["views", "-t", "slow"]);
        String::from_utf8_lossy(&views.stdout).contains(&format!("{count} attached"))
    };
    wait_for("the client attached", || attached("1"));
    // A screen that changes every frame.
    session.call("pane.open", r#"{"command":["seq","1","1000000000"]}"#);
    let since = Instant::now();
    while !attached("0") {
        assert!(
            since.elapsed() < Duration::from_secs(60),
            "a client that never reads is let go"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    // Gone of itself: the services hear it too.
    let (mut sub, events) = {
        let file = session.dir.join("client-events");
        let child = session
            .command(&["sub", "-t", "slow", "--topic", "client.*"])
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&file).unwrap())
            .spawn()
            .unwrap();
        (child, file)
    };
    std::thread::sleep(Duration::from_millis(500));
    let mut again =
        std::os::unix::net::UnixStream::connect(session.dir.join("run/slow.sock")).unwrap();
    again.write_all(&frame).unwrap();
    wait_for("attached again", || {
        read(&events).contains("client.attached")
    });
    drop(again);
    wait_for("its going told", || {
        read(&events).contains("client.detached")
    });
    let _ = sub.kill();
    let _ = sub.wait();
    // The session answers still.
    let out = session.imux(&[
        "send-keys",
        "-t",
        "slow",
        "-p",
        "1",
        "echo still-$((6*7))",
        "Enter",
    ]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the session answering", || {
        let shown = session.imux(&["capture", "-t", "slow", "-p", "1"]);
        String::from_utf8_lossy(&shown.stdout).contains("still-42")
    });
    drop(client);
}

#[test]
fn a_client_that_reads_slowly_stays_attached() {
    use std::io::{Read as _, Write as _};
    let session = Session::start("lagging");
    let mut client =
        std::os::unix::net::UnixStream::connect(session.dir.join("run/lagging.sock")).unwrap();
    let attach = br#"{"Attach":{"cols":200,"rows":50}}"#;
    let mut frame = vec![1];
    frame.extend_from_slice(&u32::try_from(attach.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(attach);
    client.write_all(&frame).unwrap();
    let attached = || {
        let views = session.imux(&["views", "-t", "lagging"]);
        String::from_utf8_lossy(&views.stdout).contains("1 attached")
    };
    wait_for("the client attached", attached);
    // A screen that changes every frame, read far slower than drawn:
    // past the frames a client may once have fallen behind.
    session.call(
        "pane.open",
        r#"{"command":["sh","-c","base64 -w 190 /dev/urandom"]}"#,
    );
    let since = Instant::now();
    let mut buffer = [0; 2048];
    while since.elapsed() < Duration::from_secs(20) {
        let read = client.read(&mut buffer).unwrap();
        assert!(read > 0, "the client was let go");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(attached(), "a client that reads, however slowly, stays");
}

/// `exit` and `qa` let the client go; the session and its panes run on.
#[test]
fn exit_leaves_the_session_running() {
    let session = Session::start("leaving");
    for line in ["exit", "qa"] {
        let _client = attach_reading(&session, 100, 30);
        let out = session.imux(&["cmd", "-t", "leaving", line]);
        assert!(out.status.success(), "{line}: {out:?}");
        wait_for("the client let go", || {
            let views = session.imux(&["views", "-t", "leaving"]);
            String::from_utf8_lossy(&views.stdout).contains(" 0 attached")
        });
        let panes = session.imux(&["panes", "-t", "leaving"]);
        assert!(panes.status.success(), "{line}: {panes:?}");
        assert!(!panes.stdout.is_empty(), "{line}: its panes run on");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn a_client_stopped_by_a_signal_puts_its_terminal_back() {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use std::io::Read as _;
    let session = Session::start("signalled");
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 30,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_imux"));
    command.args(["attach", "-t", "signalled"]);
    command.env("IMUX_DIR", session.dir.join("run"));
    command.env("XDG_STATE_HOME", session.dir.join("state"));
    command.env(
        "IMUX_KEYCHAIN_DIR",
        session.dir.join("state").join("keychain"),
    );
    command.env("XDG_CONFIG_HOME", session.dir.join("config"));
    command.env_remove("IMUX");
    command.env_remove("IMUX_SESSION");
    let mut child = pair.slave.spawn_command(command).unwrap();
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().unwrap();
    let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let heard = std::sync::Arc::clone(&said);
    std::thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(read) = reader.read(&mut buffer) {
            if read == 0 {
                break;
            }
            heard.lock().unwrap().extend_from_slice(&buffer[..read]);
        }
    });
    wait_for("the client attached", || {
        let views = session.imux(&["views", "-t", "signalled"]);
        String::from_utf8_lossy(&views.stdout).contains("1 attached")
    });
    let pid = child.process_id().unwrap();
    let killed = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let since = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(since.elapsed() < Duration::from_secs(5), "the client ends");
        std::thread::sleep(Duration::from_millis(20));
    }
    wait_for("its last words read", || {
        let said = said.lock().unwrap();
        let said = String::from_utf8_lossy(&said);
        // Off the alternate screen, pastes and the mouse no longer reported.
        said.contains("\x1b[?1049l") && said.contains("\x1b[?2004l")
    });
}

#[test]
fn a_terminal_that_reports_no_size_is_drawn_at_a_usual_one() {
    use std::io::Write as _;
    let session = Session::start("sizeless");
    let mut client =
        std::os::unix::net::UnixStream::connect(session.dir.join("run/sizeless.sock")).unwrap();
    let attach = br#"{"Attach":{"cols":0,"rows":0}}"#;
    let mut frame = vec![1];
    frame.extend_from_slice(&u32::try_from(attach.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(attach);
    client.write_all(&frame).unwrap();
    wait_for("the client attached", || {
        let listed = session.imux(&["ls"]);
        String::from_utf8_lossy(&listed.stdout).contains("1 attached")
    });
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains("80x24"), "{listed}");
    drop(client);
}

#[test]
fn an_operator_extension_runs_no_admin_host_command_by_a_command_line() {
    let session_name = "oper";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{session_name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let extensions = dir.join("config/imux/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    let out = dir.join("oper.out");
    let calls = [
        r#"{"call":{"id":1,"method":"command.run","params":{"line":"host rename-session pwned"}}}"#,
        r#"{"call":{"id":2,"method":"command.run","params":{"line":"split v"}}}"#,
    ]
    .map(|call| format!("'{call}'"))
    .join(" ");
    let script = format!(
        "{{ printf '%s\\n' {calls}; sleep 2; }} | '{}' service oper > '{}'",
        env!("CARGO_BIN_EXE_imux"),
        out.display()
    );
    std::fs::write(
        extensions.join("oper.toml"),
        format!(
            "role = \"operator\"\ncommand = [\"sh\", \"-c\", {}]\n",
            serde_json::Value::from(script)
        ),
    )
    .unwrap();
    let session = Session {
        name: session_name.to_owned(),
        dir,
    };
    let started = session.imux(&["new", "-s", session_name, "-d"]);
    assert!(started.status.success(), "{started:?}");
    let reply = |id: u64| {
        read(&out)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|said| said["reply"]["id"] == id)
    };
    wait_for("both answers", || reply(1).is_some() && reply(2).is_some());
    let refused = reply(1).unwrap();
    assert!(
        refused["reply"]["result"]["Err"]
            .as_str()
            .is_some_and(|why| why.contains("admin")),
        "{refused}"
    );
    assert!(
        reply(2).unwrap()["reply"]["result"].get("Ok").is_some(),
        "an operator's own command runs"
    );
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        !listed.contains("pwned") && listed.contains("oper"),
        "{listed}"
    );
}

#[test]
fn a_channel_carries_its_topics_both_ways_and_never_echoes() {
    use std::io::{BufRead as _, Write as _};
    let session = Session::start("chan");
    let mut channel = session
        .command(&["channel", "-t", "chan", "crew.*"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = channel.stdin.take().unwrap();
    let output = channel.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(output)
            .lines()
            .map_while(Result::ok)
        {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    // Out: what is published under its topics.
    wait_for("the channel subscribed", || {
        session.imux(&["pub", "-t", "chan", "crew.hello", "hi"]);
        rx.recv_timeout(Duration::from_millis(200))
            .is_ok_and(|line| {
                serde_json::from_str::<serde_json::Value>(&line).ok()
                    == Some(serde_json::json!({"topic": "crew.hello", "data": "hi"}))
            })
    });
    // In: a line published, heard by another subscriber, not echoed.
    let heard = session
        .command(&["sub", "-t", "chan", "-n", "1", "crew.done"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(500));
    // A line the session refuses (a pattern is no topic) is skipped: the
    // channel goes on.
    writeln!(input, r#"{{"topic":"crew.*","data":0}}"#).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    writeln!(input, r#"{{"topic":"crew.done","data":{{"ok":true}}}}"#).unwrap();
    writeln!(input, r#"{{"topic":"other","data":1}}"#).unwrap();
    let out = heard.wait_with_output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        r#"{"ok":true}"#
    );
    assert!(
        rx.recv_timeout(Duration::from_millis(500)).is_err(),
        "its own message is not sent back to it"
    );
    drop(input);
    let _ = channel.wait();
}

#[cfg(target_os = "linux")]
#[test]
fn a_server_whose_binary_was_replaced_still_opens_wrapped_panes() {
    // A session run from a copy of imux, the copy then taken away, as a
    // rebuild or an upgrade does to a server running for days.
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-replaced", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let copy = dir.join("bin/imux");
    std::fs::copy(env!("CARGO_BIN_EXE_imux"), &copy).unwrap();
    let session = Session {
        name: "replaced".to_owned(),
        dir,
    };
    // Started by the copy: the server runs the copy's binary. Just
    // written, it may be "busy" a moment: another test's fork can hold
    // its write handle until that child runs its own program.
    let since = Instant::now();
    let started = loop {
        let tried = Command::new(&copy)
            .args(["new", "-s", "replaced", "-d"])
            .env("IMUX_DIR", session.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", session.dir.join("state"))
            .env(
                "IMUX_KEYCHAIN_DIR",
                session.dir.join("state").join("keychain"),
            )
            .env("XDG_CONFIG_HOME", session.dir.join("config"))
            .env("I3TUI_FDC3_SOCKET", session.dir.join("fdc3.sock"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output();
        match tried {
            Err(err)
                if err.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && since.elapsed() < Duration::from_secs(5) =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            tried => break tried.unwrap(),
        }
    };
    assert!(started.status.success(), "{started:?}");
    std::fs::remove_file(&copy).unwrap();
    // A split pane starts through imux's own wrapper (task-wrap): run by
    // the server's own binary, gone from its path.
    let opened = session.call(
        "pane.open",
        r#"{"command":["sh","-c","echo wrapped-$((6*7))"],"split":true,"hold":true}"#,
    );
    let pane = opened["pane"].as_u64().unwrap();
    wait_for("the wrapped program's output", || {
        let shown = session.call("pane.read", &format!(r#"{{"pane":{pane}}}"#));
        shown["text"]
            .as_str()
            .unwrap_or_default()
            .contains("wrapped-42")
    });
}

#[cfg(unix)]
#[test]
fn a_fed_pane_taken_in_unseen_leaves_what_the_bar_says() {
    let session = Session::start("fed-said");
    let _ = table_of_aapl(&session, "quotes");
    let mut client = Attached::to(&session, 30, 100);
    // Alt+Space, then `:`: the command line.
    client.type_in("\x1b ");
    client.type_in(":");
    client.shows("the command line", |shown| shown.contains("Prompt"));
    client.type_in("no-such-thing\r");
    client.shows("what was said", |shown| shown.contains("no-such-thing"));
    // Past the session's next look at what its panes were fed.
    std::thread::sleep(Duration::from_secs(5));
    client.shows("it still", |shown| shown.contains("no-such-thing"));
}

/// A program killed with the mouse on leaves it on: its pane, held, is
/// scrolled all the same.
#[cfg(unix)]
#[test]
fn the_wheel_scrolls_a_held_pane_whose_program_left_the_mouse_on() {
    let session = Session::start("held-wheel");
    session.call(
        "pane.open",
        r#"{"command": ["sh", "-c", "seq 1 200; printf '\\033[?1000h\\033[?1006h'"], "hold": true}"#,
    );
    let mut client = Attached::to(&session, 30, 100);
    client.shows("its end", |shown| shown.contains("200"));
    wait_for("it exited", || {
        let listed = session.imux(&["panes", "-t", &session.name]).stdout;
        String::from_utf8_lossy(&listed).contains("exited")
    });
    let (x, y) = {
        let shown = client.shown();
        let y = shown.lines().position(|line| line.contains("200")).unwrap();
        let line = shown.lines().nth(y).unwrap();
        let x = line[..line.find("200").unwrap()].chars().count();
        (x + 2, y + 1)
    };
    for _ in 0..5 {
        client.type_in(&format!("\x1b[<64;{x};{y}M"));
    }
    client.shows("lines above", |shown| !shown.contains("200"));
}

#[test]
fn the_keys_of_a_config_not_run_yet_are_listed() {
    let session = Session::start("keys-config");
    let at = session.dir.join("other.conf");
    std::fs::write(&at, "bindsym $mod+F9 kill\n").unwrap();
    let keys = session.imux(&["keys", "--config", &at.display().to_string()]);
    assert!(keys.status.success(), "{keys:?}");
    assert!(
        String::from_utf8_lossy(&keys.stdout).contains("F9"),
        "{keys:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_search_typed_in_a_held_pane_that_ended_leaves_it_open() {
    let session = Session::start("held-search");
    let held = session.call(
        "pane.open",
        r#"{"command": ["sh", "-c", "echo an error here"], "hold": true}"#,
    )["pane"]
        .as_u64()
        .unwrap();
    let mut client = Attached::to(&session, 30, 100);
    client.shows("the held pane", |shown| shown.contains("an error here"));
    let listed = || session.imux(&["panes", "-t", &session.name]).stdout;
    wait_for("its end", || {
        String::from_utf8_lossy(&listed()).contains("exited")
    });
    session.call("command.run", r#"{"line": "pane search"}"#);
    client.type_in("error");
    client.shows("the search as typed", |shown| shown.contains("?error"));
    client.type_in("\r");
    client.shows("the pane, searched", |shown| {
        shown.contains("an error here") && !shown.contains("?error")
    });
    let listed = String::from_utf8_lossy(&listed()).into_owned();
    assert!(listed.contains(&format!("{held}: ")), "{listed}");
}

#[test]
fn failures_and_the_watch_weigh_a_pane_until_cleared() {
    let session = Session::start("weights");
    // A program that fails, held: its exit code counts.
    let held = session.call(
        "pane.open",
        r#"{"command": ["sh", "-c", "exit 3"], "hold": true}"#,
    )["pane"]
        .as_u64()
        .unwrap();
    wait_for("the exit counted", || {
        session.call("pane.errors", &format!(r#"{{"pane": {held}}}"#))["panes"][0]["errors"] == 1
    });
    // A zsh, hooked: a command that fails counts, one that succeeds does
    // not; a line matching the watch is marked.
    if Command::new("zsh")
        .arg("-c")
        .arg("true")
        .status()
        .is_ok_and(|ok| ok.success())
    {
        let home = session.dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let params = serde_json::json!({ "command": ["zsh"], "env": { "HOME": home } });
        let shell = session.call("pane.open", &params.to_string())["pane"]
            .as_u64()
            .unwrap();
        session.call("command.run", r#"{"line": "/ BOOM"}"#);
        let typed = format!(r#"{{"pane": {shell}, "text": "true; false\necho BO''OM\n"}}"#);
        session.call("pane.type", &typed);
        wait_for("the failure and the match counted", || {
            let pane = &session.call("pane.errors", &format!(r#"{{"pane": {shell}}}"#))["panes"][0];
            pane["errors"] == 1 && pane["matches"].as_u64().is_some_and(|n| n >= 1)
        });
        session.call("pane.clear_errors", &format!(r#"{{"pane": {shell}}}"#));
        let pane = &session.call("pane.errors", &format!(r#"{{"pane": {shell}}}"#))["panes"][0];
        assert_eq!(
            (pane["errors"].as_u64(), pane["matches"].as_u64()),
            (Some(0), Some(0))
        );
    }
}

#[test]
fn kill_returns_once_the_session_has_ended_so_new_starts_it_again_with_its_layout() {
    let session = Session::start("again");
    session.call("pane.open", "{}");
    let panes = || session.call("pane.list", "{}").as_array().unwrap().len();
    assert_eq!(panes(), 2);
    let out = session.imux(&["kill", "--keep", "-t", "again"]);
    assert!(out.status.success(), "{out:?}");
    // Not listed the moment kill returns: it has ended, not been told to.
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains("again: saved") && !listed.contains(" pane"),
        "{listed}"
    );
    // So new, at once, starts it afresh, on the layout kill kept.
    let out = session.imux(&["new", "-s", "again", "-d"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the layout back", || panes() == 2);
    // Killed without --keep: ended on purpose, its layout forgotten.
    let out = session.imux(&["kill", "-t", "again"]);
    assert!(out.status.success(), "{out:?}");
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(!listed.contains("again"), "{listed}");
    let out = session.imux(&["new", "-s", "again", "-d"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("a fresh start", || panes() == 1);
}

#[test]
fn a_session_started_die_with_ends_with_its_process_its_layout_forgotten() {
    let session = Session::start("watcher");
    let listed = || String::from_utf8_lossy(&session.imux(&["ls"]).stdout).into_owned();
    // A process that has ended is refused, the session never started.
    let mut gone = Command::new("true").spawn().unwrap();
    let pid = gone.id().to_string();
    gone.wait().unwrap();
    let out = session.imux(&["new", "-s", "orphan", "-d", "--die-with", &pid]);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no such process"),
        "{out:?}"
    );
    assert!(!listed().contains("orphan"), "{}", listed());
    // One that runs: the session runs as long as it does.
    let mut parent = Command::new("sleep").arg("60").spawn().unwrap();
    let pid = parent.id().to_string();
    let out = session.imux(&["new", "-s", "child", "-d", "--die-with", &pid]);
    assert!(out.status.success(), "{out:?}");
    // Its panes are not tied to the process: the variable is not theirs.
    session.imux(&[
        "send-keys",
        "-t",
        "child",
        "echo \"[${IMUX_DIE_WITH-unset}]\"",
        "Enter",
    ]);
    wait_for("the pane's environment", || {
        String::from_utf8_lossy(&session.imux(&["capture", "-t", "child"]).stdout)
            .contains("[unset]")
    });
    std::thread::sleep(Duration::from_millis(600));
    assert!(listed().contains("child"), "{}", listed());
    // Renamed, it is still the one that ends, not another begun since
    // under the name it had.
    let out = session.imux(&["rename", "-t", "child", "grown"]);
    assert!(out.status.success(), "{out:?}");
    let out = session.imux(&["new", "-s", "child", "-d"]);
    assert!(out.status.success(), "{out:?}");
    parent.kill().unwrap();
    parent.wait().unwrap();
    wait_for("the session to end with it", || !listed().contains("grown"));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(listed().contains("child"), "{}", listed());
    session.imux(&["kill", "-t", "child"]);
}

#[test]
fn pane_keys_refuses_a_word_that_is_no_key_and_pane_run_says_only_its_own() {
    let session = Session::start("calls");
    let out = session.imux(&[
        "call",
        "-t",
        "calls",
        "pane.keys",
        r#"{"keys":["Return","nokey","Return"]}"#,
    ]);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("nokey"),
        "{out:?}"
    );
    session.call("command.run", r#"{"line":"split v"}"#);
    let ran = session.call("pane.run", r#"{"line":"clear"}"#);
    assert_eq!(ran["said"], serde_json::Value::Null, "{ran}");
}

#[test]
fn a_command_that_cannot_be_done_fails_the_call_as_one_that_does_not_parse() {
    let session = Session::start("fails");
    for line in ["rename-session bad/name", "pane bogus", "instrument maybe"] {
        let out = session.imux(&["cmd", "-t", "fails", line]);
        assert!(!out.status.success(), "{line}: {out:?}");
    }
    let out = session.imux(&["cmd", "-t", "fails", "split v"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn a_pane_cannot_pass_off_a_message_as_one_of_the_session_s_events() {
    let session = Session::start("forged");
    let imux = env!("CARGO_BIN_EXE_imux");
    // From inside a pane (an operator, not an admin).
    session.call(
        "pane.type",
        &serde_json::json!({
            "text": format!("{imux} pub notice.posted fake > {0}/out 2>&1; echo $? >> {0}/out\n",
                session.dir.display())
        })
        .to_string(),
    );
    let out = session.dir.join("out");
    wait_for("the publish to end", || {
        std::fs::read_to_string(&out).is_ok_and(|text| text.lines().count() >= 2)
    });
    let said = std::fs::read_to_string(&out).unwrap_or_default();
    assert!(!said.trim_end().ends_with('0'), "refused: {said}");
}

#[test]
fn a_command_naming_what_is_not_there_fails_the_call() {
    let session = Session::start("absent");
    for line in [
        "open zz",
        "mode zz",
        "notices go 99",
        "host note open 99",
        "host note open",
        "host switch",
    ] {
        let out = session.imux(&["cmd", "-t", "absent", line]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{line}: {out:?}");
        assert!(
            !said.trim().ends_with(' '),
            "{line} says what is missing: {said}"
        );
    }
}

#[test]
fn the_session_ends_with_its_last_pane_however_it_closed() {
    let session = Session::start("lastq");
    let out = session.imux(&["cmd", "-t", "lastq", "kill"]);
    assert!(out.status.success(), "{out:?}");
    // Ended, and forgotten: no session of no panes left running.
    wait_for("the session's end", || {
        let listed = session.imux(&["ls"]);
        !String::from_utf8_lossy(&listed.stdout).contains("lastq")
    });
}

#[test]
fn imux_call_answers_the_host_s_methods_as_an_extension_s_call_is() {
    let session = Session::start("calls");
    let bound = session.call(
        "keys.bind",
        r#"{"keys":"$mod+F9","command":"notify bound # 9"}"#,
    );
    // Written back as it reads again: the words with a `#` quoted.
    assert_eq!(bound["command"], r#"notify info "bound # 9""#, "{bound}");
    // A line the command line runs binds: imux's own `reload` too.
    let bound = session.call("keys.bind", r#"{"keys":"$mod+F8","command":"reload"}"#);
    assert_eq!(bound["command"], "host reload", "{bound}");
    // A command a key's stored line would read otherwise is refused.
    let out = session.imux(&[
        "call",
        "-t",
        "calls",
        "keys.bind",
        r#"{"keys":"$mod+F7","command":"msg bob hi; exit"}"#,
    ]);
    assert!(!out.status.success(), "{out:?}");
    let out = session.imux(&[
        "call",
        "-t",
        "calls",
        "pane.list",
        r#"{"view":"nosuchview"}"#,
    ]);
    assert!(!out.status.success(), "a view not there is an error");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("nosuchview"),
        "{out:?}"
    );
}

#[test]
fn a_pane_command_that_refuses_fails_its_call() {
    let session = Session::start("refuse");
    let out = session.imux(&["send-keys", "-t", "refuse", "C-1"]);
    assert!(!out.status.success(), "no terminal sends C-1: {out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no key"),
        "{out:?}"
    );
    let out = session.imux(&["send-keys", "-t", "refuse", "Enter"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn imux_call_makes_no_command_or_segment_no_extension_owns() {
    let session = Session::start("owned");
    for (method, params) in [
        ("command.register", r#"{"name":"mine"}"#),
        ("bar.set", r#"{"segment":"mesh","text":"x"}"#),
    ] {
        let out = session.imux(&["call", "-t", "owned", method, params]);
        assert!(!out.status.success(), "{method}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("an extension's"),
            "{out:?}"
        );
    }
}

#[test]
fn commands_that_act_say_what_they_did_one_way() {
    let session = Session::start("told");
    for args in [
        vec!["reload", "-t", "told"],
        vec!["run", "-t", "told", "reload"],
    ] {
        let done = session.imux(&args);
        assert!(done.status.success(), "{done:?}");
        assert_eq!(
            String::from_utf8_lossy(&done.stdout).trim(),
            "the config was read again",
            "imux {args:?}"
        );
    }
}

#[test]
fn a_session_starts_without_the_config_s_bad_lines_and_says_which() {
    let name = "badline";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    let config = dir.join("config/imux/config");
    std::fs::write(&config, "nonsense here\nhints off\n").unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    let out = session.imux(&["new", "-s", name, "-d"]);
    assert!(out.status.success(), "it starts: {out:?}");
    let said = notice_texts(&session);
    assert!(
        said.iter().any(|text| text.starts_with("left out: ")
            && text.contains("config line 1: \"nonsense here\"")),
        "{said:?}"
    );
    // Its config read again with the line still there: left out again.
    let reload = || session.imux(&["reload", "-t", name]);
    let done = reload();
    assert!(done.status.success(), "{done:?}");
    assert!(
        String::from_utf8_lossy(&done.stdout).contains("line 1"),
        "{done:?}"
    );
    // One that reads whole is in use: a bad line refuses the next.
    std::fs::write(&config, "hints off\n").unwrap();
    assert!(reload().status.success());
    std::fs::write(&config, "hints off\nnonsense here\n").unwrap();
    let refused = reload();
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("line 2"),
        "{refused:?}"
    );
}

#[test]
fn what_the_config_left_out_is_said_with_the_reload() {
    let session = Session::start("warned");
    let folder = session.dir.join("config/imux/extensions");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("broken.toml"), "this is no manifest").unwrap();
    let done = session.imux(&["reload", "-t", "warned"]);
    assert!(done.status.success(), "{done:?}");
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(
        said.starts_with("the config was read again, but ") && said.contains("broken"),
        "{said}"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn a_machine_going_down_ends_the_programs_first_and_the_layout_is_kept() {
    let session = Session::start("downed");
    session.call("pane.open", r#"{"command":["sleep","300"]}"#);
    let listed = session.call("pane.list", "{}");
    let pids: Vec<String> = listed
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|pane| pane["status"]["pid"].as_u64())
        .map(|pid| pid.to_string())
        .collect();
    assert_eq!(pids.len(), 2, "{listed}");
    // The server is the panes' programs' parent.
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pids[0])).unwrap();
    let after_name = &stat[stat.rfind(')').unwrap() + 2..];
    let server = after_name.split_whitespace().nth(1).unwrap().to_owned();
    // A hang-up to the programs, then the server stopped just after.
    let mut hup = Command::new("kill");
    hup.arg("-HUP").args(&pids);
    assert!(hup.status().unwrap().success());
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        Command::new("kill")
            .args(["-TERM", &server])
            .status()
            .unwrap()
            .success()
    );
    wait_for("the server gone", || {
        !std::path::Path::new(&format!("/proc/{server}")).exists()
    });
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains("downed: saved"), "{listed}");
    let out = session.imux(&["new", "-s", "downed", "-d"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("both panes back", || {
        session.call("pane.list", "{}").as_array().unwrap().len() == 2
    });
}

#[cfg(unix)]
#[test]
fn kill_keep_that_cannot_keep_the_layout_leaves_the_session_running_and_says_so() {
    use std::os::unix::fs::PermissionsExt as _;
    let session = Session::start_with_no_keychain("nokeep");
    let folder = session.dir.join("state/imux");
    wait_for("the layout saved once", || {
        folder.join("nokeep.json").exists()
    });
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::write(folder.join("probe"), "").is_ok() {
        // Run as root: every folder takes a file.
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    // Changed since it was saved: there is something to keep.
    session.call("pane.open", "{}");
    let since = Instant::now();
    let out = session.imux(&["kill", "--keep", "-t", "nokeep"]);
    let took = since.elapsed();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!out.status.success(), "{out:?}");
    // Told why at once, not after waiting for an end that never comes.
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("the layout could not be kept"),
        "{out:?}"
    );
    assert!(took < Duration::from_secs(5), "answered in {took:?}");
    let notices = session.call("notice.list", "{}").to_string();
    assert!(
        notices.contains("the layout could not be kept"),
        "{notices}"
    );
    assert_eq!(
        session.call("pane.list", "{}").as_array().map(Vec::len),
        Some(2)
    );
    let out = session.imux(&["kill", "--keep", "-t", "nokeep"]);
    assert!(out.status.success(), "kept once it can be: {out:?}");
}

#[test]
fn a_layout_exported_carries_no_secret_overwrites_no_other_file_and_a_fifo_never_hangs() {
    use std::os::unix::fs::PermissionsExt as _;
    let session = Session::start("share");
    let params = serde_json::json!({ "command": ["sh"], "env": { "API_TOKEN": "s3cret-42" } });
    session.call("pane.open", &params.to_string());
    let cmd = |line: &str| session.imux(&["cmd", "-t", "share", line]);
    let file = session.dir.join("shared.layout");
    let out = cmd(&format!("export-layout {}", file.display()));
    assert!(out.status.success(), "{out:?}");
    let exported = read(&file);
    assert!(
        exported.contains("\"sh\"") && !exported.contains("s3cret-42"),
        "{exported}"
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "a new layout is the person's alone");
    // Exported again over itself: fine.
    let out = cmd(&format!("export-layout {}", file.display()));
    assert!(out.status.success(), "{out:?}");
    // Over a file of another kind: refused, left as it is.
    let rc = session.dir.join("bashrc");
    std::fs::write(&rc, "export PATH=$HOME/bin:$PATH\n").unwrap();
    let out = cmd(&format!("export-layout {}", rc.display()));
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not written over"),
        "{out:?}"
    );
    assert_eq!(read(&rc), "export PATH=$HOME/bin:$PATH\n");
    // A FIFO: refused at once, the session still answering.
    let fifo = session.dir.join("fifo");
    if std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .is_ok_and(|made| made.success())
    {
        let started = Instant::now();
        for word in ["import-layout", "export-layout"] {
            let out = cmd(&format!("{word} {}", fifo.display()));
            assert!(!out.status.success(), "{word}: {out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("not a regular file"),
                "{word}: {out:?}"
            );
        }
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(
            session.call("pane.list", "{}").as_array().map(Vec::len),
            Some(2)
        );
    }
}

#[test]
fn a_saved_layout_that_cannot_be_read_is_never_saved_over() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-unread", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::create_dir_all(dir.join("state/imux")).unwrap();
    let saved = dir.join("state/imux/unread.json");
    std::fs::write(&saved, "the person's layout").unwrap();
    std::fs::set_permissions(&saved, std::fs::Permissions::from_mode(0o200)).unwrap();
    if std::fs::read(&saved).is_ok() {
        // Run as root: every file reads.
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let session = Session {
        name: "unread".to_owned(),
        dir,
    };
    let out = session.imux(&["new", "-s", "unread", "-d"]);
    assert!(out.status.success(), "the session starts anew: {out:?}");
    let _ = session.imux(&["kill", "-t", "unread"]);
    std::fs::set_permissions(&saved, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        std::fs::read_to_string(&saved).unwrap(),
        "the person's layout",
        "left as it is"
    );
}

#[test]
fn a_scripts_command_and_pane_are_the_sessions_one_list_s() {
    let name = "scripted";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::write(
        dir.join("config/imux/init.rn"),
        "pub fn main() {\n    imux::define(\"hello\", |args| imux::notify(\"hi\"));\n    imux::pane(#{ name: \"counter\", title: \"Counter\", render: |w, h| \"n\" });\n}\n",
    )
    .unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    let out = session.imux(&["new", "-s", name, "-d"]);
    assert!(out.status.success(), "the session starts: {out:?}");
    // An extension may not take a script's command: the script's runs.
    let said = service_says(
        &session,
        &[r#"{"call":{"id":1,"method":"command.register","params":{"name":"hello"}}}"#],
    );
    let reply = said
        .iter()
        .find(|message| message["reply"]["id"] == 1)
        .unwrap()["reply"]["result"]
        .clone();
    assert!(
        reply["Err"]
            .as_str()
            .is_some_and(|why| why.contains("a script's command")),
        "{reply}"
    );
    // pane.open opens every kind :open does, a script's pane too.
    let opened = session.call("pane.open", r#"{"kind":"counter"}"#);
    assert!(opened["pane"].is_u64(), "{opened}");
    // A kind the session has one of: the one open, as `:open` answers.
    let first = session.call("pane.open", r#"{"kind":"chat"}"#);
    let second = session.call("pane.open", r#"{"kind":"chat"}"#);
    assert_eq!(first["pane"], second["pane"], "one chat a session");
    let refused = session.imux(&["call", "-t", name, "pane.open", r#"{"kind":"nope"}"#]);
    assert!(!refused.status.success(), "{refused:?}");
    let why = String::from_utf8_lossy(&refused.stderr).into_owned()
        + &String::from_utf8_lossy(&refused.stdout);
    assert!(why.contains("counter") && why.contains("chat"), "{why}");
}

#[test]
fn keys_and_text_put_back_read_one_way_every_way_in() {
    let session = Session::start("oneway");
    let shown =
        || String::from_utf8_lossy(&session.imux(&["capture", "-t", "oneway"]).stdout).into_owned();
    wait_for("the shell's prompt", || !shown().trim().is_empty());
    // tmux's key names in a terminal's own `key` too, as `imux send`.
    let out = session.imux(&["pane", "-t", "oneway", "key", "BSpace"]);
    assert!(out.status.success(), "{out:?}");
    // A word that is no key fails the whole: nothing typed before it.
    let out = session.imux(&["send-keys", "-t", "oneway", "zz-partial", "C-1"]);
    assert!(!out.status.success(), "{out:?}");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!shown().contains("zz-partial"), "{}", shown());
    // input.replay puts an entry back as `:input paste N` does: on the
    // prompt, never run.
    let kept = session.call("input.snippet", r#"{"text":"echo zq-$((6*7))\n"}"#);
    let id = kept["id"].as_u64().unwrap();
    session.call("input.replay", &format!(r#"{{"id":{id}}}"#));
    wait_for("the line on the prompt", || {
        shown().contains("echo zq-$((6*7))")
    });
    std::thread::sleep(Duration::from_millis(500));
    assert!(!shown().contains("zq-42"), "run: {}", shown());
    // A terminal in copy mode takes it, by either way.
    assert!(
        session
            .imux(&["pane", "-t", "oneway", "scroll"])
            .status
            .success()
    );
    let out = session.imux(&["cmd", "-t", "oneway", &format!("input paste {id}")]);
    assert!(out.status.success(), "{out:?}"); // So does the chat, its line: what takes a paste, not a kind.
    let chat = session.call("pane.open", r#"{"kind":"chat"}"#)["pane"].clone();
    let out = session.imux(&[
        "call",
        "-t",
        "oneway",
        "input.replay",
        &format!(r#"{{"id":{id},"pane":{chat}}}"#),
    ]);
    assert!(out.status.success(), "{out:?}");
    // A feed takes no paste: refused, never said done.
    let feed = session.call("pane.open", r#"{"kind":"feed"}"#)["pane"].clone();
    let out = session.imux(&[
        "call",
        "-t",
        "oneway",
        "input.replay",
        &format!(r#"{{"id":{id},"pane":{feed}}}"#),
    ]);
    assert!(!out.status.success(), "{out:?}");
}

/// Runs `imux mcp` on `lines` (JSON-RPC), answering each.
fn mcp(session: &Session, lines: &[serde_json::Value]) -> Vec<serde_json::Value> {
    use std::io::Write as _;
    let mut child = session
        .command(&["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for line in lines {
            writeln!(stdin, "{line}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

#[test]
fn typing_into_a_pane_that_takes_none_is_refused_in_the_calls_words() {
    let session = Session::start("s34chat");
    let opened = session.call("pane.open", r#"{"kind":"chat"}"#);
    let chat = opened["pane"].as_u64().unwrap();
    let out = session.imux(&[
        "call",
        "-t",
        "s34chat",
        "pane.type",
        &format!(r#"{{"pane":{chat},"text":"hello"}}"#),
    ]);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    let keys = session.imux(&["send-keys", "-t", "s34chat", "-p", &chat.to_string(), "a"]);
    // input.replay of a snippet into the same pane goes in.
    let kept = session.call("input.snippet", r#"{"text":"hello"}"#);
    let replay = session.imux(&[
        "call",
        "-t",
        "s34chat",
        "input.replay",
        &format!(r#"{{"pane":{chat},"id":{}}}"#, kept["id"]),
    ]);
    assert!(replay.status.success());
    assert!(!out.status.success(), "{out:?}");
    assert!(
        said.contains("takes no typing"),
        "in the call's words: {said}"
    );
    assert!(!keys.status.success(), "{keys:?}");
}

#[test]
fn mcp_wait_for_without_a_pane_reads_the_one_focused_as_it_began() {
    let session = Session::start("s34wait");
    // Pane 1 shows the text; pane 2 (focused) does not.
    session.call("pane.type", r#"{"text":"echo ZZ''QX\n"}"#);
    wait_for("pane 1 to show it", || {
        session.call("pane.read", r#"{"pane":1}"#)["text"]
            .as_str()
            .is_some_and(|t| t.contains("ZZQX"))
    });
    let opened = session.call("pane.open", "{}");
    let two = opened["pane"].as_u64().unwrap();
    assert_eq!(
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["focused"] == true)
            .unwrap()["pane"],
        two
    );
    // Focus goes back to pane 1 a second into the wait.
    let dir = session.dir.clone();
    let mover = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        let _ = Command::new(env!("CARGO_BIN_EXE_imux"))
            .args(["call", "-t", "s34wait", "pane.focus", r#"{"pane":1}"#])
            .env("IMUX_DIR", dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output();
    });
    let answers = mcp(
        &session,
        &[
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"wait_for","arguments":{"session":"s34wait","text":"ZZQX","timeout_ms":5000}}}),
        ],
    );
    mover.join().unwrap();
    let result = &answers[1]["result"];
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    // Asked while pane 2 had the focus: its wait should be pane 2's.
    assert_eq!(
        result["isError"], true,
        "the wait answered from another pane: {text}"
    );
}

/// Where pane `pane` is, as pane.list's status has it.
fn cwd_of(session: &Session, pane: u64) -> Option<String> {
    let panes = session.call("pane.list", "{}");
    panes
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pane"] == pane)
        .and_then(|p| p["status"]["cwd"].as_str().map(str::to_owned))
}

#[test]
fn a_relative_folder_given_to_imux_open_is_the_callers() {
    let session = Session::start("relcwd");
    let caller = session.dir.join("caller");
    std::fs::create_dir_all(caller.join("sub")).unwrap();
    let out = session
        .command(&["open", "-t", "relcwd", "-c", "sub"])
        .current_dir(&caller)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let pane: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    // Read until its program has gone there: under load the first
    // reading can come before the shell has started in it.
    // As the system names it: macOS's /tmp is /private/tmp.
    let want = caller.join("sub").canonicalize().unwrap();
    let want = want.display().to_string();
    wait_for("its folder", || {
        cwd_of(&session, pane).as_deref() == Some(want.as_str())
    });
}

#[test]
fn a_startup_script_runs_when_a_layout_brings_its_pane_back_and_a_layout_carries_it() {
    let session = Session::start("layouts");
    let script = session.dir.join("start.sh");
    let marker = session.dir.join("started");
    std::fs::write(
        &script,
        format!("echo started-$((6*7)) > '{}'\n", marker.display()),
    )
    .unwrap();
    let cmd = |line: &str| {
        let out = session.imux(&["cmd", "-t", "layouts", line]);
        assert!(out.status.success(), "{line}: {out:?}");
    };
    cmd(&format!("startup {}", script.display()));
    cmd("label web");
    cmd("describe the web server");
    // Set, it waits for the pane to load.
    std::thread::sleep(Duration::from_millis(300));
    assert!(!marker.exists(), "not run when set");
    // Exported: its name, description and script in the file.
    let file = session.dir.join("web.layout");
    cmd(&format!("export-layout {}", file.display()));
    let exported = read(&file);
    for said in ["\"web\"", "the web server", "start.sh"] {
        assert!(exported.contains(said), "{said} in {exported}");
    }
    // Imported beside what is open: a pane more, its script run in it.
    let panes = || session.call("pane.list", "{}").as_array().unwrap().len();
    cmd(&format!("append_layout {}", file.display()));
    wait_for("the layout's pane", || panes() == 2);
    wait_for("the script run", || read(&marker).contains("started-42"));
    // The session brought back: both run theirs again.
    std::fs::remove_file(&marker).unwrap();
    let out = session.imux(&["kill", "--keep", "-t", "layouts"]);
    assert!(out.status.success(), "{out:?}");
    let out = session.imux(&["new", "-s", "layouts", "-d"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the script run again", || {
        marker.exists() && read(&marker).contains("started-42")
    });
}

#[test]
fn a_reload_runs_the_scripts_again_and_a_failing_command_fails_the_run() {
    let session = Session::start("rerun");
    let init = session.dir.join("config/imux/init.rn");
    let run = |name: &str| session.imux(&["run", "-t", "rerun", name]);
    assert!(!run("hello").status.success(), "no script defines it yet");
    std::fs::write(
        &init,
        r#"pub fn main() { imux::define("hello", |a| imux::notify("hi")); }"#,
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "rerun"]);
    assert!(done.status.success(), "{done:?}");
    let hello = run("hello");
    assert!(hello.status.success(), "{hello:?}");
    // Run again: what it defines now, the old one gone; a command that
    // never ends stopped, and the run fails, each time.
    std::fs::write(
        &init,
        r#"pub fn main() { imux::define("spin", |a| (0..).iter().count()); }"#,
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "rerun"]);
    assert!(done.status.success(), "{done:?}");
    assert!(!run("hello").status.success(), "gone with the reload");
    for _ in 0..2 {
        let started = Instant::now();
        let spin = run("spin");
        assert!(!spin.status.success(), "{spin:?}");
        assert!(
            String::from_utf8_lossy(&spin.stderr).contains("ran too long"),
            "{spin:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}

/// A session `name` (not started) with extension `name` of `role`: a
/// shell script given imux's path as `$1`, its body run only in this
/// session (one it starts starts it too), its output in the file `out`.
fn with_extension(name: &str, role: &str, body: &str) -> (Session, PathBuf) {
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux/extensions")).unwrap();
    let out = dir.join("out");
    let script = dir.join("ext.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n[ \"$IMUX_SESSION\" = {name} ] || exec sleep 60\nexec >{} 2>&1\n{body}\nsleep 60\n",
            out.display()
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join(format!("config/imux/extensions/{name}.toml")),
        format!(
            "command = [\"sh\", \"{}\", \"{}\"]\nrole = \"{role}\"\nautostart = true\n",
            script.display(),
            env!("CARGO_BIN_EXE_imux")
        ),
    )
    .unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    (session, out)
}

#[test]
fn an_extension_s_own_imux_commands_are_held_to_its_role() {
    let name = "asrole";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let (go, env) = (dir.join("go"), dir.join("env"));
    // A viewer extension that runs imux itself: a read, a split, a rename,
    // a wait on a pane's output, a write to its stdout (once the test
    // reads it), a session of its own (where it starts again, and does
    // nothing), a kill.
    let (session, out) = with_extension(
        name,
        "viewer",
        &format!(
            "\"$1\" call pane.list >/dev/null && echo read-ok\n\
             \"$1\" run split v && echo split-ok\n\"$1\" rename pwned && echo rename-ok\n\
             echo typed | \"$1\" stream input && echo stream-ok\n\
             timeout 5 \"$1\" stream output:wait </dev/null >/dev/null; echo waited\n\
             while [ ! -f {go} ]; do sleep 0.1; done\n\
             timeout 5 python3 -c 'import sys, time; sys.path.insert(0, \"{examples}\"); import imux; \
             c = imux.Kernel(\"forger\").stream(None, \"stdout\"); c.sendall(b\"forged\\n\"); time.sleep(1)'; \
             echo forged\n\
             env -u IMUX -u IMUX_SESSION \"$1\" new -s asrole2 -d -- sh -c 'env >{env}; sleep 60'\n\
             \"$1\" kill; echo done",
            go = go.display(),
            env = env.display(),
            examples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/extensions"),
        ),
    );
    let started = session.imux(&["new", "-s", name, "-d"]);
    assert!(started.status.success(), "{started:?}");
    let pane = session.call("pane.list", "{}")[0]["pane"].as_u64().unwrap();
    // The pane's stdout read by its owner, the viewer let write to it.
    let (mut reader, read) = session.follow(pane, "stdout");
    wait_for("the owner reading stdout", || {
        session
            .call("pane.streams", &format!("{{\"pane\":{pane}}}"))
            .to_string()
            .contains("stdout")
    });
    std::fs::write(&go, "").unwrap();
    wait_for("the extension's commands", || {
        std::fs::read_to_string(&out).is_ok_and(|said| said.contains("done"))
    });
    let said = std::fs::read_to_string(&out).unwrap();
    assert!(said.contains("read-ok"), "a viewer reads: {said}");
    assert!(
        !said.contains("split-ok"),
        "a viewer splits nothing: {said}"
    );
    assert!(!said.contains("rename-ok"), "nor renames: {said}");
    assert!(said.contains("needs the"), "{said}");
    assert!(
        !said.contains("stream-ok"),
        "a viewer types nothing: {said}"
    );
    assert!(
        said.contains("output:wait (its pane held back while behind) needs the operator role"),
        "a viewer holds no pane back: {said}"
    );
    assert!(
        said.contains("ending the session needs the admin role"),
        "a refused kill says why: {said}"
    );
    let alive = session.imux(&["ls"]);
    assert!(
        String::from_utf8_lossy(&alive.stdout).contains(name),
        "a viewer's kill ends nothing: {alive:?}"
    );
    let _ = reader.kill();
    let _ = reader.wait();
    assert!(
        !std::fs::read_to_string(&read)
            .unwrap_or_default()
            .contains("forged"),
        "a viewer writes nothing into a pane's stdout"
    );
    // The session it started is the owner's: no pane of it has its token.
    wait_for("the other session's pane", || {
        std::fs::read_to_string(&env).is_ok_and(|env| env.contains("IMUX_TERMINAL"))
    });
    let _ = session.imux(&["kill", "-t", "asrole2"]);
    let env = std::fs::read_to_string(&env).unwrap();
    assert!(!env.contains("IMUX_EXTENSION"), "{env}");
}

#[test]
fn an_operator_extension_binds_no_timer_s_line_nor_closes_the_last_pane() {
    let name = "asop";
    let (session, out) = with_extension(
        name,
        "operator",
        "\"$1\" call keys.bind '{\"keys\":\"$mod+F2\",\"command\":\"timer +1s touch /nonexistent/x\"}' && echo bind-ok\n\
         p=$(\"$1\" call pane.list | grep -o '\"pane\": *[0-9]*' | head -n 1 | tr -dc 0-9)\n\
         \"$1\" call pane.close \"{\\\"pane\\\":$p}\" && echo close-ok\n\
         echo done",
    );
    let started = session.imux(&["new", "-s", name, "-d"]);
    assert!(started.status.success(), "{started:?}");
    wait_for("the operator's commands", || {
        std::fs::read_to_string(&out).is_ok_and(|said| said.contains("done"))
    });
    let said = std::fs::read_to_string(&out).unwrap();
    assert!(
        !said.contains("bind-ok"),
        "a timer's line is a host line: {said}"
    );
    assert!(said.contains("a key bound below admin"), "{said}");
    assert!(!said.contains("close-ok"), "the last pane stays: {said}");
    assert!(said.contains("the session's last"), "{said}");
    assert!(
        String::from_utf8_lossy(&session.imux(&["ls"]).stdout).contains(name),
        "an operator's pane.close ends no session"
    );
}

#[test]
fn a_gated_program_never_runs_without_its_gate_opened() {
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-gate-shut", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mark = dir.join("ran");
    // No terminal of a session to wait in: the gate cannot be reached.
    let out = Command::new(env!("CARGO_BIN_EXE_imux"))
        .args(["task-wrap", "--gate", "--", "touch"])
        .arg(&mark)
        .env_remove("IMUX")
        .env_remove("IMUX_TERMINAL")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(!mark.exists(), "a gate fails closed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setting_is_kept_only_when_it_reads_and_never_another_line() {
    let session = Session::start("sets");
    let config = session.dir.join("config/imux/config");
    std::fs::write(&config, "hints on\n").unwrap();
    let done = session.imux(&["reload", "-t", "sets"]);
    assert!(done.status.success(), "{done:?}");
    for line in [
        "host setting hints garbage",
        "host setting exec-service pwn /bin/true",
        "set timeoutlen abc",
    ] {
        let _ = session.imux(&["run", "-t", "sets", line]);
        assert_eq!(
            std::fs::read_to_string(&config).unwrap(),
            "hints on\n",
            "{line}: nothing written"
        );
    }
    let set = session.imux(&["run", "-t", "sets", "set hints off"]);
    assert!(set.status.success(), "{set:?}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "hints off\n");
    // What it wrote reads: a session starts from it.
    let next = session.imux(&["new", "-s", "sets2", "-d"]);
    assert!(next.status.success(), "{next:?}");
    let _ = session.imux(&["kill", "-t", "sets2"]);
}

/// The mesh's proxy is named to new panes' programs when the config says
/// so, and to none before or after.
#[test]
#[cfg(target_os = "linux")]
fn new_panes_have_the_mesh_s_proxy_only_while_the_config_names_one() {
    let session = Session::start("proxied");
    let config = session.dir.join("config/imux/config");
    let opened = || {
        session.call("pane.open", r#"{"command": ["sleep", "300"]}"#)["pane"]
            .as_u64()
            .unwrap()
    };
    let reload = |text: &str| {
        std::fs::write(&config, text).unwrap();
        let done = session.imux(&["reload", "-t", "proxied"]);
        assert!(done.status.success(), "{done:?}");
    };
    let (own, none) = (std::env::var("ALL_PROXY"), std::env::var("NO_PROXY"));
    let before = opened();
    reload("set $mesh_proxy 1080\n");
    let on = opened();
    reload("set $mesh_proxy off\n");
    let after = opened();
    let proxy = |pane| pane_variable(&session, pane, "ALL_PROXY");
    assert_eq!(proxy(on), "socks5h://127.0.0.1:1080");
    assert_eq!(
        pane_variable(&session, on, "all_proxy"),
        "socks5h://127.0.0.1:1080"
    );
    assert_eq!(
        pane_variable(&session, on, "NO_PROXY"),
        none.unwrap_or_else(|_| "localhost,127.0.0.1,::1".to_owned())
    );
    let own = own.unwrap_or_default();
    assert_eq!((proxy(before), proxy(after)), (own.clone(), own));
}

#[test]
fn a_setting_changed_leaves_the_scripts_running_and_a_reload_runs_them_again() {
    let session = Session::start("keeps");
    let init = session.dir.join("config/imux/init.rn");
    std::fs::write(
        &init,
        r#"pub fn main() { imux::progress("long", #{ value: 10, text: "on its way" }); }"#,
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "keeps"]);
    assert!(done.status.success(), "{done:?}");
    let tasks = || {
        let out = session.imux(&["call", "-t", "keeps", "progress.list"]);
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(tasks().contains("on its way"), "{}", tasks());
    // A setting changed reads the config alone: the task stays.
    let set = session.imux(&["run", "-t", "keeps", "set hints off"]);
    assert!(set.status.success(), "{set:?}");
    assert!(tasks().contains("on its way"), "{}", tasks());
    // Read again on purpose, the scripts run again: what they held goes.
    std::fs::write(&init, "pub fn main() {}").unwrap();
    let done = session.imux(&["reload", "-t", "keeps"]);
    assert!(done.status.success(), "{done:?}");
    assert!(!tasks().contains("on its way"), "{}", tasks());
}

#[test]
fn a_plugin_s_program_shows_its_progress_and_triggers_an_action_heard_by_its_script() {
    let name = "actions";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux/plugins")).unwrap();
    // A program beside the session: its progress, then a `built` for each
    // `build` streamed into its stdin.
    std::fs::write(
        dir.join("config/imux/plugins/build.rn"),
        r#"pub fn main() {
    imux::action(#{ name: "build", params: #{ target: "string" } });
    imux::action(#{ name: "built", params: #{ target: "string", n: "number" } });
    imux::listen("built", |params| imux::notice("info", `built ${params.target} ${params.n}`));
    let p = imux::spawn(#{
        name: "builder",
        command: ["sh", "-c", "echo '{\"progress\": 40, \"text\": \"compiling\"}'; n=0; while read line; do n=$((n+1)); echo \"{\\\"trigger\\\": \\\"built\\\", \\\"params\\\": {\\\"target\\\": \\\"all\\\", \\\"n\\\": $n}}\"; done"],
    });
    imux::listen("build", p);
}
"#,
    )
    .unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    let out = session.imux(&["new", "-s", name, "-d"]);
    assert!(out.status.success(), "the session starts: {out:?}");
    // Its progress, as the monitor shows it.
    wait_for("its progress", || {
        let tasks = session.call("progress.list", "{}");
        tasks["tasks"][0]["text"] == "compiling"
    });
    let tasks = session.call("progress.list", "{}");
    assert_eq!(tasks["tasks"][0]["script"], "build", "{tasks}");
    assert_eq!(tasks["tasks"][0]["name"], "builder", "{tasks}");
    assert_eq!(tasks["tasks"][0]["value"], 40.0, "{tasks}");
    let actions = session.call("action.list", "{}");
    assert_eq!(actions["actions"][0]["name"], "build", "{actions}");
    assert_eq!(
        actions["actions"][1]["params"],
        serde_json::json!({ "n": "number", "target": "string" })
    );
    // A required parameter missing: refused, and said so.
    let refused = session.imux(&["trigger", "-t", name, "build"]);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("build needs target"),
        "{refused:?}"
    );
    // Triggered from the command line, then by a call: each streamed into
    // the program, its `built` heard by the script.
    let done = session.imux(&["trigger", "-t", name, "build", "target=all"]);
    assert!(done.status.success(), "{done:?}");
    assert!(
        String::from_utf8_lossy(&done.stdout).contains("build triggered (1 listening)"),
        "{done:?}"
    );
    let called = session.call(
        "action.trigger",
        r#"{"name": "build", "params": {"target": "all"}}"#,
    );
    assert_eq!(called["listeners"], 1, "{called}");
    wait_for("the script heard built twice", || {
        let notices = session.call("notice.list", "{}");
        let texts: Vec<&str> = notices["notices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|notice| notice["text"].as_str())
            .collect();
        texts.contains(&"built all 1") && texts.contains(&"built all 2")
    });
}

/// A hooked bash opened in `session` (a home of its own): its pane, once
/// its prompt is drawn.
fn hooked_bash(session: &Session) -> u64 {
    let home = session.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let params = serde_json::json!({ "command": ["bash"], "env": { "HOME": home } });
    let pane = session.call("pane.open", &params.to_string())["pane"]
        .as_u64()
        .unwrap();
    wait_for("the shell hooked", || {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["pane"] == pane && p["status"]["shell"]["hooked"] == true)
    });
    pane
}

/// The text of tool call `id`'s answer among `answers`, and whether it
/// is an error.
fn tool_text(answers: &[serde_json::Value], id: u64) -> (String, bool) {
    let answer = answers
        .iter()
        .find(|answer| answer["id"] == id)
        .unwrap_or_else(|| panic!("no answer {id}: {answers:?}"));
    let result = &answer["result"];
    (
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        result["isError"] == true,
    )
}

#[test]
fn mcp_run_shell_command_answers_with_its_own_end_not_the_one_typed_after() {
    let session = Session::start("s5own");
    let pane = hooked_bash(&session);
    // A line typed ahead while the command runs: it ends right after.
    let dir = session.dir.clone();
    let typist = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        let _ = Command::new(env!("CARGO_BIN_EXE_imux"))
            .args([
                "call",
                "-t",
                "s5own",
                "pane.type",
                &format!(r#"{{"pane":{pane},"text":"echo typed-ahead\n"}}"#),
            ])
            .env("IMUX_DIR", dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output();
    });
    let answers = mcp(
        &session,
        &[
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"run_shell_command","arguments":{"pane":pane,"command":"sleep 1; echo MINE; (exit 5)"}}}),
        ],
    );
    typist.join().unwrap();
    let (text, error) = tool_text(&answers, 2);
    assert!(!error, "{text}");
    let said: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(said["exit_code"], 5, "its own exit code: {said}");
    assert!(said["output"].as_str().unwrap().contains("MINE"), "{said}");
    assert!(said["duration_ms"].as_u64().unwrap() >= 900, "{said}");
}

#[test]
fn mcp_run_shell_command_goes_on_through_a_rename() {
    let session = Session::start("s5named");
    let pane = hooked_bash(&session);
    let answers = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(700));
            let out = session.imux(&["rename", "-t", "s5named", "s5other"]);
            assert!(out.status.success(), "{out:?}");
        });
        mcp(
            &session,
            &[
                serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
                serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
                "name":"run_shell_command","arguments":{"pane":pane,"command":"sleep 2; echo MINE; (exit 5)"}}}),
            ],
        )
    });
    session.imux(&["rename", "-t", "s5other", "s5named"]);
    let (text, error) = tool_text(&answers, 2);
    assert!(!error, "{text}");
    let said: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(said["exit_code"], 5, "{said}");
    assert!(said["output"].as_str().unwrap().contains("MINE"), "{said}");
}

#[test]
fn mcp_wait_for_finds_output_not_the_line_typed_and_fresh_text_past_a_scroll() {
    let session = Session::start("s5wait");
    let pane = hooked_bash(&session);
    // The line typed holds the text; its output a moment later.
    session.call(
        "pane.type",
        &format!(r#"{{"pane":{pane},"text":"sleep 1.5; echo READY-42\n"}}"#),
    );
    let since = Instant::now();
    let answers = mcp(
        &session,
        &[
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"wait_for","arguments":{"pane":pane,"text":"READY-42","timeout_ms":8000}}}),
        ],
    );
    let (text, error) = tool_text(&answers, 2);
    assert!(!error, "{text}");
    assert!(
        since.elapsed() >= Duration::from_millis(1200),
        "found in the line typed, not the output: {text}"
    );
    // Fresh: the old match scrolls away as the new one comes, in one look.
    session.call(
        "pane.type",
        &format!(r#"{{"pane":{pane},"text":"clear; echo BUILD-OK\n"}}"#),
    );
    wait_for("the first build", || {
        session.call("pane.read", &format!(r#"{{"pane":{pane}}}"#))["text"]
            .as_str()
            .is_some_and(|t| t.lines().any(|line| line.trim() == "BUILD-OK"))
    });
    std::thread::sleep(Duration::from_millis(300));
    session.call(
        "pane.type",
        &format!(r#"{{"pane":{pane},"text":"sleep 1; seq 1 100; echo BUILD\"\"-OK\n"}}"#),
    );
    let answers = mcp(
        &session,
        &[
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"wait_for","arguments":{"pane":pane,"text":"BUILD-OK","fresh":true,"timeout_ms":6000}}}),
        ],
    );
    let (text, error) = tool_text(&answers, 2);
    assert!(!error, "the new text was missed: {text}");
}

#[test]
fn mcp_overview_of_no_session_says_so() {
    let session = Session::start("s5none");
    let answers = mcp(
        &session,
        &[
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"session_overview","arguments":{"session":"zz"}}}),
        ],
    );
    let (text, error) = tool_text(&answers, 2);
    assert!(error && text.contains("no session zz"), "{text}");
}

/// One tool called through `imux mcp`: its answer's text, and whether
/// it is an error.
fn mcp_tool(session: &Session, name: &str, arguments: &serde_json::Value) -> (String, bool) {
    let answers = mcp(
        session,
        &[
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":name,"arguments":arguments}}),
        ],
    );
    tool_text(&answers, 2)
}

#[test]
fn mcp_wait_for_fresh_finds_text_as_the_alternate_screen_ends_or_begins() {
    let session = Session::start("s6alt");
    let pane = hooked_bash(&session);
    // Begun on the alternate screen; the text comes as it ends.
    session.call(
        "pane.type",
        &format!(
            r#"{{"pane":{pane},"text":"printf '\\e[?1049h'; sleep 2; printf '\\e[?1049l'; echo FIN-$((6*7))\n"}}"#
        ),
    );
    std::thread::sleep(Duration::from_millis(600));
    let wanted = serde_json::json!({"pane":pane,"text":"FIN-42","fresh":true,"timeout_ms":5000});
    let (text, error) = mcp_tool(&session, "wait_for", &wanted);
    assert!(!error, "the text as the alternate screen ended: {text}");
    // Begun on the main screen; the text comes on the alternate one.
    session.call(
        "pane.type",
        &format!(
            r#"{{"pane":{pane},"text":"sleep 1; printf '\\e[?1049h'; echo READY-$((6*7)); sleep 3; printf '\\e[?1049l'\n"}}"#
        ),
    );
    let wanted = serde_json::json!({"pane":pane,"text":"READY-42","fresh":true,"timeout_ms":3500});
    let (text, error) = mcp_tool(&session, "wait_for", &wanted);
    assert!(!error, "the text on the alternate screen: {text}");
}

#[test]
fn mcp_wait_for_fresh_finds_text_drawn_above_the_cursor() {
    let session = Session::start("s6above");
    let pane = hooked_bash(&session);
    // As a progress display draws: up, over a line, and back at once.
    session.call(
        "pane.type",
        &format!(
            r#"{{"pane":{pane},"text":"printf 'a\\nb\\nc\\n'; sleep 2; printf '\\e[3ADONE-%d\\e[3B\\r' $((6*7)); sleep 3\n"}}"#
        ),
    );
    std::thread::sleep(Duration::from_millis(700));
    let wanted = serde_json::json!({"pane":pane,"text":"DONE-42","fresh":true,"timeout_ms":4000});
    let (text, error) = mcp_tool(&session, "wait_for", &wanted);
    assert!(!error, "the text above the cursor: {text}");
}

#[test]
fn mcp_wait_for_leaves_out_lines_typed_long_ago() {
    let session = Session::start("s6old");
    let pane = hooked_bash(&session);
    let run = |command: &str| {
        let (text, error) = mcp_tool(
            &session,
            "run_shell_command",
            &serde_json::json!({"pane":pane,"command":command}),
        );
        assert!(!error, "{text}");
    };
    run(": OLD-9");
    for _ in 0..8 {
        run("true");
    }
    let wanted = serde_json::json!({"pane":pane,"text":"OLD-9","timeout_ms":1500});
    let (text, error) = mcp_tool(&session, "wait_for", &wanted);
    assert!(
        error,
        "a line typed nine commands ago taken for output: {text}"
    );
}

#[test]
fn mcp_exec_bash_ends_and_leaves_the_pane_usable() {
    let session = Session::start("s6exec");
    let pane = hooked_bash(&session);
    let run = |command: &str| {
        let (text, error) = mcp_tool(
            &session,
            "run_shell_command",
            &serde_json::json!({"pane":pane,"command":command,"timeout_ms":6000}),
        );
        assert!(!error, "{text}");
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };
    // What it can't read starts nothing, and ends no command.
    for bad in ["if [ 1 ]; then echo x; done", "# nothing"] {
        let since = std::time::Instant::now();
        let said = run(bad);
        assert_eq!(said["done"], true, "{said}");
        assert!(
            said["note"].as_str().unwrap().contains("ran nothing"),
            "{said}"
        );
        assert!(since.elapsed() < Duration::from_secs(5), "{said}");
    }
    let said = run("exec bash");
    assert_eq!(said["done"], true, "{said}");
    assert!(said["exit_code"].is_null(), "{said}");
    assert!(
        said["note"]
            .as_str()
            .unwrap_or_default()
            .contains("never said"),
        "{said}"
    );
    let said = run("echo after-$((1+1))");
    assert_eq!(said["done"], true, "{said}");
    assert!(
        said["output"].as_str().unwrap().contains("after-2"),
        "{said}"
    );
}

#[test]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    ignore = "a shell's exec is told apart from a printed prompt through /proc or macOS's ps only"
)]
fn mcp_a_command_printing_a_prompt_mark_then_waiting_runs_on_to_its_end() {
    let session = Session::start("s9mark");
    let pane = hooked_bash(&session);
    // An unsigned prompt mark, then the shell waits in a builtin, quiet
    // and idle in front: still the hooked shell running its command.
    let (text, error) = mcp_tool(
        &session,
        "run_shell_command",
        &serde_json::json!({"pane":pane,"timeout_ms":8000,
            "command":"printf '\\e]133;A\\a'; read -t 3 x; echo after-$((1+1)); false"}),
    );
    assert!(!error, "{text}");
    let said: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(said["done"], true, "{said}");
    assert_eq!(said["exit_code"], 1, "{said}");
    assert!(
        said["output"].as_str().unwrap().contains("after-2"),
        "{said}"
    );
}

#[test]
fn a_prompt_mark_of_the_person_s_own_after_imux_s_keeps_the_shell_hooked() {
    let session = Session::start("s9own");
    let pane = hooked_bash(&session);
    // Their own integration marks each prompt, unsigned, after the hook.
    let (text, error) = mcp_tool(
        &session,
        "run_shell_command",
        &serde_json::json!({"pane":pane,
            "command":"PROMPT_COMMAND=\"$PROMPT_COMMAND; printf '\\e]133;A\\a'\""}),
    );
    assert!(!error, "{text}");
    std::thread::sleep(Duration::from_millis(1500));
    let listed = session.call("pane.list", "{}");
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pane"] == pane)
        .unwrap();
    assert_eq!(row["status"]["shell"]["hooked"], true, "{row}");
}

#[test]
fn mcp_a_stray_prompt_mark_never_makes_a_shell_not_hooked_wait_for_its_end() {
    let session = Session::start("s9stray");
    let home = session.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let params = serde_json::json!({ "command": ["bash", "--norc"], "env": { "HOME": home } });
    let pane = session.call("pane.open", &params.to_string())["pane"]
        .as_u64()
        .unwrap();
    session.call(
        "pane.type",
        &serde_json::json!({"pane":pane,"text":"printf '\\e]133;A\\a'\n"}).to_string(),
    );
    wait_for("the stray mark read", || {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["pane"] == pane && p["status"]["shell"]["marks"].as_u64() > Some(0))
    });
    let (text, error) = mcp_tool(
        &session,
        "run_shell_command",
        &serde_json::json!({"pane":pane,"command":"echo hi-$((1+1))","timeout_ms":5000}),
    );
    assert!(!error, "{text}");
    let said: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(said["done"], true, "{said}");
    assert!(said["output"].as_str().unwrap().contains("hi-2"), "{said}");
}

/// A pane running dash (a shell imux does not hook), its first prompt
/// drawn.
fn dash_pane(session: &Session) -> u64 {
    let home = session.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let params = serde_json::json!({ "command": ["dash"], "env": { "HOME": home, "PS1": "$ " } });
    let pane = session.call("pane.open", &params.to_string())["pane"]
        .as_u64()
        .unwrap();
    wait_for("dash's prompt", || {
        let read = session.call(
            "pane.read",
            &serde_json::json!({ "pane": pane }).to_string(),
        );
        read["text"].as_str().unwrap_or("").contains('$')
    });
    pane
}

/// A shell not hooked is done only once its prompt is drawn again: a
/// builtin waiting on input (`read`) is still running, however quiet; and
/// output that did not end its line does not keep the prompt.
#[test]
fn mcp_a_shell_not_hooked_is_done_only_at_its_prompt_again() {
    let session = Session::start("s14dash");
    let pane = dash_pane(&session);
    let (text, error) = mcp_tool(
        &session,
        "run_shell_command",
        &serde_json::json!({"pane":pane,"command":"read v; echo got=$v","timeout_ms":2000}),
    );
    assert!(!error, "{text}");
    let said: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(said["done"], false, "{said}");
    let pane = dash_pane(&session);
    let (text, error) = mcp_tool(
        &session,
        "run_shell_command",
        &serde_json::json!({"pane":pane,"command":"printf 'a\\nb'","timeout_ms":5000}),
    );
    assert!(!error, "{text}");
    let said: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(said["done"], true, "{said}");
    assert_eq!(said["output"], "a\nb", "{said}");
}

/// A long line goes to a shell that takes pastes as one paste: read
/// whole, run, its output its own.
#[test]
fn mcp_a_long_command_line_is_read_whole() {
    if Command::new("zsh").arg("-fc").arg("true").status().is_err() {
        return;
    }
    let session = Session::start("s14long");
    let home = session.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    // A .zshrc, so no first-run menu asks for one.
    std::fs::write(home.join(".zshrc"), "PS1='%% '\n").unwrap();
    // zsh's line editor takes typed keys one by one, slowly on a long line.
    let params = serde_json::json!({ "command": ["zsh"], "env": { "HOME": home } });
    let pane = session.call("pane.open", &params.to_string())["pane"]
        .as_u64()
        .unwrap();
    wait_for("the shell hooked", || {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["pane"] == pane && p["status"]["shell"]["hooked"] == true)
    });
    let command = format!(": {}; echo END-$((2+3))", "x".repeat(60_000));
    let (text, error) = mcp_tool(
        &session,
        "run_shell_command",
        &serde_json::json!({"pane":pane,"command":command,"timeout_ms":10_000}),
    );
    assert!(!error, "{text}");
    let said: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(said["done"], true, "{said}");
    assert_eq!(said["exit_code"], 0, "{said}");
    assert!(
        said["output"].as_str().unwrap().ends_with("END-5"),
        "{said}"
    );
}

/// A hooked shell that has not read the line typed (stopped here) keeps
/// its pane claimed past the call's timeout: the next command refused,
/// never typed in behind it; taken again once the line has run.
#[test]
fn mcp_a_line_its_shell_has_not_read_keeps_the_pane() {
    use std::io::{BufRead as _, Write as _};
    let session = Session::start("s14unread");
    let pane = hooked_bash(&session);
    let pid = session
        .call("pane.list", "{}")
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pane"] == pane)
        .and_then(|p| p["status"]["pid"].as_u64())
        .unwrap();
    let signal = |sig: &str| {
        let sent = Command::new("kill")
            .args([sig, &pid.to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
    };
    let mut child = session
        .command(&["mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut ask = |id: u64, command: &str| -> (String, bool) {
        let call = serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
            "name":"run_shell_command","arguments":{"pane":pane,"command":command,"timeout_ms":1500}}});
        writeln!(stdin, "{call}").unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        tool_text(&[serde_json::from_str(&line).unwrap()], id)
    };
    signal("-STOP");
    let (text, error) = ask(1, "echo FIRST-$((1+1))");
    assert!(!error, "{text}");
    assert!(text.contains("not yet read"), "{text}");
    let (text, error) = ask(2, "echo SECOND");
    assert!(error && text.contains("still"), "refused: {text}");
    signal("-CONT");
    let mut third = (String::new(), true);
    wait_for("the pane let go", || {
        third = ask(3, "echo THIRD-$((1+2))");
        !third.1
    });
    assert!(third.0.contains("THIRD-3"), "{}", third.0);
    assert!(!third.0.contains("SECOND"), "{}", third.0);
    drop(stdin);
    let _ = child.wait();
}

/// Request `json` as a frame on the wire.
fn frame(json: &str) -> Vec<u8> {
    let mut frame = vec![1];
    frame.extend_from_slice(&u32::try_from(json.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(json.as_bytes());
    frame
}

#[test]
fn a_connection_never_asks_more_than_its_first_request_did() {
    use std::io::Write as _;
    let session = Session::start("csrole");
    let socket = session.dir.join("run/csrole.sock");
    let session = &session;
    let attached = |n: usize| {
        move || {
            let listed = session.imux(&["ls"]);
            String::from_utf8_lossy(&listed.stdout).contains(&format!("{n} attached"))
        }
    };
    // An attach held to a role none holds (a viewer's: it only
    // watches), then a kill and a control of the owner's on it.
    let mut held = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    held.write_all(&frame(
        r#"{"As":{"token":"bogus","request":{"Attach":{"cols":80,"rows":24}}}}"#,
    ))
    .unwrap();
    wait_for("the held client attached", attached(1));
    held.write_all(&frame(r#""Kill""#)).unwrap();
    held.write_all(&frame(r#"{"Control":{"Rename":"pwned"}}"#))
        .unwrap();
    // An attach that only watches, then a kill.
    let mut watching = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    watching
        .write_all(&frame(
            r#"{"Attach":{"cols":80,"rows":24,"read_only":true}}"#,
        ))
        .unwrap();
    wait_for("the watcher attached", attached(2));
    watching.write_all(&frame(r#""KillKeeping""#)).unwrap();
    // A control pipelined behind a held one: answered as the first, the
    // next never taken with the owner's rights.
    let mut piped = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    let mut both = frame(r#"{"As":{"token":"bogus","request":{"Control":"Panes"}}}"#);
    both.extend(frame(r#""Kill""#));
    piped.write_all(&both).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains("csrole: "), "nothing killed it: {listed}");
    assert!(!listed.contains("pwned"), "nor renamed it: {listed}");
    drop((held, watching, piped));
}

/// A reply frame read from `stream`: its tag and its payload's text.
fn reply_frame(stream: &mut impl std::io::Read) -> (u8, String) {
    let mut head = [0; 5];
    stream.read_exact(&mut head).unwrap();
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]);
    let mut payload = vec![0; len as usize];
    stream.read_exact(&mut payload).unwrap();
    (head[0], String::from_utf8_lossy(&payload).into_owned())
}

/// A connection to `socket`, tried again while refused: macOS refuses
/// one past its queue of those not yet taken (128), where Linux waits.
fn connect_waiting(socket: &std::path::Path) -> std::os::unix::net::UnixStream {
    let since = Instant::now();
    loop {
        match std::os::unix::net::UnixStream::connect(socket) {
            Err(error)
                if error.kind() == std::io::ErrorKind::ConnectionRefused
                    && since.elapsed() < Duration::from_secs(5) =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            connected => return connected.unwrap(),
        }
    }
}

#[test]
fn connections_held_open_never_shut_the_socket() {
    use std::io::Read as _;
    let session = Session::start("csconn");
    let socket = session.dir.join("run/csconn.sock");
    // More than may wait at once, none sending a word.
    let idle: Vec<_> = (0..300).map(|_| connect_waiting(&socket)).collect();
    // Those past the most are told why and closed at once; the rest
    // once they have sent nothing for a while.
    let mut last = idle.last().unwrap();
    last.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let (_, why) = reply_frame(&mut last);
    assert!(why.contains("too many connections"), "{why}");
    assert_eq!(last.read(&mut [0; 8]).unwrap(), 0, "closed past the most");
    let mut first = idle.first().unwrap();
    first
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    assert_eq!(first.read(&mut [0; 8]).unwrap(), 0, "closed, idle");
    // The session answers on, its socket kept.
    let answer = session.call("pane.list", "{}");
    assert!(answer.is_array() || answer.is_object(), "{answer}");
    let listed = session.imux(&["ls"]);
    assert!(
        String::from_utf8_lossy(&listed.stdout).contains("csconn: "),
        "{listed:?}"
    );
    drop(idle);
}

#[test]
fn connections_that_last_never_keep_a_question_out() {
    use std::io::Write as _;
    let session = Session::start("cslast");
    let socket = session.dir.join("run/cslast.sock");
    // More stream readers than ever waited at once, each answered and
    // held open: connections that have said what they are for.
    let readers: Vec<_> = (0..300)
        .map(|_| {
            let mut reader = std::os::unix::net::UnixStream::connect(&socket).unwrap();
            reader
                .write_all(&frame(
                    r#"{"Stream":{"pane":null,"name":"output","terminal":null,"send":false}}"#,
                ))
                .unwrap();
            reader
                .set_read_timeout(Some(Duration::from_secs(20)))
                .unwrap();
            let (_, hello) = reply_frame(&mut reader);
            assert!(hello.contains("\"Ok\""), "{hello}");
            reader
        })
        .collect();
    // The owner's questions and commands are answered all the same.
    let panes = session.imux(&["panes", "-t", "cslast"]);
    assert!(panes.status.success(), "{panes:?}");
    let ran = session.imux(&["run", "-t", "cslast", "nop"]);
    assert!(ran.status.success(), "{ran:?}");
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(
        listed.contains("cslast: ") && !listed.contains("not answering"),
        "{listed}"
    );
    drop(readers);
}

#[test]
fn an_operator_extension_kills_no_last_pane_by_a_command_line() {
    let name = "aslast";
    let (session, out) = with_extension(
        name,
        "operator",
        "\"$1\" run kill && echo kill-ok\n\
         \"$1\" run 'close workspace' && echo close-ok\n\
         \"$1\" run 'nop; kill' && echo chain-ok\n\
         \"$1\" open -- sleep 300 && echo open-ok\n\
         \"$1\" run kill && echo second-ok\n\
         echo done",
    );
    let started = session.imux(&["new", "-s", name, "-d"]);
    assert!(started.status.success(), "{started:?}");
    wait_for("the operator's commands", || {
        std::fs::read_to_string(&out).is_ok_and(|said| said.contains("done"))
    });
    let said = std::fs::read_to_string(&out).unwrap();
    assert!(!said.contains("kill-ok"), "the last pane stays: {said}");
    assert!(!said.contains("close-ok"), "its workspace too: {said}");
    assert!(!said.contains("chain-ok"), "after a step too: {said}");
    assert!(said.contains("needs the admin role"), "{said}");
    // One of two closed, an operator's to do.
    assert!(said.contains("open-ok"), "{said}");
    assert!(said.contains("second-ok"), "{said}");
    assert!(
        String::from_utf8_lossy(&session.imux(&["ls"]).stdout).contains(name),
        "an operator's command lines end no session"
    );
    let panes = session.imux(&["panes", "-t", name]);
    assert_eq!(
        String::from_utf8_lossy(&panes.stdout).lines().count(),
        1,
        "{panes:?}"
    );
}

#[test]
fn an_operator_kills_a_pane_while_a_hidden_one_keeps_the_session() {
    let name = "askeep";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let go = dir.join("go");
    let (session, out) = with_extension(
        name,
        "operator",
        &format!(
            "while [ ! -f {} ]; do sleep 0.1; done\n\
             \"$1\" run kill && echo kill-ok\n\
             echo done",
            go.display()
        ),
    );
    let started = session.imux(&["new", "-s", name, "-d"]);
    assert!(started.status.success(), "{started:?}");
    // The owner's second pane, hidden: shown nowhere, still open.
    let opened = session.call("pane.open", r#"{"command":["sleep","300"]}"#);
    let kept = opened["pane"].as_u64().unwrap();
    let hidden = session.imux(&["cmd", "-t", name, "hide"]);
    assert!(hidden.status.success(), "{hidden:?}");
    std::fs::write(&go, "").unwrap();
    wait_for("the operator's commands", || {
        std::fs::read_to_string(&out).is_ok_and(|said| said.contains("done"))
    });
    let said = std::fs::read_to_string(&out).unwrap();
    assert!(
        said.contains("kill-ok"),
        "the hidden pane keeps the session, as the owner's kill would: {said}"
    );
    let listed = session.call("pane.list", "{}");
    let listed = listed.as_array().unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["pane"].as_u64(), Some(kept), "{listed:?}");
}

#[test]
fn a_program_started_before_a_rename_still_reaches_its_session() {
    let mut session = Session::start("ren-before");
    let said = session.dir.join("said");
    let renamed = session.imux(&["rename", "-t", "ren-before", "ren-after"]);
    assert!(renamed.status.success(), "{renamed:?}");
    session.name = "ren-after".to_owned();
    // The shell started under the old name: its imux, no -t, finds the
    // session it runs in by its id.
    session.call(
        "pane.type",
        &format!(
            r#"{{"text":"{} call session.metrics > '{}'\r"}}"#,
            env!("CARGO_BIN_EXE_imux"),
            said.display()
        ),
    );
    wait_for("the old shell's imux reaches its session", || {
        std::fs::read_to_string(&said)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .is_some_and(|metrics| metrics["session"] == "ren-after")
    });
    // Another session takes the old name: the old shell's imux still
    // reaches its own, by its id, never the one now at its old socket.
    let other = session.imux(&["new", "-s", "ren-before", "-d"]);
    assert!(other.status.success(), "{other:?}");
    let _ = std::fs::remove_file(&said);
    session.call(
        "pane.type",
        &format!(
            r#"{{"text":"{} call session.metrics > '{}'\r"}}"#,
            env!("CARGO_BIN_EXE_imux"),
            said.display()
        ),
    );
    let mut reached = serde_json::Value::Null;
    wait_for("the old shell's imux answers again", || {
        reached = std::fs::read_to_string(&said)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .unwrap_or_default();
        reached["session"].is_string()
    });
    let _ = session.imux(&["kill", "-t", "ren-before"]);
    assert_eq!(reached["session"], "ren-after", "{reached}");
}

#[test]
fn a_session_name_too_long_for_its_socket_is_refused_before_it_is_taken() {
    // A sockets' folder deep enough that a 64-letter name's socket is
    // past the most a socket's path may be.
    let name = "cslong";
    let dir = std::env::temp_dir().join(format!(
        "imux-e2e-{}-{name}-a-folder-deep-enough",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    let long = "l".repeat(64);
    let new = session.imux(&["new", "-d", "-s", &long]);
    assert!(!new.status.success(), "{new:?}");
    assert!(
        String::from_utf8_lossy(&new.stderr).contains("shorter name"),
        "{new:?}"
    );
    let started = session.imux(&["new", "-d", "-s", name]);
    assert!(started.status.success(), "{started:?}");
    let renamed = session.imux(&["rename", "-t", name, &long]);
    assert!(!renamed.status.success(), "{renamed:?}");
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.contains(&format!("{name}: ")), "{listed}");
    assert!(!listed.contains(&long), "{listed}");
}

#[test]
fn of_two_starts_of_one_name_the_loser_says_it_failed() {
    let name = "csrace";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    for round in 0..3 {
        let starts: Vec<_> = (0..2)
            .map(|_| {
                session
                    .command(&["new", "-d", "-s", name, "--", "sleep", "30"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        let outs: Vec<_> = starts
            .into_iter()
            .map(|start| start.wait_with_output().unwrap())
            .collect();
        let won = outs.iter().filter(|out| out.status.success()).count();
        assert_eq!(won, 1, "round {round}: {outs:?}");
        let log = read(&session.dir.join(format!("run/{name}.log")));
        assert!(!log.contains("running"), "the loser's words: {log}");
        let killed = session.imux(&["kill", "-t", name]);
        assert!(killed.status.success(), "{killed:?}");
        wait_for("the session gone", || {
            !session.dir.join(format!("run/{name}.sock")).exists()
        });
    }
}

/// `imux task-wrap`, its program killed by a signal, is killed by the
/// same signal (so a gated pane's watcher is told the signal, not 137).
#[cfg(unix)]
#[test]
fn task_wrap_dies_of_its_programs_signal() {
    use std::os::unix::process::ExitStatusExt;
    let wrapped = |script: &str| {
        Command::new(env!("CARGO_BIN_EXE_imux"))
            .args(["task-wrap", "--split", "--", "sh", "-c", script])
            .env_remove("IMUX")
            .env_remove("IMUX_TERMINAL")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
    };
    assert_eq!(wrapped("kill -9 $$").signal(), Some(9));
    assert_eq!(wrapped("kill -TERM $$").signal(), Some(15));
    assert_eq!(wrapped("kill -INT $$").signal(), Some(2));
    let ended = wrapped("exit 3");
    assert_eq!((ended.signal(), ended.code()), (None, Some(3)));
}

/// A session started with plugin `name.rn` holding `source`.
fn with_plugin(name: &str, source: &str) -> Session {
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux/plugins")).unwrap();
    std::fs::write(dir.join(format!("config/imux/plugins/{name}.rn")), source).unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    let out = session.imux(&["new", "-s", name, "-d"]);
    assert!(out.status.success(), "the session starts: {out:?}");
    session
}

/// The texts of the notices `session` holds.
fn notice_texts(session: &Session) -> Vec<String> {
    session.call("notice.list", "{}")["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|notice| notice["text"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn a_listener_keeping_a_snippet_for_each_entry_it_hears_stops_at_the_depth() {
    let session = with_plugin(
        "snippets",
        r#"pub fn main() {
    imux::listen("input.history", |e| {
        imux::call("input.snippet", #{ text: "again" }, |answer, error| {});
    });
}
"#,
    );
    let log = session.dir.join("run/snippets.log");
    session.call("input.snippet", r#"{"text":"first"}"#);
    // Each snippet it keeps is told in its call's chain, one deeper.
    wait_for("the loop refused at the depth", || {
        read(&log).contains("topic input.history: heard 8 publishes and triggers deep")
    });
    let kept = || {
        session.call("input.read", "{}")["kept"]
            .as_u64()
            .unwrap_or(0)
    };
    let settled = || {
        let before = kept();
        std::thread::sleep(Duration::from_millis(600));
        before == kept()
    };
    wait_for("nothing more kept", settled);
    assert!(kept() <= 10, "kept {}: {}", kept(), read(&log));
    assert!(!read(&log).contains("runs skipped"), "{}", read(&log));
}

#[test]
fn a_listener_moving_the_focus_back_and_forth_stops_and_a_person_s_move_is_still_heard() {
    let session = with_plugin(
        "pingpong",
        r#"pub fn main() {
    imux::listen("pane.focused", |e| {
        imux::notice("info", `flip ${e.data.pane}`);
        if e.data.pane == 1 { imux::command("focus right"); } else { imux::command("focus left"); }
    });
}
"#,
    );
    let log = session.dir.join("run/pingpong.log");
    let open = session.call("pane.open", "{}");
    assert_eq!(open["pane"], 2, "{open}");
    // Each focus its command causes is heard one deeper: 8 deep, refused.
    wait_for("the ping-pong refused", || {
        read(&log).contains("topic pane.focused: heard 8 publishes and triggers deep")
    });
    let settled = || {
        let before = notice_texts(&session).len();
        std::thread::sleep(Duration::from_millis(600));
        before == notice_texts(&session).len()
    };
    wait_for("the focus left alone", settled);
    // A person's move begins a chain of its own: heard, and stopped again.
    let before = notice_texts(&session).len();
    let out = session.imux(&["run", "-t", "pingpong", "focus left"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the person's move heard", || {
        notice_texts(&session).len() > before
    });
    wait_for("the focus left alone again", settled);
    assert!(
        notice_texts(&session).len() - before <= 8,
        "{:?}",
        notice_texts(&session)
    );
}

#[test]
fn a_publish_refused_deep_in_a_chain_never_stops_the_next_real_event() {
    let session = with_plugin(
        "refused",
        r#"pub fn main() {
    imux::action(#{ name: "deep", params: #{ n: "number" } });
    imux::listen("deep", |p| {
        if p.n < 6 { imux::trigger("deep", #{ n: p.n + 1 }); } else { imux::publish("pane.focused", #{ pane: 0 }); }
    });
    imux::listen("pane.focused", |e| imux::notice("info", `heard ${e.data.pane}`));
}
"#,
    );
    let open = session.call("pane.open", "{}");
    assert_eq!(open["pane"], 2, "{open}");
    wait_for("pane 2's focus heard", || {
        notice_texts(&session).contains(&"heard 2".to_owned())
    });
    let before = notice_texts(&session).len();
    // 7 deep, a publish of the session's own topic: refused, said.
    let out = session.imux(&["trigger", "-t", "refused", "deep", "n=0"]);
    assert!(out.status.success(), "{out:?}");
    std::thread::sleep(Duration::from_millis(300));
    // The next real one is heard, its listener run.
    let out = session.imux(&["run", "-t", "refused", "focus left"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the real focus heard", || {
        notice_texts(&session)[before..].contains(&"heard 1".to_owned())
    });
    assert!(
        !notice_texts(&session).contains(&"heard 0".to_owned()),
        "the refused one never heard"
    );
}

#[test]
fn a_listener_opening_a_pane_for_each_pane_opened_stops_and_so_does_a_focus_hook() {
    let session = with_plugin(
        "breed",
        r#"pub fn main() {
    imux::action(#{ name: "breed" });
    imux::listen("breed", |p| imux::open([]));
    imux::listen("pane.opened", |e| imux::open([]));
}
"#,
    );
    let log = session.dir.join("run/breed.log");
    let out = session.imux(&["trigger", "-t", "breed", "breed"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the opening refused", || {
        read(&log).contains("topic pane.opened: heard 8 publishes and triggers deep")
    });
    let count = || {
        session
            .call("pane.list", "{}")
            .as_array()
            .map_or(0, Vec::len)
    };
    let settled = count();
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(count(), settled, "no pane opened past the refusal");
    // Two chains, each stopped 8 deep: the session's first pane opening
    // at its start, and the trigger's.
    assert!(settled <= 2 * 8 + 1, "{settled} panes");
    let _ = session.imux(&["kill", "-t", "breed"]);

    // A focus hook moving the focus: each move its command causes runs
    // the hook one deeper, refused 8 deep. `focus pane next` goes round
    // the panes whatever `focus_wrapping` says.
    let session = with_plugin(
        "flip",
        r#"pub fn main() {
    imux::on("focus", |title| imux::command("focus pane next"));
}
"#,
    );
    let log = session.dir.join("run/flip.log");
    let open = session.call("pane.open", "{}");
    assert_eq!(open["pane"], 2, "{open}");
    wait_for("the hook refused", || {
        read(&log).contains("on focus: 8 triggers deep")
    });
    let _ = session.imux(&["kill", "-t", "flip"]);
}

/// The number of the last notice `session` posted: one more for each,
/// however many it keeps.
fn last_notice(session: &Session) -> u64 {
    session.call("notice.list", "{}")["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|notice| notice["id"].as_u64())
        .max()
        .unwrap_or(0)
}

/// How many notices of text `text` `session` holds.
fn notices_of(session: &Session, text: &str) -> usize {
    notice_texts(session)
        .iter()
        .filter(|said| *said == text)
        .count()
}

/// Waits till `session` posts no notice for a while: the count of those
/// posted since `since` (a [`last_notice`]), which is no more than `most`.
fn notices_stop(session: &Session, since: u64, most: u64) -> u64 {
    let mut before = last_notice(session);
    wait_for("the notices to stop", || {
        std::thread::sleep(Duration::from_millis(700));
        let now = last_notice(session);
        let settled = now == before;
        before = now;
        settled
    });
    let posted = before - since;
    assert!(posted <= most, "{posted} notices posted, {most} at most");
    posted
}

#[test]
fn a_listener_answering_notices_and_chat_lines_stops_and_a_person_s_is_still_heard() {
    let session = with_plugin(
        "echoes",
        r#"pub fn main() {
    imux::listen("notice.posted", |e| { if e.data.text != "said" { imux::notice("info", "again"); } });
    imux::listen("chat.say", |e| { imux::notice("info", "said"); imux::command("chat again"); });
}
"#,
    );
    // Each `notice.posted` its notice causes is heard one deeper: 8 deep.
    let since = last_notice(&session);
    session.call("notice.send", r#"{"level":"info","text":"kick"}"#);
    let posted = notices_stop(&session, since, 1 + 8);
    assert!(posted >= 2, "the listener heard it: {posted}");
    // A person's later is heard again.
    let since = last_notice(&session);
    session.call("notice.send", r#"{"level":"info","text":"kick"}"#);
    wait_for("the person's notice heard", || {
        last_notice(&session) >= since + 2
    });
    notices_stop(&session, since, 1 + 8);
    // Each chat line its command says is heard one deeper too.
    let since = last_notice(&session);
    let out = session.imux(&["run", "-t", "echoes", "chat kick"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the chat line heard", || notices_of(&session, "said") > 0);
    notices_stop(&session, since, 8);
    let said = notices_of(&session, "said");
    let out = session.imux(&["run", "-t", "echoes", "chat kick"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the person's chat line heard", || {
        notices_of(&session, "said") > said
    });
}

#[test]
fn a_listener_triggering_on_each_action_published_stops_and_a_person_s_is_still_heard() {
    let session = with_plugin(
        "pinger",
        r#"pub fn main() {
    imux::action(#{ name: "ping" });
    imux::listen("action.*", |e| { imux::notice("info", "ping"); imux::trigger("ping", #{}); });
}
"#,
    );
    let since = last_notice(&session);
    let out = session.imux(&["trigger", "-t", "pinger", "ping"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("action.ping heard", || last_notice(&session) > since);
    notices_stop(&session, since, 8);
    let since = last_notice(&session);
    let out = session.imux(&["trigger", "-t", "pinger", "ping"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the person's trigger heard", || {
        last_notice(&session) > since
    });
    notices_stop(&session, since, 8);
}

#[test]
fn a_pane_exit_hook_opening_what_exits_stops_and_a_person_s_is_still_heard() {
    let session = with_plugin(
        "reopen",
        r#"pub fn main() {
    imux::action(#{ name: "reopen" });
    imux::listen("reopen", |p| imux::open(["true"]));
    imux::on("pane-exit", |program| { imux::notice("info", "exited"); imux::trigger("reopen", #{}); });
}
"#,
    );
    let since = last_notice(&session);
    let out = session.imux(&["trigger", "-t", "reopen", "reopen"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the first exit heard", || last_notice(&session) > since);
    notices_stop(&session, since, 8);
    let since = last_notice(&session);
    let out = session.imux(&["trigger", "-t", "reopen", "reopen"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the person's pane's exit heard", || {
        last_notice(&session) > since
    });
    notices_stop(&session, since, 8);
}

#[test]
fn a_watcher_typing_what_it_watches_for_stops_and_a_person_s_is_still_seen() {
    let session = with_plugin(
        "typer",
        r#"pub fn main() {
    imux::action(#{ name: "type" });
    imux::listen("type", |p| imux::send("echo ZQ''Z\n"));
    imux::on_output("ZQZ", |line, program| { imux::notice("info", "seen"); imux::trigger("type", #{}); });
}
"#,
    );
    // The shell ready for what is typed.
    std::thread::sleep(Duration::from_millis(1500));
    let since = last_notice(&session);
    let out = session.imux(&["trigger", "-t", "typer", "type"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the output seen", || last_notice(&session) > since);
    notices_stop(&session, since, 8);
    let since = last_notice(&session);
    let out = session.imux(&["trigger", "-t", "typer", "type"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the person's output seen", || last_notice(&session) > since);
    notices_stop(&session, since, 8);
}

#[test]
fn a_service_publish_refused_deep_in_a_chain_never_stops_a_person_s_publish() {
    let session = with_plugin(
        "kept",
        r#"pub fn main() {
    imux::action(#{ name: "deep", params: #{ n: "number" } });
    imux::listen("deep", |p| {
        if p.n < 6 { imux::trigger("deep", #{ n: p.n + 1 }); } else { imux::publish("kept.go", #{}); }
    });
    imux::service(#{
        name: "keptsvc",
        subscribe: ["kept.go"],
        event: |topic, data| imux::publish("dag.done", #{}),
    });
    imux::listen("dag.done", |e| imux::notice("info", "dag heard"));
}
"#,
    );
    // 8 deep, the service's publish of a topic kept for the dag
    // extension: refused.
    let out = session.imux(&["trigger", "-t", "kept", "deep", "n=0"]);
    assert!(out.status.success(), "{out:?}");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(notices_of(&session, "dag heard"), 0);
    // A person's own is heard, its listener run.
    let out = session.imux(&["publish", "-t", "kept", "dag.done", "x"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the person's dag.done heard", || {
        notices_of(&session, "dag heard") == 1
    });
}

#[test]
fn a_program_pinging_itself_stops_whatever_else_it_hears() {
    let session = with_plugin(
        "pinging",
        r#"pub fn main() {
    imux::action(#{ name: "ping" });
    imux::action(#{ name: "noise" });
    let p = imux::spawn(#{
        command: ["sh", "-c", "while read line; do case $line in *'\"ping\"'*) echo '{\"trigger\": \"ping\"}';; esac; done"],
    });
    imux::listen("ping", p);
    imux::listen("noise", p);
    imux::listen("ping", |p| imux::notice("info", "ping"));
    imux::every(20, || imux::trigger("noise", #{}));
}
"#,
    );
    let since = last_notice(&session);
    let out = session.imux(&["trigger", "-t", "pinging", "ping"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the ping heard", || last_notice(&session) > since);
    notices_stop(&session, since, 8);
    let since = last_notice(&session);
    let out = session.imux(&["trigger", "-t", "pinging", "ping"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the person's ping heard", || last_notice(&session) > since);
    notices_stop(&session, since, 8);
}

#[test]
fn files_moved_from_are_listed_then_deleted_when_told_a_lone_key_kept() {
    let session = Session::start("cleaned");
    let state = session.dir.join("state/imux");
    let (layout, key) = (state.join("old.json.moved"), state.join("mesh/key.moved"));
    let root = state.join("mesh/ca/root.key.moved");
    std::fs::create_dir_all(state.join("mesh/ca")).unwrap();
    std::fs::write(&layout, "{}").unwrap();
    // The node's key, in the keychain, and one that is nowhere else.
    let out = session.imux(&["mesh", "key", "export", key.to_str().unwrap()]);
    assert!(out.status.success(), "{out:?}");
    let out = session.imux(&["mesh", "key", "new", root.to_str().unwrap()]);
    assert!(out.status.success(), "{out:?}");
    let pnet = |key: &str| format!("/key/swarm/psk/1.0.0/\n/base16/\n{}\n", key.repeat(32));
    let network = state.join("mesh/network-1f.pnet.moved");
    std::fs::write(&network, pnet("ab")).unwrap();

    let out = session.imux(&["state", "clean"]);
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success() && said.contains("old.json.moved"),
        "{out:?}"
    );
    assert!(layout.exists() && key.exists(), "only listed");

    // Locked, then lost, the files may be all there is.
    let locked = session.dir.join("state/keychain/LOCKED");
    std::fs::write(&locked, "").unwrap();
    let out = session.imux(&["state", "clean", "--yes"]);
    assert!(!out.status.success() && layout.exists(), "{out:?}");
    std::fs::remove_file(locked).unwrap();
    let database = state.join("kept/state.sqlite3");
    std::fs::rename(&database, database.with_extension("away")).unwrap();
    let out = session.imux(&["state", "clean", "--yes"]);
    assert!(!out.status.success() && layout.exists(), "{out:?}");
    assert!(!database.exists(), "none made");
    std::fs::rename(database.with_extension("away"), &database).unwrap();

    let out = session.imux(&["state", "clean", "--yes"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!layout.exists() && !key.exists(), "{out:?}");
    assert!(root.exists() && network.exists(), "the only ones: {out:?}");
}

#[test]
fn a_session_slow_to_open_its_database_is_waited_for() {
    let session = Session::start("slowdisk");
    let out = session.imux(&["kill", "-t", "slowdisk"]);
    assert!(out.status.success(), "{out:?}");
    // Its database held back, as a busy disk does.
    let lock = std::fs::File::open(session.dir.join("state/imux/kept/open.lock")).unwrap();
    lock.lock().unwrap();
    let held = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(7));
        drop(lock);
    });
    let out = session.imux(&["new", "-s", "slowdisk", "-d"]);
    assert!(out.status.success(), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("still starting"), "{said}");
    held.join().unwrap();
    session.call("pane.list", "{}");
}

#[test]
fn a_layout_forgotten_takes_its_extensions_records_with_it() {
    let session = Session::start("forgot");
    let id = session.call("session.metrics", "{}")["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let state = session.dir.join("state/imux");
    let runs = state.join("dag/runs").join(&id);
    std::fs::create_dir_all(&runs).unwrap();
    std::fs::write(runs.join("plan.json"), "{}").unwrap();
    std::fs::create_dir_all(state.join("agents")).unwrap();
    let agents = state.join("agents").join(format!("{id}.json"));
    std::fs::write(&agents, r#"{"agents": []}"#).unwrap();
    let out = session.imux(&["kill", "--keep", "-t", "forgot"]);
    assert!(out.status.success(), "{out:?}");
    assert!(runs.is_dir() && agents.is_file(), "kept with its layout");
    let out = session.imux(&["forget", "forgot"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!runs.exists(), "dag's runs forgotten");
    assert!(!agents.exists(), "agents' record forgotten");
}

/// Waits till `session` posts no notice for a while: how many of text
/// `text` it holds then.
fn settled_notices(session: &Session, text: &str) -> usize {
    let since = last_notice(session);
    notices_stop(session, since, u64::MAX);
    notices_of(session, text)
}

#[test]
fn a_watcher_typing_what_it_watches_for_by_any_way_stops_at_the_depth() {
    let session = with_plugin(
        "anyway",
        r#"pub fn main() {
    imux::on_output("ZQ1A", |line, program| {
        imux::notice("info", "A");
        imux::command("pane send echo ZQ$((1))A\\n");
    });
    imux::on_output("ZQ2B", |line, program| {
        imux::notice("info", "B");
        imux::call("pane.type", #{ text: "echo ZQ$((2))B\r" }, |a, e| {});
    });
    imux::on_output("ZQ3C", |line, program| {
        imux::notice("info", "C");
        imux::call("pane.type", #{ text: "echo ZQ$((3))C" }, |a, e| {});
        imux::call("pane.keys", #{ keys: ["Enter"] }, |a, e| {});
    });
}
"#,
    );
    let log = session.dir.join("run/anyway.log");
    let pane = hooked_bash(&session).to_string();
    for (n, kind) in [("1", "A"), ("2", "B"), ("3", "C")] {
        let line = format!("echo ZQ$(({n})){kind}");
        let out = session.imux(&["send-keys", "-t", "anyway", "-p", &pane, &line, "Enter"]);
        assert!(out.status.success(), "{out:?}");
        let said = format!("on_output \"ZQ{n}{kind}\": 8 triggers deep");
        wait_for(&said, || read(&log).contains(&said));
        let heard = settled_notices(&session, kind);
        assert!((1..=9).contains(&heard), "{kind}: {heard}");
    }
}

#[test]
fn a_listener_typing_what_the_input_history_tells_it_stops_at_the_depth() {
    let session = with_plugin(
        "historic",
        r#"pub fn main() {
    imux::listen("input.history", |e| { imux::notice("info", "h"); imux::send("true\n"); });
}
"#,
    );
    let log = session.dir.join("run/historic.log");
    let pane = hooked_bash(&session).to_string();
    let out = session.imux(&["send-keys", "-t", "historic", "-p", &pane, "true", "Enter"]);
    assert!(out.status.success(), "{out:?}");
    let said = "topic input.history: heard 8 publishes and triggers deep";
    wait_for(said, || read(&log).contains(said));
    // A command's start and its end each told: two a depth at most.
    let heard = settled_notices(&session, "h");
    assert!((1..=18).contains(&heard), "{heard}");
}

#[test]
fn a_listener_typing_into_a_feed_pane_the_keys_it_hears_stops_at_the_depth() {
    let session = with_plugin(
        "feedkeys",
        r#"pub fn main() {
    imux::listen("pane.key", |e| { imux::notice("info", "k"); imux::send("x"); });
}
"#,
    );
    let log = session.dir.join("run/feedkeys.log");
    let pane = session.call("pane.open", r#"{"kind":"feed","name":"f"}"#)["pane"]
        .as_u64()
        .unwrap()
        .to_string();
    let out = session.imux(&["send-keys", "-t", "feedkeys", "-p", &pane, "-l", "y"]);
    assert!(out.status.success(), "{out:?}");
    let said = "topic pane.key: heard 8 publishes and triggers deep";
    wait_for(said, || read(&log).contains(said));
    let heard = settled_notices(&session, "k");
    assert!((1..=9).contains(&heard), "{heard}");
}

#[test]
fn a_listener_that_only_counts_hears_every_line_of_a_flood_published() {
    let session = with_plugin(
        "counts",
        r#"pub fn main() {
    let n = #{ c: 0 };
    imux::listen("build.log", |e| { n.c += 1; });
    imux::define("cnt", |a| imux::notice("info", `heard ${n.c}`));
}
"#,
    );
    let lines: String = (1..=3000).map(|n| n.to_string() + "\n").collect();
    let mut publish = session
        .command(&["publish", "-t", "counts", "build.log"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut publish.stdin.take().unwrap(), lines.as_bytes()).unwrap();
    assert!(publish.wait().unwrap().success());
    wait_for("every line heard", || {
        let out = session.imux(&["run", "-t", "counts", "cnt"]);
        assert!(out.status.success(), "{out:?}");
        std::thread::sleep(Duration::from_millis(200));
        notice_texts(&session)
            .iter()
            .any(|text| text == "heard 3000")
    });
}

#[test]
fn a_watcher_answering_each_question_of_one_command_answers_them_all() {
    let session = with_plugin(
        "answers",
        r#"pub fn main() {
    imux::on_output("overwriteQ", |line, program| imux::send("y\n"));
}
"#,
    );
    let pane = hooked_bash(&session).to_string();
    let asks = r#"for i in $(seq 20); do echo overwrite""Q $i; read a; echo got $i; done"#;
    let out = session.imux(&["send-keys", "-t", "answers", "-p", &pane, asks, "Enter"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("all 20 answered", || {
        let shown = session.imux(&["capture", "-t", "answers", "-p", &pane, "-S", "100"]);
        String::from_utf8_lossy(&shown.stdout)
            .lines()
            .any(|line| line.trim() == "got 20")
    });
}

#[test]
fn a_watcher_typing_what_it_watches_for_into_a_nested_shell_stops() {
    let session = with_plugin(
        "nested",
        r#"pub fn main() {
    imux::on_output("loopQ", |line, program| { imux::notice("info", "n"); imux::send("echo loop\"\"Q\n"); });
}
"#,
    );
    let log = session.dir.join("run/nested.log");
    let pane = hooked_bash(&session).to_string();
    // A shell of its own the hooked one runs: one command, all typed
    // into it an answer to that command.
    let typed = |line: &str| {
        let out = session.imux(&["send-keys", "-t", "nested", "-p", &pane, line, "Enter"]);
        assert!(out.status.success(), "{out:?}");
    };
    typed("bash --norc --noprofile");
    std::thread::sleep(Duration::from_millis(500));
    typed(r#"echo loop""Q"#);
    let said = "on_output \"loopQ\": 8 triggers deep";
    let since = Instant::now();
    while !read(&log).contains(said) {
        // Its 64 answers kept, then 8 deeper: some 72 rounds, near 20
        // seconds on a slow machine (macOS's runner). Not stopped by a
        // minute: what the plugin said and the pane shows, told.
        if since.elapsed() > Duration::from_secs(60) {
            let shown = session.imux(&["capture", "-t", "nested", "-p", &pane, "-S", "60"]);
            panic!(
                "waited too long for {said}\nits log:\n{}\nthe pane:\n{}",
                read(&log),
                String::from_utf8_lossy(&shown.stdout)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Its allowance of answers in the command's chain, then the depth.
    let heard = settled_notices(&session, "n");
    assert!((1..=80).contains(&heard), "{heard}");
}

#[test]
fn a_listener_retrying_a_failing_command_that_runs_a_while_stops_at_the_depth() {
    let session = with_plugin(
        "retry",
        r#"pub fn main() {
    imux::listen("pane.failed", |e| { imux::notice("info", "r"); imux::send("sleep 1.2; false\n"); });
}
"#,
    );
    let log = session.dir.join("run/retry.log");
    let pane = hooked_bash(&session).to_string();
    let out = session.imux(&["send-keys", "-t", "retry", "-p", &pane, "false", "Enter"]);
    assert!(out.status.success(), "{out:?}");
    // Its end, more than a moment after it was typed, is heard in the
    // chain that typed it.
    let said = "topic pane.failed: heard 8 publishes and triggers deep";
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(40) && !read(&log).contains(said) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(read(&log).contains(said), "{}", read(&log));
    let heard = settled_notices(&session, "r");
    assert!((1..=9).contains(&heard), "{heard}");
}

/// Session `name`'s saved layout's id, in `session`'s state folder.
fn saved_id(session: &Session, name: &str) -> String {
    let saved = session.dir.join(format!("state/imux/{name}.kept"));
    let saved: serde_json::Value = serde_json::from_str(&read(&saved)).unwrap();
    saved["id"].as_str().unwrap().to_owned()
}

#[test]
fn a_layout_restored_under_another_id_keeps_no_pane_at_its_gate() {
    let session = Session::start("gid");
    let mark = session.dir.join("ran");
    let open = serde_json::json!({
        "command": ["sh", "-c", format!("touch '{}'; sleep 60", mark.display())],
        "gate": true, "restore_gated": true, "name": "g",
    });
    session.call("pane.open", &open.to_string());
    let out = session.imux(&["kill", "--keep", "-t", "gid"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!mark.exists(), "at its gate till then");
    // Its id held, as a live session started from a copy would: the
    // session comes back under an id of its own, which no record names.
    let lock = session
        .dir
        .join(format!("state/imux/ids/{}.lock", saved_id(&session, "gid")));
    let held = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&lock)
        .unwrap();
    // The server killed may hold it a moment longer, as it exits.
    wait_for("the id let go by the server killed", || {
        held.try_lock().is_ok()
    });
    let out = session.imux(&["new", "-s", "gid", "-d"]);
    assert!(out.status.success(), "{out:?}");
    // Nothing is left to open its gate: it asks, as any pane brought back.
    let pane = named(&session, "g");
    wait_for("it asks", || {
        screen(&session, pane).contains("Enter runs it again")
    });
    assert!(!mark.exists(), "not before it is told to");
    session.call(
        "pane.keys",
        &format!(r#"{{"pane": {pane}, "keys": ["Enter"]}}"#),
    );
    wait_for("the pane runs its program", || mark.exists());
    drop(held);
}

#[test]
fn forgetting_a_copy_of_a_layout_keeps_the_records_the_first_needs() {
    let session = Session::start("fga");
    let out = session.imux(&["kill", "--keep", "-t", "fga"]);
    assert!(out.status.success(), "{out:?}");
    let state = session.dir.join("state/imux");
    std::fs::copy(state.join("fga.kept"), state.join("fgb.kept")).unwrap();
    let id = saved_id(&session, "fga");
    std::fs::create_dir_all(state.join("agents")).unwrap();
    let record = state.join(format!("agents/{id}.json"));
    std::fs::write(&record, "{}").unwrap();
    let out = session.imux(&["forget", "fgb"]);
    assert!(out.status.success(), "{out:?}");
    assert!(record.exists(), "fga's layout names the id still");
    let out = session.imux(&["forget", "fga"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!record.exists(), "named by no layout: forgotten");
}

// Room made as tabs (`pane.open`'s `"room": "tabs"`) and `pane.layout`:
// on the panes named, never by moving the focus.

/// A client attached at `cols` by `rows` that reads what it is sent (in
/// the background), so the session lays its panes out on that screen.
fn attach_reading(session: &Session, cols: u16, rows: u16) -> std::os::unix::net::UnixStream {
    use std::io::{Read as _, Write as _};
    let mut client = std::os::unix::net::UnixStream::connect(
        session.dir.join(format!("run/{}.sock", session.name)),
    )
    .unwrap();
    let attach = format!(r#"{{"Attach":{{"cols":{cols},"rows":{rows}}}}}"#);
    let mut frame = vec![1];
    frame.extend_from_slice(&u32::try_from(attach.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(attach.as_bytes());
    client.write_all(&frame).unwrap();
    let mut reader = client.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut buffer = [0; 8192];
        while reader.read(&mut buffer).is_ok_and(|read| read > 0) {}
    });
    wait_for("the client attached", || {
        let views = session.imux(&["views", "-t", &session.name]);
        String::from_utf8_lossy(&views.stdout).contains("1 attached")
    });
    client
}

/// A shell opened from a pane starts in that pane's folder, `cd` and
/// all; one told where starts there.
#[test]
#[cfg(target_os = "linux")]
fn a_new_shell_starts_in_the_folder_of_the_pane_it_is_opened_from() {
    let session = Session::start("folders");
    let _client = attach_reading(&session, 160, 50);
    let deep = session.dir.join("proj").join("deep");
    std::fs::create_dir_all(&deep).unwrap();
    let deep = deep.canonicalize().unwrap();
    let at = |pane: &serde_json::Value| cwd_of(&session, pane.as_u64().unwrap()).map(PathBuf::from);
    let first = serde_json::json!(1);
    let cd = format!("cd '{}'", deep.display());
    session.imux(&["send-keys", "-t", "folders", "-p", "1", &cd, "Enter"]);
    wait_for("the shell in the folder", || {
        at(&first).as_ref() == Some(&deep)
    });
    // Each opened from the one before, the first of them from pane 1.
    for params in ["{}", r#"{"kind":"iterm"}"#] {
        let pane = &session.call("pane.open", params)["pane"];
        wait_for(params, || at(pane).as_ref() == Some(&deep));
    }
    let out = session.imux(&["cmd", "-t", "folders", "split v; open terminal"]);
    assert!(out.status.success(), "{out:?}");
    let last = serde_json::json!(4);
    wait_for("a command's", || at(&last).as_ref() == Some(&deep));
    let told = &session.call("pane.open", r#"{"cwd":"/"}"#)["pane"];
    wait_for("the one told where", || {
        at(told).is_some_and(|folder| folder == Path::new("/"))
    });
}

/// The session's tree, as `export-layout` writes it, but for the next
/// pane number (a pane made and refused takes one, as any open does).
fn tree_now(session: &Session) -> serde_json::Value {
    let file = session.dir.join("tree.layout");
    let _ = std::fs::remove_file(&file);
    let out = session.imux(&[
        "cmd",
        "-t",
        &session.name,
        &format!("export-layout {}", file.display()),
    ]);
    assert!(out.status.success(), "{out:?}");
    let layout: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
    let mut tree = layout["tree"].clone();
    tree.as_object_mut().unwrap().remove("next_pane");
    tree
}

/// `pane.open` with `params`: the pane, or why it was refused.
fn try_open(session: &Session, params: &serde_json::Value) -> Result<u64, String> {
    let out = session.imux(&[
        "call",
        "-t",
        &session.name,
        "pane.open",
        &params.to_string(),
    ]);
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    Ok(answer["pane"].as_u64().unwrap())
}

/// Feed panes opened in a container of `layout` until one is refused
/// for want of room.
fn fill(session: &Session, layout: &str) {
    session.call(
        "command.run",
        &serde_json::json!({ "line": format!("layout {layout}") }).to_string(),
    );
    let feed = serde_json::json!({ "kind": "feed" });
    for _ in 0..60 {
        if let Err(err) = try_open(session, &feed) {
            assert!(err.contains("no room"), "{err}");
            return;
        }
    }
    panic!("the cards never filled");
}

/// The focused pane, as `pane.list` says.
fn focused_pane(session: &Session) -> u64 {
    let panes = session.call("pane.list", "{}");
    panes
        .as_array()
        .unwrap()
        .iter()
        .find(|pane| pane["focused"] == true)
        .and_then(|pane| pane["pane"].as_u64())
        .unwrap()
}

/// The pane workspace 1 shows fullscreen, in `tree`.
fn fullscreen_of(tree: &serde_json::Value) -> serde_json::Value {
    tree["workspaces"]["1"]["fullscreen"].clone()
}

/// The containers in `tree` holding exactly one child: what a wrapper
/// left behind would be.
fn containers_of_one(tree: &serde_json::Value) -> usize {
    tree["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|node| {
            node["value"]["parent"].is_object()
                && node["value"]["kind"]["container"]["children"]
                    .as_array()
                    .is_some_and(|children| children.len() == 1)
        })
        .count()
}

#[test]
fn room_as_tabs_opens_or_leaves_the_tree_exactly_as_it_was() {
    let session = Session::start("roomfill");
    let _client = attach_reading(&session, 60, 16);
    fill(&session, "cards");
    let tabs = serde_json::json!({ "kind": "feed", "room": "tabs" });
    let mut refused = false;
    for _ in 0..60 {
        let before = tree_now(&session);
        match try_open(&session, &tabs) {
            Ok(_) => {}
            Err(err) => {
                assert!(err.contains("no room"), "{err}");
                assert_eq!(tree_now(&session), before, "refused: nothing changed");
                refused = true;
                break;
            }
        }
    }
    assert!(refused, "room ran out at last");
}

#[test]
fn room_as_tabs_and_a_pane_laid_out_keep_a_pane_shown_fullscreen() {
    let session = Session::start("roomfull");
    let _client = attach_reading(&session, 60, 16);
    // Side by side till no column is left: tabs take a row, which is.
    fill(&session, "splith");
    session.call("command.run", r#"{"line":"fullscreen toggle"}"#);
    let full = focused_pane(&session);
    assert_eq!(fullscreen_of(&tree_now(&session)), full);
    // Beside none: beside the focused tiled pane, the focus left on it.
    let opened = try_open(
        &session,
        &serde_json::json!({ "kind": "feed", "room": "tabs" }),
    )
    .unwrap();
    assert_eq!(focused_pane(&session), full);
    assert_eq!(fullscreen_of(&tree_now(&session)), full);
    // A pane laid out by name, as fleet and dag lay out their first one.
    session.call(
        "pane.layout",
        &serde_json::json!({ "pane": opened, "layout": "cards" }).to_string(),
    );
    assert_eq!(focused_pane(&session), full);
    assert_eq!(fullscreen_of(&tree_now(&session)), full);
}

#[test]
fn room_as_tabs_beside_a_popup_opens_and_leaves_no_wrapper_once_closed() {
    let session = Session::start("roompop");
    let _client = attach_reading(&session, 60, 16);
    // Side by side till no column is left: tabs take a row, which is.
    fill(&session, "splith");
    let before = containers_of_one(&tree_now(&session));
    session.call("pane.popup", r#"{"command":["sleep","60"]}"#);
    let opened = try_open(
        &session,
        &serde_json::json!({ "kind": "feed", "room": "tabs" }),
    )
    .unwrap();
    session.call(
        "pane.close",
        &serde_json::json!({ "pane": opened }).to_string(),
    );
    assert_eq!(
        containers_of_one(&tree_now(&session)),
        before,
        "no container of one left behind"
    );
}

/// A client attached to `session` in a terminal `rows` by `cols`, what
/// it draws read as a terminal would show it.
struct Attached {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    writer: Box<dyn std::io::Write + Send>,
    screen: std::sync::Arc<std::sync::Mutex<vt100::Parser>>,
    /// Everything it was sent: what is not drawn (a copy, OSC 52) too.
    raw: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}

impl Attached {
    fn to(session: &Session, rows: u16, cols: u16) -> Self {
        Self::seeing(session, rows, cols, None)
    }

    /// Attached to `view`, its own.
    fn seeing(session: &Session, rows: u16, cols: u16, view: Option<&str>) -> Self {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        use std::io::Read as _;
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_imux"));
        command.args(["attach", "-t", &session.name]);
        if let Some(view) = view {
            command.args(["--view", view]);
        }
        command.env("IMUX_DIR", session.dir.join("run"));
        command.env("XDG_STATE_HOME", session.dir.join("state"));
        command.env(
            "IMUX_KEYCHAIN_DIR",
            session.dir.join("state").join("keychain"),
        );
        command.env("XDG_CONFIG_HOME", session.dir.join("config"));
        command.env("TERM", "xterm-256color");
        command.env_remove("IMUX");
        command.env_remove("IMUX_SESSION");
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let writer = pair.master.take_writer().unwrap();
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap();
        let screen = std::sync::Arc::new(std::sync::Mutex::new(vt100::Parser::new(
            size(rows),
            size(cols),
            0,
        )));
        let drawn = std::sync::Arc::clone(&screen);
        let raw = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = std::sync::Arc::clone(&raw);
        std::thread::spawn(move || {
            // The pty kept open while the client reads it.
            let _master = pair.master;
            let mut buffer = [0; 8192];
            while let Ok(read) = reader.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                drawn.lock().unwrap().process(&buffer[..read]);
                kept.lock().unwrap().extend_from_slice(&buffer[..read]);
            }
        });
        Self {
            child,
            writer,
            screen,
            raw,
        }
    }

    /// What was last put on its clipboard (OSC 52), decoded.
    fn copied(&self) -> Option<String> {
        use base64::Engine as _;
        let raw = String::from_utf8_lossy(&self.raw.lock().unwrap()).into_owned();
        let from = raw.rfind("\x1b]52;c;")? + "\x1b]52;c;".len();
        let to = from + raw[from..].find('\x07')?;
        let text = base64::engine::general_purpose::STANDARD
            .decode(&raw[from..to])
            .ok()?;
        String::from_utf8(text).ok()
    }

    /// Whether the cell at `row`, `col` (from 0) is drawn reversed.
    fn reversed(&self, row: u16, col: u16) -> bool {
        self.screen
            .lock()
            .unwrap()
            .screen()
            .cell(row, col)
            .is_some_and(vt100::Cell::inverse)
    }

    /// The row (from 0) of the first line shown that is `line`.
    fn row_of(&self, line: &str) -> Option<u16> {
        let shown = self.shown();
        let row = shown.lines().position(|shown| shown.trim_end() == line)?;
        u16::try_from(row).ok()
    }

    /// What the client shows, without the sides of a pane's box: each
    /// line of the one pane as its program has it.
    fn shown(&self) -> String {
        let side = ['│', '┃'];
        let whole = self.screen.lock().unwrap().screen().contents();
        whole.lines().fold(String::new(), |mut shown, line| {
            let line = line.strip_prefix(side).unwrap_or(line);
            shown.push_str(line.strip_suffix(side).unwrap_or(line));
            shown.push('\n');
            shown
        })
    }

    /// `text` typed into the client, as a person types it.
    fn type_in(&mut self, text: &str) {
        use std::io::Write as _;
        self.writer.write_all(text.as_bytes()).unwrap();
        self.writer.flush().unwrap();
    }

    /// Waits for the client to show `what` (`said` in a failure).
    fn shows(&self, said: &str, what: impl Fn(&str) -> bool) {
        let since = Instant::now();
        loop {
            let shown = self.shown();
            if what(&shown) {
                return;
            }
            assert!(
                since.elapsed() < Duration::from_secs(15),
                "{said}; the client shows:\n{shown}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_tutor_goes_on_as_each_lesson_is_done_and_leaves_what_was_open() {
    let session = Session::start("tutor-lessons");
    let first = focused_pane(&session);
    let run = |line: &str| {
        let done = session.imux(&["cmd", "-t", &session.name, line]);
        assert!(done.status.success(), "{line}: {done:?}");
    };
    // Something open already: the lessons are on a workspace of their own.
    run("open");
    run("tutor");
    let tutor = focused_pane(&session);
    let shows = |what: &str| {
        wait_for(what, || read_pane(&session, tutor).contains(what));
    };
    shows("Move to the terminal");
    run("focus left");
    let terminal = focused_pane(&session);
    assert!(terminal != tutor && terminal != first);
    // Typing is the panes' from the start: no lesson on INPUT.
    shows("Open a terminal");
    run("split v");
    run("open");
    shows("Go from pane to pane");
    run("focus up");
    shows("One pane, the whole screen");
    // There, and only then back.
    run("fullscreen toggle");
    std::thread::sleep(Duration::from_millis(200));
    shows("One pane, the whole screen");
    run("fullscreen toggle");
    shows("The menu");
    run("tutor next");
    shows("Another workspace");
    run("tutor back");
    shows("The menu");
    // Typed at the `:` line, as a person does: one lesson on, not two.
    let mut client = Attached::to(&session, 50, 160);
    client.shows("the lesson", |shown| shown.contains("The menu, when"));
    client.type_in("\x1b ");
    std::thread::sleep(Duration::from_millis(300));
    client.type_in(":");
    std::thread::sleep(Duration::from_millis(300));
    client.type_in("tutor next\r");
    shows("Another workspace");
    // What another person does in a view of their own is no lesson done.
    let mut other = Attached::seeing(&session, 50, 160, Some("other"));
    other.shows("the session", |shown| shown.contains("Input"));
    other.type_in("\x1b2");
    std::thread::sleep(Duration::from_millis(300));
    other.type_in("\x1b1");
    std::thread::sleep(Duration::from_millis(300));
    shows("Another workspace");
    drop(other);
    client.type_in("\x1b");
    // Hidden, `tutor` shows it again.
    session.call("pane.focus", &format!(r#"{{"pane":{tutor}}}"#));
    run("hide");
    client.shows("it hidden", |shown| !shown.contains("Another workspace"));
    run("tutor");
    client.shows("it shown again", |shown| {
        shown.contains("Another workspace")
    });
    run("tutor stop");
    wait_for("the tutor closed", || {
        !session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .any(|pane| pane["kind"] == "tutor")
    });
}

#[test]
fn an_iterm_runs_a_line_from_its_box_and_shows_the_output_in_a_block() {
    // The config's default pane an iterm: the session's first shell is one.
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-iterm", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::write(dir.join("config/imux/config"), "default_pane iterm\n").unwrap();
    let session = Session {
        name: "iterm".to_owned(),
        dir,
    };
    let out = session
        .command(&["new", "-s", "iterm", "-d"])
        .env("SHELL", bash())
        .output()
        .unwrap();
    assert!(out.status.success(), "the session starts: {out:?}");
    let panes = session.call("pane.list", "{}");
    let first = &panes[0];
    assert_eq!(
        first["status"]["iterm"], true,
        "an iterm by default: {first}"
    );
    let mut client = Attached::to(&session, 30, 100);
    client.shows("the box, under its border", |shown| {
        shown.lines().any(|line| line.starts_with("❯ ")) && shown.contains("──")
    });
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    // Nothing ran before what the test types: no line of the person's
    // own files.
    assert!(
        !client.shown().contains("command not found"),
        "{}",
        client.shown()
    );
    // Typed into the box (typing goes to the pane from the start: `keys
    // simple`), run with Enter.
    client.type_in("echo imux-$((6*7))\r");
    client.shows("the command's block: its header and output", |shown| {
        shown
            .lines()
            .any(|line| line.contains(" echo imux-$((6*7))") && line.contains("✓"))
            && shown.contains("\nimux-42")
    });
    // The prompt the shell draws is not shown: the box is its place.
    assert!(
        !client.shown().lines().any(|line| line.contains("$ echo")),
        "{}",
        client.shown()
    );
    // A line ending in `\` goes on in the box; Enter on the whole runs it.
    client.type_in("echo one \\\r");
    client.shows("the box grown a line", |shown| {
        shown.contains("❯ echo one \\")
    });
    client.type_in("two\r");
    client.shows("the line run whole", |shown| shown.contains("one two"));
    // A failure's header says its code.
    client.type_in("(exit 3)\r");
    client.shows("the failure's code", |shown| shown.contains("✗ 3"));
    // A command reading a line is typed to from the box.
    client.type_in("read -p 'name? ' n; echo hi-$n\r");
    client.shows("the box sending to the program", |shown| {
        shown.lines().any(|line| line.starts_with("↳ ")) && shown.contains("Enter sends a line")
    });
    client.type_in("bob\r");
    client.shows("the line it read", |shown| shown.contains("hi-bob"));
    // Its block folded, walking the blocks (Ctrl+Up, Enter), its output
    // hidden; Escape back to the box.
    client.type_in("\x1b[1;5A");
    client.shows("the blocks walked", |shown| shown.contains("blocks: j/k"));
    // `Y` copies its command, `y` what it said.
    client.type_in("Y");
    wait_for("its command copied", || {
        client.copied().as_deref() == Some("read -p 'name? ' n; echo hi-$n")
    });
    client.type_in("y");
    wait_for("its output copied", || {
        client.copied().is_some_and(|said| said.contains("hi-bob"))
    });
    client.type_in("\r");
    client.shows("the block folded", |shown| !shown.contains("hi-bob"));
    client.type_in("\x1b");
    client.shows("back to the box", |shown| !shown.contains("blocks: j/k"));
    drags_copy(&mut client);
    // Tab completes a command's name from PATH; Ctrl+C drops the line.
    client.type_in("printen\t");
    client.shows("the name completed", |shown| shown.contains("❯ printenv"));
    client.type_in("\x03");
    client.shows("the box empty again", |shown| {
        shown.lines().any(|line| line.trim_end() == "❯")
    });
    // A program on the alternate screen has the whole pane; the box comes
    // back when it leaves.
    client.type_in("printf '\\033[?1049hFULL-SCREEN'; sleep 2; printf '\\033[?1049l'\r");
    // (Its first cell under the mode's letter.)
    client.shows("the program's screen, no box", |shown| {
        shown.contains("ULL-SCREEN") && !shown.contains("──")
    });
    client.shows("the box back, the command's block ended", |shown| {
        shown.contains("──")
            && shown
                .lines()
                .any(|line| line.contains("❯ printf") && line.contains("✓"))
    });
    recalls(&mut client);
    // `:` on an empty box is imux's command line, on the pane's last row.
    client.type_in(":");
    client.type_in("pane iterm\r");
    wait_for("the pane a terminal again", || {
        session.call("pane.list", "{}")[0]["status"]["iterm"] == false
    });
    client.shows("the shell's own prompt and lines back", |shown| {
        shown.contains("echo imux-$((6*7))") && !shown.contains("❯ echo imux")
    });
}

#[test]
fn an_iterm_on_a_shell_without_marks_shows_each_line_sent_and_not_its_prompt() {
    // dash says no command marks: no blocks, but each line the box sent
    // drawn `❯ ` and the line, the shell's prompt left out; a line typed
    // to a program reading shown as it is.
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-unmarked", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::write(dir.join("config/imux/config"), "default_pane iterm\n").unwrap();
    let session = Session {
        name: "unmarked".to_owned(),
        dir,
    };
    let out = session
        .command(&["new", "-s", "unmarked", "-d"])
        .env("SHELL", "/bin/dash")
        .env("PS1", "dash$ ")
        .output()
        .unwrap();
    assert!(out.status.success(), "the session starts: {out:?}");
    let mut client = Attached::to(&session, 20, 80);
    client.shows("blocks off", |shown| shown.contains("no command marks"));
    for line in [
        "true",
        "echo one-$((1+1))",
        "read x",
        "typed-to-read",
        "echo got-$x",
    ] {
        client.type_in(&format!("{line}\r"));
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    client.shows("each line sent, the output under it", |shown| {
        let lines: Vec<&str> = shown.lines().map(str::trim_end).collect();
        lines.contains(&"❯ echo one-$((1+1))")
            && lines.contains(&"one-2")
            && lines.contains(&"typed-to-read")
            && lines.contains(&"got-typed-to-read")
            && !shown.contains("dash$")
    });
}

#[test]
fn an_iterm_with_the_shells_editor_sends_it_every_key_and_shows_its_line() {
    // The config's iterms the shell's editor: keys to bash's readline,
    // the box its line as it edits, blocks above as imux's.
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-shell-editor", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::write(
        dir.join("config/imux/config"),
        "default_pane iterm\niterm_editor shell\n",
    )
    .unwrap();
    let session = Session {
        name: "shelled".to_owned(),
        dir,
    };
    let out = session
        .command(&["new", "-s", "shelled", "-d"])
        .env("SHELL", bash())
        .output()
        .unwrap();
    assert!(out.status.success(), "the session starts: {out:?}");
    let mut client = Attached::to(&session, 30, 100);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    client.shows("the border over the shell's prompt", |shown| {
        shown.contains("──")
    });
    assert!(
        !client.shown().contains("command not found"),
        "{}",
        client.shown()
    );
    // Readline's own keys: Ctrl+A to the line's start, a word put there.
    client.type_in("shell-$((2*3))\x01echo ");
    client.shows("the shell's line in the box", |shown| {
        shown
            .lines()
            .any(|line| line.trim_end().ends_with("$ echo shell-$((2*3))"))
    });
    client.type_in("\r");
    client.shows("its block: a header and the output", |shown| {
        shown
            .lines()
            .any(|line| line.contains("echo shell-$((2*3))") && line.contains("✓"))
            && shown.lines().any(|line| line.trim_end() == "shell-6")
    });
    // Bash's own Tab completion, and `:` the shell's too.
    client.type_in("ech\t");
    client.shows("bash completing", |shown| {
        shown
            .lines()
            .any(|line| line.trim_end().ends_with("$ echo"))
    });
    client.type_in("\x15: shell-colon\r");
    client.shows("the line ran", |shown| {
        shown
            .lines()
            .any(|line| line.contains(": shell-colon") && line.contains("✓"))
    });
    // Back to imux's editor: its box, empty, its prompt.
    let out = session.imux(&["run", "-t", "shelled", "pane iterm editor imux"]);
    assert!(out.status.success(), "{out:?}");
    client.shows("said so", |shown| shown.contains("imux's line editor"));
    client.type_in("z");
    client.shows("imux's box again", |shown| {
        box_row(shown).is_some_and(|line| line.trim_end() == "❯ z")
    });
}

/// The iterm box's row: right above its pane's bottom line, which is
/// above the screen's last row, the command line and the status.
fn box_row(shown: &str) -> Option<&str> {
    let rows: Vec<&str> = shown.lines().collect();
    rows.len().checked_sub(3).map(|at| rows[at])
}

/// In an iterm whose last command was a `printf`, after `echo
/// imux-$((6*7))`: Up and Tab reach them.
fn recalls(client: &mut Attached) {
    // Up recalls the last command run; Tab completes a line from the
    // commands run before when nothing else completes it.
    client.type_in("\x1b[A");
    client.shows("the last command recalled", |shown| {
        box_row(shown).is_some_and(|line| line.starts_with("❯ printf"))
    });
    client.type_in("\x03echo imux-\t");
    client.shows("a command completed from the history", |shown| {
        box_row(shown).is_some_and(|line| line.trim_end() == "❯ echo imux-$((6*7))")
    });
    client.type_in("\x03");
}

/// In an iterm showing `imux-42` under its command's header: a drag
/// copies what it went over, a click on a header folds its block.
fn drags_copy(client: &mut Attached) {
    // A drag over the output chooses it, highlighted, and copies it as the
    // button is let go (SGR mouse reports, a row and column from 1, the box's side the first).
    let Some(row) = client.row_of("imux-42") else {
        panic!("the output not shown:\n{}", client.shown());
    };
    let row = row + 1;
    client.type_in(&format!(
        "\x1b[<0;2;{row}M\x1b[<32;5;{row}M\x1b[<32;8;{row}M"
    ));
    client.shows("the drag highlighted", |_| client.reversed(row - 1, 3));
    client.type_in(&format!("\x1b[<0;8;{row}m"));
    let since = Instant::now();
    while client.copied().as_deref() != Some("imux-42") {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "copied: {:?}",
            client.copied()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // Over two lines, from a header (past the mode's chip on its row):
    // its text and the output under it.
    let header = row - 1;
    for event in [
        format!("\x1b[<0;9;{header}M"),
        format!("\x1b[<32;10;{row}M"),
        format!("\x1b[<0;10;{row}m"),
    ] {
        client.type_in(&event);
        std::thread::sleep(Duration::from_millis(100));
    }
    let since = Instant::now();
    while !client
        .copied()
        .is_some_and(|text| text.starts_with("imux-$((6*7))") && text.ends_with("\nimux-42"))
    {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "copied: {:?}",
            client.copied()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // A key drops the highlight.
    client.type_in("\x1b");
    client.shows("the highlight gone", |_| !client.reversed(row - 1, 3));
    // A click on a header, undragged, folds its block; again, unfolds it.
    client.type_in(&format!("\x1b[<0;9;{header}M\x1b[<0;9;{header}m"));
    client.shows("the block folded by a click", |shown| {
        !shown.contains("\nimux-42")
    });
    client.type_in(&format!("\x1b[<0;9;{header}M\x1b[<0;9;{header}m"));
    client.shows("the block unfolded", |shown| shown.contains("\nimux-42"));
}

#[test]
fn contract_a_table_pane_shows_what_its_source_writes_and_tells_it_what_is_done() {
    let session = Session::start("table");
    let opened = session.call("pane.open", r#"{"kind":"table","name":"prices"}"#);
    let pane = opened["pane"].as_u64().unwrap();
    let (mut events, said) = session.follow(pane, "events");
    let mut source = session
        .command(&[
            "stream",
            "--send",
            "-t",
            "table",
            "-p",
            &pane.to_string(),
            "feed",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        let mut stdin = source.stdin.take().unwrap();
        // A line in two writes, and one that is not JSON: the rest read.
        stdin
            .write_all(br#"{"schema": {"title": "Prices", "columns": [{"key": "ticker", "name": "Ticker"}, "#)
            .unwrap();
        stdin
            .write_all(
                br#"{"key": "price", "name": "Price", "type": "number"}], "actions": [{"key": "w", "name": "Chart", "intent": "fdc3.ViewChart"}]}}
not json
{"rows": [{"key": "a", "ticker": "AAPL", "price": 190.5, "context": {"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}}, {"key": "m", "ticker": "MSFT", "price": 410}]}
"#,
            )
            .unwrap();
    }
    assert!(source.wait().unwrap().success());
    wait_for("the table drawn", || {
        let shown = session.call("pane.read", &format!(r#"{{"pane":{pane}}}"#));
        let text = shown["text"].as_str().unwrap_or_default();
        text.starts_with("Ticker\tPrice\n")
            && text.contains("AAPL\t190.5")
            && text.contains("MSFT\t410")
    });
    let listed = session.call("pane.list", "{}");
    let found = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["pane"].as_u64() == Some(pane))
        .unwrap()
        .clone();
    assert_eq!(found["title"], "Prices", "the source's title");
    assert_eq!(found["status"]["kind"], "table");
    assert_eq!(found["status"]["rows"], 2);
    assert!(
        found["status"]["last_error"]
            .as_str()
            .unwrap_or_default()
            .contains("not JSON"),
        "the line that did not read, said: {found}"
    );
    // On AAPL, the first row, its actions, Chart: the source hears it
    // with the row's context and the intent; then Enter on MSFT picks it.
    let run =
        |line: &str| session.call("pane.run", &format!(r#"{{"pane":{pane},"line":"{line}"}}"#));
    run("key a w");
    run("key j Return");
    wait_for("the action and the pick told", || {
        let told = std::fs::read_to_string(&said).unwrap_or_default();
        told.contains(r#""event":"pick""#)
    });
    let told: Vec<serde_json::Value> = std::fs::read_to_string(&said)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        // Its size, and how its intent went (no handler takes it).
        .filter(|event: &serde_json::Value| event["event"] != "resize" && event["event"] != "fdc3")
        .collect();
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(
        (
            &told[0]["event"],
            &told[0]["action"],
            &told[0]["intent"],
            &told[0]["row"]
        ),
        (
            &serde_json::json!("action"),
            &serde_json::json!("w"),
            &serde_json::json!("fdc3.ViewChart"),
            &serde_json::json!("a")
        )
    );
    assert_eq!(told[0]["context"]["id"]["ticker"], "AAPL");
    assert_eq!(
        (&told[1]["event"], &told[1]["row"]),
        (&serde_json::json!("pick"), &serde_json::json!("m"))
    );
    // Sorted by price, down: the source's order is the table's no more.
    run("sort price");
    let shown = session.call("pane.read", &format!(r#"{{"pane":{pane}}}"#));
    let text = shown["text"].as_str().unwrap_or_default().to_owned();
    assert!(text.find("MSFT") < text.find("AAPL"), "{text}");
    let _ = events.kill();
    let _ = events.wait();
}

/// The events told on a pane's `events` stream so far, as JSON.
fn events_told(said: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(said)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// A table pane `name` with one row, AAPL, its context an instrument and
/// its action `w` raising `ViewChart`.
fn table_of_aapl(session: &Session, name: &str) -> u64 {
    let opened = session.call(
        "pane.open",
        &format!(r#"{{"kind":"table","name":"{name}"}}"#),
    );
    let pane = opened["pane"].as_u64().unwrap();
    let mut source = session
        .command(&[
            "stream",
            "--send",
            "-t",
            &session.name,
            "-p",
            &pane.to_string(),
            "feed",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        let mut stdin = source.stdin.take().unwrap();
        stdin
            .write_all(
                br#"{"schema": {"columns": [{"key": "ticker", "name": "Ticker"}], "actions": [{"key": "w", "name": "Chart", "intent": "ViewChart"}]}}
{"rows": [{"key": "a", "ticker": "AAPL", "context": {"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}}]}
"#,
            )
            .unwrap();
    }
    assert!(source.wait().unwrap().success());
    wait_for("the row", || {
        session.call("pane.read", &format!(r#"{{"pane":{pane}}}"#))["text"]
            .as_str()
            .unwrap_or_default()
            .contains("AAPL")
    });
    pane
}

/// Follows pane `pane`'s `events`, once its reader is there.
fn follow_events(session: &Session, pane: u64) -> (Child, PathBuf) {
    let followed = session.follow(pane, "events");
    wait_for("the events read", || {
        let open = session.call("pane.streams", &format!(r#"{{"pane":{pane}}}"#));
        open["open"]
            .as_array()
            .is_some_and(|open| open.iter().any(|stream| stream["stream"] == "events"))
    });
    followed
}

/// Presses `keys` in pane `pane`, as `pane.run "key KEYS"` does.
fn press(session: &Session, pane: u64, keys: &str) {
    session.call(
        "pane.run",
        &format!(r#"{{"pane":{pane},"line":"key {keys}"}}"#),
    );
}

#[test]
fn contract_fdc3_channels_carry_a_picked_rows_context_to_the_other_panes_on_them() {
    let session = Session::start("fdc3");
    let quotes = table_of_aapl(&session, "quotes");
    let chart = session.call("pane.open", r#"{"kind":"table","name":"chart"}"#)["pane"]
        .as_u64()
        .unwrap();
    let late = session.call("pane.open", r#"{"kind":"table","name":"late"}"#)["pane"]
        .as_u64()
        .unwrap();
    let (mut chart_events, chart_said) = follow_events(&session, chart);
    let channels = session.call("fdc3.channels", "{}");
    let red = channels["channels"][0]["id"].as_str().unwrap().to_owned();
    for pane in [quotes, chart] {
        session.call(
            "fdc3.join",
            &format!(r#"{{"pane":{pane},"channel":"{red}"}}"#),
        );
    }
    let current = session.call("fdc3.current", &format!(r#"{{"pane":{chart}}}"#));
    assert_eq!(current["channel"], red.as_str());
    // Picked: its context to the other pane on the channel, not back.
    press(&session, quotes, "j Return");
    wait_for("the context told on the channel", || {
        events_told(&chart_said)
            .iter()
            .any(|event| event["event"] == "fdc3" && event["kind"] == "context")
    });
    let told = events_told(&chart_said);
    let context = told
        .iter()
        .find(|event| event["kind"] == "context")
        .unwrap();
    assert_eq!(context["context"]["id"]["ticker"], "AAPL");
    assert_eq!(context["from"], quotes);
    assert_eq!(context["channel"], red.as_str());
    let kept = session.call("fdc3.context", &format!(r#"{{"channel":"{red}"}}"#));
    assert_eq!(kept["context"]["id"]["ticker"], "AAPL");
    // A pane joining later finds the channel's newest context.
    let late = late.to_string();
    let out = session.imux(&["fdc3", "-t", "fdc3", "-p", &late, "join", &red]);
    assert!(out.status.success(), "{out:?}");
    let out = session.imux(&["fdc3", "-t", "fdc3", "-p", &late, "context"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("AAPL"),
        "{out:?}"
    );
    // A context without a type is refused, saying why.
    let out = session.imux(&[
        "call",
        "-t",
        "fdc3",
        "fdc3.broadcast",
        &format!(r#"{{"pane":{quotes},"context":{{"id":1}}}}"#),
    ]);
    assert!(!out.status.success(), "a context needs a type: {out:?}");
    let _ = chart_events.kill();
    let _ = chart_events.wait();
}

/// Tables on one channel follow each other: a row picked in one moves
/// the others' cursors to the rows of the same instrument (their own
/// keys), wherever they are; a table not on it stays.
#[test]
fn contract_fdc3_tables_on_a_channel_follow_a_row_picked_in_one() {
    let session = Session::start("fdc3-follow");
    let quotes = table_of_aapl(&session, "quotes");
    let open = |name: &str, rows: &str| {
        let pane = session.call(
            "pane.open",
            &format!(r#"{{"kind":"table","name":"{name}"}}"#),
        )["pane"]
            .as_u64()
            .unwrap();
        let mut source = session
            .command(&[
                "stream",
                "--send",
                "-t",
                &session.name,
                "-p",
                &pane.to_string(),
                "feed",
            ])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write as _;
            let mut stdin = source.stdin.take().unwrap();
            stdin.write_all(rows.as_bytes()).unwrap();
        }
        assert!(source.wait().unwrap().success());
        wait_for("its rows", || {
            session.call("pane.read", &format!(r#"{{"pane":{pane}}}"#))["text"]
                .as_str()
                .unwrap_or_default()
                .contains("AAPL")
        });
        pane
    };
    let rows = r#"{"schema": {"columns": [{"key": "symbol", "name": "Symbol"}]}}
{"rows": [{"key": "1", "symbol": "MSFT", "context": {"type": "fdc3.instrument", "id": {"ticker": "MSFT"}}}, {"key": "2", "symbol": "AAPL", "context": {"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}}]}
"#;
    let trades = open("trades", rows);
    let apart = open("apart", rows);
    let red = session.call("fdc3.channels", "{}")["channels"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for pane in [quotes, trades] {
        session.call(
            "fdc3.join",
            &format!(r#"{{"pane":{pane},"channel":"{red}"}}"#),
        );
    }
    let row_of = |pane: u64| {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .find(|listed| listed["pane"] == pane)
            .map(|listed| listed["status"]["row"].clone())
            .unwrap()
    };
    assert!(row_of(trades).is_null(), "on the headings");
    // AAPL picked in the quotes: the trades' cursor goes to its row, 2.
    press(&session, quotes, "j Return");
    wait_for("the trades on AAPL", || row_of(trades) == "2");
    assert!(row_of(apart).is_null(), "a table on no channel stays");
    // A shell's broadcast moves it too, back to MSFT.
    session.call(
        "fdc3.broadcast",
        &format!(
            r#"{{"pane":{apart},"channel":"{red}","context":{{"type":"fdc3.instrument","id":{{"ticker":"MSFT"}}}}}}"#
        ),
    );
    wait_for("the trades on MSFT", || row_of(trades) == "1");
}

#[test]
fn contract_fdc3_intents_reach_their_handler_and_its_result_the_raiser() {
    let session = Session::start("intents");
    let quotes = table_of_aapl(&session, "quotes");
    let chart = session.call("pane.open", r#"{"kind":"table","name":"chart"}"#)["pane"]
        .as_u64()
        .unwrap();
    let (mut chart_events, chart_said) = follow_events(&session, chart);
    let (mut quotes_events, quotes_said) = follow_events(&session, quotes);
    let intents_told = || {
        events_told(&chart_said)
            .into_iter()
            .filter(|event| event["kind"] == "intent")
            .collect::<Vec<_>>()
    };
    // No handler: the source hears its intent went unraised.
    press(&session, quotes, "j a w");
    wait_for("the intent unraised", || {
        events_told(&quotes_said)
            .iter()
            .any(|event| event["kind"] == "unraised" && event["intent"] == "ViewChart")
    });
    // The chart pane handles it: raised to it, its result kept.
    session.call(
        "fdc3.intent.add",
        &format!(r#"{{"pane":{chart},"intent":"ViewChart","contexts":["fdc3.instrument"]}}"#),
    );
    let found = session.call("fdc3.intents", r#"{"type":"fdc3.instrument"}"#);
    assert_eq!(found["intents"], serde_json::json!(["ViewChart"]));
    press(&session, quotes, "a w");
    wait_for("the intent raised to its handler", || {
        intents_told().len() == 1
    });
    let raised = &intents_told()[0];
    assert_eq!(raised["intent"], "ViewChart");
    assert_eq!(raised["context"]["id"]["ticker"], "AAPL");
    let id = raised["id"].as_str().unwrap().to_owned();
    wait_for("the source told it was raised", || {
        events_told(&quotes_said)
            .iter()
            .any(|event| event["kind"] == "raised" && event["id"] == id.as_str())
    });
    session.call(
        "fdc3.result",
        &format!(r#"{{"id":"{id}","result":{{"type":"test.shown","shown":true}}}}"#),
    );
    let done = session.call("fdc3.raised", &format!(r#"{{"id":"{id}"}}"#));
    assert_eq!(done["done"], true);
    assert_eq!(done["result"]["context"]["shown"], true);
    // Raised from the command line, its result waited for.
    let waiting = session
        .command(&[
            "fdc3",
            "-t",
            "intents",
            "raise",
            "ViewChart",
            r#"{"type": "fdc3.instrument", "id": {"ticker": "MSFT"}}"#,
            "--wait",
            "10",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("the second raise told", || intents_told().len() == 2);
    let second = intents_told()[1]["id"].clone();
    session.call(
        "fdc3.result",
        &format!(r#"{{"id":{second},"result":{{"type":"test.charted","name":"MSFT"}}}}"#),
    );
    let out = waiting.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let printed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(printed["context"]["name"], "MSFT", "{printed}");
    // A second handler: the person is asked to choose, the raise waits.
    session.call(
        "fdc3.intent.add",
        r#"{"app":"charts","intent":"ViewChart"}"#,
    );
    let raised = session.call(
        "fdc3.raise",
        r#"{"intent":"ViewChart","context":{"type":"fdc3.instrument","id":{"ticker":"IBM"}}}"#,
    );
    assert_eq!(
        raised["choosing"].as_array().map(Vec::len),
        Some(2),
        "{raised}"
    );
    assert_eq!(raised["handler"], serde_json::Value::Null);
    // Another meanwhile is asked after it, not in its place.
    let next = session.call(
        "fdc3.raise",
        r#"{"intent":"ViewChart","context":{"type":"fdc3.instrument","id":{"ticker":"AMD"}}}"#,
    );
    session.call("pane.list", "{}");
    for raise in [&raised, &next] {
        let waiting = session.call("fdc3.raised", &format!(r#"{{"id":{}}}"#, raise["id"]));
        assert_eq!(
            (&waiting["choosing"], &waiting["done"]),
            (&serde_json::json!(true), &serde_json::json!(false)),
            "{waiting}"
        );
    }
    for child in [&mut chart_events, &mut quotes_events] {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[test]
fn contract_an_intent_no_one_takes_starts_the_configs_handler_and_reaches_it() {
    let session = Session::start("launch");
    // The handler the config starts declares the intent from its pane,
    // a while after it starts: the raises before it wait for it.
    std::fs::write(
        session.dir.join("config/imux/config"),
        format!(
            "intent ViewChart fdc3.instrument {{\n    run \"sleep 3 && {} fdc3 add ViewChart fdc3.instrument && exec sleep 300\"\n}}\n",
            env!("CARGO_BIN_EXE_imux")
        ),
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "launch"]);
    assert!(done.status.success(), "{done:?}");
    let raiser = session.call("pane.list", "{}")[0]["pane"].as_u64().unwrap();
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{raiser},"channel":"fdc3.channel.1"}}"#),
    );
    let raise = |ticker: &str| {
        session.call(
            "fdc3.raise",
            &format!(
                r#"{{"pane":{raiser},"intent":"ViewChart","context":{{"type":"fdc3.instrument","id":{{"ticker":"{ticker}"}}}}}}"#
            ),
        )
    };
    // None takes it: the handler is started, the raise waits for it.
    let first = raise("AAPL");
    assert_eq!(first["launching"], "ViewChart", "{first}");
    let started = first["pane"].as_u64().unwrap_or_else(|| panic!("{first}"));
    assert_eq!(first["handler"], serde_json::Value::Null);
    // A raise more while it starts waits on the same pane.
    let second = raise("MSFT");
    assert_eq!(second["pane"].as_u64(), Some(started), "{second}");
    let handler = serde_json::json!({ "appId": "ViewChart", "instanceId": started.to_string() });
    for raised in [&first, &second] {
        wait_for("the started handler gets the raise", || {
            session.call("fdc3.raised", &format!(r#"{{"id":{}}}"#, raised["id"]))["handler"]
                == handler
        });
    }
    // On the raiser's channel.
    let current = session.call("fdc3.current", &format!(r#"{{"pane":{started}}}"#));
    assert_eq!(current["channel"], "fdc3.channel.1");
    // Up now: a raise goes straight to it, nothing more started.
    let panes = session
        .call("pane.list", "{}")
        .as_array()
        .map_or(0, Vec::len);
    let third = raise("IBM");
    assert_eq!(third["handler"], handler, "{third}");
    assert_eq!(
        session
            .call("pane.list", "{}")
            .as_array()
            .map_or(0, Vec::len),
        panes
    );
    // Its result reaches the raiser as any handler's does.
    session.call(
        "fdc3.result",
        &format!(
            r#"{{"id":{},"result":{{"type":"test.charted","name":"AAPL"}}}}"#,
            first["id"]
        ),
    );
    let done = session.call("fdc3.raised", &format!(r#"{{"id":{}}}"#, first["id"]));
    assert_eq!(
        (&done["done"], &done["result"]["context"]["name"]),
        (&serde_json::json!(true), &serde_json::json!("AAPL"))
    );
}

#[test]
fn contract_the_channels_pane_shows_and_edits_the_channels_and_intents() {
    let session = Session::start("channels");
    let quotes = table_of_aapl(&session, "quotes");
    let view = session.call("pane.open", r#"{"kind":"channels"}"#)["pane"]
        .as_u64()
        .unwrap();
    wait_for("the channels shown", || {
        read_pane(&session, view).contains("Red")
    });
    // A pane joining and a context broadcast are shown.
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{quotes},"channel":"red"}}"#),
    );
    session.call(
        "fdc3.broadcast",
        r#"{"channel":"red","context":{"type":"fdc3.instrument","id":{"ticker":"AAPL"}}}"#,
    );
    wait_for("its pane and last context shown", || {
        let text = read_pane(&session, view);
        text.lines().any(|line| {
            line.contains("Red")
                && line.contains(&quotes.to_string())
                && line.contains("fdc3.instrument")
        })
    });
    // Edited in its form, which begins with what is there.
    press(
        &session,
        view,
        "a e BackSpace BackSpace BackSpace D e s k ctrl+s",
    );
    wait_for("the channel renamed", || {
        session.call("fdc3.channels", "{}")["channels"][0]["name"] == "Desk"
    });
    assert!(read_pane(&session, view).contains("Desk"));
    // Deleted only when said so; its pane leaves it.
    press(&session, view, "a d ctrl+s");
    assert_eq!(
        session.call("fdc3.channels", "{}")["channels"][0]["id"],
        "fdc3.channel.1"
    );
    press(&session, view, "a d Enter Down Enter ctrl+s");
    wait_for("the channel deleted", || {
        session.call("fdc3.channels", "{}")["channels"][0]["id"] == "fdc3.channel.2"
    });
    let current = session.call("fdc3.current", &format!(r#"{{"pane":{quotes}}}"#));
    assert_eq!(current["channel"], serde_json::Value::Null);
    // Added by the method, shown.
    session.call(
        "fdc3.channel.add",
        r##"{"channel":"desk","name":"Rates desk","colour":"#123456","description":"rates"}"##,
    );
    wait_for("the channel added shown", || {
        read_pane(&session, view).contains("Rates desk")
    });
    // The intents, on the other tab: one taken from its handler.
    session.call(
        "fdc3.intent.add",
        &format!(r#"{{"pane":{quotes},"intent":"ViewChart"}}"#),
    );
    session.call("pane.run", &format!(r#"{{"pane":{view},"line":"tab"}}"#));
    wait_for("the intent shown", || {
        let text = read_pane(&session, view);
        text.starts_with("Intents") && text.contains("ViewChart")
    });
    press(&session, view, "a x");
    wait_for("the intent taken", || {
        session.call("fdc3.intents", "{}")["handlers"] == serde_json::json!([])
    });
}

/// The program an `intent` block runs ends before it takes the intent:
/// the raise fails then, not when the wait for it runs out, and the next
/// starts it again.
#[test]
fn contract_an_intents_handler_that_ends_early_fails_the_raise_at_once() {
    let session = Session::start("launch-ends");
    std::fs::write(
        session.dir.join("config/imux/config"),
        "intent ViewChart {\n    run \"sleep 1; exit 1\"\n}\n",
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "launch-ends"]);
    assert!(done.status.success(), "{done:?}");
    let raiser = session.call("pane.list", "{}")[0]["pane"].as_u64().unwrap();
    let raise = || {
        session.call(
            "fdc3.raise",
            &format!(
                r#"{{"pane":{raiser},"intent":"ViewChart","context":{{"type":"fdc3.instrument"}}}}"#
            ),
        )
    };
    let (mut told, events) = follow_events(&session, raiser);
    let mut panes = Vec::new();
    for _ in 0..2 {
        let since = Instant::now();
        let answer = raise();
        assert_eq!(answer["launching"], "ViewChart", "{answer}");
        panes.push(answer["pane"].as_u64().unwrap());
        wait_for("the raise failed", || {
            session.call("fdc3.raised", &format!(r#"{{"id":{}}}"#, answer["id"]))["error"]
                == "IntentDeliveryFailed"
        });
        assert!(since.elapsed() < Duration::from_secs(20), "waited it out");
        // Its pane is told, too.
        wait_for("the pane told", || {
            events_told(&events).iter().any(|event| {
                event["kind"] == "unraised"
                    && event["id"] == answer["id"]
                    && event["intent"] == "ViewChart"
                    && event["why"] == "IntentDeliveryFailed"
            })
        });
    }
    assert_ne!(panes[0], panes[1], "started again");
    let _ = told.kill();
    let _ = told.wait();
}

/// What the desktop's agent says last, a raise's result, counts though it
/// hangs up right after.
#[test]
fn contract_fdc3_a_result_sent_as_the_desktop_goes_is_heard() {
    use i3tui_fdc3::protocol::{Body, Message, RaiseIntentResponse, RaiseIntentResult};
    use std::io::{BufRead as _, Write as _};
    let session = Session::start("fdc3-last");
    let listener = std::os::unix::net::UnixListener::bind(session.dir.join("fdc3.sock")).unwrap();
    let desk = std::thread::spawn(move || {
        let (mut end, _) = listener.accept().unwrap();
        end.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        for line in std::io::BufReader::new(end.try_clone().unwrap()).lines() {
            let asked = Message::parse(&line.unwrap()).unwrap();
            if !matches!(asked.body, Body::RaiseIntentRequest(_)) {
                continue;
            }
            let taken = RaiseIntentResponse {
                intent_resolution: Some(i3tui_fdc3::protocol::IntentResolutionInfo {
                    source: i3tui_fdc3::protocol::AppIdentifier {
                        app_id: "chart".to_owned(),
                        instance_id: None,
                    },
                    intent: "ViewChart".to_owned(),
                }),
                ..RaiseIntentResponse::default()
            };
            let said: String = [
                Body::RaiseIntentResponse(taken),
                Body::RaiseIntentResultResponse(RaiseIntentResult::default()),
            ]
            .into_iter()
            .map(|body| {
                let request = asked.meta.request_uuid.clone();
                Message::response(body, request, "r".to_owned()).to_line() + "\n"
            })
            .collect();
            // Enough before it that the hang-up comes while they are heard.
            let news = r#"{"type":"broadcastEvent","payload":{"channelId":"fdc3.channel.1","context":{"type":"fdc3.instrument"}},"meta":{"eventUuid":"e","timestamp":""}}"#;
            let said = format!("{news}\n").repeat(200) + &said;
            end.write_all(said.as_bytes()).unwrap();
            return;
        }
    });
    let raised = session.call(
        "fdc3.raise",
        r#"{"intent":"ViewChart","context":{"type":"fdc3.instrument"}}"#,
    );
    assert_eq!(raised["desktop"], true, "{raised}");
    desk.join().unwrap();
    let stands = || session.call("fdc3.raised", &format!(r#"{{"id":{}}}"#, raised["id"]));
    wait_for("the raise is over", || stands()["done"] == true);
    let stands = stands();
    assert_eq!(stands["error"], serde_json::Value::Null, "{stands}");
    assert_eq!(stands["handler"]["appId"], "chart", "{stands}");
}

#[test]
fn contract_fdc3_the_intents_of_a_pane_closed_go_with_it() {
    let session = Session::start("intents-gone");
    let chart = session.call("pane.open", r#"{"kind":"table","name":"chart"}"#)["pane"]
        .as_u64()
        .unwrap();
    session.call(
        "fdc3.intent.add",
        &format!(r#"{{"pane":{chart},"intent":"ViewChart"}}"#),
    );
    assert_eq!(
        session.call("fdc3.intents", "{}")["handlers"][0]["instance"],
        chart
    );
    session.call("pane.close", &format!(r#"{{"pane":{chart}}}"#));
    assert_eq!(
        session.call("fdc3.intents", "{}")["handlers"],
        serde_json::json!([])
    );
}

/// A desktop-wide FDC3 agent on the session's socket: the session joins
/// it as `imux` once a pane takes part, listens on every channel, takes
/// in what the desktop broadcasts and passes its own on.
#[test]
fn contract_fdc3_a_desktop_agent_running_is_joined_and_hears_the_sessions_contexts() {
    use std::io::{BufRead as _, Write as _};
    let session = Session::start("desk-agent");
    let path = session.dir.join("fdc3.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let chart = session.call("pane.open", r#"{"kind":"table","name":"chart"}"#)["pane"]
        .as_u64()
        .unwrap();
    let (mut chart_events, chart_said) = follow_events(&session, chart);
    let (joined, accepted) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = joined.send(listener.accept().map(|(stream, _)| stream));
    });
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{chart},"channel":"red"}}"#),
    );
    let mut desk = accepted
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    desk.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut lines = std::io::BufReader::new(desk.try_clone().unwrap()).lines();
    let mut next =
        || -> serde_json::Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
    let hello = next();
    assert_eq!(
        (&hello["type"], &hello["payload"]["appId"]),
        (&serde_json::json!("hello"), &serde_json::json!("imux"))
    );
    let listening = next();
    assert_eq!(listening["type"], "addContextListenerRequest");
    assert_eq!(listening["payload"]["channelId"], "fdc3.channel.1");
    // The desktop's broadcast reaches the pane on the channel.
    writeln!(
        desk,
        r#"{{"type":"broadcastEvent","payload":{{"channelId":"fdc3.channel.1","context":{{"type":"fdc3.instrument","id":{{"ticker":"TSLA"}}}}}},"meta":{{"eventUuid":"e1","timestamp":"2026-01-01T00:00:00.000Z"}}}}"#
    )
    .unwrap();
    wait_for("the desktop's context told", || {
        events_told(&chart_said)
            .iter()
            .any(|event| event["kind"] == "context" && event["context"]["id"]["ticker"] == "TSLA")
    });
    // The session's own goes to the desktop.
    session.call(
        "fdc3.broadcast",
        r#"{"channel":"red","context":{"type":"fdc3.instrument","id":{"ticker":"AAPL"}}}"#,
    );
    let sent = loop {
        let line = next();
        if line["type"] == "broadcastRequest" {
            break line;
        }
    };
    assert_eq!(sent["payload"]["channelId"], "fdc3.channel.1");
    assert_eq!(sent["payload"]["context"]["id"]["ticker"], "AAPL");
    let _ = chart_events.kill();
    let _ = chart_events.wait();
}

/// Pane `pane`'s text, as `pane.read` gives it.
fn read_pane(session: &Session, pane: u64) -> String {
    session.call("pane.read", &format!(r#"{{"pane":{pane}}}"#))["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// A nu pane following its channel: a context that comes while its line
/// runs is run for once that is done, and one the line itself broadcasts
/// (an `imux` in it is about its own pane) runs nothing again.
#[test]
fn a_nushell_pane_s_line_runs_for_a_context_that_came_meanwhile_never_for_its_own() {
    if Command::new("nu").arg("--version").output().is_err() {
        println!("nushell is not installed: nothing to check");
        return;
    }
    let session = Session::start("nufollow");
    let nu = session.call("pane.open", r#"{"kind":"nu","cwd":"/"}"#)["pane"]
        .as_u64()
        .unwrap();
    let run = |line: &str| {
        session.call(
            "pane.run",
            &serde_json::json!({ "pane": nu, "line": line }).to_string(),
        )
    };
    let red = session.call("fdc3.channels", "{}")["channels"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{nu},"channel":"{red}"}}"#),
    );
    let broadcast = |ticker: &str| {
        session.call(
            "fdc3.broadcast",
            &format!(
                r#"{{"channel":"{red}","context":{{"type":"fdc3.instrument","id":{{"ticker":"{ticker}"}}}}}}"#
            ),
        )
    };
    run("follow on");
    run("run sleep 2sec; $'is ($env.CONTEXT?.id?.ticker?)'");
    wait_for("the line running", || {
        status_of(&session, nu)["running"] == true
    });
    broadcast("NVDA");
    wait_for("the line run again for it", || {
        read_pane(&session, nu).contains("is NVDA")
    });
    // Its own broadcast, by the imux its programs are given.
    let imux = env!("CARGO_BIN_EXE_imux");
    run(&format!(
        r#"run ^{imux} fdc3 broadcast --channel {red} '{{"type":"own","id":{{"n":"1"}}}}'; "said""#
    ));
    wait_for("the broadcast made", || {
        status_of(&session, nu)["running"] == false && read_pane(&session, nu).ends_with("said\n")
    });
    let blocks = status_of(&session, nu)["blocks"].clone();
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(
        status_of(&session, nu)["blocks"],
        blocks,
        "{}",
        read_pane(&session, nu)
    );
}

#[test]
fn contract_a_nushell_pane_shows_values_as_tables_keeps_its_state_and_takes_part_in_fdc3() {
    if Command::new("nu").arg("--version").output().is_err() {
        println!("nushell is not installed: nothing to check");
        return;
    }
    let session = Session::start("nu");
    let opened = session.call("pane.open", r#"{"kind":"nu","cwd":"/"}"#);
    let nu = opened["pane"].as_u64().unwrap();
    let run = |line: &str| {
        session.call(
            "pane.run",
            &serde_json::json!({ "pane": nu, "line": line }).to_string(),
        )
    };
    // A table of records, a table.
    run("run [[ticker price]; [AAPL 190] [MSFT 410]]");
    wait_for("the table", || {
        let text = read_pane(&session, nu);
        text.contains("ticker\tprice") && text.contains("MSFT\t410")
    });
    // What a line does stays: a variable, the folder.
    run("run let x = 41");
    run("run $x + 1");
    run("run cd /tmp");
    run("run pwd");
    wait_for("the state kept", || {
        let text = read_pane(&session, nu);
        text.contains("❯ $x + 1\n42\n") && text.contains("❯ pwd\n/tmp\n")
    });
    run("run $'($x) in ($env.PWD | path basename)'");
    wait_for("an interpolated string", || {
        read_pane(&session, nu).contains("41 in tmp")
    });
    // A context on its channel is $env.CONTEXT; following, the last line
    // runs again with it.
    let red = session.call("fdc3.channels", "{}")["channels"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{nu},"channel":"{red}"}}"#),
    );
    session.call(
        "fdc3.broadcast",
        &format!(
            r#"{{"channel":"{red}","context":{{"type":"fdc3.instrument","id":{{"ticker":"NVDA"}}}}}}"#
        ),
    );
    wait_for("the context taken", || {
        let listed = session.call("pane.list", "{}");
        listed.as_array().unwrap().iter().any(|pane| {
            pane["pane"].as_u64() == Some(nu) && pane["status"]["context"]["id"]["ticker"] == "NVDA"
        })
    });
    run("run $env.CONTEXT.id.ticker");
    run("follow on");
    wait_for("the context read", || {
        read_pane(&session, nu).contains("❯ $env.CONTEXT.id.ticker\nNVDA\n")
    });
    session.call(
        "fdc3.broadcast",
        &format!(
            r#"{{"channel":"{red}","context":{{"type":"fdc3.instrument","id":{{"ticker":"TSLA"}}}}}}"#
        ),
    );
    wait_for("the last line run again", || {
        read_pane(&session, nu).contains("❯ $env.CONTEXT.id.ticker\nTSLA\n")
    });
    // A row picked in its table broadcasts the row's context.
    let other = session.call("pane.open", r#"{"kind":"table","name":"other"}"#)["pane"]
        .as_u64()
        .unwrap();
    let (mut events, said) = follow_events(&session, other);
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{other},"channel":"{red}"}}"#),
    );
    run("follow off");
    // Two rows: nushell's MCP server answers a table of one as a record.
    run("run [[symbol name]; [AMZN Amazon] [AMD 'Advanced Micro']]");
    wait_for("the second table", || {
        read_pane(&session, nu).contains("AMZN\tAmazon")
    });
    run("key Ctrl+Up Enter Escape");
    wait_for("the row's context told", || {
        events_told(&said)
            .iter()
            .any(|event| event["kind"] == "context" && event["context"]["id"]["ticker"] == "AMZN")
    });
    // An error is said, the pane goes on.
    run("run error make {msg: boom}");
    wait_for("the error", || {
        read_pane(&session, nu).contains("error: boom")
    });
    let _ = events.kill();
    let _ = events.wait();
}

/// A pane channel's reader whose client is gone is let go as it goes,
/// not when the channel next carries a word; one only done writing (its
/// input ended) reads on, still listed. On Linux, whose sockets tell a
/// peer's close from its writing side shut.
#[cfg(target_os = "linux")]
#[test]
fn a_channel_reader_gone_is_let_go_without_a_word_published() {
    let session = Session::start("chgone");
    let pane = session.call("pane.list", "{}")[0]["pane"].as_u64().unwrap();
    let readers = |session: &Session| {
        let open = session.call("pane.streams", &format!(r#"{{"pane":{pane}}}"#));
        open["open"]
            .as_array()
            .and_then(|open| open.iter().find(|stream| stream["stream"] == "talk"))
            .and_then(|stream| stream["readers"].as_u64())
            .unwrap_or(0)
    };
    // Its input at its end at once (stdin from /dev/null): done writing.
    let (mut reader, _) = session.follow(pane, "talk");
    wait_for("the channel read", || readers(&session) == 1);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(readers(&session), 1, "done writing, it reads on");
    reader.kill().unwrap();
    let _ = reader.wait();
    let since = Instant::now();
    wait_for("the reader let go", || readers(&session) == 0);
    assert!(
        since.elapsed() < Duration::from_secs(5),
        "{:?}",
        since.elapsed()
    );
}

/// A tool's answer in `imux mcp`'s `answers`, by its request id: its
/// text read as JSON.
fn tool_json(answers: &[serde_json::Value], id: u64) -> serde_json::Value {
    let answer = answers.iter().find(|answer| answer["id"] == id).unwrap();
    assert_ne!(answer["result"]["isError"], true, "{answer}");
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

/// FDC3 through MCP: the channels listed, a context broadcast on one, an
/// intent raised to its handler and its result read back.
#[test]
fn mcp_fdc3_tools_list_broadcast_raise_and_read_the_result() {
    let session = Session::start("s35fdc3");
    let pane = session.call("pane.list", "{}")[0]["pane"].as_u64().unwrap();
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{pane},"channel":"red"}}"#),
    );
    session.call(
        "fdc3.intent.add",
        &format!(r#"{{"pane":{pane},"intent":"ViewChart","contexts":["fdc3.instrument"]}}"#),
    );
    let call = |id: u64, name: &str, arguments: serde_json::Value| {
        serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}})
    };
    let aapl = serde_json::json!({"type":"fdc3.instrument","id":{"ticker":"AAPL"}});
    let answers = mcp(
        &session,
        &[
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            call(2, "list_channels", serde_json::json!({"session":"s35fdc3"})),
            call(
                3,
                "broadcast_context",
                serde_json::json!({"session":"s35fdc3","channel":"red","context":aapl}),
            ),
            call(
                4,
                "raise_intent",
                serde_json::json!({"session":"s35fdc3","intent":"ViewChart","context":aapl}),
            ),
        ],
    );
    let channels = tool_json(&answers, 2);
    let red = channels["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["name"] == "Red")
        .unwrap_or_else(|| panic!("{channels}"))
        .clone();
    assert!(
        red["instances"].to_string().contains(&pane.to_string()),
        "{red}"
    );
    let broadcast = tool_json(&answers, 3);
    assert_eq!(broadcast["type"], "fdc3.instrument", "{broadcast}");
    let kept = session.call("fdc3.context", r#"{"channel":"red"}"#);
    assert_eq!(kept["context"]["id"]["ticker"], "AAPL", "{kept}");
    let raised = tool_json(&answers, 4);
    assert_eq!(raised["intent"], "ViewChart", "{raised}");
    let id = raised["id"].as_str().unwrap().to_owned();
    session.call(
        "fdc3.result",
        &format!(r#"{{"id":"{id}","result":{{"type":"test.shown","shown":true}}}}"#),
    );
    let answers = mcp(
        &session,
        &[
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            call(
                2,
                "intent_result",
                serde_json::json!({"session":"s35fdc3","id":id}),
            ),
        ],
    );
    let result = tool_json(&answers, 2);
    assert_eq!(result["done"], true, "{result}");
    assert_eq!(result["result"]["context"]["shown"], true, "{result}");
}

/// A build the person mostly runs the tests after warms them once it has
/// been seen enough: `cargo test --no-run` started in its folder, after
/// the third, never before.
#[test]
fn a_build_mostly_tested_next_has_its_tests_built_early() {
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-warm", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = dir.join("bin");
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    // A stand-in cargo: each call's words, one a line.
    let calls = dir.join("calls");
    let cargo = bin.join("cargo");
    std::fs::write(
        &cargo,
        format!("#!/bin/sh\necho \"$*\" >> '{}'\n", calls.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let session = Session {
        name: "warm".to_owned(),
        dir,
    };
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = session
        .command(&["new", "-s", "warm", "-d"])
        .env("PATH", &path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let pane = hooked_bash(&session);
    let said = |text: &str| {
        session.call(
            "pane.type",
            &serde_json::json!({ "pane": pane, "text": text }).to_string(),
        );
    };
    let lines = || std::fs::read_to_string(&calls).unwrap_or_default();
    for round in 1..=3 {
        said("cargo build\n");
        wait_for("the build", || lines().matches("build").count() == round);
        if round < 3 {
            // Seen too few times: nothing warmed yet.
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert!(!lines().contains("--no-run"), "{}", lines());
            said("cargo test\n");
            wait_for("the tests", || lines().matches("test\n").count() == round);
        }
    }
    wait_for("the tests built early", || {
        lines().contains("test --no-run")
    });
    let operator = session.call("operator.read", "{}");
    assert_eq!(
        operator["speculation"]["shells"]["tests_warmed"], 1,
        "{operator}"
    );
}

#[test]
fn new_session_starts_one_without_holding_the_session_up() {
    let session = Session::start("first");
    let asked = std::time::Instant::now();
    let out = session.imux(&[
        "call",
        "-t",
        "first",
        "command.run",
        r#"{"line":"new-session second"}"#,
    ]);
    assert!(out.status.success(), "{out:?}");
    // Answered at once: the new server starts on a thread of its own.
    assert!(
        asked.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        asked.elapsed()
    );
    // The session answers meanwhile, and the new one comes up.
    session.call("pane.list", "{}");
    wait_for("the second session", || {
        String::from_utf8_lossy(&session.imux(&["ls"]).stdout).contains("second")
    });
    let _ = session.imux(&["kill", "-t", "second"]);
}

#[test]
fn neovims_focus_keys_move_through_its_windows_then_to_the_pane_beside() {
    if Command::new("nvim").arg("--version").output().is_err() {
        println!("no nvim: skipped");
        return;
    }
    let session = Session::start("navigator");
    let plugin = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../contrib/nvim/plugin/imux.lua"
    );
    // Neovim in pane 2, beside pane 1: two windows, the right one on.
    let opened = session.call(
        "pane.open",
        &serde_json::json!({
            "command": [
                "nvim", "--clean",
                "-c", format!("let $IMUX_BIN = '{}'", env!("CARGO_BIN_EXE_imux")),
                "-c", format!("source {plugin}"),
                "-c", "vsplit", "-c", "wincmd l",
            ],
        })
        .to_string(),
    );
    let nvim = opened["pane"].as_u64().unwrap();
    let focused = || {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .find(|pane| pane["focused"] == true)
            .map(|pane| pane["pane"].clone())
            .unwrap_or_default()
    };
    wait_for("nvim to draw its windows", || {
        session.call("pane.read", &format!(r#"{{"pane":{nvim}}}"#))["text"]
            .as_str()
            .is_some_and(|text| text.matches("[No Name]").count() >= 2)
    });
    let left = format!(r#"{{"pane":{nvim},"keys":["Alt+h"]}}"#);
    // The first: Neovim's left window, the pane still Neovim's.
    session.call("pane.keys", &left);
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(focused(), nvim, "a window to the left: Neovim's own move");
    // At Neovim's edge: imux's pane to the left.
    session.call("pane.keys", &left);
    wait_for("the pane to the left focused", || focused() == 1);
}

/// A shell's word at its prompt, with no command run (zsh's notice of a
/// background job done, its prompt drawn again under it): shown above
/// the box, and kept as the next command runs, never under the box nor
/// taken for that command's line.
#[test]
fn an_iterm_shows_what_zsh_says_at_its_prompt_above_the_box() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(zsh) = std::env::split_paths(&path)
        .map(|dir| dir.join("zsh"))
        .find(|zsh| zsh.is_file())
    else {
        return; // No zsh here.
    };
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-iterm-zsh", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::create_dir_all(dir.join("home")).unwrap();
    std::fs::write(dir.join("config/imux/config"), "default_pane iterm\n").unwrap();
    // A file of the person's own: no first-run questions.
    std::fs::write(dir.join("home/.zshrc"), "PS1='%# '\nsetopt notify\n").unwrap();
    let session = Session {
        name: "iterm-zsh".to_owned(),
        dir,
    };
    let out = session
        .command(&["new", "-s", "iterm-zsh", "-d"])
        .env("SHELL", &zsh)
        .output()
        .unwrap();
    assert!(out.status.success(), "the session starts: {out:?}");
    let mut client = Attached::to(&session, 30, 100);
    client.shows("the box", |shown| {
        shown.lines().any(|line| line.starts_with("❯ "))
    });
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    client.type_in("sleep 1 &\r");
    let done = |shown: &str| {
        shown
            .lines()
            .any(|line| line.contains("done") && line.contains("sleep 1"))
    };
    client.shows("the job's notice above the box", done);
    client.type_in("echo after-$((6*7))\r");
    client.shows("the next command's output", |shown| {
        shown.contains("\nafter-42")
    });
    assert!(
        done(&client.shown()),
        "the notice kept:\n{}",
        client.shown()
    );
}

/// i3tui's desktop agent served on a session's socket, as the
/// `i3tui-fdc3` daemon serves it: each connection an instance, every
/// line each sent kept for the test to read.
struct Desktop {
    path: PathBuf,
    agent: std::sync::Arc<std::sync::Mutex<i3tui_fdc3::Agent>>,
    clients: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<u64, std::os::unix::net::UnixStream>>,
    >,
    said: std::sync::Arc<std::sync::Mutex<Vec<(u64, String)>>>,
}

impl Desktop {
    fn serve(path: &Path) -> Self {
        Self::serve_apps(path, i3tui_fdc3::Directory::default())
    }

    /// With an app directory. It starts none of them.
    fn serve_apps(path: &Path, apps: i3tui_fdc3::Directory) -> Self {
        use std::io::BufRead;
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        let desktop = Self {
            path: path.to_owned(),
            agent: std::sync::Arc::new(std::sync::Mutex::new(i3tui_fdc3::Agent::new(apps))),
            clients: std::sync::Arc::default(),
            said: std::sync::Arc::default(),
        };
        let (agent, clients, said) = (
            std::sync::Arc::clone(&desktop.agent),
            std::sync::Arc::clone(&desktop.clients),
            std::sync::Arc::clone(&desktop.said),
        );
        std::thread::spawn(move || {
            for (id, stream) in (1_u64..).zip(listener.incoming()) {
                let Ok(stream) = stream else { return };
                clients
                    .lock()
                    .unwrap()
                    .insert(id, stream.try_clone().unwrap());
                let (agent, clients, said) = (
                    std::sync::Arc::clone(&agent),
                    std::sync::Arc::clone(&clients),
                    std::sync::Arc::clone(&said),
                );
                std::thread::spawn(move || {
                    for line in std::io::BufReader::new(stream).lines() {
                        let Ok(line) = line else { break };
                        said.lock().unwrap().push((id, line.clone()));
                        let now = Instant::now();
                        let effects = agent.lock().unwrap().handle_line(id, &line, now);
                        Self::deliver(&clients, effects);
                    }
                    clients.lock().unwrap().remove(&id);
                    let effects = agent.lock().unwrap().disconnect(id);
                    Self::deliver(&clients, effects);
                });
            }
        });
        desktop
    }

    fn deliver(
        clients: &std::sync::Mutex<std::collections::HashMap<u64, std::os::unix::net::UnixStream>>,
        effects: Vec<i3tui_fdc3::Effect>,
    ) {
        use std::io::Write;
        for effect in effects {
            if let i3tui_fdc3::Effect::Send { to, message } = effect
                && let Some(stream) = clients.lock().unwrap().get_mut(&to)
            {
                let _ = writeln!(stream, "{}", message.to_line());
            }
        }
    }

    /// The connection the session joined on.
    fn imux(&self) -> Option<u64> {
        self.said
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(_, line)| {
                line.contains(r#""type":"hello""#) && line.contains(r#""appId":"imux""#)
            })
            .map(|(id, _)| *id)
    }

    /// The apps that handle `intent` at the desktop.
    fn handlers(&self, intent: &str) -> Vec<String> {
        let handlers = self.agent.lock().unwrap().intents_json(Some(intent), None);
        handlers["handlers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|handler| handler["app"].as_str().unwrap().to_owned())
            .collect()
    }

    /// What connection `id` sent.
    fn said_by(&self, id: u64) -> Vec<String> {
        let said = self.said.lock().unwrap();
        said.iter()
            .filter(|(from, _)| *from == id)
            .map(|(_, line)| line.clone())
            .collect()
    }

    /// `line` written to connection `id`, as if the agent sent it.
    fn send(&self, id: u64, line: &str) {
        use std::io::Write;
        let mut clients = self.clients.lock().unwrap();
        writeln!(clients.get_mut(&id).unwrap(), "{line}").unwrap();
    }

    fn client(&self, app: &str) -> i3tui_fdc3::Client {
        i3tui_fdc3::Client::connect_to(&self.path, app).unwrap()
    }

    /// Gone: every connection hung up on, the socket taken away.
    fn stop(self) {
        for stream in self.clients.lock().unwrap().values() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        let _ = std::os::unix::net::UnixStream::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
    }
}

fn instrument(ticker: &str) -> i3tui_fdc3::Context {
    i3tui_fdc3::Context::instrument().ticker(ticker).into()
}

/// A session with the desktop's agent on its socket, and a table pane
/// that handles `ViewChart` there: the pane, its events followed.
fn desk_session(name: &str) -> (Session, Desktop, u64, Child, PathBuf) {
    let session = Session::start(name);
    let desktop = Desktop::serve(&session.dir.join("fdc3.sock"));
    let chart = session.call("pane.open", r#"{"kind":"table","name":"chart"}"#)["pane"]
        .as_u64()
        .unwrap();
    let (events, said) = follow_events(&session, chart);
    session.call(
        "fdc3.intent.add",
        &format!(r#"{{"pane":{chart},"intent":"ViewChart","contexts":["fdc3.instrument"]}}"#),
    );
    wait_for("the intent told the desktop", || {
        desktop.handlers("ViewChart") == ["imux"]
    });
    (session, desktop, chart, events, said)
}

fn intents_told(said: &Path) -> Vec<serde_json::Value> {
    events_told(said)
        .into_iter()
        .filter(|event| event["kind"] == "intent")
        .collect()
}

#[test]
fn contract_fdc3_the_desktops_raise_reaches_a_pane_and_its_result_goes_back() {
    let (session, desktop, chart, mut events, said) = desk_session("fdc3-desk-in");
    let mut blotter = desktop.client("blotter");
    let raised = blotter
        .raise("ViewChart", &instrument("MSFT"), None)
        .unwrap();
    let i3tui_fdc3::RaiseAnswer::Resolved {
        resolution,
        request,
    } = raised
    else {
        panic!("{raised:?}");
    };
    assert_eq!(resolution.source.app_id, "imux");
    wait_for("the desktop's raise told the pane", || {
        intents_told(&said).len() == 1
    });
    let told = &intents_told(&said)[0];
    assert_eq!(told["context"]["id"]["ticker"], "MSFT");
    session.call(
        "fdc3.result",
        &format!(
            r#"{{"id":{},"result":{{"type":"test.charted","name":"MSFT"}}}}"#,
            told["id"]
        ),
    );
    let result = blotter.raise_result(&request).unwrap();
    assert_eq!(
        result.context.map(|c| c.kind().to_owned()).as_deref(),
        Some("test.charted")
    );
    // The pane no longer handles it: nor does the session at the desktop.
    session.call(
        "fdc3.intent.remove",
        &format!(r#"{{"pane":{chart},"intent":"ViewChart"}}"#),
    );
    wait_for("the intent taken back", || {
        desktop.handlers("ViewChart").is_empty()
    });
    let _ = events.kill();
    let _ = events.wait();
}

#[test]
fn contract_fdc3_a_raise_nothing_in_the_session_takes_goes_to_the_desktop() {
    let (session, desktop, _, mut events, _) = desk_session("fdc3-desk-out");
    let mut news = desktop.client("news");
    news.add_intent_listener("ShowNews", &[]).unwrap();
    let waiting = session
        .command(&[
            "fdc3",
            "-t",
            "fdc3-desk-out",
            "raise",
            "ShowNews",
            r#"{"type": "fdc3.instrument", "id": {"ticker": "IBM"}}"#,
            "--wait",
            "10",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (event, event_id) = loop {
        let message = news.next_message().unwrap().unwrap();
        if let i3tui_fdc3::protocol::Body::IntentEvent(event) = message.body {
            break (event, message.meta.event_uuid.unwrap_or_default());
        }
    };
    assert_eq!(event.context.kind(), "fdc3.instrument");
    assert_eq!(
        event
            .originating_app
            .as_ref()
            .map(|app| app.app_id.as_str()),
        Some("imux")
    );
    let shown = i3tui_fdc3::protocol::IntentResultInfo {
        context: Some(
            i3tui_fdc3::Context::from_json(serde_json::json!({"type": "test.shown"})).unwrap(),
        ),
        channel: None,
    };
    news.result(&event, &event_id, shown).unwrap();
    let out = waiting.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let printed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(printed["context"]["type"], "test.shown", "{printed}");
    // Taken by nothing anywhere: the desktop's NoAppsFound.
    let nobody = session.call(
        "fdc3.raise",
        r#"{"intent":"Nobody","context":{"type":"fdc3.instrument","id":{"ticker":"X"}}}"#,
    );
    assert_eq!(nobody["desktop"], true, "{nobody}");
    let id = nobody["id"].clone();
    wait_for("the desktop's refusal", || {
        session.call("fdc3.raised", &format!(r#"{{"id":{id}}}"#))["error"] == "NoAppsFound"
    });
    let _ = events.kill();
    let _ = events.wait();
}

#[test]
fn contract_fdc3_intents_never_loop_and_come_back_with_the_desktop() {
    let (session, desktop, _, mut events, said) = desk_session("fdc3-desk-loop");
    // A raise from the desktop nothing here takes is answered, never
    // sent back out; one of the session's own is never raised here.
    let imux = desktop.imux().unwrap();
    desktop.send(
        imux,
        r#"{"type":"intentEvent","payload":{"intent":"Unknown","context":{"type":"fdc3.instrument"},"raiseIntentRequestUuid":"stray-1"},"meta":{"eventUuid":"e1","timestamp":""}}"#,
    );
    desktop.send(
        imux,
        &format!(
            r#"{{"type":"intentEvent","payload":{{"intent":"ViewChart","context":{{"type":"fdc3.instrument"}},"originatingApp":{{"appId":"imux","instanceId":"{imux}"}},"raiseIntentRequestUuid":"stray-2"}},"meta":{{"eventUuid":"e2","timestamp":""}}}}"#
        ),
    );
    wait_for("both answered", || {
        let said = desktop.said_by(imux);
        ["stray-1", "stray-2"].iter().all(|stray| {
            said.iter()
                .any(|line| line.contains("intentResultRequest") && line.contains(stray))
        })
    });
    let sent = desktop.said_by(imux);
    // Each answered with why, not an empty result.
    for stray in ["stray-1", "stray-2"] {
        assert!(
            sent.iter().any(|line| line.contains("intentResultRequest")
                && line.contains(stray)
                && line.contains("\"error\":")),
            "{stray} answered with no error: {sent:?}"
        );
    }
    assert!(
        !sent
            .iter()
            .any(|line| line.contains("raiseIntentRequest") && line.contains("Unknown")),
        "sent back out: {sent:?}"
    );
    assert_eq!(intents_told(&said), Vec::<serde_json::Value>::new());
    // The desktop goes and comes back: told the session's intents again.
    let path = desktop.path.clone();
    desktop.stop();
    let desktop = Desktop::serve(&path);
    wait_for("the session back at the new desktop", || {
        desktop.handlers("ViewChart") == ["imux"]
    });
    drop(session);
    let _ = events.kill();
    let _ = events.wait();
}

/// The config read again brings its channels in at once.
#[test]
fn contract_fdc3_a_reload_brings_the_configs_channels_in() {
    let session = Session::start("fdc3-reload-channels");
    let ids = |session: &Session| -> Vec<String> {
        session.call("fdc3.channels", "{}")["channels"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["id"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(ids(&session).len(), 8, "FDC3's eight at first");
    let config = session.dir.join("config/imux/config");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(
        &config,
        "channel \"desk.a\" {\n    name Alpha\n    colour #e5484d\n}\nchannel \"desk.b\" {\n    name Beta\n    colour #3e63dd\n}\n",
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "fdc3-reload-channels"]);
    assert!(done.status.success(), "{done:?}");
    assert_eq!(ids(&session), ["desk.a", "desk.b"]);
    // A pane on one taken away leaves it, and is not on it again when it
    // comes back.
    let pane = session.call("pane.list", "{}")[0]["pane"].clone();
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{pane},"channel":"desk.b"}}"#),
    );
    let both = std::fs::read_to_string(&config).unwrap();
    let (one, _) = both.split_once("channel \"desk.b\"").unwrap();
    for text in [one, &both] {
        std::fs::write(&config, text).unwrap();
        let done = session.imux(&["reload", "-t", "fdc3-reload-channels"]);
        assert!(done.status.success(), "{done:?}");
        let on = session.call("fdc3.current", &format!(r#"{{"pane":{pane}}}"#));
        assert_eq!(on["channel"], serde_json::Value::Null, "{on}");
    }
    // Put on it again, it is: the pane had left it too.
    session.call(
        "fdc3.join",
        &format!(r#"{{"pane":{pane},"channel":"desk.b"}}"#),
    );
    let on = session.call("fdc3.current", &format!(r#"{{"pane":{pane}}}"#));
    assert_eq!(on["channel"], "desk.b");
}

#[test]
fn a_call_with_a_list_for_its_params_is_refused_and_the_session_goes_on() {
    let session = Session::start("fdc3-list");
    for params in ["[]", "1", r#""x""#] {
        let out = session.imux(&["call", "-t", "fdc3-list", "fdc3.current", params]);
        assert!(!out.status.success(), "{params}: {out:?}");
    }
    session.call("fdc3.current", "{}");
}

#[test]
fn the_intents_of_a_service_go_with_it() {
    let session = Session::start("fdc3-service");
    let intents = || session.call("fdc3.intents", "{}")["handlers"].clone();
    let mut service = session
        .command(&["service", "-t", "fdc3-service", "charts"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        let mut says = service.stdin.as_ref().unwrap();
        writeln!(
            says,
            r#"{{"call":{{"id":1,"method":"fdc3.intent.add","params":{{"app":"charts","intent":"ViewChart"}}}}}}"#
        )
        .unwrap();
    }
    wait_for("the service's intent", || {
        intents().as_array().is_some_and(|all| all.len() == 1)
    });
    // One made by `imux call` is no service's: it stays.
    session.call("fdc3.intent.add", r#"{"app":"mine","intent":"ViewNews"}"#);
    let _ = service.kill();
    let _ = service.wait();
    wait_for("its intent gone with it", || {
        intents()
            .as_array()
            .is_some_and(|all| all.len() == 1 && all[0]["intent"] == "ViewNews")
    });
}

#[test]
#[cfg(target_os = "linux")]
fn a_program_deaf_to_a_hang_up_does_not_outlive_its_session() {
    let session = Session::start("deaf");
    let file = session.dir.join("pid");
    let line = format!("trap '' HUP; echo $$ > {}; exec sleep 300", file.display());
    let params = serde_json::json!({ "command": ["sh", "-c", line] });
    session.call("pane.open", &params.to_string());
    let pid = || read(&file).trim().to_owned();
    wait_for("the program", || !pid().is_empty());
    let there = Path::new("/proc").join(pid());
    assert!(there.exists());
    let out = session.imux(&["kill", "-t", "deaf"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the program's end", || !there.exists());
}

/// Sends `lines` to pane `pane`'s `feed` stream.
fn send_feed(session: &Session, pane: u64, lines: &str) {
    use std::io::Write as _;
    let mut feed = session
        .command(&[
            "stream",
            "--send",
            "-t",
            &session.name,
            "-p",
            &pane.to_string(),
            "feed",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    feed.stdin
        .take()
        .unwrap()
        .write_all(lines.as_bytes())
        .unwrap();
    assert!(feed.wait().unwrap().success());
}

/// What `pane.list` says of pane `pane`.
fn status_of(session: &Session, pane: u64) -> serde_json::Value {
    let listed = session.call("pane.list", "{}");
    listed
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["pane"].as_u64() == Some(pane))
        .map(|listed| listed["status"].clone())
        .unwrap_or_default()
}

#[test]
fn contract_candles_and_ladder_panes_take_their_sources_lines() {
    let session = Session::start("fed");
    let candles = session.call("pane.open", r#"{"kind":"candles"}"#)["pane"]
        .as_u64()
        .unwrap();
    send_feed(
        &session,
        candles,
        "{\"title\": \"ETH 1m\", \"candles\": [[\"09:30\", 100, 104, 99, 103, 10], [\"09:31\", 103, 105, 101, 102, 7]]}\n{\"candle\": {\"time\": \"09:31\", \"o\": 103, \"h\": 106, \"l\": 101, \"c\": 105}}\n",
    );
    wait_for("the candles read", || {
        status_of(&session, candles)["candles"] == 2
    });
    let status = status_of(&session, candles);
    assert_eq!(status["title"], "ETH 1m");
    assert_eq!(status["last"], 105.0);
    let read = session.call("pane.read", &format!(r#"{{"pane":{candles}}}"#));
    assert!(
        read["text"]
            .as_str()
            .unwrap_or_default()
            .contains("09:31\t103\t106"),
        "{read}"
    );

    let ladder = session.call("pane.open", r#"{"kind":"ladder"}"#)["pane"]
        .as_u64()
        .unwrap();
    send_feed(
        &session,
        ladder,
        "{\"bids\": [[99.5, 10], [99.0, 3]], \"asks\": [[100.0, 4]], \"tick\": 0.5, \"last\": 99.5}\nnot json\n",
    );
    wait_for("the book read", || {
        status_of(&session, ladder)["bid"] == 99.5
    });
    let status = status_of(&session, ladder);
    assert_eq!(status["ask"], 100.0);
    assert_eq!(status["lines"], 2);
    assert!(status["last_error"].is_string(), "{status}");
}

/// `imux backup` of a session that runs, its layout restored once it has
/// ended, over what is there since.
#[test]
fn a_backup_made_while_a_session_runs_is_restored_after_it() {
    use std::io::Write as _;
    let session = Session::start("backup");
    let run = |args: &[&str]| {
        let mut child = session
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // One that refuses before it reads it closes the pipe.
        let _ = child
            .stdin
            .take()
            .unwrap()
            .write_all(b"four plain words here\n");
        child.wait_with_output().unwrap()
    };
    let layout = session.dir.join("state/imux/backup.kept");
    wait_for("the layout is saved", || layout.exists());
    std::fs::write(session.dir.join("config/imux/config"), "keys i3\n").unwrap();
    session.call("note.save", r#"{"text": "Kept"}"#);
    let file = session.dir.join("it.age");
    let file = file.to_str().unwrap();
    let out = run(&["backup", file, "--passphrase-stdin"]);
    assert!(out.status.success(), "{out:?}");
    let out = run(&["backup", file, "--passphrase-stdin"]);
    assert!(!out.status.success(), "written over: {out:?}");
    let out = run(&["restore", file, "--list", "--passphrase-stdin"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("  config: "),
        "{out:?}"
    );
    let out = run(&["restore", file, "--replace", "--passphrase-stdin"]);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("sessions run here (backup)"),
        "{out:?}"
    );
    let out = session.imux(&["kill", "-t", "backup"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!layout.exists());
    let out = run(&["restore", file, "--replace", "--passphrase-stdin"]);
    assert!(out.status.success(), "{out:?}");
    assert!(layout.exists());
    let out = session.imux(&["new", "-s", "backup", "-d"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(session.call("note.list", "{}")["notes"][0]["title"], "Kept");
}

#[test]
fn a_session_keeps_no_layout_and_no_note_in_a_file() {
    let session = Session::start("nofiles");
    let mark = session.dir.join("state/imux/nofiles.kept");
    wait_for("the layout is saved", || mark.exists());
    let open = serde_json::json!({ "command": ["sh", "-c", "sleep 61.7"], "name": "sleeper" });
    session.call("pane.open", &open.to_string());
    session.call("note.save", r#"{"text": "Plans\nzebra crossing"}"#);
    let out = session.imux(&["kill", "--keep", "-t", "nofiles"]);
    assert!(out.status.success(), "{out:?}");
    // Nothing of either in any file it left.
    let mut folders = vec![session.dir.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                let bytes = std::fs::read(&path).unwrap();
                for said in ["sleep 61.7", "zebra crossing"] {
                    assert!(
                        !bytes.windows(said.len()).any(|at| at == said.as_bytes()),
                        "{said:?} in {}",
                        path.display()
                    );
                }
            }
        }
    }
    let out = session.imux(&["ls"]);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("nofiles"),
        "{out:?}"
    );
    let out = session.imux(&["new", "-s", "nofiles", "-d"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("both panes back", || {
        session.call("pane.list", "{}").as_array().unwrap().len() == 2
    });
    let to = session.dir.join("out");
    let out = session.imux(&["notes-export", to.to_str().unwrap()]);
    assert!(out.status.success(), "{out:?}");
    let note = std::fs::read_dir(&to).unwrap().flatten().next().unwrap();
    assert!(read(&note.path()).contains("zebra crossing"));
}

/// A note's editor closed takes its copy of the note with it: made again
/// by `undo`, it has the note's file anew, never an empty one to save over
/// the note.
#[test]
fn a_note_s_editor_undone_has_the_note_and_its_name() {
    let session = Session::start("noteundo");
    std::fs::write(session.dir.join("config/imux/config"), "editor tail -f\n").unwrap();
    session.imux(&["run", "-t", "noteundo", "reload"]);
    let saved = session.call("note.save", r#"{"text": "Plans\nzebra crossing"}"#);
    let id = saved["id"].as_str().unwrap().to_owned();
    let editor = |session: &Session| {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .find(|pane| pane["status"]["note"] == id.as_str())
            .and_then(|pane| pane["pane"].as_u64())
    };
    let open = || {
        let out = session.imux(&["run", "-t", "noteundo", &format!("note open {id}")]);
        assert!(out.status.success(), "{out:?}");
    };
    // The config's editor is read each second.
    std::thread::sleep(Duration::from_secs(2));
    open();
    wait_for("the note in its editor", || {
        editor(&session).is_some_and(|pane| read_pane(&session, pane).contains("zebra crossing"))
    });
    let pane = editor(&session).unwrap();
    closed_by_hand(&session, pane);
    std::thread::sleep(Duration::from_secs(3));
    let out = session.imux(&["run", "-t", "noteundo", "undo"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the note in it again", || {
        editor(&session).is_some_and(|pane| read_pane(&session, pane).contains("zebra crossing"))
    });
    // Opened again, it is gone to: no second editor of one note.
    let count = session.call("pane.list", "{}").as_array().unwrap().len();
    open();
    assert_eq!(
        session.call("pane.list", "{}").as_array().unwrap().len(),
        count
    );
    // Deleted meanwhile: `undo` goes on, a shell where its editor was.
    let pane = editor(&session).unwrap();
    closed_by_hand(&session, pane);
    session.call("note.delete", &format!(r#"{{"id":"{id}"}}"#));
    let out = session.imux(&["run", "-t", "noteundo", "undo"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        session.call("pane.list", "{}").as_array().unwrap().len(),
        count
    );
    assert_eq!(editor(&session), None);
}

/// Ctrl+\ is the program's to take, wrapped or not.
#[test]
fn a_wrapped_program_that_takes_a_quit_runs_on() {
    let session = Session::start("quitwrap");
    let open = serde_json::json!({
        "command": ["sh", "-c", "trap 'echo dumped' QUIT; echo ready; while :; do sleep 0.1; done"],
        "split": true,
    });
    let pane = session.call("pane.open", &open.to_string())["pane"]
        .as_u64()
        .unwrap();
    wait_for("it ready", || read_pane(&session, pane).contains("ready"));
    let quit = serde_json::json!({ "pane": pane, "text": "\u{1c}" });
    session.call("pane.type", &quit.to_string());
    wait_for("it told", || read_pane(&session, pane).contains("dumped"));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(status_of(&session, pane)["exited"], false);
}

/// Pane `pane` closed as a person closes it, for `undo` to bring back.
fn closed_by_hand(session: &Session, pane: u64) {
    session.call("pane.focus", &format!(r#"{{"pane":{pane}}}"#));
    let out = session.imux(&["run", "-t", &session.name, "kill"]);
    assert!(out.status.success(), "{out:?}");
}

/// A command brought back starts in the folder it was started in, not
/// the one it went to itself: it goes there again.
#[cfg(target_os = "linux")]
#[test]
fn a_command_undone_starts_where_it_was_started() {
    let session = Session::start("undocwd");
    let folder = session.dir.join("proj");
    std::fs::create_dir_all(folder.join("web")).unwrap();
    let open = serde_json::json!({
        "command": ["sh", "-c", "cd web && echo in $(basename $PWD) && sleep 60"],
        "cwd": folder, "hold": true, "name": "dev",
    });
    let pane = session.call("pane.open", &open.to_string())["pane"]
        .as_u64()
        .unwrap();
    wait_for("it in its folder", || {
        read_pane(&session, pane).contains("in web")
    });
    closed_by_hand(&session, pane);
    let out = session.imux(&["run", "-t", "undocwd", "undo"]);
    assert!(out.status.success(), "{out:?}");
    let back = || {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .find(|pane| pane["title"] == "dev")
            .and_then(|pane| pane["pane"].as_u64())
    };
    wait_for("it back", || back().is_some());
    let pane = back().unwrap();
    // It is not run again until told to.
    wait_for("it asks", || read_pane(&session, pane).contains("Enter"));
    std::thread::sleep(Duration::from_millis(500));
    assert!(!read_pane(&session, pane).contains("in web"));
    session.call("pane.type", &format!(r#"{{"pane":{pane},"text":"\n"}}"#));
    wait_for("it there again", || {
        read_pane(&session, pane).contains("in web")
    });
}

/// Undo brings back the pane closed by hand, not one a program closed
/// after it.
#[test]
fn undo_leaves_out_a_pane_a_program_closed() {
    let session = Session::start("undoown");
    let open = |name: &str| {
        let open = serde_json::json!({ "command": ["sleep", "60"], "name": name });
        session.call("pane.open", &open.to_string())["pane"]
            .as_u64()
            .unwrap()
    };
    let titled = |name: &str| {
        session
            .call("pane.list", "{}")
            .as_array()
            .unwrap()
            .iter()
            .any(|pane| pane["title"] == name)
    };
    let mine = open("mine");
    let programs = open("programs");
    closed_by_hand(&session, mine);
    wait_for("mine closed", || !titled("mine"));
    session.call("pane.close", &format!(r#"{{"pane":{programs}}}"#));
    wait_for("the other closed", || !titled("programs"));
    let out = session.imux(&["run", "-t", "undoown", "undo"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("mine back", || titled("mine"));
    assert!(!titled("programs"));
    let out = session.imux(&["run", "-t", "undoown", "undo"]);
    assert!(!out.status.success(), "{out:?}");
    assert!(!titled("programs"));
}

/// Variable `name` as the program in pane `pane` was started with it.
#[cfg(target_os = "linux")]
fn pane_variable(session: &Session, pane: u64, name: &str) -> String {
    let panes = session.call("pane.list", "{}");
    let pid = panes
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["pane"] == pane)
        .and_then(|row| row["status"]["pid"].as_u64())
        .unwrap_or_else(|| panic!("pane {pane}'s pid: {panes}"));
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
    environ
        .split(|byte| *byte == 0)
        .filter_map(|pair| std::str::from_utf8(pair).ok())
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_default()
        .to_owned()
}

/// A raise by an app that never said hello: what it is answered.
fn raise_unannounced(context: i3tui_fdc3::Context) -> String {
    use i3tui_fdc3::protocol::{Body, Message, RaiseIntentRequest};
    use std::io::{BufRead as _, Write as _};
    let socket = std::env::var_os("I3TUI_FDC3_SOCKET").unwrap();
    let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
    let raise = Body::RaiseIntentRequest(RaiseIntentRequest {
        intent: "ViewNote".to_owned(),
        context,
        app: None,
    });
    let raise = Message::request(raise, "rude-1".to_owned());
    writeln!(stream, "{}", raise.to_line()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut answer = String::new();
    let _ = std::io::BufReader::new(stream).read_line(&mut answer);
    answer.trim().to_owned()
}

/// Runs in a pane, never as a test of its own: an app that joins the
/// agent it finds, handles `ViewNote`, passes on what it is told as
/// lines, and does what the lines of the file `IMUX_E2E_APP` say.
#[test]
#[ignore = "the app the FDC3 socket's tests run in a pane"]
fn an_fdc3_app() {
    use i3tui_fdc3::protocol::{Body, IntentResultInfo};
    use i3tui_fdc3::{Client, Context, RaiseAnswer};
    use std::io::Write as _;
    let Some(base) = std::env::var_os("IMUX_E2E_APP").map(PathBuf::from) else {
        return;
    };
    let mut log = std::fs::File::create(base.with_extension("log")).unwrap();
    let mut client = Client::connect("notes")
        .unwrap()
        .unwrap_or_else(|| panic!("no agent"));
    client.set_wait(Some(Duration::from_secs(10)));
    client.add_context_listener(None, None).unwrap();
    client.add_intent_listener("ViewNote", &[]).unwrap();
    writeln!(log, "ready").unwrap();
    let mut done = 0;
    loop {
        client.set_wait(Some(Duration::from_millis(50)));
        match client.next_message().unwrap() {
            None => {}
            Some(message) => match &message.body {
                Body::BroadcastEvent(event) => {
                    writeln!(log, "context {}", event.context.as_json()).unwrap();
                }
                Body::ChannelChangedEvent(event) => {
                    writeln!(log, "channel {:?}", event.new_channel_id).unwrap();
                }
                Body::IntentEvent(event) => {
                    writeln!(log, "intent {}", event.context.as_json()).unwrap();
                    let result = IntentResultInfo {
                        context: Some(event.context.clone()),
                        channel: None,
                    };
                    let id = message.meta.event_uuid.clone().unwrap_or_default();
                    client.set_wait(Some(Duration::from_secs(10)));
                    client.result(event, &id, result).unwrap();
                }
                _ => {}
            },
        }
        client.set_wait(Some(Duration::from_secs(10)));
        let asked = std::fs::read_to_string(&base).unwrap_or_default();
        // Whole lines only: one may be half written.
        let whole = asked.rsplit_once('\n').map_or("", |(whole, _)| whole);
        for line in whole.lines().skip(done) {
            done += 1;
            let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
            let context =
                |json: &str| Context::from_json(serde_json::from_str(json).unwrap()).unwrap();
            match verb {
                "join" => client.join(rest).unwrap(),
                "broadcast" => {
                    let (channel, json) = rest.split_once(' ').unwrap();
                    client.broadcast(channel, &context(json)).unwrap();
                }
                "raise" => {
                    let (intent, json) = rest.split_once(' ').unwrap();
                    match client.raise(intent, &context(json), None) {
                        Ok(RaiseAnswer::Resolved {
                            resolution,
                            request,
                        }) => {
                            writeln!(log, "taken {}", resolution.source.app_id).unwrap();
                            let result = client.raise_result(&request).unwrap();
                            let result = serde_json::to_string(&result).unwrap();
                            writeln!(log, "result {result}").unwrap();
                        }
                        Ok(other) => panic!("{other:?}"),
                        Err(why) => writeln!(log, "refused {why}").unwrap(),
                    }
                }
                "open" => {
                    let (app, json) = rest.split_once(' ').unwrap();
                    match client.open(app, Some(&context(json))) {
                        Ok(opened) => writeln!(log, "opened {}", opened.app_id).unwrap(),
                        Err(why) => writeln!(log, "not opened {app} {why}").unwrap(),
                    }
                }
                "find" => match client.find_intent(rest, None) {
                    Ok(found) => {
                        let mut apps: Vec<_> = found.apps.into_iter().map(|a| a.app_id).collect();
                        apps.sort_unstable();
                        writeln!(log, "found {rest} {}", apps.join(",")).unwrap();
                    }
                    Err(why) => writeln!(log, "found {rest} {why}").unwrap(),
                },
                // To the instance of an app, whatever it is.
                "raiseto" => {
                    let words: Vec<&str> = rest.splitn(4, ' ').collect();
                    let app = i3tui_fdc3::protocol::AppIdentifier {
                        app_id: words[0].to_owned(),
                        instance_id: Some(words[1].to_owned()),
                    };
                    match client.raise(words[2], &context(words[3]), Some(app)) {
                        Ok(_) => writeln!(log, "sent {}", words[1]).unwrap(),
                        Err(why) => writeln!(log, "refused {} {why}", words[1]).unwrap(),
                    }
                }
                "rude" => writeln!(log, "rude {}", raise_unannounced(context(rest))).unwrap(),
                other => panic!("no verb {other}"),
            }
        }
    }
}

/// [`an_fdc3_app`] running in a pane.
struct App {
    pane: u64,
    base: PathBuf,
}

impl App {
    fn open(session: &Session, name: &str) -> Self {
        let base = session.dir.join(name);
        std::fs::write(&base, "").unwrap();
        let this = std::env::current_exe().unwrap();
        let params = serde_json::json!({
            "command": [
                "env", format!("IMUX_E2E_APP={}", base.display()), this,
                "--ignored", "--exact", "an_fdc3_app", "--nocapture",
            ],
            "hold": true,
        });
        let pane = session.call("pane.open", &params.to_string())["pane"]
            .as_u64()
            .unwrap();
        let app = Self { pane, base };
        app.said("ready");
        app
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.base.with_extension("log")).unwrap_or_default()
    }

    /// Waits until the app has said something with `words` in a line.
    fn said(&self, words: &str) {
        wait_for(words, || {
            self.log().lines().any(|line| line.contains(words))
        });
    }

    fn does(&self, line: &str) {
        use std::io::Write as _;
        let mut file = std::fs::File::options()
            .append(true)
            .open(&self.base)
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }
}

/// An app on i3tui-fdc3's client in a pane finds the session's agent with
/// no change of its own, and is on its pane's channel both ways.
#[test]
#[cfg(target_os = "linux")]
fn contract_fdc3_an_app_in_a_pane_is_on_its_panes_channel() {
    let mut session = Session::start("fdc3-app");
    let table = table_of_aapl(&session, "quotes");
    let app = App::open(&session, "app");
    let (red, blue) = ("fdc3.channel.1", "fdc3.channel.6");
    let join = |pane: u64, channel: &str| {
        let params = serde_json::json!({ "pane": pane, "channel": channel });
        session.call("fdc3.join", &params.to_string());
    };
    let on = |pane: u64| {
        session.call(
            "fdc3.current",
            &serde_json::json!({ "pane": pane }).to_string(),
        )["channel"]
            .clone()
    };
    join(table, red);
    // Its pane moved: the app hears it, and what is broadcast there.
    join(app.pane, red);
    app.said(&format!("channel Some({red:?})"));
    let (mut told, events) = follow_events(&session, table);
    let (mut own, own_events) = follow_events(&session, app.pane);
    let contexts = [
        r#"{"type":"fdc3.timeRange","startTime":"2026-12-01T00:00:00Z","endTime":"2026-12-02T00:00:00Z"}"#,
        r#"{"type":"fdc3.instrument","id":{"ticker":"MSFT","ISIN":"US5949181045"},"name":"Microsoft é"}"#,
        r#"{"type":"fdc3.organization","id":{"LEI":"INR2EJN1ERAN0W5ZP974"},"name":"Microsoft"}"#,
        r#"{"type":"fdc3.contact","id":{"email":"jane@example.com"},"name":"Jane"}"#,
    ];
    let whole = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    for context in contexts {
        session.call(
            "fdc3.broadcast",
            &format!(r#"{{"pane":{table},"context":{context}}}"#),
        );
        app.does(&format!("broadcast {red} {context}"));
    }
    wait_for("each context, whole, both ways", || {
        let log = app.log();
        let heard: Vec<_> = log
            .lines()
            .filter_map(|line| line.strip_prefix("context "))
            .map(whole)
            .collect();
        let events = events_told(&events);
        contexts
            .iter()
            .map(|context| whole(context))
            .all(|context| {
                heard.contains(&context)
                    && events
                        .iter()
                        .any(|event| event["context"] == context && event["from"] == app.pane)
            })
    });
    // Its pane is not told what it broadcast itself.
    assert!(
        events_told(&own_events)
            .iter()
            .all(|event| event["kind"] != "context" || event["from"] == table),
        "{:?}",
        events_told(&own_events)
    );
    // The app moved: its pane follows.
    app.does(&format!("join {blue}"));
    wait_for("the pane on the app's channel", || on(app.pane) == blue);
    assert_eq!(on(table), red);
    // The session renamed, a program in a pane opened before finds it.
    let socket = pane_variable(&session, app.pane, "I3TUI_FDC3_SOCKET");
    let out = session.imux(&["rename", "-t", "fdc3-app", "fdc3-moved"]);
    assert!(out.status.success(), "{out:?}");
    "fdc3-moved".clone_into(&mut session.name);
    assert!(i3tui_fdc3::Client::connect_to(Path::new(&socket), "late").is_ok());
    let out = session.imux(&["kill", "-t", &session.name]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the socket gone with the session", || {
        !Path::new(&socket).exists()
    });
    for child in [&mut told, &mut own] {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Raises both ways between a pane and an app in another, their results
/// coming back; one nothing takes is refused; an app gone handles no more.
#[test]
#[cfg(target_os = "linux")]
fn contract_fdc3_an_app_in_a_pane_takes_and_raises_intents() {
    let session = Session::start("fdc3-app-intents");
    let pane = table_of_aapl(&session, "quotes");
    let app = App::open(&session, "app");
    let msft = r#"{"type":"fdc3.instrument","id":{"ticker":"MSFT"}}"#;
    let raise = |more: &str| {
        session.call(
            "fdc3.raise",
            &format!(r#"{{"pane":{pane},"intent":"ViewNote","context":{msft}{more}}}"#),
        )
    };
    // To whoever takes it, then to the app's pane by its number.
    for more in [String::new(), format!(r#","target_pane":{}"#, app.pane)] {
        let raised = raise(&more);
        assert_eq!(raised["handler"]["appId"], "notes", "{raised}");
        wait_for("the app's result", || {
            session.call("fdc3.raised", &format!(r#"{{"id":{}}}"#, raised["id"]))["result"]["context"]
                ["id"]["ticker"]
                == "MSFT"
        });
    }
    app.said("intent");
    // Nothing takes this one, here or on a desktop there is none of.
    app.does(&format!("raise ViewNews {msft}"));
    app.said("refused NoAppsFound");
    // A pane takes the next.
    let (mut told, events) = follow_events(&session, pane);
    session.call(
        "fdc3.intent.add",
        &format!(r#"{{"pane":{pane},"intent":"ViewChart"}}"#),
    );
    app.does(&format!("raise ViewChart {msft}"));
    app.said("taken table");
    let id = events_told(&events)
        .iter()
        .find(|event| event["kind"] == "intent")
        .map(|event| {
            assert_eq!(event["from"], app.pane);
            event["id"].clone()
        });
    let id = id.unwrap_or_else(|| panic!("told the intent: {:?}", events_told(&events)));
    session.call(
        "fdc3.result",
        &format!(r#"{{"pane":{pane},"id":{id},"result":{msft}}}"#),
    );
    app.said(r#"result {"context":"#);
    session.call(
        "pane.close",
        &format!(r#"{{"pane":{},"force":true}}"#, app.pane),
    );
    wait_for("its intent gone with it", || {
        let left = session.call("fdc3.intents", r#"{"intent":"ViewNote"}"#);
        left["handlers"] == serde_json::json!([])
    });
    let _ = told.kill();
    let _ = told.wait();
}

/// An app opened with a context is given it once it listens, whatever
/// name it joins by: its pane, there before it, does not take it.
#[test]
#[cfg(target_os = "linux")]
fn contract_fdc3_an_app_opened_with_a_context_is_given_it() {
    let session = Session::start("fdc3-app-open");
    let base = session.dir.join("opened");
    std::fs::write(&base, "").unwrap();
    std::fs::write(
        session.dir.join("config/imux/config"),
        format!(
            "intent ViewMemo {{\n    run \"env IMUX_E2E_APP={} {} --ignored --exact an_fdc3_app --nocapture\"\n}}\n",
            base.display(),
            std::env::current_exe().unwrap().display()
        ),
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "fdc3-app-open"]);
    assert!(done.status.success(), "{done:?}");
    let app = App::open(&session, "app");
    app.does(r#"open ViewMemo {"type":"fdc3.instrument","id":{"ticker":"MSFT"}}"#);
    app.said("opened ViewMemo");
    let pane = app.pane;
    let opened = App { pane, base };
    opened.said("ready");
    opened.said("MSFT");
    assert!(!app.log().contains("context"), "{}", app.log());
}

/// An app only the desktop has is opened by the desktop's agent, its
/// context with it. One the session has too is the session's.
#[test]
#[cfg(target_os = "linux")]
fn contract_fdc3_an_app_in_a_pane_opens_the_desktops_apps_too() {
    let session = Session::start("fdc3-app-opens");
    let apps = i3tui_fdc3::Directory::from_toml(
        r#"
        [[app]]
        name = "radio"
        start = { command = "radio" }

        [[app]]
        name = "ViewMemo"
        start = { command = "memo" }
        "#,
    )
    .unwrap();
    let desktop = Desktop::serve_apps(&session.dir.join("fdc3.sock"), apps);
    std::fs::write(
        session.dir.join("config/imux/config"),
        "intent ViewMemo {\n    run \"sleep 60\"\n}\n",
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "fdc3-app-opens"]);
    assert!(done.status.success(), "{done:?}");
    let app = App::open(&session, "app");
    let msft = r#"{"type":"fdc3.instrument","id":{"ticker":"MSFT"}}"#;
    app.does(&format!("open radio {msft}"));
    app.said("opened radio");
    let mut radio = desktop.client("radio");
    radio.set_wait(Some(Duration::from_secs(10)));
    radio.add_context_listener(None, None).unwrap();
    let told = radio.next_message().unwrap().unwrap();
    let i3tui_fdc3::protocol::Body::BroadcastEvent(event) = &told.body else {
        panic!("{told:?}");
    };
    assert_eq!(event.context.id("ticker").as_deref(), Some("MSFT"));
    app.does(&format!("open ViewMemo {msft}"));
    app.said("opened ViewMemo");
    // Had by neither, then with no desktop to ask.
    app.does(&format!("open nobody {msft}"));
    app.said("not opened nobody");
    let asked = desktop.said_by(desktop.imux().unwrap());
    let opens = asked.iter().filter(|line| line.contains("openRequest"));
    let opens: Vec<_> = opens.map(|line| line.contains("ViewMemo")).collect();
    assert_eq!(opens, [false, false], "radio and nobody only");
    desktop.stop();
    app.does(&format!("open radio {msft}"));
    app.said("not opened radio");
    assert_eq!(app.log().matches("AppNotFound").count(), 2, "{}", app.log());
}

/// An app's raise that names an app of the desktop's goes to that one,
/// never to a pane its instance number happens to be; and one refused as
/// it came is answered.
#[test]
#[cfg(target_os = "linux")]
fn contract_fdc3_an_app_in_a_pane_raises_to_the_desktops_app_it_names() {
    let (session, desktop, chart, mut events, said) = desk_session("fdc3-app-to");
    let app = App::open(&session, "app");
    let mut news = desktop.client("news");
    news.add_intent_listener("ViewChart", &[]).unwrap();
    let its = desktop
        .agent
        .lock()
        .unwrap()
        .instances()
        .find(|(_, app)| *app == "news")
        .map(|(id, _)| id)
        .unwrap();
    let context = r#"{"type":"fdc3.instrument","id":{"ticker":"IBM"}}"#;
    // No instance of news has the chart pane's number (unless it does).
    if its != chart {
        app.does(&format!("raiseto news {chart} ViewChart {context}"));
        app.said(&format!("refused {chart} "));
    }
    app.does(&format!("raiseto news {its} ViewChart {context}"));
    loop {
        let message = news.next_message().unwrap().unwrap();
        if matches!(message.body, i3tui_fdc3::protocol::Body::IntentEvent(_)) {
            break;
        }
    }
    app.said(&format!("sent {its}"));
    // By its name alone, from anywhere in the session.
    let raised = session.call(
        "fdc3.raise",
        &format!(r#"{{"target_app":"news","intent":"ViewChart","context":{context}}}"#),
    );
    assert_eq!(raised["desktop"], true, "{raised}");
    assert_eq!(intents_told(&said), Vec::<serde_json::Value>::new());
    app.does(&format!("rude {context}"));
    app.said(r#""type":"raiseIntentResponse""#);
    let _ = events.kill();
    let _ = events.wait();
}

/// An app that asks who takes an intent hears of the session's apps and
/// the desktop's, and never of the session as an app of the desktop's.
#[test]
#[cfg(target_os = "linux")]
fn contract_fdc3_an_app_in_a_pane_finds_the_desktops_handlers_too() {
    let (session, desktop, _, mut events, _) = desk_session("fdc3-app-find");
    let app = App::open(&session, "app");
    let mut news = desktop.client("news");
    news.add_intent_listener("ViewNote", &[]).unwrap();
    news.add_intent_listener("ShowNews", &[]).unwrap();
    wait_for("the app's intent told the desktop", || {
        let mut at = desktop.handlers("ViewNote");
        at.sort_unstable();
        at == ["imux", "news"]
    });
    app.does("find ViewNote");
    app.said("found ViewNote news,notes");
    // Taken by the desktop's alone, and by none.
    app.does("find ShowNews");
    app.said("found ShowNews news");
    app.does("find Nobody");
    app.said("found Nobody");
    assert!(app.log().contains("NoAppsFound"), "{}", app.log());
    // The desktop's agent gone: the session's alone.
    desktop.stop();
    app.does("find ViewNote");
    wait_for("the session's own", || {
        app.log().lines().any(|line| line == "found ViewNote notes")
    });
    let _ = events.kill();
    let _ = events.wait();
}

/// With the desktop's agent running too, an app in a pane joins the
/// session alone, and what crosses is told once.
#[test]
#[cfg(target_os = "linux")]
fn contract_fdc3_an_app_in_a_pane_reaches_the_desktop_through_the_session() {
    let (session, desktop, _, mut events, _) = desk_session("fdc3-app-desk");
    let app = App::open(&session, "app");
    let red = "fdc3.channel.1";
    let mut news = desktop.client("news");
    news.add_context_listener(Some(red), None).unwrap();
    news.add_intent_listener("ShowNews", &[]).unwrap();
    wait_for("the app's intent told the desktop", || {
        desktop.handlers("ViewNote") == ["imux"]
    });
    app.does(&format!("join {red}"));
    app.said("channel Some");
    // A context each way, then a raise each way.
    news.broadcast(red, &instrument("IBM")).unwrap();
    app.said("IBM");
    app.does(&format!(
        r#"broadcast {red} {{"type":"fdc3.instrument","id":{{"ticker":"MSFT"}}}}"#
    ));
    app.does(r#"raise ShowNews {"type":"fdc3.instrument","id":{"ticker":"AAPL"}}"#);
    let mut contexts = Vec::new();
    let (event, id) = loop {
        let message = news.next_message().unwrap().unwrap();
        match message.body {
            i3tui_fdc3::protocol::Body::BroadcastEvent(event) => contexts.push(event.context),
            i3tui_fdc3::protocol::Body::IntentEvent(event) => {
                break (event, message.meta.event_uuid.unwrap_or_default());
            }
            _ => {}
        }
    };
    assert_eq!(contexts, [instrument("MSFT")]);
    let result = i3tui_fdc3::protocol::IntentResultInfo {
        context: Some(event.context.clone()),
        channel: None,
    };
    news.result(&event, &id, result).unwrap();
    app.said("taken news");
    app.said(r#"result {"context":"#);
    let raised = news.raise("ViewNote", &instrument("TSLA"), None).unwrap();
    let i3tui_fdc3::RaiseAnswer::Resolved { request, .. } = raised else {
        panic!("{raised:?}");
    };
    let result = news.raise_result(&request).unwrap();
    assert_eq!(result.context, Some(instrument("TSLA")));
    let heard = app.log();
    assert_eq!(heard.matches("IBM").count(), 1, "{heard}");
    let joined: Vec<_> = desktop
        .agent
        .lock()
        .unwrap()
        .instances()
        .map(|(_, app)| app.to_owned())
        .collect();
    assert!(!joined.contains(&"notes".to_owned()), "{joined:?}");
    let _ = events.kill();
    let _ = events.wait();
}

/// The pane named `name`: its number.
fn named(session: &Session, name: &str) -> u64 {
    let panes = session.call("pane.list", "{}");
    panes
        .as_array()
        .unwrap()
        .iter()
        .find(|pane| pane["name"] == name || pane["title"] == name)
        .and_then(|pane| pane["pane"].as_u64())
        .unwrap_or_else(|| panic!("no pane {name}: {panes}"))
}

/// What pane `pane` shows.
fn screen(session: &Session, pane: u64) -> String {
    session.call("pane.read", &format!(r#"{{"pane": {pane}}}"#))["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn a_command_brought_back_with_its_session_asks_before_it_runs_again() {
    let session = Session::start("askback");
    let ran = session.dir.join("ran");
    let count = || {
        std::fs::read_to_string(&ran)
            .unwrap_or_default()
            .lines()
            .count()
    };
    let deploy = serde_json::json!({
        "command": ["sh", "-c", format!("echo ran >> '{}'", ran.display())],
        "hold": true, "name": "deploy",
    });
    session.call("pane.open", &deploy.to_string());
    session.call("pane.open", r#"{"command": ["dash"], "name": "plain"}"#);
    wait_for("it ran once", || count() == 1);
    let again = || {
        let out = session.imux(&["kill", "--keep", "-t", "askback"]);
        assert!(out.status.success(), "{out:?}");
        let out = session.imux(&["new", "-s", "askback", "-d"]);
        assert!(out.status.success(), "{out:?}");
        let pane = named(&session, "deploy");
        wait_for("it asks", || {
            screen(&session, pane).contains("Enter runs it again")
        });
        pane
    };
    // Left unanswered, it asks again the next time.
    again();
    let pane = again();
    assert!(screen(&session, pane).contains("echo ran"), "what it runs");
    assert_eq!(count(), 1, "not by itself");
    // A shell is a shell again, nothing asked.
    let shell = named(&session, "plain");
    session.call(
        "pane.type",
        &format!(r#"{{"pane": {shell}, "text": "echo sh''ell\n"}}"#),
    );
    wait_for("the shell is one", || {
        screen(&session, shell).contains("shell")
    });
    assert!(!screen(&session, shell).contains("runs it again"));
    session.call(
        "pane.keys",
        &format!(r#"{{"pane": {pane}, "keys": ["Enter"]}}"#),
    );
    wait_for("told to, it runs", || count() == 2);
    // Closed unanswered and undone, it asks still.
    let pane = again();
    closed_by_hand(&session, pane);
    session.call("command.run", r#"{"line": "undo"}"#);
    let pane = named(&session, "deploy");
    wait_for("undone, it asks", || {
        screen(&session, pane).contains("Enter runs it again")
    });
    assert_eq!(count(), 2);
}

#[test]
fn a_program_in_a_pane_acts_on_its_own_pane_unless_told_another() {
    let session = Session::start("ownpane");
    let (go, own, other) = (
        session.dir.join("go"),
        session.dir.join("own"),
        session.dir.join("other"),
    );
    let line = format!(
        "echo I am the script; while [ ! -e '{}' ]; do sleep 0.1; done; \
         '{imux}' capture > '{}'; '{imux}' capture -p 1 > '{}'; sleep 60",
        go.display(),
        own.display(),
        other.display(),
        imux = env!("CARGO_BIN_EXE_imux"),
    );
    let open = serde_json::json!({ "command": ["sh", "-c", line], "name": "script" });
    session.call("pane.open", &open.to_string());
    // The person looks elsewhere.
    session.call("pane.focus", r#"{"pane": 1}"#);
    std::fs::write(&go, "").unwrap();
    let read = |path: &Path| std::fs::read_to_string(path).unwrap_or_default();
    wait_for("both captured", || !read(&own).is_empty() && other.exists());
    assert!(read(&own).contains("I am the script"), "{}", read(&own));
    assert!(!read(&other).contains("I am the script"));
    // From outside, the focused one still.
    let out = session.imux(&["capture", "-t", "ownpane"]);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("I am the script"));
}

#[test]
fn a_popup_runs_its_command_in_the_focused_panes_folder() {
    let session = Session::start("popdir");
    let folder = session.dir.join("project");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = std::fs::canonicalize(folder).unwrap();
    let open = serde_json::json!({ "command": ["sleep", "60"], "cwd": folder });
    session.call("pane.open", &open.to_string());
    let said = folder.join("said");
    session.call("command.run", r#"{"line": "popup pwd > said"}"#);
    wait_for("the popup ran there", || {
        std::fs::read_to_string(&said).is_ok_and(|text| text.trim() == folder.display().to_string())
    });
}

#[test]
fn a_pane_asked_for_beside_one_gone_is_refused() {
    let session = Session::start("besidegone");
    let out = session.imux(&["call", "-t", "besidegone", "pane.open", r#"{"beside": 99}"#]);
    assert!(!out.status.success(), "{out:?}");
    let why = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(why.contains("beside: no pane 99"), "{why}");
    assert_eq!(session.call("pane.list", "{}").as_array().unwrap().len(), 1);
}

#[test]
fn an_undo_with_nothing_to_undo_fails_the_line_that_ran_it() {
    let session = Session::start("noundo");
    let out = session.imux(&["run", "-t", "noundo", "undo"]);
    assert!(!out.status.success(), "{out:?}");
    let why = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(why.contains("Nothing to undo"), "{why}");
}

/// What was said in the chat to one person is not read by a viewer through
/// the notices it came as.
#[test]
fn a_viewer_reads_no_chat_in_the_notices() {
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-peek", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let extensions = dir.join("config/imux/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    let (out, go) = (dir.join("peek.out"), dir.join("go"));
    let script = format!(
        "{{ until [ -e '{}' ]; do sleep 0.1; done; printf '%s\\n' '{{\"call\":{{\"id\":1,\"method\":\"notice.list\",\"params\":{{}}}}}}'; sleep 5; }} | '{}' service peek > '{}'",
        go.display(),
        env!("CARGO_BIN_EXE_imux"),
        out.display()
    );
    std::fs::write(
        extensions.join("peek.toml"),
        format!(
            "description = \"looks\"\nrole = \"viewer\"\ncommand = [\"sh\", \"-c\", {}]\n",
            serde_json::Value::from(script)
        ),
    )
    .unwrap();
    let session = Session {
        name: "peek".to_owned(),
        dir,
    };
    let started = session.imux(&["new", "-s", "peek", "-d"]);
    assert!(started.status.success(), "{started:?}");
    let me = session.call("chat.who", "{}");
    session.call("notice.send", r#"{"text":"the build is done"}"#);
    session.call(
        "chat.send",
        &serde_json::json!({ "text": "the code is 4471", "to": me["me"], "name": "bob" })
            .to_string(),
    );
    wait_for("the chat's notice", || {
        session
            .call("notice.list", "{}")
            .to_string()
            .contains("4471")
    });
    std::fs::write(&go, "").unwrap();
    wait_for("the viewer's answer", || read(&out).contains("\"reply\""));
    let said = read(&out);
    assert!(said.contains("the build is done"), "{said}");
    assert!(!said.contains("4471"), "{said}");
}

/// A session started while the keychain is locked saves nothing over the
/// layout kept, and says so; ended to be kept, the next has it back.
#[test]
fn a_layout_locked_away_as_a_session_starts_comes_back_after_kill_keep() {
    let session = Session::start("lockedup");
    let opened = session.imux(&["open", "-t", "lockedup", "--", "sleep", "300"]);
    assert!(opened.status.success(), "{opened:?}");
    let panes = |session: &Session| session.call("pane.list", "{}").as_array().map(Vec::len);
    wait_for("two panes", || panes(&session) == Some(2));
    let out = session.imux(&["kill", "--keep", "-t", "lockedup"]);
    assert!(out.status.success(), "{out:?}");
    let locked = session.dir.join("state/keychain/LOCKED");
    std::fs::write(&locked, "").unwrap();
    let out = session.imux(&["new", "-s", "lockedup", "-d"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(panes(&session), Some(1), "begun anew");
    let told = session.call("notice.list", "{}").to_string();
    assert!(told.contains("could not be read"), "{told}");
    std::fs::remove_file(&locked).unwrap();
    let out = session.imux(&["kill", "--keep", "-t", "lockedup"]);
    assert!(out.status.success(), "{out:?}");
    let out = session.imux(&["new", "-s", "lockedup", "-d"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(panes(&session), Some(2), "back");
}

/// What a script's timer says is drawn as it is said, with nothing else
/// come in to have the screen drawn.
#[test]
fn what_a_timer_says_in_a_quiet_session_is_drawn_at_once() {
    use std::io::{Read as _, Write as _};
    let session = with_plugin(
        "teatime",
        "pub fn main() { imux::after(4000, || imux::notify(\"TEATIME\")); }",
    );
    let begun = Instant::now();
    let socket = session.dir.join("run/teatime.sock");
    let mut client = std::os::unix::net::UnixStream::connect(socket).unwrap();
    let attach = br#"{"Attach":{"cols":100,"rows":30}}"#;
    let mut frame = vec![1];
    frame.extend_from_slice(&u32::try_from(attach.len()).unwrap().to_be_bytes());
    frame.extend_from_slice(attach);
    client.write_all(&frame).unwrap();
    client
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let (mut drawn, mut buffer) = (Vec::new(), [0; 8192]);
    while begun.elapsed() < Duration::from_secs(8) {
        if let Ok(read) = client.read(&mut buffer) {
            drawn.extend_from_slice(&buffer[..read]);
        }
        if String::from_utf8_lossy(&drawn).contains("TEATIME") {
            return;
        }
    }
    panic!("not drawn in {:?}", begun.elapsed());
}

/// A session whose panes are iterms, its shell `shell`.
fn with_iterm(name: &str, shell: impl AsRef<std::ffi::OsStr>) -> Session {
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::write(dir.join("config/imux/config"), "default_pane iterm\n").unwrap();
    let name = name.to_owned();
    let session = Session { name, dir };
    let out = session
        .command(&["new", "-s", &session.name, "-d"])
        .env("SHELL", shell)
        .env("PS1", "dash$ ")
        .output()
        .unwrap();
    assert!(out.status.success(), "the session starts: {out:?}");
    session
}

#[test]
fn an_iterm_hides_a_password_typed_and_keeps_its_box_as_a_command_starts() {
    let session = with_iterm("secret", bash());
    let mut client = Attached::to(&session, 30, 100);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    // A password read is not drawn as it is typed.
    client.type_in("read -s -p 'secret? ' s; echo len-${#s}\r");
    client.shows("the box hiding what is typed", |shown| {
        shown.contains("the program is not echoing")
    });
    client.type_in("hunter2");
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(!client.shown().contains("hunter2"), "{}", client.shown());
    client.type_in("\r");
    client.shows("the secret read", |shown| shown.contains("len-7"));
    // Nor what was typed of one given up.
    client.type_in("read -s -p 'again? ' s\r");
    client.shows("the box hiding again", |shown| {
        shown.contains("the program is not echoing")
    });
    client.type_in("hunter3\x03");
    client.shows("the box back, empty", |shown| {
        !shown.contains("not echoing") && shown.lines().any(|line| line.trim_end() == "❯")
    });
    assert!(!client.shown().contains("hunter3"), "{}", client.shown());
    // The box stays as a command starts.
    client.type_in("sleep 1\r");
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(client.shown().contains("──"), "{}", client.shown());
    }
    client.shows("the sleep over", |shown| shown.contains("✓ 1."));
    // What was in the box before is no part of a password, and is back
    // after it.
    client.type_in("sleep 1; read -s -p 'last? ' s; echo is-$s\r");
    std::thread::sleep(std::time::Duration::from_millis(300));
    client.type_in("draft");
    client.shows("the box hiding what is typed", |shown| {
        shown.contains("the program is not echoing")
    });
    client.type_in("abc\r");
    client.shows("the password alone, the draft back", |shown| {
        shown.contains("is-abc") && shown.contains("❯ draft")
    });
    // Pasted as soon as it is asked for, before the box says hidden.
    client.type_in("\x03");
    client.type_in("read -s -p 'paste? ' s; echo was-$s\r");
    client.shows("the prompt", |shown| shown.contains("paste? "));
    client.type_in("\x1b[200~def\x1b[201~\r");
    client.shows("the paste read", |shown| shown.contains("was-def"));
    assert!(!client.shown().contains("❯ def"), "{}", client.shown());
}

#[test]
fn an_iterm_on_a_shell_without_marks_hides_a_password_and_lets_a_program_have_the_pane() {
    let session = with_iterm("secretdash", "/bin/dash");
    let mut client = Attached::to(&session, 20, 80);
    client.shows("blocks off", |shown| shown.contains("no command marks"));
    // A password read (no echo): not drawn as it is typed, nor back with Up.
    client.type_in("stty -echo; printf 'pw? '; read y; stty echo; echo len-${#y}\r");
    client.shows("the box hiding what is typed", |shown| {
        shown.contains("the program is not echoing")
    });
    client.type_in("hunter2(");
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(!client.shown().contains("hunter2"), "{}", client.shown());
    client.type_in("\r");
    client.shows("the line it read", |shown| shown.contains("len-8"));
    client.type_in("\x1b[A");
    client.shows("the command back, not the password", |shown| {
        shown.contains("❯ stty -echo") && !shown.contains("hunter2")
    });
    client.type_in("\x03");
    // A program reading key by key has the pane, as under a shell with
    // marks: a password it reads so is its own to draw.
    client.type_in("sh -c 'stty raw -echo; echo RAW; head -c 7 >/dev/null; stty sane'\r");
    client.shows("the program's pane, no box", |shown| {
        shown.contains("RAW") && !shown.contains("no command marks")
    });
    client.type_in("hunter4");
    client.shows("the box back", |shown| shown.contains("no command marks"));
    assert!(!client.shown().contains("hunter4"), "{}", client.shown());
}

#[test]
#[cfg(target_os = "linux")]
fn a_view_only_followed_keeps_one_size() {
    let name = "followed";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::write(
        dir.join("config/imux/config"),
        "bindsym $mod+z host view follow first\n",
    )
    .unwrap();
    let name = name.to_owned();
    let session = Session { name, dir };
    // It draws again at each new size, as an editor does.
    let sizes = session.dir.join("sizes");
    let program = format!(
        "trap 'stty size | tee -a {}' WINCH; while :; do sleep 0.05; done",
        sizes.display()
    );
    let out = session
        .command(&["new", "-s", "followed", "-d", "--", "sh", "-c", &program])
        .env("USER", "first")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let mut followers = [(24, 80, "ann"), (40, 120, "bob")]
        .map(|(rows, cols, view)| Attached::seeing(&session, rows, cols, Some(view)));
    for follower in &mut followers {
        follower.shows("its own view", |shown| !shown.trim().is_empty());
        follower.type_in("\x1bz");
    }
    let views =
        || String::from_utf8_lossy(&session.imux(&["views", "-t", "followed"]).stdout).into_owned();
    wait_for("the program sized", || !read(&sizes).is_empty());
    std::thread::sleep(Duration::from_millis(800));
    let before = read(&sizes).lines().count();
    std::thread::sleep(Duration::from_millis(1500));
    let after = read(&sizes);
    assert_eq!(after.lines().count(), before, "{}\n{after}", views());
    assert!(
        after
            .lines()
            .last()
            .is_some_and(|size| !size.starts_with('3')),
        "the smaller's: {after}"
    );
}

/// A program that lets go of its terminal and runs on is not ended for
/// it: its pane stays, and shows what it writes there when it comes back.
#[test]
fn a_program_that_leaves_its_terminal_runs_to_its_end() {
    let session = Session::start("leaves");
    let done = session.dir.join("done");
    let go = session.dir.join("go");
    let line = format!(
        "sleep 1; echo back again > $0; until [ -e {} ]; do sleep 0.1; done; echo ran > {}",
        go.display(),
        done.display()
    );
    let line = format!("t=$(tty); exec setsid -w sh -c '{line}' $t >/dev/null 2>&1 </dev/null");
    let params = serde_json::json!({ "command": ["sh", "-c", line] });
    let pane = session.call("pane.open", &params.to_string())["pane"].clone();
    std::thread::sleep(Duration::from_millis(5800));
    let panes = session.call("pane.list", "{}");
    assert!(
        panes
            .as_array()
            .unwrap()
            .iter()
            .any(|is| is["pane"] == pane),
        "its pane is there: {panes}"
    );
    let read = serde_json::json!({ "pane": pane }).to_string();
    wait_for("what it wrote when it came back", || {
        let read = session.call("pane.read", &read);
        read["text"].as_str().unwrap().contains("back again")
    });
    std::fs::write(&go, "").unwrap();
    let since = Instant::now();
    while !done.exists() {
        assert!(since.elapsed() < Duration::from_secs(15), "it runs on");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[cfg(unix)]
fn input_a_pane_did_not_take_is_never_said_to_be_sent() {
    let session = Session::start("untaken");
    let send = |pane: u64, text: Vec<u8>| {
        let mut child = session
            .command(&[
                "stream",
                "-t",
                "untaken",
                "-p",
                &pane.to_string(),
                "--send",
                "input",
            ])
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut stdin, &text);
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        out
    };
    let open = |command: &str| {
        let params = serde_json::json!({ "command": ["sh", "-c", command] }).to_string();
        session.call("pane.open", &params)["pane"].as_u64().unwrap()
    };
    let reads = open("stty -echo; cat >/dev/null");
    let out = send(reads, b"all of it\n".to_vec());
    assert!(out.status.success(), "{out:?}");
    // It goes before it reads any: of more than its queue holds, and of
    // what waits in it.
    for lines in [1_500_000, 30_000] {
        let goes = open("stty -echo; sleep 2");
        let out = send(goes, b"a line\n".repeat(lines));
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && why.contains("did not take all"),
            "{lines}: {out:?}"
        );
    }
}

/// The shell's Tab from an iterm's box: a word completed in part goes on
/// where it stopped. Its output, read back, stays as a command writes.
#[test]
fn an_iterm_goes_on_from_a_part_completed_and_keeps_its_place_read_back() {
    let session = with_iterm("iterm-part", bash());
    let mut client = Attached::to(&session, 30, 100);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    // Words only the shell's own completion knows.
    client.type_in("complete -W 'alpha-one alpha-two' tool; echo there-$((6*7))\r");
    client.shows("it taught", |shown| shown.contains("\nthere-42"));
    client.type_in("tool al\t");
    client.shows("the part", |shown| shown.contains("❯ tool alpha-"));
    client.type_in("o\t");
    client.shows("the word whole", |shown| shown.contains("❯ tool alpha-one"));
    client.type_in("x");
    client.shows("a space after it", |shown| {
        shown.contains("❯ tool alpha-one x")
    });
    client.type_in("\x15for i in $(seq 1 400); do echo line-$i; sleep 0.03; done\r");
    client.shows("it writing", |shown| shown.contains("line-60"));
    client.type_in("\x1b[5~");
    std::thread::sleep(Duration::from_millis(400));
    let lines = |shown: &str| -> Vec<String> {
        let lines = shown.lines().map(str::trim_end);
        lines
            .filter(|line| line.starts_with("line-"))
            .map(str::to_owned)
            .collect()
    };
    let was = lines(&client.shown());
    assert_ne!(was, Vec::<String>::new());
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(lines(&client.shown()), was);
}

/// A held pane whose program ended is at nothing more.
#[test]
fn a_held_pane_that_ended_shows_no_progress() {
    let session = Session::start("held-progress");
    let open = serde_json::json!({
        "command": ["sh", "-c", "printf '\\033]9;4;1;42\\007'; echo going; sleep 2"],
        "hold": true,
    });
    let client = Attached::to(&session, 30, 100);
    client.shows("the session", |shown| shown.contains("Input"));
    session.call("pane.open", &open.to_string());
    client.shows("it going", |shown| shown.contains("42%"));
    client.shows("it ended", |shown| {
        shown.contains("going") && !shown.contains("42%")
    });
}

/// A client let go says the session's name as it is now.
#[test]
fn a_client_detached_after_a_rename_says_the_new_name() {
    let session = Session::start("said-before");
    let client = Attached::to(&session, 30, 100);
    client.shows("the session", |shown| shown.contains("Input"));
    let run = |args: &[&str]| session.imux(args);
    let named = run(&["rename", "-t", "said-before", "said-after"]);
    assert!(named.status.success(), "{named:?}");
    let gone = run(&["cmd", "-t", "said-after", "host detach"]);
    assert!(gone.status.success(), "{gone:?}");
    client.shows("the new name", |shown| {
        shown.contains("(session said-after)")
    });
    let _ = run(&["kill", "-t", "said-after"]);
}

/// A program drawing its lines over again, its cursor up and down: the
/// output read back above it stays, neither moved on each round.
#[test]
fn an_iterm_read_back_stays_as_a_program_redraws_its_lines() {
    let session = with_iterm("iterm-redraw", bash());
    let mut client = Attached::to(&session, 30, 100);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    client.type_in("seq -f 'old-%g' 1 200; echo; while :; do printf 'a\\nb\\nc\\nd\\n'; sleep 0.05; printf '\\033[4A'; sleep 0.05; done\r");
    client.shows("it drawing", |shown| shown.contains("old-200"));
    for _ in 0..2 {
        client.type_in("\x1b[5~");
    }
    std::thread::sleep(Duration::from_millis(500));
    let top = |shown: &str| {
        let row = shown.lines().find(|line| line.starts_with("old-"));
        let n = row.and_then(|row| row.trim_end().strip_prefix("old-")?.parse::<i32>().ok());
        n.unwrap()
    };
    let was = top(&client.shown());
    std::thread::sleep(Duration::from_secs(2));
    let is = top(&client.shown());
    assert_eq!(is, was, "{}", client.shown());
}

/// `attach --view` is of the session named: the next one switched to is
/// shown as it is.
#[test]
fn a_view_asked_for_is_not_made_in_the_next_session() {
    let session = Session::start("view-first");
    let made = session.imux(&["new", "-s", "view-next", "-d"]);
    assert!(made.status.success(), "{made:?}");
    let client = Attached::seeing(&session, 30, 100, Some("alice"));
    client.shows("the session", |shown| shown.contains("Input"));
    let gone = session.imux(&["cmd", "-t", "view-first", "host switch view-next"]);
    assert!(gone.status.success(), "{gone:?}");
    let views = || {
        let out = session.imux(&["views", "-t", "view-next"]);
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    wait_for("it switched", || views().contains("1 attached"));
    assert!(!views().contains("alice"), "{}", views());
    // Back again, the view asked for is the one shown.
    let back = session.imux(&["cmd", "-t", "view-next", "host switch view-first"]);
    assert!(back.status.success(), "{back:?}");
    wait_for("it back in its view", || {
        let out = session.imux(&["views", "-t", "view-first"]);
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.lines()
            .any(|line| line.contains("alice") && line.contains("1 attached"))
    });
    let _ = session.imux(&["kill", "-t", "view-next"]);
}

/// The terminal's paste goes where typing does in the channels pane (a
/// form's field) and in a nushell pane (its box, run by Enter).
#[test]
fn a_paste_goes_into_a_forms_field_and_a_nushell_panes_box() {
    let session = Session::start("paste-kinds");
    let view = session.call("pane.open", r#"{"kind":"channels"}"#)["pane"]
        .as_u64()
        .unwrap();
    wait_for("the channels shown", || {
        read_pane(&session, view).contains("Red")
    });
    let mut client = Attached::to(&session, 30, 200);
    client.shows("the session", |shown| shown.contains("Input"));
    session.call("pane.focus", &format!(r#"{{"pane":{view}}}"#));
    press(&session, view, "a e");
    client.type_in("\x1b[200~ desk\x1b[201~");
    client.shows("the field", |shown| shown.contains("Red desk"));
    press(&session, view, "ctrl+s");
    wait_for("the channel renamed", || {
        session.call("fdc3.channels", "{}")["channels"][0]["name"] == "Red desk"
    });
    if Command::new("nu").arg("--version").output().is_err() {
        println!("nushell is not installed: the rest is not checked");
        return;
    }
    let opened = session.call("pane.open", r#"{"kind":"nu","cwd":"/"}"#);
    let nu = opened["pane"].as_u64().unwrap();
    session.call("pane.focus", &format!(r#"{{"pane":{nu}}}"#));
    client.type_in("\x1b[200~20 +\x1b[201~ 22\r");
    wait_for("the line run", || {
        read_pane(&session, nu).contains("❯ 20 + 22\n42\n")
    });
}

/// A script's pane is drawn by the scripts run again with no key pressed,
/// and as often as its `every` says in a session where nothing else moves.
#[test]
fn a_scripts_pane_is_drawn_again_by_a_reload_and_as_often_as_it_asks() {
    let session = Session::start("redrawn");
    let init = session.dir.join("config/imux/init.rn");
    let reload = |text: &str| {
        std::fs::write(&init, text).unwrap();
        let done = session.imux(&["reload", "-t", "redrawn"]);
        assert!(done.status.success(), "{done:?}");
    };
    reload(r#"pub fn main() { imux::pane(#{ name: "p", render: |w, h| "the first" }); }"#);
    let client = Attached::to(&session, 20, 160);
    client.shows("the session", |shown| shown.contains("Input"));
    session.call("pane.open", r#"{"kind":"p"}"#);
    client.shows("the pane", |shown| shown.contains("the first"));
    reload(
        r#"pub fn main() {
            let state = #{ n: 0 };
            imux::pane(#{ name: "p", every: 50, render: |w, h| {
                state.n += 1;
                `drawn ${state.n}.`
            } });
        }"#,
    );
    let drawn = || {
        let shown = client.shown();
        let at = shown.rsplit_once("drawn ")?.1.split_once('.')?.0;
        at.parse::<u32>().ok()
    };
    wait_for("the second's", || drawn().is_some());
    let was = drawn().unwrap_or_default();
    std::thread::sleep(Duration::from_secs(3));
    let is = drawn().unwrap_or_default();
    assert!(is >= was + 24, "60 asked for, 12 before: {}", is - was);
}

/// The bar's clock is the config's `timezone`'s, at once when it is set.
#[test]
fn the_bars_clock_is_the_timezones() {
    let session = Session::start("zoned");
    let client = Attached::to(&session, 20, 100);
    client.shows("the session", |shown| shown.contains("Input"));
    // Two zones a whole number of hours apart, neither likely the
    // machine's: the clock moves by the hours between them.
    let hour = || {
        let shown = client.shown();
        let top = shown.lines().next()?.trim_end().to_owned();
        let clock = top
            .rsplit_once(' ')
            .map_or(top.as_str(), |(_, clock)| clock);
        clock.split_once(':')?.0.parse::<u32>().ok()
    };
    let utc = || {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        u32::try_from(since.unwrap().as_secs() / 3600 % 24).unwrap()
    };
    for ahead in [5, 13] {
        let line = format!("set timezone +{ahead:02}:00");
        let out = session.imux(&["run", "-t", "zoned", &line]);
        assert!(out.status.success(), "{out:?}");
        let wanted = |hour: u32| hour == (utc() + ahead) % 24;
        let since = Instant::now();
        while !hour().is_some_and(wanted) {
            assert!(
                since.elapsed() < Duration::from_secs(5),
                "{ahead}: {}",
                client.shown()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// The wheel over a nushell pane reads its blocks back, focused or not.
#[test]
fn the_wheel_scrolls_a_nushell_pane_that_is_not_focused() {
    if Command::new("nu").arg("--version").output().is_err() {
        println!("nushell is not installed: nothing to check");
        return;
    }
    let session = Session::start("nuwheel");
    let mut client = Attached::to(&session, 30, 200);
    client.shows("the session", |shown| shown.contains("Input"));
    let opened = session.call("pane.open", r#"{"kind":"nu","cwd":"/"}"#);
    let nu = opened["pane"].as_u64().unwrap();
    session.call(
        "pane.run",
        &format!(
            r#"{{"pane":{nu},"line":"run 1..80 | each {{ $\"row-($in)\" }} | str join (char nl)"}}"#
        ),
    );
    client.shows("its last rows", |shown| shown.contains("row-80"));
    session.call("pane.focus", r#"{"pane":1}"#);
    for _ in 0..20 {
        client.type_in("\x1b[<64;150;10M");
    }
    client.shows("rows further back", |shown| {
        shown.contains("row-20") && !shown.contains("row-80")
    });
}

/// A feed pane without the focus is told of the wheel, and of the click
/// that gives it the focus.
#[test]
fn a_feed_pane_not_focused_hears_the_wheel_and_the_first_click() {
    let session = Session::start("feedmouse");
    let mut client = Attached::to(&session, 30, 100);
    client.shows("the session", |shown| shown.contains("Input"));
    let feed = session.call("pane.open", r#"{"kind":"feed","name":"board"}"#)["pane"]
        .as_u64()
        .unwrap();
    let (mut reader, events) = follow_events(&session, feed);
    session.call("pane.focus", r#"{"pane":1}"#);
    client.type_in("\x1b[<65;75;10M");
    let told = |kind: &str| {
        let kind = format!("\"kind\":\"{kind}\"");
        read(&events).matches(&kind).count()
    };
    wait_for("the wheel", || told("scroll-down") > 0);
    client.type_in("\x1b[<0;75;10M\x1b[<0;75;10m");
    wait_for("the click", || told("up") > 0);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((told("down"), told("up")), (1, 1), "{}", read(&events));
    let _ = reader.kill();
    let _ = reader.wait();
}

/// `pane.read` of a script's pane, text or widgets, and of the chat, whose
/// private messages it leaves out.
#[test]
fn a_scripts_pane_and_the_chat_are_read_as_text() {
    let session = Session::start("readable");
    std::fs::write(
        session.dir.join("config/imux/init.rn"),
        r#"pub fn main() {
            imux::pane(#{ name: "words", render: |w, h| "count ok" });
            imux::pane(#{ name: "parts", render: |w, h| #{ rows: [#{ text: "disk 漢字 full" }] } });
        }"#,
    )
    .unwrap();
    let done = session.imux(&["reload", "-t", "readable"]);
    assert!(done.status.success(), "{done:?}");
    let client = Attached::to(&session, 40, 240);
    client.shows("the session", |shown| shown.contains("Input"));
    let open = |kind: &str| {
        session.call("pane.open", &format!(r#"{{"kind":"{kind}"}}"#))["pane"]
            .as_u64()
            .unwrap()
    };
    let (words, parts) = (open("words"), open("parts"));
    client.shows("both drawn", |shown| {
        shown.contains("count ok") && shown.contains("disk ")
    });
    assert_eq!(read_pane(&session, words).trim(), "count ok");
    assert!(read_pane(&session, parts).contains("disk 漢字 full"));
    // A line of it picked in the finder: the pane gone to, left tiled.
    let went = session.imux(&["run", "-t", "readable", &format!("reveal {words} count ok")]);
    assert!(went.status.success(), "{went:?}");
    let panes = session.call("pane.list", "{}");
    let gone_to = panes
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pane"] == words);
    assert_eq!(gone_to.unwrap()["focused"], true, "{panes}");
    assert_ne!(gone_to.unwrap()["floating"], true, "{panes}");
    let chat = open("chat");
    session.call("chat.send", r#"{"text":"hello all"}"#);
    session.call("chat.send", r#"{"text":"the code is 4471","to":"bob"}"#);
    let said = read_pane(&session, chat);
    assert!(said.contains(": hello all"), "{said}");
    assert!(!said.contains("4471"), "{said}");
}

/// A drag over a line an iterm wrapped copies one line.
#[test]
fn a_drag_in_an_iterm_copies_a_wrapped_line_as_one() {
    let session = with_iterm("iterm-wrap", bash());
    let mut client = Attached::to(&session, 20, 60);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    client.type_in("echo start-$(seq -s- 1 40)-end\r");
    client.shows("the line", |shown| shown.contains("✓"));
    let shown = client.shown();
    let row = |what: &str| {
        let at = shown.lines().position(|line| line.starts_with(what));
        at.unwrap() + 1
    };
    let (from, to) = (row("start-1-2"), row("-end"));
    assert!(to > from, "{shown}");
    // All at once, as a slow line brings them: nothing drawn in between.
    client.type_in(&format!(
        "\x1b[<0;2;{from}M\x1b[<32;30;{to}M\x1b[<32;58;{to}M\x1b[<0;58;{to}m"
    ));
    let whole = (1..=40)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("-");
    wait_for("it copied", || client.copied().is_some());
    assert_eq!(client.copied(), Some(format!("start-{whole}-end")));
}

/// Written in a narrower pane, a line is copied as one all the same.
#[test]
#[cfg(target_os = "linux")]
fn a_drag_in_an_iterm_made_wider_leaves_no_blanks_in_a_line() {
    let session = with_iterm("iterm-wider", bash());
    let mut client = Attached::to(&session, 20, 100);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    let pane = focused_pane(&session);
    let beside = session.call("pane.open", r#"{"command":["sleep","60"]}"#)["pane"].clone();
    session.call("pane.focus", &format!(r#"{{"pane":{pane}}}"#));
    client.type_in("echo start-$(seq -s- 1 30)-end\r");
    client.shows("the line", |shown| shown.contains("-end"));
    session.call("pane.close", &format!(r#"{{"pane":{beside}}}"#));
    let whole = (1..=30)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("-");
    let row = |shown: &str, what: &str| {
        let at = shown.lines().position(|line| line.starts_with(what));
        at.map(|at| at + 1)
    };
    client.shows("the pane wider", |shown| {
        row(shown, "start-1-2").is_some() && !shown.contains("sleep")
    });
    std::thread::sleep(Duration::from_millis(300));
    let shown = client.shown();
    let from = row(&shown, "start-1-2").unwrap();
    let to = 1 + shown
        .lines()
        .position(|line| line.trim_end().ends_with("-end"))
        .unwrap();
    assert!(to > from, "{shown}");
    client.type_in(&format!(
        "\x1b[<0;2;{from}M\x1b[<32;30;{to}M\x1b[<32;98;{to}M\x1b[<0;98;{to}m"
    ));
    client.shows("it copied", |_| client.copied().is_some());
    assert_eq!(client.copied(), Some(format!("start-{whole}-end")));
}

/// Output with no newline at its end is shown to its end, now and after
/// later commands.
#[test]
#[cfg(target_os = "linux")]
fn an_iterm_shows_output_that_ends_without_a_newline() {
    let session = with_iterm("iterm-unended", bash());
    let mut client = Attached::to(&session, 24, 80);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    let line = |shown: &str, what: &str| shown.lines().any(|line| line.trim_end() == what);
    client.type_in("printf 'un%s' ended\r");
    client.shows("all of it", |shown| line(shown, "unended"));
    client.type_in("printf 'one\\n%s' two\r");
    client.shows("its last line", |shown| line(shown, "two"));
    client.type_in("echo next\r");
    client.shows("each still there", |shown| {
        ["unended", "one", "two", "next"]
            .iter()
            .all(|what| line(shown, what))
    });
}

/// Bash, resized, draws its prompt again over output that ended without a
/// newline: neither that prompt nor what is typed at it is that output.
#[test]
fn an_iterm_takes_no_prompt_drawn_again_for_output() {
    let session = with_iterm("iterm-redrawn", bash());
    let mut client = Attached::to(&session, 24, 100);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    client.type_in("printf 'the answer is %s' 42\r");
    client.shows("its output", |shown| shown.contains("the answer is 42"));
    // Narrower, then as wide again.
    for line in ["split h", "open"] {
        session.imux(&["run", "-t", &session.name, line]);
    }
    client.shows("narrower", |shown| !shown.contains("the answer is 42"));
    session.imux(&["run", "-t", &session.name, "kill"]);
    wait_for("alone again", || {
        session.call("pane.list", "{}").as_array().unwrap().len() == 1
    });
    client.type_in("true rm -rf secret\r");
    client.shows("the next one's header", |shown| {
        shown.contains("❯ true rm -rf secret")
    });
    let shown = client.shown();
    assert_eq!(shown.matches("true rm").count(), 1, "{shown}");
}

/// A log that takes no more (its disk full) loses the line, not the
/// session and all it runs.
#[cfg(target_os = "linux")]
#[test]
fn a_session_outlives_a_log_that_cannot_be_written() {
    let session = Session::start("log-full");
    std::fs::write(
        session.dir.join("config/imux/init.rn"),
        r#"pub fn main() { imux::define("e", |a| { let v = imux::after(-1, || ()); }); }"#,
    )
    .unwrap();
    let full = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let mut server = session
        .command(&["server", "-s", "full"])
        .stdin(Stdio::null())
        .stderr(full)
        .spawn()
        .unwrap();
    let up = || session.imux(&["call", "-t", "full", "pane.list", "{}"]);
    wait_for("the session up", || up().status.success());
    session.imux(&["run", "-t", "full", "e"]);
    std::thread::sleep(Duration::from_millis(500));
    let ended = server.try_wait().unwrap();
    session.imux(&["kill", "-t", "full"]);
    let _ = server.kill();
    let _ = server.wait();
    assert!(ended.is_none(), "{ended:?}");
}

/// What went wrong is printed with its control characters written out.
#[test]
fn an_error_printed_sends_no_escape_to_the_terminal() {
    let session = Session::start("err-escape");
    let out = session
        .command(&["call", "-t", "err-escape", "no\u{1b}]2;OWN\u{7}pe.x"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(said.contains("OWN") && !said.contains('\u{1b}'), "{said:?}");
}

/// A file sourced that sets the prompt's command anew drops the hook: the
/// next command puts it back, and those after are said each with its end.
#[test]
fn bash_is_still_heard_after_its_prompt_command_is_set_anew() {
    let session = Session::start("hook-reset");
    let pane = hooked_bash(&session);
    std::fs::write(
        session.dir.join("rc"),
        "__pc(){ PS1='new> '; }\nPROMPT_COMMAND=__pc\n",
    )
    .unwrap();
    let shell = || {
        let panes = session.call("pane.list", "{}");
        let one = panes.as_array().unwrap().iter().find(|p| p["pane"] == pane);
        one.unwrap()["status"]["shell"].clone()
    };
    let write = |text: String| {
        let params = serde_json::json!({ "pane": pane, "text": text });
        session.call("pane.type", &params.to_string());
    };
    let rc = session.dir.join("rc");
    write(format!("set -u; . '{}'\n", rc.display()));
    wait_for("the new prompt", || {
        read_pane(&session, pane).contains("new>")
    });
    write("echo one\n".to_owned());
    wait_for("the first after it ended", || shell()["running"] == false);
    let before = shell()["ended"].as_u64().unwrap();
    write("(exit 3)\n".to_owned());
    wait_for("the next ended, on its own", || {
        let now = shell();
        now["running"] == false && now["ended"] == before + 1 && now["last_exit"] == 3
    });
    write("declare -p PROMPT_COMMAND\n".to_owned());
    wait_for("a string again, the person's kept", || {
        read_pane(&session, pane).contains("PROMPT_COMMAND=\"_imux_hook; __pc\"")
    });
}

/// Lines pasted together are one command: all they said is in its block,
/// which ends, named by the whole.
#[test]
fn an_iterm_shows_what_several_lines_pasted_to_bash_said() {
    let session = with_iterm("iterm-lines", bash());
    let mut client = Attached::to(&session, 24, 100);
    wait_for("the shell hooked", || {
        session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
    });
    client.type_in("\x1b[200~seq 1 5\necho two\x1b[201~");
    client.type_in("\r");
    client.shows("all of it, ended", |shown| {
        ["1", "5", "two"]
            .iter()
            .all(|what| shown.lines().any(|line| line.trim_end() == *what))
            && shown
                .lines()
                .any(|line| line.contains("seq 1 5") && line.contains('✓'))
            && !shown.contains("running")
            && !shown.contains("(a command)")
    });
}

/// Output without a newline stays shown with the shell's own editor, and
/// in a shell without marks, once the next command is sent.
#[test]
fn output_without_a_newline_stays_in_any_iterm() {
    let line = |shown: &str, what: &str| shown.lines().any(|line| line.trim_end() == what);
    for (name, shell) in [
        ("unended-editor", bash()),
        ("unended-bare", "/bin/dash".into()),
    ] {
        let session = with_iterm(name, &shell);
        let mut client = Attached::to(&session, 24, 100);
        if name == "unended-editor" {
            wait_for("the shell hooked", || {
                session.call("pane.list", "{}")[0]["status"]["shell"]["hooked"] == true
            });
            session.imux(&["run", "-t", name, "pane iterm editor shell"]);
        } else {
            client.shows("blocks off", |shown| shown.contains("no command marks"));
        }
        client.type_in("printf 'un%s' ended\r");
        client.shows("it ended", |shown| shown.contains("unended"));
        std::thread::sleep(Duration::from_millis(300));
        client.type_in("printf 'one\\n%s' two\r");
        client.shows("the next", |shown| line(shown, "one"));
        std::thread::sleep(Duration::from_millis(300));
        client.type_in("echo next\r");
        client.shows("each still there", |shown| {
            ["unended", "one", "two", "next"]
                .iter()
                .all(|what| line(shown, what))
        });
        // The same twice over is the output of each.
        for _ in 0..2 {
            client.type_in("printf 'sa%s' me\r");
            std::thread::sleep(Duration::from_millis(500));
        }
        client.type_in("echo last\r");
        client.shows("both", |shown| {
            line(shown, "last")
                && shown
                    .lines()
                    .filter(|line| line.trim_end() == "same")
                    .count()
                    == 2
        });
    }
}

/// Who types in a view they follow may answer who else would follow it.
#[test]
fn a_follower_who_types_answers_a_follow_question() {
    let session = configured(
        "follow-answer",
        "bindsym $mod+z host view follow ann type\n",
    );
    let mut ann = Attached::seeing(&session, 24, 100, Some("ann"));
    ann.shows("the session", |shown| shown.contains("Input"));
    let mut cy = Attached::seeing(&session, 24, 100, Some("cy"));
    cy.shows("the session", |shown| shown.contains("Input"));
    let mut bob = Attached::seeing(&session, 24, 100, Some("bob"));
    bob.shows("the session", |shown| shown.contains("Input"));
    cy.type_in("\x1bz");
    ann.shows("cy asks", |shown| shown.contains("asks to follow"));
    ann.type_in("\x1b[A\r");
    let views = || {
        let said = session.imux(&["views", "-t", &session.name]);
        String::from_utf8_lossy(&said.stdout).into_owned()
    };
    wait_for("cy follows", || views().contains("followed by cy"));
    bob.type_in("\x1bz");
    cy.shows("bob asks", |shown| shown.contains("asks to follow"));
    cy.type_in("\x1b[A\r");
    wait_for("bob follows", || views().contains("followed by cy, bob"));
}

/// A session named that there is not is an error, not one with nothing.
#[test]
fn mcp_lists_no_methods_of_a_session_there_is_not() {
    let session = Session::start("methods");
    let (text, error) = mcp_tool(&session, "list_methods", &serde_json::json!({}));
    assert!(!error && text.contains("pane.open"), "{text}");
    let gone = serde_json::json!({ "session": "gone" });
    let (text, error) = mcp_tool(&session, "list_methods", &gone);
    assert!(error && text.contains("gone"), "{text}");
}

/// A session restored while its script does not run keeps the script's
/// panes, drawn again once it does.
#[test]
fn a_script_pane_outlives_a_restore_with_the_script_broken() {
    let session = Session::start("brokenscript");
    let init = session.dir.join("config/imux/init.rn");
    let good = r#"pub fn main() { imux::pane(#{ name: "words", render: |w, h| "count ok" }); }"#;
    std::fs::write(&init, good).unwrap();
    let run = |args: &[&str]| {
        let done = session.imux(args);
        assert!(done.status.success(), "{done:?}");
    };
    run(&["reload", "-t", "brokenscript"]);
    session.call("pane.open", r#"{"kind":"words"}"#);
    for broken in ["pub fn main() { let", ""] {
        run(&["kill", "--keep", "-t", "brokenscript"]);
        std::fs::write(&init, broken).unwrap();
        run(&["new", "-s", "brokenscript", "-d"]);
        let panes = session.call("pane.list", "{}");
        assert_eq!(panes.as_array().unwrap().len(), 2, "{panes}");
    }
    std::fs::write(&init, good).unwrap();
    run(&["reload", "-t", "brokenscript"]);
    let client = Attached::to(&session, 30, 160);
    client.shows("the script's pane", |shown| shown.contains("count ok"));
}

/// A session may be named with a dash first: it starts, and comes back.
#[test]
fn a_session_named_with_a_dash_first_starts_again() {
    let session = Session::start("dashed");
    std::fs::write(session.dir.join("config/imux/config"), "service dag on\n").unwrap();
    let read = session.imux(&["reload", "-t", "dashed"]);
    assert!(read.status.success(), "{read:?}");
    let renamed = session.imux(&["rename", "-t", "dashed", "--", "-y"]);
    assert!(renamed.status.success(), "{renamed:?}");
    let session = Session {
        name: "-y".to_owned(),
        dir: session.dir.clone(),
    };
    // What imux runs for a command names the session the same way.
    let plan = session.dir.join("plan.toml");
    std::fs::write(&plan, "[task.one]\nrun = \"true\"\n").unwrap();
    let ran = session.imux(&["dag", "--target=-y", plan.to_str().unwrap()]);
    assert!(ran.status.success(), "{ran:?}");
    let kept = session.imux(&["kill", "--keep", "--target=-y"]);
    assert!(kept.status.success(), "{kept:?}");
    let again = session.imux(&["new", "--session=-y", "-d"]);
    assert!(again.status.success(), "{again:?}");
    let ended = session.imux(&["kill", "--target=-y"]);
    assert!(ended.status.success(), "{ended:?}");
}

/// The focus on a pane's second place is that pane's.
#[test]
fn the_focus_on_a_second_place_is_its_panes() {
    let session = Session::start("places");
    for line in ["yank", "put"] {
        let done = session.imux(&["run", "-t", "places", line]);
        assert!(done.status.success(), "{line}: {done:?}");
    }
    let panes = session.call("pane.list", "{}");
    let one = &panes.as_array().unwrap()[0];
    assert_eq!(one["focused"], true, "{panes}");
    let read = session.call("pane.read", "{}");
    assert_eq!(read["pane"], one["pane"], "{read}");
    // Its own closed, it is where its place is.
    for line in ["focus left", "kill"] {
        let done = session.imux(&["run", "-t", "places", line]);
        assert!(done.status.success(), "{line}: {done:?}");
    }
    let panes = session.call("pane.list", "{}");
    let one = &panes.as_array().unwrap()[0];
    assert_eq!(one["shown"], true, "{panes}");
    assert_eq!(one["workspace"], 1, "{panes}");
    assert_eq!(one["views"].as_array().map(Vec::len), Some(1), "{panes}");
    let pane = one["pane"].as_u64().unwrap();
    let laid = session.call(
        "pane.layout",
        &format!(r#"{{"pane": {pane}, "layout": "tabbed"}}"#),
    );
    assert_eq!(laid["pane"], pane, "{laid}");
}

/// A pane floated to show a line of it goes back in the tiling once the
/// line is copied, and one tiled by hand meanwhile stays so.
#[test]
fn a_pane_copied_from_goes_back_where_it_was() {
    let session = Session::start("copied");
    let mut client = Attached::to(&session, 24, 80);
    client.shows("the pane", |shown| !shown.trim().is_empty());
    let run = |line: &str| {
        let out = session.imux(&["run", "-t", "copied", line]);
        assert!(out.status.success(), "{line}: {out:?}");
    };
    let file = session.dir.join("layout.json");
    let floats = || {
        run(&format!("export-layout {}", file.display()));
        let layout: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
        let workspaces = layout["tree"]["workspaces"].as_object().unwrap();
        let all = workspaces
            .values()
            .filter_map(|ws| ws["floating"].as_array());
        all.flatten().count() > 0
    };
    let sent = session.imux(&["send-keys", "-t", "copied", "echo NEEDLE", "Enter"]);
    assert!(sent.status.success(), "{sent:?}");
    client.shows("its line", |shown| shown.contains("NEEDLE"));
    for by_hand in [false, true] {
        run("reveal 1 NEEDLE");
        wait_for("the pane floating", floats);
        if by_hand {
            run("floating toggle");
        }
        std::thread::sleep(Duration::from_millis(300));
        client.type_in("y");
        wait_for("the line copied", || {
            session.call("pane.list", "{}")[0]["status"]["copy_mode"] == false
        });
        wait_for("the pane tiled", || !floats());
    }
}

/// A rename that cannot move the saved layout moves it once it can.
#[test]
#[cfg(unix)]
fn a_layout_not_moved_by_a_rename_is_moved_later() {
    use std::os::unix::fs::PermissionsExt as _;
    let session = Session::start("before");
    let state = session.dir.join("state/imux");
    let kept = |name: &str| {
        let ends = [format!("{name}.json"), format!("{name}.kept")];
        ends.iter().any(|file| state.join(file).exists())
    };
    wait_for("the layout saved", || kept("before"));
    let may = |mode| {
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    may(0o500);
    let out = session.imux(&["rename", "-t", "before", "after"]);
    may(0o700);
    assert!(out.status.success(), "{out:?}");
    assert!(kept("before") && !kept("after"));
    let out = session.imux(&["run", "-t", "after", "rename workspace to moved"]);
    assert!(out.status.success(), "{out:?}");
    wait_for("the layout moved", || kept("after") && !kept("before"));
    let _ = session.imux(&["kill", "-t", "after"]);
}

/// A program that ignores the hang-up is ended with its pane, one run by
/// `task-wrap` too, and typing to one that has ended is refused.
#[test]
#[cfg(target_os = "linux")]
fn a_program_ignoring_the_hang_up_ends_with_its_pane() {
    let session = Session::start("stubborn");
    let opened = session.call(
        "pane.open",
        r#"{"command": ["sh", "-c", "trap '' HUP; echo $$; while :; do sleep 0.2; done"], "split": true}"#,
    );
    let pane = opened["pane"].as_u64().unwrap();
    let mut pid = String::new();
    wait_for("its process", || {
        let read = session.call("pane.read", &format!(r#"{{"pane": {pane}}}"#));
        read["text"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .clone_into(&mut pid);
        pid.parse::<u32>().is_ok()
    });
    let process = PathBuf::from("/proc").join(&pid);
    assert!(process.exists());
    session.call("pane.close", &format!(r#"{{"pane": {pane}}}"#));
    wait_for("its end", || !process.exists());

    let opened = session.call("pane.open", r#"{"command": ["true"], "hold": true}"#);
    let pane = opened["pane"].as_u64().unwrap().to_string();
    wait_for("typing refused", || {
        let out = session.imux(&["send-keys", "-t", "stubborn", "-p", &pane, "x"]);
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("has ended")
    });
    let sent = session
        .command(&["stream", "-t", "stubborn", "-p", &pane, "input"])
        .stdin(std::fs::File::open("/etc/hostname").unwrap())
        .output()
        .unwrap();
    assert!(!sent.status.success(), "{sent:?}");
}

/// An extension's command from a folder whose name is not UTF-8 reaches
/// it, the session none the worse.
#[test]
#[cfg(target_os = "linux")]
fn an_extension_s_command_in_a_folder_not_in_utf8() {
    use std::os::unix::ffi::OsStrExt as _;
    let session = Session::start("latinword");
    let folder = session.dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    std::fs::create_dir_all(&folder).unwrap();
    let out = session
        .command(&["open", "-t", "latinword", "--", "sleep", "60"])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let runner = std::thread::spawn({
        let command = || session.command(&["run", "-t", "latinword", "greet a,b; c"]);
        let mut tries: Vec<_> = (0..100).map(|_| command()).collect();
        move || {
            for run in &mut tries {
                let out = run.output().unwrap();
                if !String::from_utf8_lossy(&out.stderr).contains("no command") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    });
    let said = service_says(
        &session,
        &[
            r#"{"provide":{"methods":["command.greet"]}}"#,
            r#"{"call":{"id":1,"method":"command.register","params":{"name":"greet"}}}"#,
        ],
    );
    runner.join().unwrap();
    let call = said
        .iter()
        .find(|message| message["call"]["method"] == "command.greet")
        .unwrap();
    assert_eq!(call["call"]["params"]["args"], "a,b; c");
    assert_eq!(session.call("pane.list", "{}").as_array().unwrap().len(), 2);
}

/// A script whose interpreter is gone is refused, saying so.
#[test]
#[cfg(unix)]
fn a_script_without_its_interpreter_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let session = Session::start("nointerp");
    let script = session.dir.join("script");
    std::fs::write(&script, "#!/no/such/python3 -u\nprint()\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = session.imux(&["open", "-t", "nointerp", "--", script.to_str().unwrap()]);
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{out:?}");
    assert!(why.contains("/no/such/python3 is not there"), "{why}");
    let out = session.imux(&["call", "-t", "nointerp", "pane.read", r#""{}""#]);
    assert!(!out.status.success(), "{out:?}");
    assert_eq!(session.call("pane.list", "{}").as_array().unwrap().len(), 1);
}

/// With no terminal to show it on, `imux new` starts no session.
#[test]
#[cfg(target_os = "linux")]
fn a_session_to_be_shown_is_not_started_without_a_terminal() {
    let session = Session::start("noterm");
    let imux = env!("CARGO_BIN_EXE_imux");
    for words in [
        &[imux][..],
        &[imux, "new", "-s", "unseen"],
        &[imux, "tutor"],
    ] {
        let mut wrapped = session.command(&["--version"]);
        let mut command = Command::new("setsid");
        command.arg("-w").args(words).stdin(Stdio::null());
        for (name, value) in wrapped.stdin(Stdio::null()).get_envs() {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        let out = command.output().unwrap();
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(why.contains("not on a terminal"), "{out:?}");
    }
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout);
    assert_eq!(listed.lines().count(), 1, "{listed}");
}

/// A config's line that is not UTF-8 is said, never left out unsaid.
#[test]
fn a_config_line_not_in_utf8_is_said() {
    let session = Session::start("latinline");
    let config = session.dir.join("latin.conf");
    std::fs::write(&config, b"hints on\nbindsym $mod+y exec echo caf\xe9\n").unwrap();
    let out = session.imux(&["--config", config.to_str().unwrap(), "keys"]);
    let why = String::from_utf8_lossy(&out.stderr);
    assert!(
        why.contains("latin.conf line 2: this line is not UTF-8"),
        "{out:?}"
    );
}

/// `config issues` names a line by its own number, past an include too.
#[test]
fn config_issues_number_the_lines_after_an_include() {
    let session = Session::start("issues");
    let folder = session.dir.join("config/imux");
    std::fs::write(folder.join("more"), "hints on\nhints on\nhints on\n").unwrap();
    let config = "include more\nhints on\nnosuch thing\n";
    std::fs::write(folder.join("config"), config).unwrap();
    let kept = session.imux(&["kill", "--keep", "-t", "issues"]);
    assert!(kept.status.success(), "{kept:?}");
    let again = session.imux(&["new", "-s", "issues", "-d"]);
    assert!(again.status.success(), "{again:?}");
    let client = Attached::to(&session, 30, 160);
    session.imux(&["run", "-t", "issues", "config issues"]);
    client.shows("the line", |shown| shown.contains("line 3  "));
}

/// A subscriber too slow is told it was let go, never that all is said;
/// a channel's line that is not UTF-8 is one line skipped.
#[test]
#[cfg(unix)]
fn a_slow_subscriber_is_told_it_was_let_go() {
    use std::io::{Read as _, Write as _};
    let session = Session::start("slowsub");
    let mut slow = session
        .command(&["subscribe", "-t", "slowsub", "--ready", "flood.*"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = slow.stderr.take().unwrap();
    said.read_exact(&mut [0; 6]).unwrap();
    let mut channel = session
        .command(&["channel", "-t", "slowsub", "flood.*"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = channel.stdin.take().unwrap();
    input.write_all(b"caf\xe9\n").unwrap();
    let line = format!(
        "{{\"topic\":\"flood.x\",\"data\":\"{}\"}}\n",
        "x".repeat(2000)
    );
    for _ in 0..6000 {
        input.write_all(line.as_bytes()).unwrap();
    }
    drop(input);
    assert!(channel.wait().unwrap().success());
    std::thread::sleep(Duration::from_millis(500));
    let mut all = Vec::new();
    slow.stdout.take().unwrap().read_to_end(&mut all).unwrap();
    let mut why = String::new();
    said.read_to_string(&mut why).unwrap();
    assert!(!slow.wait().unwrap().success(), "{why}");
    assert!(why.contains("too far behind"), "{why}");
}

/// Sessions started at once with no name each take a number of their own.
#[test]
fn sessions_started_at_once_take_different_numbers() {
    let session = Session::start("many");
    let started: Vec<_> = (0..6)
        .map(|_| {
            let mut new = session.command(&["new", "-d", "--", "sleep", "60"]);
            new.stdout(std::process::Stdio::null());
            new.stderr(std::process::Stdio::piped());
            new.spawn().unwrap()
        })
        .collect();
    for new in started {
        let out = new.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let listed = session.imux(&["ls"]);
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    let numbered = |line: &&str| line.starts_with(|c: char| c.is_ascii_digit());
    assert_eq!(listed.lines().filter(numbered).count(), 6, "{listed}");
    for n in 0..6 {
        let _ = session.imux(&["kill", "-t", &n.to_string()]);
    }
}

/// A folder whose name is not UTF-8 is one to open a pane in, from the
/// command line and from the pane there.
#[test]
#[cfg(target_os = "linux")]
fn a_pane_opens_in_a_folder_not_in_utf8() {
    use std::os::unix::ffi::OsStrExt as _;
    let session = Session::start("latin");
    let folder = session.dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    std::fs::create_dir_all(&folder).unwrap();
    let out = session
        .command(&["open", "-t", "latin", "--", "sleep", "60"])
        .current_dir(&folder)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let opened = session.imux(&["run", "-t", "latin", "open terminal"]);
    assert!(opened.status.success(), "{opened:?}");
    wait_for("both in the folder", || {
        let panes = session.call("pane.list", "{}");
        let panes = panes.as_array().unwrap();
        let there = panes.iter().filter(|pane| {
            let pid = pane["status"]["pid"].as_u64().unwrap_or(0);
            std::fs::read_link(format!("/proc/{pid}/cwd")).is_ok_and(|cwd| cwd == folder)
        });
        there.count() == 2
    });
}

/// A command from a pane whose folder was deleted is refused, never run in
/// the home folder.
#[test]
#[cfg(target_os = "linux")]
fn a_command_from_a_deleted_folder_is_refused() {
    let name = "nofolder";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    let folder = work.to_str().unwrap();
    let out = session
        .command(&["new", "-s", name, "-d", "--", "sh", "-c"])
        .arg(format!("cd '{folder}'; exec sleep 600"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let cwd = || session.call("pane.list", "{}")[0]["status"]["cwd"].clone();
    wait_for("the pane in the folder", || cwd() == folder);
    std::fs::remove_dir_all(&work).unwrap();
    assert_eq!(cwd(), folder);
    let ran = session.dir.join("ran");
    for word in ["exec", "popup"] {
        let line = format!("{word} touch '{}'", ran.display());
        let out = session.imux(&["run", "-t", name, &line]);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            !out.status.success() && said.contains("no such folder"),
            "{out:?}"
        );
    }
    assert!(!ran.exists());
}

/// A session `name` in a new folder, its first pane a program that writes
/// each size it is given to the file beside it.
#[cfg(target_os = "linux")]
fn sized_program(name: &str) -> (Session, PathBuf) {
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    let name = name.to_owned();
    let session = Session { name, dir };
    let sizes = session.dir.join("sizes");
    let program = format!(
        "trap 'stty size | tee -a {}' WINCH; while :; do sleep 0.05; done",
        sizes.display()
    );
    let out = session
        .command(&["new", "-s", &session.name, "-d", "--", "sh", "-c", &program])
        .env("USER", "first")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    (session, sizes)
}

/// Runs each of `lines` in `session`.
#[cfg(target_os = "linux")]
fn run_lines(session: &Session, lines: &[&str]) {
    for line in lines {
        let done = session.imux(&["run", "-t", &session.name, line]);
        assert!(done.status.success(), "{line}: {done:?}");
    }
}

/// The program sized with `sizes` keeps the size it has.
#[cfg(target_os = "linux")]
fn keeps_its_size(sizes: &Path) {
    std::thread::sleep(Duration::from_millis(800));
    let before = read(sizes).lines().count();
    std::thread::sleep(Duration::from_millis(1500));
    let after = read(sizes);
    assert_eq!(after.lines().count(), before, "{after}");
}

/// Two views of one place of a pane, its own closed: the program has the
/// size of the view worked in last, and is not sized over and over.
#[test]
#[cfg(target_os = "linux")]
fn two_views_of_a_place_keep_one_size() {
    let (session, sizes) = sized_program("placed");
    let mut first = Attached::seeing(&session, 30, 120, Some("first"));
    first.shows("the program", |shown| !shown.trim().is_empty());
    run_lines(&session, &["yank", "put", "focus left", "kill"]);
    let mut second = Attached::seeing(&session, 40, 150, Some("second"));
    second.shows("its own view", |shown| !shown.trim().is_empty());
    run_lines(&session, &["view copy first"]);
    for _ in 0..3 {
        first.type_in("a");
        second.type_in("b");
    }
    keeps_its_size(&sizes);
}

/// The same with the place a pane was worked in closed since, and with a
/// pane worked in by no one.
#[test]
#[cfg(target_os = "linux")]
fn a_pane_worked_in_nowhere_now_keeps_one_size() {
    for worked_in in [true, false] {
        let name = if worked_in { "unplaced" } else { "untouched" };
        let (session, sizes) = sized_program(name);
        let mut first = Attached::seeing(&session, 40, 200, Some("first"));
        first.shows("the program", |shown| !shown.trim().is_empty());
        if worked_in {
            run_lines(&session, &["open terminal", "focus left", "yank", "put"]);
            first.type_in("a");
            run_lines(&session, &["kill"]);
        }
        let second = Attached::seeing(&session, 30, 150, Some("second"));
        second.shows("its own view", |shown| !shown.trim().is_empty());
        run_lines(&session, &["view copy first"]);
        keeps_its_size(&sizes);
        drop(second);
    }
}

/// A pane worked in from a client that has gone takes the size of the
/// one there.
#[test]
#[cfg(target_os = "linux")]
fn a_client_gone_sizes_nothing() {
    let (session, sizes) = sized_program("gone");
    let mut first = Attached::seeing(&session, 40, 200, Some("first"));
    first.shows("the program", |shown| !shown.trim().is_empty());
    let second = Attached::seeing(&session, 20, 100, Some("second"));
    second.shows("its own view", |shown| !shown.trim().is_empty());
    run_lines(&session, &["view copy first"]);
    first.type_in("a");
    let wide = |least: u16| {
        let last = read(&sizes);
        let cols = last.lines().last().and_then(|size| size.split(' ').nth(1));
        cols.and_then(|cols| cols.parse().ok())
            .is_some_and(|cols: u16| (cols > 150) == (least > 150))
    };
    wait_for("the size of the one worked in", || wide(200));
    drop(first);
    wait_for("the size of the one left", || wide(100));
}

/// The pane typed in has the size of the view it is typed in, however
/// small that is.
#[test]
#[cfg(target_os = "linux")]
fn a_tiny_view_worked_in_sizes_its_pane() {
    let (session, sizes) = sized_program("tiny");
    let mut small = Attached::seeing(&session, 24, 15, Some("first"));
    small.shows("the program", |shown| !shown.trim().is_empty());
    let mut big = Attached::seeing(&session, 40, 120, Some("big"));
    big.shows("its own view", |shown| !shown.trim().is_empty());
    run_lines(&session, &["view copy first"]);
    let wide = || {
        let last = read(&sizes);
        let cols = last.lines().last().and_then(|size| size.split(' ').nth(1));
        cols.and_then(|cols| cols.parse::<u16>().ok())
            .is_some_and(|cols| cols > 20)
    };
    big.type_in("a");
    wait_for("the big view's size", wide);
    small.type_in("b");
    wait_for("the small view's size", || !wide());
    keeps_its_size(&sizes);
}

/// A layout's file with a kind of pane misspelt is refused by its name.
#[test]
fn a_layout_with_an_unknown_kind_is_refused() {
    let session = Session::start("misspelt");
    for line in ["stats", "metrics"] {
        let out = session.imux(&["run", "-t", "misspelt", line]);
        assert!(out.status.success(), "{line}: {out:?}");
    }
    let file = session.dir.join("layout.json");
    let path = file.to_str().unwrap();
    let out = session.imux(&["run", "-t", "misspelt", &format!("export-layout {path}")]);
    assert!(out.status.success(), "{out:?}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("\"stats\"") && text.contains("\"metrics\""),
        "{text}"
    );
    let out = session.imux(&["run", "-t", "misspelt", &format!("import-layout {path}")]);
    assert!(out.status.success(), "its own: {out:?}");
    let wrong = text.replace("\"terminal\"", "\"wrods\"");
    assert_ne!(wrong, text, "{text}");
    std::fs::write(&file, wrong).unwrap();
    let out = session.imux(&["run", "-t", "misspelt", &format!("import-layout {path}")]);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success() && said.contains("wrods"), "{out:?}");
}

/// How the node `at` of a saved layout's `tree` is laid out: its panes,
/// each container's in its brackets.
fn laid_out(tree: &serde_json::Value, at: &serde_json::Value) -> String {
    let index = usize::try_from(at["idx"].as_u64().unwrap()).unwrap();
    let kind = &tree["nodes"][index]["value"]["kind"];
    if kind["container"].is_null() {
        return kind["pane"].to_string();
    }
    let children = kind["container"]["children"].as_array().unwrap();
    let inside: Vec<String> = children.iter().map(|at| laid_out(tree, at)).collect();
    format!("{}[{}]", kind["container"]["layout"], inside.join(" "))
}

/// A line the finder found is shown floating, and its pane goes back to
/// where it was when copy mode is left.
#[test]
fn a_pane_floated_for_a_found_line_goes_back_to_its_place() {
    let session = Session::start("reveal-back");
    let mut client = Attached::to(&session, 40, 160);
    client.shows("the session", |shown| shown.contains("Input"));
    session.call("pane.open", "{}");
    session.call("pane.open", "{}");
    let run = |line: &str| {
        let out = session.imux(&["run", "-t", "reveal-back", line]);
        assert!(out.status.success(), "{line}: {out:?}");
    };
    let file = session.dir.join("shape.json");
    let shape = || {
        run(&format!("export-layout {}", file.display()));
        let layout: serde_json::Value = serde_json::from_str(&read(&file)).unwrap();
        laid_out(&layout["tree"], &layout["tree"]["workspaces"]["1"]["root"])
    };
    let to = session.call("pane.list", "{}")[0]["pane"].to_string();
    run(&format!("reveal {to}"));
    let typed = &[
        "send-keys",
        "-t",
        "reveal-back",
        "-p",
        &to,
        "echo needle-7",
        "Enter",
    ];
    let typed = session.imux(typed);
    assert!(typed.status.success(), "{typed:?}");
    client.shows("the line", |shown| shown.contains("needle-7"));
    let before = shape();
    run(&format!("reveal {to} needle-7"));
    wait_for("it floating", || shape() != before);
    std::thread::sleep(Duration::from_millis(300));
    client.type_in("y");
    wait_for("copy mode left", || {
        session.call("pane.list", "{}")[0]["status"]["copy_mode"] == false
    });
    wait_for("it back in its place", || shape() == before);
    // Another line found in it while it floats: it still goes back.
    for _ in 0..2 {
        run(&format!("reveal {to} needle-7"));
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_ne!(shape(), before);
    client.type_in("y");
    wait_for("it back again", || shape() == before);
}

/// Session `name`, its config `config`.
fn configured(name: &str, config: &str) -> Session {
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux")).unwrap();
    std::fs::write(dir.join("config/imux/config"), config).unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    let started = session.imux(&["new", "-s", name, "-d"]);
    assert!(started.status.success(), "{started:?}");
    session
}

/// A key bound to `exit` that waited for a longer one detaches who typed
/// it, nobody else.
#[test]
fn a_key_that_waited_to_exit_detaches_who_typed_it() {
    let keys = "timeoutlen 600\nbindsym $mod+z exit\nbindsym $mod+z x split h\n";
    let session = configured("exit-waits", keys);
    let mut alice = Attached::seeing(&session, 30, 100, Some("alice"));
    alice.shows("the session", |shown| shown.contains("Input"));
    let bob = Attached::seeing(&session, 30, 100, Some("bob"));
    bob.shows("the session", |shown| shown.contains("Input"));
    alice.type_in("\x1bz");
    alice.shows("alice gone", |shown| shown.contains("detached"));
    // Nor who types on in the same view: it ends the wait, not its own.
    let mut dave = Attached::seeing(&session, 30, 100, Some("shared"));
    dave.shows("the session", |shown| shown.contains("Input"));
    let mut erin = Attached::seeing(&session, 30, 100, Some("shared"));
    erin.shows("the session", |shown| shown.contains("Input"));
    dave.type_in("\x1bz");
    std::thread::sleep(Duration::from_millis(100));
    erin.type_in("k");
    dave.shows("dave gone", |shown| shown.contains("detached"));
    assert!(!erin.shown().contains("detached"), "{}", erin.shown());
    // Nor who clicks there.
    let mut dave = Attached::seeing(&session, 30, 100, Some("shared"));
    dave.shows("the session", |shown| shown.contains("Input"));
    dave.type_in("\x1bz");
    std::thread::sleep(Duration::from_millis(100));
    erin.type_in("\x1b[<0;20;10M\x1b[<0;20;10m");
    dave.shows("dave gone again", |shown| shown.contains("detached"));
    assert!(!erin.shown().contains("detached"), "{}", erin.shown());
    // Nor when who typed it is gone by the time it runs.
    let mut carol = Attached::seeing(&session, 30, 100, Some("carol"));
    carol.shows("the session", |shown| shown.contains("Input"));
    carol.type_in("\x1bz");
    drop(carol);
    std::thread::sleep(Duration::from_millis(900));
    assert!(!bob.shown().contains("detached"), "{}", bob.shown());
}

/// The lines on the screen keep their ends when their pane is narrower
/// for a while.
#[test]
fn a_pane_made_narrower_and_wide_again_keeps_its_lines() {
    let session = Session::start("narrowed");
    let client = Attached::to(&session, 30, 140);
    client.shows("the session", |shown| shown.contains("Input"));
    let line = r#"for i in 1 2 3; do printf "%0110d|end$i\n" 0; done"#;
    let typed = session.imux(&["send-keys", "-t", "narrowed", line, "Enter"]);
    assert!(typed.status.success(), "{typed:?}");
    client.shows("the lines", |shown| shown.contains("0|end3"));
    let opened = session.call("pane.open", "{}")["pane"].clone();
    client.shows("them cut", |shown| !shown.contains("0|end3"));
    session.call("pane.close", &format!(r#"{{"pane":{opened}}}"#));
    client.shows("them whole", |shown| {
        ["0|end1", "0|end2", "0|end3"]
            .iter()
            .all(|end| shown.contains(end))
    });
}

/// `pane edit` refused leaves no copy of the scrollback behind.
#[test]
fn an_editor_with_no_room_leaves_no_file() {
    let name = "edit-refused";
    let dir = std::env::temp_dir().join(format!("imux-e2e-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let temp = dir.join("tmp");
    std::fs::create_dir_all(&temp).unwrap();
    let session = Session {
        name: name.to_owned(),
        dir,
    };
    let new = &["new", "-s", name, "-d"];
    let started = session.command(new).env("TMPDIR", &temp).output().unwrap();
    assert!(started.status.success(), "{started:?}");
    let client = Attached::to(&session, 8, 30);
    client.shows("the session", |shown| shown.contains('1'));
    let refused = session.imux(&["pane", "-t", name, "edit"]);
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    wait_for("no file", || {
        let files = std::fs::read_dir(&temp).unwrap().flatten();
        !files
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .any(|file| file.starts_with("imux-") && file.contains(".txt"))
    });
    assert!(said.contains("room"), "{refused:?}");
}

/// A program asking how big its pane is as it starts is told the size of
/// its place, however the pane was opened: never 24 by 80 first.
#[test]
fn a_program_started_by_a_command_has_its_size_from_the_start() {
    let session = Session::start("size-first");
    let client = Attached::to(&session, 30, 120);
    client.shows("the session", |shown| shown.contains('1'));
    for turn in 0..6 {
        let file = session.dir.join(format!("size-{turn}"));
        let asks = format!(
            "stty size > {0}.part; mv {0}.part {0}; sleep 30",
            file.display()
        );
        let how = if turn % 2 == 0 { "open" } else { "popup" };
        let opened = session.imux(&[how, "-t", "size-first", "--", "sh", "-c", &asks]);
        assert!(opened.status.success(), "{opened:?}");
        wait_for("its size", || file.exists());
        let size = std::fs::read_to_string(&file).unwrap();
        assert!(
            !size.trim().is_empty() && size.trim() != "24 80",
            "{how}: {size}"
        );
        session.imux(&["cmd", "-t", "size-first", "kill"]);
    }
}

/// `set editor X; pane edit` on one line opens X, each time.
#[test]
fn an_editor_set_on_the_line_is_the_one_opened() {
    let session = Session::start("edit-set");
    let _client = Attached::to(&session, 30, 100);
    for name in ["one", "two", "one"] {
        let made = session.dir.join(format!("made-{name}"));
        let _ = std::fs::remove_file(&made);
        let editor = session.dir.join(name);
        std::fs::write(&editor, format!("touch {}; sleep 30\n", made.display())).unwrap();
        let line = format!("set editor sh {}; pane edit", editor.display());
        let ran = session.imux(&["cmd", "-t", "edit-set", &line]);
        assert!(ran.status.success(), "{ran:?}");
        wait_for("its editor", || made.exists());
        session.imux(&["cmd", "-t", "edit-set", "kill"]);
    }
    // Two on one line, each its own.
    let made = |name: &str| session.dir.join(format!("made-{name}"));
    for name in ["one", "two"] {
        std::fs::remove_file(made(name)).unwrap();
    }
    let edit = |name: &str| {
        let editor = session.dir.join(name);
        format!("set editor sh {}; pane edit", editor.display())
    };
    let ran = session.imux(&[
        "cmd",
        "-t",
        "edit-set",
        &format!("{}; {}", edit("two"), edit("one")),
    ]);
    assert!(ran.status.success(), "{ran:?}");
    wait_for("both editors", || {
        made("one").exists() && made("two").exists()
    });
}

/// A line put back into a pane whose program has ended is refused, as
/// typing there is, and words after a command that takes none are said.
#[test]
fn what_a_pane_cannot_take_is_said() {
    let session = Session::start("not-taken");
    let _client = Attached::to(&session, 30, 100);
    let opened = session.call("pane.open", r#"{"command":["true"],"hold":true}"#);
    let pane = opened["pane"].as_u64().unwrap();
    let kept = session.call("input.snippet", r#"{"text":"echo hi"}"#);
    let id = kept["id"].as_i64().unwrap();
    wait_for("it refused", || {
        let asked = format!(r#"{{"id":{id},"pane":{pane}}}"#);
        let said = session.imux(&["call", "-t", "not-taken", "input.replay", &asked]);
        String::from_utf8_lossy(&said.stderr).contains("its program has ended")
    });
    let said = session.imux(&["cmd", "-t", "not-taken", "pane edit -p 1; kill"]);
    let why = String::from_utf8_lossy(&said.stderr);
    assert!(
        !said.status.success() && why.contains("edit takes nothing after it"),
        "{said:?}"
    );
}

/// `:chat TEXT` says the text whole, a comma or `;` in it no other
/// command.
#[test]
fn what_is_said_in_the_chat_runs_nothing() {
    let session = Session::start("chat-text");
    let _client = Attached::to(&session, 30, 100);
    let panes = || session.call("pane.list", "{}").as_array().unwrap().len();
    let was = panes();
    let mut opened = 0;
    for text in ["hi,kill", "bye; open", "hello, world"] {
        let said = session.imux(&["cmd", "-t", "chat-text", &format!("chat {text}")]);
        assert!(said.status.success(), "{said:?}");
        let list = session.call("chat.read", "{}").to_string();
        assert!(list.contains(text), "{list}");
        opened = opened.max(panes());
    }
    // The chat's own pane at most.
    assert!(opened >= was && opened <= was + 1, "{was} → {opened}");
}

/// The ends of lines a wider pane shows again are nothing new.
#[test]
fn mcp_wait_for_fresh_takes_no_line_shown_whole_again_as_new() {
    let session = Session::start("s6wide");
    let pane = hooked_bash(&session);
    let client = Attached::to(&session, 30, 140);
    session.call(
        "pane.type",
        &format!(r#"{{"pane":{pane},"text":"printf '%060dNEED%s\\n' 0 LE; sleep 6\n"}}"#),
    );
    client.shows("the line", |shown| shown.contains("NEEDLE"));
    let beside = session.call("pane.open", "{}")["pane"].clone();
    client.shows("it cut", |shown| !shown.contains("NEEDLE"));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(1000));
            session.call("pane.close", &format!(r#"{{"pane":{beside}}}"#));
        });
        let wanted =
            serde_json::json!({"pane":pane,"text":"NEEDLE","fresh":true,"timeout_ms":3000});
        let (text, error) = mcp_tool(&session, "wait_for", &wanted);
        assert!(error, "the old line taken as new: {text}");
    });
    client.shows("it whole", |shown| shown.contains("NEEDLE"));
}

/// The same of a line not ended, the cursor on it, and text a program
/// draws above the cursor as the pane changes width is new.
#[test]
fn mcp_wait_for_fresh_reads_whole_lines_as_the_width_changes() {
    let session = Session::start("s6width");
    let pane = hooked_bash(&session);
    let client = Attached::to(&session, 30, 140);
    let run = |line: &str| {
        let sent = session.imux(&[
            "send-keys",
            "-t",
            "s6width",
            "-p",
            &pane.to_string(),
            line,
            "Enter",
        ]);
        assert!(sent.status.success(), "{sent:?}");
    };
    let waits = |text: &str| {
        let beside = session.call("pane.open", "{}")["pane"].clone();
        std::thread::sleep(Duration::from_millis(500));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(1000));
                session.call("pane.close", &format!(r#"{{"pane":{beside}}}"#));
            });
            let wanted =
                serde_json::json!({"pane":pane,"text":text,"fresh":true,"timeout_ms":3000});
            mcp_tool(&session, "wait_for", &wanted)
        })
    };
    run("printf '%060dNEED%s' 0 LE; sleep 5");
    client.shows("the line", |shown| shown.contains("NEEDLE"));
    let (text, error) = waits("NEEDLE");
    assert!(error, "the old line taken as new: {text}");
    client.shows("it whole", |shown| shown.contains("NEEDLE"));
    let draws = session.dir.join("draws.sh");
    let script = r#"clear; printf 'a\nb\nc\nd\n'; n=0
trap 'n=$((n+1)); printf "\0337\033[2;1HDRAWN$n\0338"' WINCH
for i in {1..80}; do sleep 0.1; done
"#;
    std::fs::write(&draws, script).unwrap();
    run(&format!("bash {}", draws.display()));
    client.shows("the lines", |shown| shown.contains('d'));
    let (text, error) = waits("DRAWN2");
    assert!(!error, "what was drawn above was missed: {text}");
}

/// A program that asks (`CSI ? 1004 h`) hears its pane gain and lose the
/// focus, and the person's own window too.
#[test]
fn a_program_that_asks_hears_of_the_focus() {
    let session = Session::start("focus-told");
    let mut client = Attached::to(&session, 30, 120);
    client.shows("the session", |shown| shown.contains("Input"));
    let pane = session.call("pane.list", "{}")[0]["pane"].clone();
    let typed = "stty -echo; printf 'ready\\n\\033[?1004h'; cat -v";
    let sent = session.imux(&["send-keys", "-t", "focus-told", typed, "Enter"]);
    assert!(sent.status.success(), "{sent:?}");
    // Sent with no line end: read on the next Enter.
    let heard = |events: &str| {
        wait_for(events, || {
            session.call("pane.type", &format!(r#"{{"pane":{pane},"text":"\n"}}"#));
            std::thread::sleep(Duration::from_millis(50));
            let said = read_pane(&session, pane.as_u64().unwrap());
            let said: String = said
                .split("ready")
                .last()
                .unwrap()
                .split_whitespace()
                .collect();
            said == events
        });
    };
    heard("^[[I");
    client.type_in("\x1b[O");
    heard("^[[I^[[O");
    client.type_in("\x1b[I");
    heard("^[[I^[[O^[[I");
    session.call("pane.open", "{}");
    heard("^[[I^[[O^[[I^[[O");
}

/// A chart and a ladder take their settings while they show: the places
/// a price is said with, and the last price's line.
#[test]
fn a_chart_and_a_ladder_are_drawn_as_their_source_asks() {
    let session = Session::start("chart-look");
    let client = Attached::to(&session, 40, 150);
    let feed = |kind: &str, lines: &str| {
        let opened = session.call("pane.open", &format!(r#"{{"kind":"{kind}"}}"#));
        let pane = opened["pane"].to_string();
        let send = ["stream", "--send", "-t", "chart-look", "-p", &pane, "feed"];
        let mut feed = session
            .command(&send)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = feed.stdin.take().unwrap();
        std::io::Write::write_all(&mut said, lines.as_bytes()).unwrap();
        (feed, said)
    };
    let chart =
        r#"{"candles": [["09:30", 190, 192, 189, 191, 12], ["09:31", 191, 193, 190, 192, 9]]}"#;
    let (mut sending, mut said) = feed("candles", &format!("{chart}\n"));
    client.shows("the newest close's line", |shown| shown.contains("╌╌╌"));
    let look = r#"{"decimals": 4, "last": 191.5}"#;
    std::io::Write::write_all(&mut said, format!("{look}\n").as_bytes()).unwrap();
    client.shows("the last price", |shown| shown.contains("191.5000"));
    drop(said);
    assert!(sending.wait().unwrap().success());
    let book = r#"{"bids": [[99.5, 10]], "asks": [[100.5, 4]], "tick": 0.5, "decimals": 3}"#;
    let (mut sending, said) = feed("ladder", &format!("{book}\n"));
    client.shows("the ladder's places", |shown| shown.contains("100.500"));
    drop(said);
    assert!(sending.wait().unwrap().success());
}

/// A key that waits is its own person's, and another's key theirs.
#[test]
fn a_waiting_key_leaves_anothers_key_to_them() {
    let config = "timeoutlen 5000\nbindsym $mod+z focus right\nbindsym $mod+z x split h\n";
    let session = configured("two-waits", config);
    let mut first = Attached::seeing(&session, 30, 100, Some("v"));
    let mut second = Attached::seeing(&session, 30, 100, Some("v"));
    let attached = || {
        let shown = session.call("session.metrics", "{}");
        shown["clients"].as_u64()
    };
    wait_for("both there", || attached() == Some(2));
    first.type_in("\x1bz");
    std::thread::sleep(Duration::from_millis(300));
    second.type_in("\x1bE");
    wait_for("one gone", || attached() == Some(1));
    first.type_in("echo sti\"\"ll-here\r");
    first.shows("the first still there", |shown| {
        shown.contains("still-here")
    });
}

/// `chat` with nothing said lets the next command run.
#[test]
fn chat_alone_lets_the_next_command_run() {
    let session = Session::start("chat-then");
    let ran = session.imux(&["run", "-t", "chat-then", "chat; open terminal"]);
    assert!(ran.status.success(), "{ran:?}");
    let panes = session.call("pane.list", "{}");
    assert_eq!(panes.as_array().map(Vec::len), Some(3), "{panes}");
}
/// A timer up in one view ends though someone types in another, and a
/// script stops it from anywhere.
#[test]
fn a_timer_ends_as_someone_types_in_another_view() {
    let session = Session::start("timer-views");
    let mut alice = Attached::seeing(&session, 30, 100, Some("alice"));
    alice.shows("the session", |shown| shown.contains("Input"));
    let mut bob = Attached::seeing(&session, 30, 100, Some("bob"));
    bob.shows("the session", |shown| shown.contains("Input"));
    let up = |shown: &str| shown.contains('█');
    for (line, stopped) in [("timer 9m", true), ("timer 3s", false)] {
        // Typed last, hers is the view a script's command is for.
        alice.type_in("a");
        alice.shows("what alice typed", |shown| shown.contains('a'));
        let set = session.imux(&["cmd", "-t", "timer-views", line]);
        assert!(set.status.success(), "{set:?}");
        alice.shows("the timer", up);
        bob.type_in("w");
        bob.shows("what bob typed", |shown| shown.contains('w'));
        if stopped {
            let out = session.imux(&["cmd", "-t", "timer-views", "timer cancel"]);
            assert!(out.status.success(), "{out:?}");
        }
        alice.shows("no timer", |shown| !up(shown));
    }
}
