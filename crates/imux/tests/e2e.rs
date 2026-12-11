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
    // A moment after the probe registers, its command is run.
    let runner = {
        let command = {
            let mut command = session.command(&["cmd", "-t", "commands", "greet", "world"]);
            command.stdout(Stdio::null());
            command
        };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            let mut command = command;
            command.status().map(|status| status.success())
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
    assert!(runner.join().unwrap().unwrap(), "the command line takes it");
    let reply = |id: u64| {
        said.iter()
            .find(|message| message["reply"]["id"] == id)
            .unwrap()["reply"]["result"]
            .clone()
    };
    assert_eq!(reply(1)["Ok"]["method"], "command.greet");
    assert!(reply(2)["Ok"].is_object());
    assert!(reply(3)["Err"].as_str().unwrap().contains("imux's own"));
    // A segment named as ctm's own is refused, as a script's is.
    assert!(
        reply(4)["Err"].as_str().unwrap().contains("ctm's own"),
        "{}",
        reply(4)
    );
    let call = said
        .iter()
        .find(|message| message["call"]["method"] == "command.greet")
        .unwrap();
    assert_eq!(call["call"]["params"]["args"], "world");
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
            .env("XDG_STATE_HOME", session.dir.join("state"))
            .env("XDG_CONFIG_HOME", session.dir.join("config"))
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
    assert_eq!(bound["command"], "notify info bound # 9", "{bound}");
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
            .env("XDG_STATE_HOME", dir.join("state"))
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
    let want = caller.join("sub").display().to_string();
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
