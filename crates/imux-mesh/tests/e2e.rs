//! End to end: two sessions, each with its mesh node, over QUIC on the
//! loopback. One is an operator on the other, which is a viewer back:
//! the operator types into the other's pane; the viewer reads, and its
//! typing is refused by the session itself; both are audited.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "tests: one scenario, start to end"
)]

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use imux_kernel::keychain::Keychain;
use imux_mesh::records::Records;
use serde_json::Value;

fn imux_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_imux-mesh")).with_file_name("imux")
}

/// Where a node of a test over TCP listens.
fn tcp_at(port: u16) -> String {
    format!("/ip4/127.0.0.1/tcp/{port}")
}

/// A free UDP port on the loopback.
fn port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Node {
    dir: PathBuf,
    name: &'static str,
}

impl Node {
    fn new(name: &'static str) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-mesh-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("config/imux/extensions")).unwrap();
        std::fs::write(
            dir.join("config/imux/extensions/mesh.toml"),
            format!(
                "command = [{}]\nrole = \"admin\"\n",
                Value::from(env!("CARGO_BIN_EXE_imux-mesh"))
            ),
        )
        .unwrap();
        Self { dir, name }
    }

    fn env(&self, command: &mut Command) {
        command
            .env("IMUX_DIR", self.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION");
    }

    fn id(&self) -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command.arg("id");
        self.env(&mut command);
        let out = command.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// `imux-mesh stream ARGS`, started.
    fn stream(&self, args: &[&str]) -> std::process::Child {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command
            .arg("stream")
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        self.env(&mut command);
        command.spawn().unwrap()
    }

    /// `imux-mesh -t SESSION ARGS`, run to its end.
    fn mesh(&self, args: &[&str]) -> std::process::Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command.args(["-t", self.name]).args(args);
        self.env(&mut command);
        command.output().unwrap()
    }

    /// The audit log, once `done` holds of it, or after ten seconds: it is
    /// written a moment after what it says.
    fn audit(&self, done: impl Fn(&str) -> bool) -> String {
        let mut log = String::new();
        for _ in 0..100 {
            log = String::from_utf8(self.mesh(&["audit"]).stdout).unwrap();
            if done(&log) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        log
    }

    fn imux(&self, args: &[&str]) -> std::process::Output {
        let mut command = Command::new(imux_bin());
        command.args(args);
        self.env(&mut command);
        command.output().unwrap()
    }

    fn call(&self, method: &str, params: &str) -> Result<Value, String> {
        let out = self.imux(&["call", "-t", self.name, method, params]);
        if out.status.success() {
            let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
            Ok(answer)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Calls `method` until `done` holds of its answer, for up to twenty
    /// seconds.
    fn until(
        &self,
        method: &str,
        params: &str,
        done: impl Fn(&Result<Value, String>) -> bool,
    ) -> Result<Value, String> {
        let mut last = Err(String::new());
        for _ in 0..200 {
            last = self.call(method, params);
            if done(&last) {
                return last;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("{} {method} {params}: {last:?}", self.name);
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.imux(&["kill", "-t", self.name]);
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
fn two_sessions_call_each_other_within_their_roles() {
    let (a, b) = (Node::new("mesha"), Node::new("meshb"));
    let (a_id, b_id) = (a.id(), b.id());
    let (a_port, b_port) = (port(), port());
    let addr = |port: u16| format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    // a is an operator on b; b is a viewer on a (its role unsaid).
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\naddr = [\"{}\"]\n",
            addr(a_port),
            addr(b_port)
        ),
    )
    .unwrap();
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\nsubscribe = [\"message\"]\n[peer.a]\nid = \"{a_id}\"\nrole = \"operator\"\npublish = [\"message\"]\naddr = [\"{}\"]\n",
            addr(b_port),
            addr(a_port)
        ),
    )
    .unwrap();
    for node in [&a, &b] {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        let peers = node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        });
        assert_eq!(peers.unwrap()["peers"].as_array().unwrap().len(), 1);
    }

    // a, an operator on b, types into b's pane; b's pane shows it.
    let typed = a.until(
        "mesh.call",
        r#"{"node":"b","method":"pane.type","params":{"text":"echo typed-from-a\n"}}"#,
        Result::is_ok,
    );
    let pane = typed.unwrap()["pane"].clone();
    let _ = b.until("pane.read", &format!("{{\"pane\":{pane}}}"), |read| {
        read.as_ref()
            .is_ok_and(|read| read["text"].as_str().unwrap().contains("\ntyped-from-a"))
    });

    // b, a viewer on a, reads a's panes; its typing is refused by a's
    // session, and a's audit log says so.
    let panes = b
        .call("mesh.call", r#"{"node":"a","method":"pane.list"}"#)
        .unwrap();
    assert!(!panes.as_array().unwrap().is_empty(), "{panes}");
    let refused = b
        .call(
            "mesh.call",
            r#"{"node":"a","method":"pane.type","params":{"text":"rm -rf ~\n"}}"#,
        )
        .unwrap_err();
    assert!(refused.contains("needs the operator role"), "{refused}");
    let log = a.audit(|log| log.contains("\"pane.type\""));
    assert!(
        log.lines()
            .any(|line| line.contains("\"pane.type\"") && line.contains("failed")),
        "{log}"
    );
    assert!(!log.contains("rm -rf"), "nothing typed is kept");

    // A peer not in mesh.toml is no one to call.
    assert!(
        a.call("mesh.call", r#"{"node":"c","method":"pane.list"}"#)
            .unwrap_err()
            .contains("no such peer")
    );

    // Streams: b watches a pane of a's as its program writes.
    let out = a.imux(&[
        "open",
        "-t",
        a.name,
        "--",
        "sh",
        "-c",
        "sleep 2; echo streamed-out; sleep 30",
    ]);
    let pane = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let mut watching = b.stream(&["a", "-p", &pane]);
    let mut stdout = watching.stdout.take().unwrap();
    let seen = std::thread::spawn(move || {
        use std::io::Read as _;
        let (mut seen, mut buffer) = (Vec::new(), [0; 4096]);
        while let Ok(read) = stdout.read(&mut buffer) {
            if read == 0 {
                break;
            }
            seen.extend_from_slice(&buffer[..read]);
            if String::from_utf8_lossy(&seen).contains("streamed-out") {
                return true;
            }
        }
        false
    });
    let found = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        seen.is_finished()
    });
    let _ = watching.kill();
    let _ = watching.wait();
    assert!(found && seen.join().unwrap(), "b never saw a's pane write");

    // b may not type into a's panes by a stream either.
    let refused = b.stream(&["a", "input"]).wait_with_output().unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("operator"),
        "{refused:?}"
    );

    // a, an operator on b, types into b's pane through one.
    let mut typing = a.stream(&["b", "-p", &pane_b(&b), "input"]);
    {
        use std::io::Write as _;
        let mut stdin = typing.stdin.take().unwrap();
        stdin.write_all(b"echo via-stream\n").unwrap();
    }
    assert!(typing.wait().unwrap().success());
    b.until(
        "pane.read",
        &format!("{{\"pane\":{}}}", pane_b(&b)),
        |read| {
            read.as_ref()
                .is_ok_and(|read| read["text"].as_str().unwrap().contains("\nvia-stream"))
        },
    )
    .unwrap();

    // b's person is told of a's typing, once for the pane however it came,
    // and of what a says to every node.
    a.call("mesh.say", r#"{"text":"deploying at 5"}"#).unwrap();
    let listed = b.until("notice.list", "{}", |listed| {
        listed
            .as_ref()
            .is_ok_and(|listed| listed.to_string().contains("mesh: a says: deploying at 5"))
    });
    let listed = listed.unwrap();
    let typing: Vec<&Value> = listed["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|notice| notice["text"].as_str().unwrap().contains("types into"))
        .collect();
    assert_eq!(typing.len(), 1, "{listed}");
    assert_eq!(
        typing[0]["text"],
        format!("mesh: a types into pane {}", pane_b(&b))
    );

    // A command run there as ssh runs one: its output here, its code.
    let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
    command.args(["run", "b", "--", "sh", "-c", "echo ran-on-b; exit 3"]);
    a.env(&mut command);
    let ran = command.output().unwrap();
    assert!(
        String::from_utf8_lossy(&ran.stdout).contains("ran-on-b"),
        "{ran:?}"
    );
    assert_eq!(ran.status.code(), Some(3), "{ran:?}");
    // With --tty and its stdin still open (a pane's), it ends with its
    // program all the same.
    let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
    command
        .args(["run", "--tty", "b", "--", "sh", "-c", "exit 4"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());
    a.env(&mut command);
    let mut running = command.spawn().unwrap();
    let held = running.stdin.take();
    let code = (0..200).find_map(|_| {
        std::thread::sleep(Duration::from_millis(100));
        running.try_wait().unwrap().map(|status| status.code())
    });
    drop(held);
    if code.is_none() {
        let _ = running.kill();
    }
    let _ = running.wait();
    assert_eq!(code, Some(Some(4)), "run --tty never ended");

    // With --tty, the pane there follows this terminal's size: run in a
    // pane of a's, which is resized (no client draws either).
    let watcher = a
        .call(
            "pane.open",
            &serde_json::json!({
                "command": [env!("CARGO_BIN_EXE_imux-mesh"), "run", "--tty", "b", "--",
                    "sh", "-c", "trap 'stty size' WINCH; stty size; while :; do sleep 0.1; done"],
                "size": [24, 80],
            })
            .to_string(),
        )
        .unwrap()["pane"]
        .to_string();
    let read_watcher = |text: &'static str| {
        a.until("pane.read", &format!("{{\"pane\":{watcher}}}"), |read| {
            read.as_ref()
                .is_ok_and(|read| read["text"].as_str().unwrap().contains(text))
        })
    };
    read_watcher("24 80").unwrap();
    a.call(
        "pane.resize",
        &format!("{{\"pane\":{watcher},\"size\":[30,100]}}"),
    )
    .unwrap();
    read_watcher("30 100").unwrap();
    a.call("pane.close", &format!("{{\"pane\":{watcher}}}"))
        .unwrap();

    // Every run is a connection of a's key: each closes its own as it
    // ends, so more runs than b lets a peer hold at once
    // (imux_mesh::MOST_PER_PEER) still each get one.
    let run = |n: usize| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command
            .args(["run", "b", "--", "echo", &format!("run-{n}")])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        a.env(&mut command);
        command.spawn().unwrap()
    };
    let ran = |child: std::process::Child, n: usize| {
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success()
                && String::from_utf8_lossy(&out.stdout).contains(&format!("run-{n}")),
            "run {n}: {out:?}"
        );
    };
    let most = usize::try_from(imux_mesh::MOST_PER_PEER).unwrap();
    for n in 0..=most + 1 {
        ran(run(n), n);
    }
    // Runs at once: their streams reach b together, each taken (none
    // dropped as the one before it waits to be); each one stream, not a
    // call a step, so pairs back to back stay within b's rate.
    for pair in 0..3 {
        let (first, second) = (run(10 + 2 * pair), run(11 + 2 * pair));
        ran(first, 10 + 2 * pair);
        ran(second, 11 + 2 * pair);
    }

    // Those went through a's own node, at its door. So does one that names
    // that node's configuration or key itself: a second node of one key
    // would take the first's place at a relay. Another file is a node of
    // its own's, which says there are two.
    assert!(a.dir.join("run/mesha.mesh").exists(), "a's door");
    let (file, key) = (a.dir.join("config/imux/mesh.toml"), a.dir.join("a.key"));
    let other = a.dir.join("other.toml");
    std::fs::copy(&file, &other).unwrap();
    let exported = a.mesh(&["key", "export", key.to_str().unwrap()]);
    assert!(exported.status.success(), "{exported:?}");
    let nodes = |log: &str| log.matches("own-node").count();
    for (flag, named, twin) in [
        ("--config", &file, false),
        ("--key", &key, false),
        ("--config", &other, true),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command
            .arg(flag)
            .arg(named)
            .args(["run", "b", "--", "echo", "own-node"]);
        a.env(&mut command);
        let ran = command.output().unwrap();
        assert!(
            ran.status.success() && nodes(&String::from_utf8_lossy(&ran.stdout)) == 1,
            "{flag}: {ran:?}"
        );
        let said = String::from_utf8_lossy(&ran.stderr).contains("has this key too");
        assert_eq!(said, twin, "{flag} {}: {ran:?}", named.display());
    }

    // A run whose command goes (killed here) has its pane there closed.
    let count = |answer: &Result<Value, String>| {
        answer
            .as_ref()
            .map_or(0, |panes| panes.as_array().map_or(0, Vec::len))
    };
    // The runs before it closed (each pane 200 ms after its exit): b's
    // own pane alone.
    let before = 1;
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before);
    let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
    command
        .args(["run", "b", "--", "sleep", "60"])
        .stdout(std::process::Stdio::null());
    a.env(&mut command);
    let mut running = command.spawn().unwrap();
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before + 1);
    running.kill().unwrap();
    let _ = running.wait();
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before);

    // Interrupted (Ctrl+C), a run exits as a shell's (130), its pane
    // there closed.
    let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
    command
        .args(["run", "b", "--", "sleep", "60"])
        .stdout(std::process::Stdio::null());
    a.env(&mut command);
    let mut running = command.spawn().unwrap();
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before + 1);
    let interrupted = Command::new("kill")
        .args(["-INT", &running.id().to_string()])
        .status()
        .unwrap();
    assert!(interrupted.success());
    assert_eq!(running.wait().unwrap().code(), Some(130));
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before);

    // A run whose command is killed while a frame to it waits (its
    // output read by no one) has its pane closed all the same.
    let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
    command
        .args(["run", "b", "--", "yes"])
        .stdout(std::process::Stdio::piped());
    a.env(&mut command);
    let mut running = command.spawn().unwrap();
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before + 1);
    std::thread::sleep(Duration::from_secs(1));
    running.kill().unwrap();
    let _ = running.wait();
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before);

    // A reader slower than the program loses nothing: the program is held
    // back, as a pipe holds back its writer.
    let lines = 300_000;
    let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
    command
        .args(["run", "b", "--", "seq", "1", &lines.to_string()])
        .stdout(std::process::Stdio::piped());
    a.env(&mut command);
    let mut running = command.spawn().unwrap();
    let mut stdout = running.stdout.take().unwrap();
    std::thread::sleep(Duration::from_secs(4));
    let mut text = String::new();
    {
        use std::io::Read as _;
        stdout.read_to_string(&mut text).unwrap();
    }
    let status = running.wait().unwrap();
    assert!(status.success(), "{status:?}");
    let last = text.lines().filter(|line| !line.trim().is_empty()).count();
    assert_eq!(last, lines, "every line: {}", text.len());

    // The tree: a feed pane listing the peers, connected or not.
    a.call("command.mesh", "{}").unwrap();
    let tree = a.call("pane.list", "{}").unwrap();
    let tree = tree
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["title"] == "mesh")
        .map_or_else(
            || panic!("no tree in {tree}"),
            |listed| listed["pane"].clone(),
        );
    a.until("pane.read", &format!("{{\"pane\":{tree}}}"), |read| {
        read.as_ref().is_ok_and(|read| {
            let text = read["text"].as_str().unwrap();
            text.contains("untagged") && text.contains(" b ")
        })
    })
    .unwrap();

    // Keys in it: down to b, opened: b's panes, asked of b.
    a.call(
        "pane.keys",
        &format!("{{\"pane\":{tree},\"keys\":[\"j\",\"Return\"]}}"),
    )
    .unwrap();
    a.until("pane.read", &format!("{{\"pane\":{tree}}}"), |read| {
        read.as_ref()
            .is_ok_and(|read| read["text"].as_str().unwrap().contains("▾ ● b"))
    })
    .unwrap();
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn a_node_asked_to_end_leaves_and_takes_its_door_away_at_once() {
    let a = Node::new("meshterm");
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!("listen = [\"/ip4/127.0.0.1/udp/{}/quic-v1\"]\n", port()),
    )
    .unwrap();
    assert!(
        a.imux(&["new", "-s", a.name, "-d", "--", "sh"])
            .status
            .success()
    );
    let _ = a.until("mesh.peers", "{}", |answer| {
        answer
            .as_ref()
            .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
    });
    let door = a.dir.join("run/meshterm.mesh");
    assert!(door.exists(), "its door");
    let pid = node_pid(&a);
    let asked = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .unwrap();
    assert!(asked.success());
    // Within the 2 s a session gives it: gone, its door with it.
    let gone = (0..20).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        !std::path::Path::new(&format!("/proc/{pid}")).exists()
            || std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|stat| stat.contains(") Z "))
    });
    assert!(gone, "still running");
    assert!(!door.exists(), "its door taken away");
}

/// A session ended (`imux kill`, a container stopped) ends its node
/// properly whichever it notices first, the signal or its session gone:
/// its peers are told it went and see it gone at once, not when the
/// connection times out. On one machine a port closed is said at once
/// anyway; a container stopped, its network gone with it, says nothing,
/// and only the node's own close tells its peers (examples/cluster shows
/// it: a node stopped leaves the host's tree at once).
#[test]
fn a_node_whose_session_ends_is_seen_gone_by_its_peers_at_once() {
    let (a, b) = (Node::new("meshgonea"), Node::new("meshgoneb"));
    let (a_id, b_id) = (a.id(), b.id());
    let (a_port, b_port) = (port(), port());
    let addr = |port: u16| format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    for (node, port, peer, id, peer_port) in [
        (&a, a_port, "b", &b_id, b_port),
        (&b, b_port, "a", &a_id, a_port),
    ] {
        std::fs::write(
            node.dir.join("config/imux/mesh.toml"),
            format!(
                "listen = [\"{}\"]\n[peer.{peer}]\nid = \"{id}\"\naddr = [\"{}\"]\n",
                addr(port),
                addr(peer_port)
            ),
        )
        .unwrap();
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
    }
    let connected = |answer: &Result<Value, String>, up: bool| {
        answer
            .as_ref()
            .is_ok_and(|peers| peers["peers"][0]["connected"] == up)
    };
    // A call made: the two connected.
    let _ = a.until(
        "mesh.call",
        r#"{"node":"b","method":"pane.list"}"#,
        Result::is_ok,
    );
    let _ = a.until("mesh.peers", "{}", |answer| connected(answer, true));
    assert!(b.imux(&["kill", "-t", b.name]).status.success());
    // Well inside QUIC's idle timeout (10 s and more): told, not timed out.
    let since = std::time::Instant::now();
    let _ = a.until("mesh.peers", "{}", |answer| connected(answer, false));
    assert!(
        since.elapsed() < Duration::from_secs(4),
        "seen gone after {:?}",
        since.elapsed()
    );
}

/// The process of `node`'s session's mesh node: a process of imux's
/// (`imux mesh`, run by its session) whose environment names its folder.
fn node_pid(node: &Node) -> u32 {
    let theirs = node.dir.display().to_string();
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .find(|pid| {
            let words = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let words: Vec<&[u8]> = words.split(|byte| *byte == 0).collect();
            let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
            let mesh = match words.as_slice() {
                [program, word, ..] => {
                    String::from_utf8_lossy(program).ends_with("imux-mesh") || *word == b"mesh"
                }
                _ => false,
            };
            mesh && String::from_utf8_lossy(&environ).contains(&theirs)
        })
        .unwrap()
}

/// Sends `signal` to process `pid`.
fn signal(signal: &str, pid: u32) {
    let sent = Command::new("kill")
        .args([&format!("-{signal}"), &pid.to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn a_run_over_tcp_is_byte_exact_and_ends_when_its_node_does() {
    let (a, b) = (Node::new("meshtcpa"), Node::new("meshtcpb"));
    let (a_id, b_id) = (a.id(), b.id());
    let tcp = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let (a_port, b_port) = (tcp(), tcp());
    let addr = tcp_at;
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\naddr = [\"{}\"]\n",
            addr(a_port),
            addr(b_port)
        ),
    )
    .unwrap();
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.a]\nid = \"{a_id}\"\nrole = \"operator\"\naddr = [\"{}\"]\n",
            addr(b_port),
            addr(a_port)
        ),
    )
    .unwrap();
    for node in [&a, &b] {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        })
        .unwrap();
    }
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command
            .arg("run")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        a.env(&mut command);
        command
    };

    // Its output as the program wrote it: no `\r` added, nothing the
    // terminal there answered echoed into it.
    let ran = run(&[
        "b",
        "--",
        "sh",
        "-c",
        "printf 'one\\ntwo\\r\\nthree\\033[c'; sleep 1; printf 'four\\n'",
    ])
    .output()
    .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "one\ntwo\r\nthree\x1b[cfour\n",
        "{ran:?}"
    );

    // Killed by a signal there: 128 and the signal, as a shell says it.
    let ran = run(&["b", "--", "sh", "-c", "kill -9 $$"])
        .output()
        .unwrap();
    assert_eq!(ran.status.code(), Some(137), "{ran:?}");

    // A folder that is not there is refused, never the home folder.
    let ran = run(&["--cwd", "/no/such/folder", "b", "--", "pwd"])
        .output()
        .unwrap();
    assert!(!ran.status.success(), "{ran:?}");
    assert!(
        String::from_utf8_lossy(&ran.stderr).contains("no such folder: /no/such/folder"),
        "{ran:?}"
    );

    let count = |answer: &Result<Value, String>| {
        answer
            .as_ref()
            .map_or(0, |panes| panes.as_array().map_or(0, Vec::len))
    };
    let before = 1;
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before);

    // Its node stopped (nothing on TCP says so): the run gives up on it
    // within three of its empty frames' times, not never.
    let mut running = run(&["b", "--", "sleep", "100"]).spawn().unwrap();
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before + 1);
    std::thread::sleep(Duration::from_secs(1));
    let node = node_pid(&b);
    signal("STOP", node);
    let since = std::time::Instant::now();
    let ended = (0..250).find_map(|_| {
        std::thread::sleep(Duration::from_millis(100));
        running.try_wait().unwrap()
    });
    signal("CONT", node);
    if ended.is_none() {
        let _ = running.kill();
    }
    let out = running.wait_with_output().unwrap();
    assert!(
        ended.is_some_and(|status| !status.success()) && since.elapsed() < Duration::from_secs(20),
        "{ended:?} after {:?}: {out:?}",
        since.elapsed()
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no word from the node"),
        "{out:?}"
    );
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before);

    // Its node killed mid-run: its session closes the pane, the program
    // with it, rather than leave it running for no one.
    let mut running = run(&["b", "--", "sleep", "100"]).spawn().unwrap();
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before + 1);
    signal("KILL", node_pid(&b));
    let _ = b.until("pane.list", "{}", |panes| count(panes) == before);
    let _ = running.kill();
    let _ = running.wait();
}

/// The first pane of `node`'s session.
fn pane_b(node: &Node) -> String {
    node.call("pane.list", "{}").unwrap()[0]["pane"].to_string()
}

/// The `imux` processes `node`'s mesh node started whose words include
/// all of `words` (`["channel"]`: channels' session sides).
fn children_of(node: &Node, words: &[&str]) -> usize {
    let parent = node_pid(node).to_string();
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            // The parent: the fourth field, after the name in brackets.
            let ppid = stat
                .rsplit_once(") ")
                .and_then(|(_, rest)| rest.split(' ').nth(1));
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            let cmdline: Vec<String> = cmdline
                .split(|byte| *byte == 0)
                .map(|word| String::from_utf8_lossy(word).into_owned())
                .collect();
            ppid == Some(parent.as_str())
                && words.iter().all(|word| cmdline.iter().any(|it| it == word))
                && !stat.contains(") Z ")
        })
        .count()
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn a_viewer_starts_no_more_than_its_most_of_imux_processes_on_a_node() {
    let (a, b) = (Node::new("meshcapa"), Node::new("meshcapb"));
    let (a_id, b_id) = (a.id(), b.id());
    let (a_port, b_port) = (port(), port());
    let addr = |port: u16| format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\naddr = [\"{}\"]\n",
            addr(a_port),
            addr(b_port)
        ),
    )
    .unwrap();
    // a is a viewer on b.
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.a]\nid = \"{a_id}\"\naddr = [\"{}\"]\n",
            addr(b_port),
            addr(a_port)
        ),
    )
    .unwrap();
    for node in [&a, &b] {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        })
        .unwrap();
    }
    let _ = a.until(
        "mesh.call",
        r#"{"node":"b","method":"pane.list"}"#,
        Result::is_ok,
    );
    let spawn = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        a.env(&mut command);
        command.spawn().unwrap()
    };
    // Forty commands each holding a channel (or a stream) open: those
    // past the most refused, every one held open counted.
    let held = |opened: &mut Vec<std::process::Child>, most: usize, words: &[&str]| {
        let mut refused = Vec::new();
        for _ in 0..300 {
            for child in opened.iter_mut() {
                if child.stderr.is_some() && child.try_wait().unwrap().is_some() {
                    let mut why = String::new();
                    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut why)
                        .unwrap();
                    refused.push(why);
                }
            }
            if refused.len() >= opened.len() - most && children_of(&b, words) >= most {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(refused.len(), opened.len() - most, "{refused:?}");
        assert!(
            refused.iter().all(|why| why.contains("busy")),
            "{refused:?}"
        );
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(children_of(&b, words), most);
        for mut child in opened.drain(..) {
            let _ = child.kill();
            let _ = child.wait();
        }
    };
    let mut opened: Vec<_> = (0..40)
        .map(|n| spawn(&["channel", "b", &format!("t{n}")]))
        .collect();
    held(&mut opened, 16, &["channel"]);
    let mut opened: Vec<_> = (0..40).map(|_| spawn(&["stream", "b", "output"])).collect();
    held(&mut opened, 32, &["stream", "output"]);
    // The streams' given back as they close: one more opens.
    let mut more = spawn(&["stream", "b", "output"]);
    std::thread::sleep(Duration::from_secs(2));
    assert!(more.try_wait().unwrap().is_none(), "refused once closed");
    let _ = more.kill();
    let _ = more.wait();
}

#[test]
fn an_operator_has_no_more_than_its_most_of_runs_going_on_a_node() {
    let (a, b) = (Node::new("meshruna"), Node::new("meshrunb"));
    let (a_id, b_id) = (a.id(), b.id());
    let (a_port, b_port) = (port(), port());
    let addr = |port: u16| format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\naddr = [\"{}\"]\n",
            addr(a_port),
            addr(b_port)
        ),
    )
    .unwrap();
    // a is an operator on b.
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.a]\nid = \"{a_id}\"\nrole = \"operator\"\naddr = [\"{}\"]\n",
            addr(b_port),
            addr(a_port)
        ),
    )
    .unwrap();
    for node in [&a, &b] {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        })
        .unwrap();
    }
    let _ = a.until(
        "mesh.call",
        r#"{"node":"b","method":"pane.list"}"#,
        Result::is_ok,
    );
    let count = |answer: &Result<Value, String>| {
        answer
            .as_ref()
            .map_or(0, |panes| panes.as_array().map_or(0, Vec::len))
    };
    // Twenty-four runs at once, each a pane there while it runs: those
    // past the most refused as busy, within its rate of calls.
    let mut runs: Vec<std::process::Child> = (0..24)
        .map(|_| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
            command
                .args(["run", "b", "--", "sleep", "60"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped());
            a.env(&mut command);
            command.spawn().unwrap()
        })
        .collect();
    let mut refused = Vec::new();
    for _ in 0..300 {
        for run in &mut runs {
            if run.stderr.is_some() && run.try_wait().unwrap().is_some() {
                let mut why = String::new();
                std::io::Read::read_to_string(&mut run.stderr.take().unwrap(), &mut why).unwrap();
                refused.push(why);
            }
        }
        if refused.len() >= 8 && count(&b.call("pane.list", "{}")) > 16 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(500));
    let panes = count(&b.call("pane.list", "{}"));
    for mut run in runs {
        let _ = run.kill();
        let _ = run.wait();
    }
    assert_eq!(refused.len(), 8, "{refused:?}");
    assert!(
        refused.iter().all(|why| why.contains("busy")),
        "{refused:?}"
    );
    assert_eq!(panes, 1 + 16);
}

/// On a private network the invited side shows its key too, or no node
/// would answer it.
#[test]
fn an_invitation_is_accepted_on_a_private_network() {
    let (a, b) = (Node::new("pnetinva"), Node::new("pnetinvb"));
    let key = a.mesh(&["pnet-key"]);
    assert!(key.status.success(), "{key:?}");
    for node in [&a, &b] {
        let file = node.dir.join("swarm.key");
        std::fs::write(&file, &key.stdout).unwrap();
        std::fs::write(
            node.dir.join("config/imux/mesh.toml"),
            format!(
                "pnet = \"{}\"\nlisten = [\"/ip4/127.0.0.1/udp/{}/quic-v1\"]\n",
                file.display(),
                port()
            ),
        )
        .unwrap();
        let new = node.imux(&["new", "-s", node.name, "-d", "--", "sh"]);
        assert!(new.status.success(), "{new:?}");
        let _ = node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        });
    }
    let invited = a.mesh(&["invite", "b"]);
    assert!(invited.status.success(), "{invited:?}");
    let code = String::from_utf8(invited.stdout).unwrap();
    let accepted = b.mesh(&["accept", code.trim(), "--name", "a"]);
    assert!(accepted.status.success(), "{accepted:?}");
}

#[test]
fn an_invitation_makes_two_nodes_peers_each_with_the_role_its_side_gave() {
    let (a, b) = (Node::new("invitea"), Node::new("inviteb"));
    let (a_id, b_id) = (a.id(), b.id());
    let addr = |port: u16| format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    // Neither knows the other: each only listens.
    for node in [&a, &b] {
        std::fs::write(
            node.dir.join("config/imux/mesh.toml"),
            format!("listen = [\"{}\"]\n", addr(port())),
        )
        .unwrap();
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        let _ = node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        });
    }

    // a invites b as an operator; b accepts, giving a the viewer's role.
    let invited = a.mesh(&["invite", "b", "--role", "operator"]);
    assert!(invited.status.success(), "{invited:?}");
    let code = String::from_utf8(invited.stdout).unwrap().trim().to_owned();
    assert!(code.starts_with("imux-invite-1:"), "{code}");
    // A role there is none of is refused before the code, good once, is used.
    let refused = b.mesh(&["accept", &code, "--name", "a", "--role", "oprator"]);
    assert!(!refused.status.success(), "{refused:?}");
    let accepted = b.mesh(&["accept", &code, "--name", "a"]);
    assert!(accepted.status.success(), "{accepted:?}");
    let accepted: Value = serde_json::from_slice(&accepted.stdout).unwrap();
    assert_eq!(accepted["id"], a_id.as_str(), "{accepted}");
    assert_eq!(accepted["you"], "b", "{accepted}");

    // Accepted again under another name: refused, that peer named.
    let twice = a.mesh(&["invite", "b2", "--role", "operator"]);
    assert!(twice.status.success(), "{twice:?}");
    let twice = String::from_utf8(twice.stdout).unwrap();
    let refused = b.mesh(&["accept", twice.trim(), "--name", "other"]);
    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("already, a:"),
        "{refused:?}"
    );

    // Each has the other, with the role its own side gave.
    let peer = |node: &Node, name: &str| {
        node.until("mesh.peers", "{}", |answer| {
            answer.as_ref().is_ok_and(|peers| {
                peers["peers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|peer| peer["peer"] == name)
            })
        })
        .unwrap()["peers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|peer| peer["peer"] == name)
            .unwrap()
            .clone()
    };
    let b_at_a = peer(&a, "b");
    assert_eq!(b_at_a["id"], b_id.as_str(), "{b_at_a}");
    assert_eq!(b_at_a["role"], "operator", "{b_at_a}");
    let a_at_b = peer(&b, "a");
    assert_eq!(a_at_b["id"], a_id.as_str(), "{a_at_b}");
    assert_eq!(a_at_b["role"], "viewer", "{a_at_b}");

    // And they call each other: a reads b's panes; b types into a's.
    let panes = a.until(
        "mesh.call",
        r#"{"node":"b","method":"pane.list"}"#,
        Result::is_ok,
    );
    let panes = panes.unwrap();
    assert!(!panes.as_array().unwrap().is_empty(), "{panes}");
    b.until(
        "mesh.call",
        r#"{"node":"a","method":"pane.type","params":{"text":"echo invited\n"}}"#,
        Result::is_ok,
    )
    .unwrap();

    // The code worked once.
    let again = b.mesh(&["accept", &code, "--name", "a"]);
    assert!(!again.status.success(), "{again:?}");
    assert!(
        String::from_utf8_lossy(&again.stderr).contains("no invitation waits"),
        "{again:?}"
    );
}

#[test]
fn an_enrollment_code_gets_a_server_its_certificate_once_and_it_joins_the_fleet() {
    let (a, b) = (Node::new("issuer"), Node::new("enrolled"));
    let (a_id, b_id) = (a.id(), b.id());
    let addr = |port: u16| format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    // a: the fleet's CA made, and a node certificate of its own from it;
    // it takes the certificates of nodes tagged web.
    let ca = a.dir.join("ca");
    let ca = ca.to_str().unwrap();
    // The fleet's CA first, its root a file; the issuing CA under the
    // same root. Alone, --issuing makes no root of its own.
    let fleet = a.dir.join("fleet");
    let fleet = fleet.to_str().unwrap();
    let alone = a.mesh(&["ca", "init", "--dir", ca, "--issuing"]);
    assert!(!alone.status.success(), "no root named: {alone:?}");
    assert!(a.mesh(&["ca", "init", "--dir", fleet]).status.success());
    let root_key = format!("{fleet}/root.key");
    let made = a.mesh(&[
        "ca",
        "init",
        "--dir",
        ca,
        "--issuing",
        "--root-key",
        &root_key,
    ]);
    assert!(made.status.success(), "{made:?}");
    assert!(
        !a.dir.join("ca/root.key").exists(),
        "no root made in the issuing folder"
    );
    let made = String::from_utf8(made.stdout).unwrap();
    let root = made
        .lines()
        .find_map(|line| line.strip_prefix("root = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap()
        .to_owned();
    let signed = a.mesh(&[
        "ca", "sign", "--dir", fleet, "node", "hub", "--key", &a_id, "--role", "admin",
    ]);
    assert!(signed.status.success(), "{signed:?}");
    let chain = a.dir.join("hub.chain");
    std::fs::write(&chain, &signed.stdout).unwrap();
    // The network is a private one: b, which has only the code, is given
    // its key as it joins.
    let made = a.mesh(&["pnet-key"]);
    let path = a.dir.join("swarm.key");
    std::fs::write(&path, &made.stdout).unwrap();
    let private = format!("pnet = {}\n", Value::from(path.to_str().unwrap()));
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "{private}listen = [\"{}\"]\n[ca]\nroot = \"{root}\"\nmost = \"operator\"\ntags = [\"web\"]\nchain = {}\nissue = {}\n",
            addr(port()),
            Value::from(chain.to_str().unwrap()),
            Value::from(ca),
        ),
    )
    .unwrap();
    // b: no network, no CA; only listens.
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!("listen = [\"{}\"]\n", addr(port())),
    )
    .unwrap();
    for node in [&a, &b] {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        let _ = node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        });
    }

    // a makes two codes; b joins with the first.
    let codes = a.mesh(&[
        "admit", "web", "--count", "2", "--tags", "web", "--role", "operator",
    ]);
    assert!(codes.status.success(), "{codes:?}");
    let codes = String::from_utf8(codes.stdout).unwrap();
    let codes: Vec<(&str, &str)> = codes
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    assert_eq!(
        codes.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        ["web-1", "web-2"]
    );
    let code = codes[0].1;
    assert!(code.starts_with("imux-enroll-1:"), "{code}");
    let enrolled = b.mesh(&["join", code]);
    assert!(enrolled.status.success(), "{enrolled:?}");
    let enrolled: Value = serde_json::from_slice(&enrolled.stdout).unwrap();
    assert_eq!(enrolled["name"], "web-1", "{enrolled}");
    assert_eq!(enrolled["tags"], serde_json::json!(["web"]), "{enrolled}");
    assert_eq!(enrolled["issuer"], a_id.as_str(), "{enrolled}");

    // b's network: the root, its chain for its own key, the issuer.
    let config = b.call("mesh.config", "{}").unwrap();
    let ca_said = &config["config"]["ca"];
    assert_eq!(ca_said["root"], root.as_str(), "{config}");
    assert_eq!(ca_said["issuer"], a_id.as_str(), "{config}");
    assert!(config["config"]["pnet"].is_string(), "{config}");
    let kept = ca_said["chain"].as_str().unwrap().strip_prefix("kept:");
    let kept = kept.unwrap().to_owned();
    let records = Records::of(&b.dir.join("state/imux/mesh"), |state| {
        Some(Keychain::Folder(state.parent()?.join("keychain")))
    });
    let chain = records.chain(&kept).unwrap().unwrap();
    let chain = imux_mesh::cert::chain_from_text(&chain).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let grant = imux_mesh::cert::check(
        &chain,
        &imux_mesh::cert::key_from_text(&root).unwrap(),
        &b_id.parse().unwrap(),
        now,
        &|_, _| false,
    )
    .unwrap();
    assert_eq!(grant.name, "web-1");

    // a takes b by its certificate: it calls b as web-1.
    let panes = a.until(
        "mesh.call",
        r#"{"node":"web-1","method":"pane.list"}"#,
        Result::is_ok,
    );
    assert!(
        !panes.unwrap().as_array().unwrap().is_empty(),
        "a calls web-1"
    );

    // The code worked once.
    let again = b.mesh(&["enroll", code]);
    assert!(!again.status.success(), "{again:?}");
    // (Not even answered: its network is a private one.)

    // b's chain due (two of its three days gone): b asks its issuer, which
    // signs it again, the same name and tags, three days from now.
    let issuing = imux_mesh::config::key(&a.dir.join("ca/ca.key")).unwrap();
    let ca_cert = std::fs::read_to_string(a.dir.join("ca/ca.cert")).unwrap();
    let b_key = imux_mesh::cert::key_from_text(&b_id).unwrap();
    let mut body = imux_mesh::cert::body(
        imux_mesh::cert::Kind::Node,
        "web-1",
        &b_key,
        "operator",
        now,
        1,
    );
    body.tags = vec!["web".to_owned()];
    body.not_before = now - 2 * 86_400;
    let due = imux_mesh::cert::Cert::sign(&body, &issuing).unwrap();
    records
        .keep_chain(&kept, &format!("{}\n{}", due.to_text(), ca_cert.trim()))
        .unwrap();
    b.call("mesh.reload", "{}").unwrap();
    let since = std::time::Instant::now();
    let renewed = loop {
        let chain =
            imux_mesh::cert::chain_from_text(&records.chain(&kept).unwrap().unwrap()).unwrap();
        let body = chain[0].body().unwrap();
        if body.not_before >= now - 60 {
            break body;
        }
        assert!(
            since.elapsed() < std::time::Duration::from_secs(30),
            "never renewed"
        );
        std::thread::sleep(std::time::Duration::from_millis(250));
    };
    assert_eq!(renewed.name, "web-1");
    assert_eq!(renewed.tags, ["web"]);
    assert_eq!(renewed.role, "operator");
    assert!(
        renewed.not_after - renewed.not_before >= 3 * 86_400,
        "{renewed:?}"
    );
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn files_go_both_ways_only_inside_a_shared_folder_and_only_what_changed() {
    let (a, b) = (Node::new("filesa"), Node::new("filesb"));
    let (a_id, b_id) = (a.id(), b.id());
    let tcp = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let (a_port, b_port) = (tcp(), tcp());
    let addr = tcp_at;
    let shared = b.dir.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(b.dir.join("secret"), "not shared").unwrap();
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\naddr = [\"{}\"]\n",
            addr(a_port),
            addr(b_port)
        ),
    )
    .unwrap();
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[files]\nfolders = [\"{}\"]\n[peer.a]\nid = \"{a_id}\"\nrole = \"admin\"\naddr = [\"{}\"]\n",
            addr(b_port),
            shared.display(),
            addr(a_port)
        ),
    )
    .unwrap();
    for node in [&a, &b] {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        })
        .unwrap();
    }
    // A folder of a's, pushed into b's shared folder.
    let src = a.dir.join("build");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    let big: Vec<u8> = (0..400_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    std::fs::write(src.join("big.bin"), &big).unwrap();
    std::fs::write(src.join("sub/note.txt"), "hello from a").unwrap();
    let push = a.mesh(&[
        "cp",
        &src.display().to_string(),
        &format!("b:{}", shared.display()),
    ]);
    assert!(push.status.success(), "{push:?}");
    assert_eq!(std::fs::read(shared.join("build/big.bin")).unwrap(), big);
    assert_eq!(
        std::fs::read_to_string(shared.join("build/sub/note.txt")).unwrap(),
        "hello from a"
    );
    // Again: nothing sent, all of it there.
    let again = a.mesh(&[
        "cp",
        &src.display().to_string(),
        &format!("b:{}", shared.display()),
    ]);
    assert!(again.status.success(), "{again:?}");
    assert!(
        String::from_utf8_lossy(&again.stderr).contains("0 B sent"),
        "{again:?}"
    );
    // By a link to it: under the link's name.
    let link = a.dir.join("current");
    std::os::unix::fs::symlink(&src, &link).unwrap();
    let push = a.mesh(&[
        "cp",
        &link.display().to_string(),
        &format!("b:{}", shared.display()),
    ]);
    assert!(push.status.success(), "{push:?}");
    assert_eq!(std::fs::read(shared.join("current/big.bin")).unwrap(), big);
    // And pulled by one.
    std::os::unix::fs::symlink(shared.join("build"), shared.join("latest")).unwrap();
    let into = a.dir.join("into");
    std::fs::create_dir_all(&into).unwrap();
    let pull = a.mesh(&[
        "cp",
        &format!("b:{}", shared.join("latest").display()),
        &into.display().to_string(),
    ]);
    assert!(pull.status.success(), "{pull:?}");
    assert_eq!(std::fs::read(into.join("latest/big.bin")).unwrap(), big);
    // A pane that is not there has no stream: said.
    let none = a.mesh(&["stream", "b", "-p", "999"]);
    assert!(
        !none.status.success() && !none.stderr.is_empty(),
        "{none:?}"
    );
    // Pulled back, under a new name.
    let back = a.dir.join("back");
    let pull = a.mesh(&[
        "cp",
        &format!("b:{}", shared.join("build").display()),
        &back.display().to_string(),
    ]);
    assert!(pull.status.success(), "{pull:?}");
    assert_eq!(std::fs::read(back.join("big.bin")).unwrap(), big);
    // Another node asked too (b again, with no store: it has none of
    // them), the rest from the node that sends.
    let both = a.dir.join("both");
    let pull = a.mesh(&[
        "cp",
        "--from",
        "b",
        &format!("b:{}", shared.join("build").display()),
        &both.display().to_string(),
    ]);
    assert!(pull.status.success(), "{pull:?}");
    assert_eq!(std::fs::read(both.join("big.bin")).unwrap(), big);
    let push = a.mesh(&["cp", "--from", "b", &src.display().to_string(), "b:/tmp"]);
    assert!(
        String::from_utf8_lossy(&push.stderr).contains("--from only when pulling"),
        "{push:?}"
    );
    // A file where a folder should go costs what was in it, no more.
    let mix = a.dir.join("mix");
    std::fs::create_dir_all(mix.join("a")).unwrap();
    std::fs::write(mix.join("a/x.txt"), "x").unwrap();
    std::fs::write(mix.join("z.txt"), "z").unwrap();
    std::fs::create_dir_all(shared.join("mix")).unwrap();
    std::fs::write(shared.join("mix/a"), "a file").unwrap();
    let push = a.mesh(&[
        "cp",
        &mix.display().to_string(),
        &format!("b:{}", shared.display()),
    ]);
    assert!(!push.status.success(), "{push:?}");
    assert_eq!(
        std::fs::read_to_string(shared.join("mix/z.txt")).unwrap(),
        "z",
        "{push:?}"
    );
    // Outside the shared folder: refused, nothing read.
    let out = a.mesh(&[
        "cp",
        &format!("b:{}", b.dir.join("secret").display()),
        &a.dir.join("stolen").display().to_string(),
    ]);
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not in a folder this node shares"),
        "{out:?}"
    );
    assert!(!a.dir.join("stolen").exists());
    let log = b.audit(|log| log.contains("\"file.put\"") && log.contains("\"file.get\""));
    assert!(
        log.contains("\"file.put\"") && log.contains("\"file.get\""),
        "{log}"
    );
    // From the command line: a pane of its own runs it.
    let typed = a.dir.join("typed");
    let ran = a.imux(&[
        "run",
        "-t",
        a.name,
        &format!(
            "cp b:{} {}",
            shared.join("build/big.bin").display(),
            typed.display()
        ),
    ]);
    assert!(ran.status.success(), "{ran:?}");
    for _ in 0..200 {
        if std::fs::read(&typed).is_ok_and(|landed| landed == big) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if std::fs::read(&typed).ok().as_ref() != Some(&big) {
        let panes: Vec<String> = (1..6)
            .map(|pane| {
                format!(
                    "{pane}: {:?}",
                    a.call("pane.read", &format!("{{\"pane\": {pane}}}"))
                )
            })
            .collect();
        panic!(":cp did not land it: {ran:?}\n{}", panes.join("\n"));
    }
    // Each transfer gone from b's list once it ended.
    b.until("mesh.transfers", "{}", |going| {
        going
            .as_ref()
            .is_ok_and(|going| going["transfers"] == serde_json::json!([]))
    })
    .unwrap();
    // An operator, below `[files]`'s admin: refused.
    let toml = std::fs::read_to_string(b.dir.join("config/imux/mesh.toml"))
        .unwrap()
        .replace("role = \"admin\"", "role = \"operator\"");
    std::fs::write(b.dir.join("config/imux/mesh.toml"), toml).unwrap();
    b.until("mesh.reload", "{}", Result::is_ok).unwrap();
    let low = a.mesh(&[
        "cp",
        &format!("b:{}", shared.join("build").display()),
        &a.dir.join("low").display().to_string(),
    ]);
    assert!(!low.status.success(), "{low:?}");
    assert!(
        String::from_utf8_lossy(&low.stderr).contains("needs the admin role"),
        "{low:?}"
    );
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "reads /proc")]
fn a_port_here_reaches_a_service_there_only_where_it_is_let() {
    use std::io::{BufRead as _, Read as _, Write as _};
    let (a, b) = (Node::new("forwarda"), Node::new("forwardb"));
    let (a_id, b_id) = (a.id(), b.id());
    let tcp = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    // b's service: an echo, and one not listed.
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let service_port = service.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in service.incoming().flatten() {
            std::thread::spawn(move || {
                let mut conn = conn;
                let mut buffer = [0; 4096];
                while let Ok(read) = conn.read(&mut buffer) {
                    if read == 0 || conn.write_all(&buffer[..read]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    let hidden = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let hidden_port = hidden.local_addr().unwrap().port();
    hidden.set_nonblocking(true).unwrap();
    let (a_port, b_port) = (tcp(), tcp());
    // Where b listens for a (-R).
    let back_port = tcp();
    // A UDP echo, and where b listens on a UDP port for a.
    let udp_echo = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let udp_port = udp_echo.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut buffer = [0; 2048];
        while let Ok((len, from)) = udp_echo.recv_from(&mut buffer) {
            let _ = udp_echo.send_to(&buffer[..len], from);
        }
    });
    let udp_free = || {
        std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let back_udp = udp_free();
    // b's service on a Unix socket, an echo too, and where b listens on
    // one for a.
    let sockets = b.dir.join("sockets");
    std::fs::create_dir_all(&sockets).unwrap();
    let (echo_sock, back_sock) = (sockets.join("echo.sock"), sockets.join("back.sock"));
    {
        let unix = std::os::unix::net::UnixListener::bind(&echo_sock).unwrap();
        std::thread::spawn(move || {
            for conn in unix.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut conn = conn;
                    let mut buffer = [0; 4096];
                    while let Ok(read) = conn.read(&mut buffer) {
                        if read == 0 || conn.write_all(&buffer[..read]).is_err() {
                            break;
                        }
                    }
                });
            }
        });
    }
    let addr = tcp_at;
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\naddr = [\"{}\"]\n",
            addr(a_port),
            addr(b_port)
        ),
    )
    .unwrap();
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[forward]\nallow = [\"127.0.0.1:{service_port}\", \"unix:{}\", \"udp:127.0.0.1:{udp_port}\"]\nlisten = [\"127.0.0.1:{back_port}\", \"unix:{}\", \"udp:127.0.0.1:{back_udp}\"]\n[peer.a]\nid = \"{a_id}\"\nrole = \"admin\"\naddr = [\"{}\"]\n",
            addr(b_port),
            echo_sock.display(),
            back_sock.display(),
            addr(a_port)
        ),
    )
    .unwrap();
    for node in [&a, &b] {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        })
        .unwrap();
    }
    let forward_with = |flags: &[&str], target: String, local: u16| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command
            .args(["-t", a.name, "forward"])
            .args(flags)
            .args([&target, &local.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        a.env(&mut command);
        command.spawn().unwrap()
    };
    let forward = |target: String, local: u16| forward_with(&[], target, local);
    let connect = |port: u16| {
        for _ in 0..100 {
            if let Ok(conn) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                conn.set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                return conn;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("127.0.0.1:{port}: nothing listening");
    };
    // Where b lets it: byte for byte, both ways.
    let local = tcp();
    let mut open = forward(format!("b:127.0.0.1:{service_port}"), local);
    let mut conn = connect(local);
    let sent: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let mut writer = conn.try_clone().unwrap();
    let to_send = sent.clone();
    let writing = std::thread::spawn(move || writer.write_all(&to_send).unwrap());
    let mut back = vec![0; sent.len()];
    conn.read_exact(&mut back).unwrap();
    writing.join().unwrap();
    assert_eq!(back, sent);
    // Listed on b while it is open, with its bytes.
    let going = b.until("mesh.transfers", "{}", |going| {
        going.as_ref().is_ok_and(|going| {
            going["transfers"][0]["op"] == "forward"
                && going["transfers"][0]["done"].as_u64() >= Some(400_000)
        })
    });
    assert_eq!(
        going.unwrap()["transfers"][0]["path"],
        format!("127.0.0.1:{service_port}")
    );
    drop(conn);
    b.until("mesh.transfers", "{}", |going| {
        going
            .as_ref()
            .is_ok_and(|going| going["transfers"] == serde_json::json!([]))
    })
    .unwrap();
    let _ = open.kill();
    let _ = open.wait();
    // From the command line: a forward in a pane of its own, as long as
    // the pane is open.
    let local = tcp();
    let ran = a.imux(&[
        "run",
        "-t",
        a.name,
        &format!("forward b:127.0.0.1:{service_port} {local}"),
    ]);
    assert!(ran.status.success(), "{ran:?}");
    let mut conn = connect(local);
    conn.write_all(b"ping").unwrap();
    let mut pong = [0; 4];
    conn.read_exact(&mut pong).unwrap();
    assert_eq!(&pong, b"ping");
    drop(conn);
    let panes = a.call("pane.list", "{}").unwrap();
    let pane = panes
        .as_array()
        .unwrap()
        .iter()
        .find(|pane| {
            pane["title"]
                .as_str()
                .is_some_and(|title| title.starts_with("forward "))
        })
        .unwrap_or_else(|| panic!("no forward pane: {panes}"))["pane"]
        .clone();
    a.call(
        "pane.close",
        &serde_json::json!({ "pane": pane }).to_string(),
    )
    .unwrap();
    let mut stopped = false;
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", local)).is_err() {
            stopped = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(stopped, "the forward outlived its pane");
    // Kept with the session: killed with its layout kept and started
    // again, its pane and the forward in it are back.
    let local = tcp();
    let ran = a.imux(&[
        "run",
        "-t",
        a.name,
        &format!("forward b:127.0.0.1:{service_port} {local}"),
    ]);
    assert!(ran.status.success(), "{ran:?}");
    drop(connect(local));
    // Under a new name too.
    let renamed = format!("{}-too", a.name);
    assert!(a.imux(&["rename", "-t", a.name, &renamed]).status.success());
    assert!(a.imux(&["kill", "-t", &renamed, "--keep"]).status.success());
    assert!(a.imux(&["new", "-s", &renamed, "-d"]).status.success());
    let mut listening = false;
    for _ in 0..150 {
        if std::net::TcpStream::connect(("127.0.0.1", local)).is_ok() {
            listening = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !listening {
        let panes = a.call("pane.list", "{}").unwrap_or_default();
        let read: Vec<String> = panes
            .as_array()
            .into_iter()
            .flatten()
            .map(|pane| {
                format!(
                    "{pane}: {:?}",
                    a.call("pane.read", &format!("{{\"pane\": {}}}", pane["pane"]))
                )
            })
            .collect();
        panic!("the forward did not come back:\n{}", read.join("\n"));
    }
    let mut conn = connect(local);
    conn.write_all(b"back").unwrap();
    let mut back = [0; 4];
    conn.read_exact(&mut back).unwrap();
    assert_eq!(&back, b"back");
    assert!(a.imux(&["rename", "-t", &renamed, a.name]).status.success());
    a.until("mesh.peers", "{}", |peers| {
        peers.as_ref().is_ok_and(|peers| peers["id"].is_string())
    })
    .unwrap();
    drop(conn);
    // The other way (-R): b listens where it says, and each connection
    // there reaches the service here.
    let mut back = forward_with(&["-R"], format!("b:127.0.0.1:{back_port}"), service_port);
    let mut conn = connect(back_port);
    conn.write_all(b"from b").unwrap();
    let mut echoed = [0; 6];
    conn.read_exact(&mut echoed).unwrap();
    assert_eq!(&echoed, b"from b");
    let going = b.until("mesh.transfers", "{}", |going| {
        going.as_ref().is_ok_and(|going| {
            going["transfers"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["op"] == "listen"))
        })
    });
    assert!(going.is_ok(), "{going:?}");
    drop(conn);
    let _ = back.kill();
    let _ = back.wait();
    // Unix sockets, either way: a port here reaching b's socket, and b
    // listening on a socket that reaches the service here, its file
    // gone once the forward stops.
    {
        let local = tcp();
        let mut open = forward(format!("b:unix:{}", echo_sock.display()), local);
        let mut conn = connect(local);
        conn.write_all(b"to a socket").unwrap();
        let mut echoed = [0; 11];
        conn.read_exact(&mut echoed).unwrap();
        assert_eq!(&echoed, b"to a socket");
        drop(conn);
        let _ = open.kill();
        let _ = open.wait();
        let mut back = forward_with(
            &["-R"],
            format!("b:unix:{}", back_sock.display()),
            service_port,
        );
        let mut conn = None;
        for _ in 0..100 {
            if let Ok(made) = std::os::unix::net::UnixStream::connect(&back_sock) {
                conn = Some(made);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let mut conn = conn.unwrap_or_else(|| panic!("b listens on its socket"));
        conn.set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        conn.write_all(b"from a socket").unwrap();
        let mut echoed = [0; 13];
        conn.read_exact(&mut echoed).unwrap();
        assert_eq!(&echoed, b"from a socket");
        drop(conn);
        let _ = back.kill();
        let _ = back.wait();
        let mut gone = false;
        for _ in 0..100 {
            if !back_sock.exists() {
                gone = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(gone, "b's socket outlived the forward");
    }
    // UDP, both ways: each datagram whole, its answer back.
    let exchange = |port: u16, datagram: &[u8]| {
        let client = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        client.connect(("127.0.0.1", port)).unwrap();
        let mut back = [0; 2048];
        // Sent again until the forward is up: UDP says nothing of a
        // port no one listens on yet.
        for _ in 0..50 {
            let _ = client.send(datagram);
            if let Ok(len) = client.recv(&mut back) {
                return Some(back[..len].to_vec());
            }
            // Refused at once while nothing listens: a moment first.
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    };
    // What the forward said, when it fails.
    let answered = |port: u16, datagram: &[u8], running: &mut std::process::Child| {
        exchange(port, datagram).unwrap_or_else(|| {
            let _ = running.kill();
            let mut said = String::new();
            if let Some(stderr) = running.stderr.as_mut() {
                let _ = stderr.read_to_string(&mut said);
            }
            panic!("127.0.0.1:{port}: no answer over UDP: {said}");
        })
    };
    let local_udp = udp_free();
    let mut open = forward(format!("b:udp:127.0.0.1:{udp_port}"), local_udp);
    assert_eq!(answered(local_udp, b"over udp", &mut open), b"over udp");
    assert_eq!(answered(local_udp, &[9; 1400], &mut open), vec![9; 1400]);
    let _ = open.kill();
    let _ = open.wait();
    let mut back = forward_with(&["-R"], format!("b:udp:127.0.0.1:{back_udp}"), udp_port);
    assert_eq!(
        answered(back_udp, b"back over udp", &mut back),
        b"back over udp"
    );
    let _ = back.kill();
    let _ = back.wait();
    // Where b does not listen: refused, said why.
    let not_listed = tcp();
    let refused = forward_with(&["-R"], format!("b:127.0.0.1:{not_listed}"), service_port)
        .wait_with_output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("not where this node listens"),
        "{refused:?}"
    );
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", not_listed)).is_err(),
        "never listened"
    );
    // Where b does not: refused, the service never reached.
    let local = tcp();
    let mut refused = forward(format!("b:127.0.0.1:{hidden_port}"), local);
    let mut conn = connect(local);
    let mut nothing = [0; 1];
    assert!(matches!(conn.read(&mut nothing), Ok(0) | Err(_)), "closed");
    assert!(hidden.accept().is_err(), "never reached");
    let _ = refused.kill();
    let out = refused.wait_with_output().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not where this node forwards"),
        "{out:?}"
    );
    // A name no peer has is said at once, nothing connected yet; it
    // listens still.
    let local = tcp();
    let mut mistyped = forward(format!("bb:127.0.0.1:{service_port}"), local);
    let said = std::io::BufReader::new(mistyped.stderr.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .find(|line| line.contains("no such peer"));
    assert!(said.is_some_and(|said| said.contains("bb")));
    drop(connect(local));
    let _ = mistyped.kill();
    let _ = mistyped.wait();
    let log = b.audit(|log| log.contains("\"forward.connect\""));
    assert!(log.contains("\"forward.connect\""), "{log}");
}

/// Asks the SOCKS5 proxy at `conn` for `host`:`port`: the code it answers.
#[cfg(target_os = "linux")]
fn socks(conn: &mut (impl std::io::Read + std::io::Write), host: &str, port: u16) -> u8 {
    conn.write_all(&[5, 1, 0]).unwrap();
    let mut method = [0; 2];
    conn.read_exact(&mut method).unwrap();
    assert_eq!(method, [5, 0]);
    let mut ask = vec![5, 1, 0, 3, u8::try_from(host.len()).unwrap()];
    ask.extend(host.as_bytes());
    ask.extend(port.to_be_bytes());
    conn.write_all(&ask).unwrap();
    let mut answer = [0; 10];
    conn.read_exact(&mut answer).unwrap();
    answer[1]
}

#[test]
#[cfg(target_os = "linux")]
fn a_proxy_here_reaches_nodes_by_name_and_the_rest_only_through_via() {
    let (a, b) = (Node::new("proxya"), Node::new("proxyb"));
    let (a_id, b_id) = (a.id(), b.id());
    let free = || {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    // b's service, saying back what it is sent; and one b does not list.
    let service = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let service_port = service.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut conn in service.incoming().flatten() {
            std::thread::spawn(move || {
                let mut out = conn.try_clone().unwrap();
                let _ = std::io::copy(&mut conn, &mut out);
            });
        }
    });
    let hidden = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let hidden_port = hidden.local_addr().unwrap().port();
    hidden.set_nonblocking(true).unwrap();
    let (a_port, b_port) = (free(), free());
    let write = |node: &Node, text: String| {
        std::fs::write(node.dir.join("config/imux/mesh.toml"), text).unwrap();
    };
    write(
        &a,
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\naddr = [\"{}\"]\n",
            tcp_at(a_port),
            tcp_at(b_port)
        ),
    );
    write(
        &b,
        format!(
            "listen = [\"{}\"]\n[forward]\nallow = [\"localhost:{service_port}\", \"127.0.0.1:{service_port}\"]\n[peer.a]\nid = \"{a_id}\"\nrole = \"admin\"\naddr = [\"{}\"]\n",
            tcp_at(b_port),
            tcp_at(a_port)
        ),
    );
    for node in [&a, &b] {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
        node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        })
        .unwrap();
    }
    let proxy = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
        command
            .args(["-t", a.name, "proxy"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        a.env(&mut command);
        command.spawn().unwrap()
    };
    let connect = |port: u16| {
        for _ in 0..100 {
            if let Ok(conn) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                conn.set_read_timeout(Some(Duration::from_secs(15)))
                    .unwrap();
                return conn;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("127.0.0.1:{port}: nothing listening");
    };
    let echoed = |conn: &mut dyn ReadWrite| {
        conn.write_all(b"over the mesh").unwrap();
        let mut back = [0; 13];
        conn.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"over the mesh");
    };

    let local = free();
    let mut only = proxy(&[&local.to_string()]);
    let mut conn = connect(local);
    assert_eq!(socks(&mut conn, "b.mesh", service_port), 0);
    echoed(&mut conn);
    assert_eq!(
        socks(&mut connect(local), "127.0.0.1", service_port),
        2,
        "no --via"
    );
    assert_eq!(
        socks(&mut connect(local), "b.mesh", hidden_port),
        1,
        "not listed"
    );
    assert_eq!(socks(&mut connect(local), "nobody.mesh", service_port), 1);
    assert!(hidden.accept().is_err(), "never reached");
    // The one open went on through the refusals.
    echoed(&mut conn);
    drop(conn);
    let _ = only.kill();
    let said = only.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&said.stderr);
    assert!(said.contains("not where this node forwards"), "{said}");
    assert!(said.contains("no --via"), "{said}");

    // At a socket, through a node: gone with the proxy.
    let socket = a.dir.join("proxy.sock");
    let mut through = proxy(&[socket.to_str().unwrap(), "--via", "b"]);
    let mut conn = (0..100)
        .find_map(|_| {
            std::thread::sleep(Duration::from_millis(100));
            std::os::unix::net::UnixStream::connect(&socket).ok()
        })
        .unwrap_or_else(|| panic!("{}: nothing listening", socket.display()));
    conn.set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    assert_eq!(socks(&mut conn, "127.0.0.1", service_port), 0);
    echoed(&mut conn);
    let _ = Command::new("kill").arg(through.id().to_string()).status();
    let _ = through.wait();
    assert!(!socket.exists(), "its file goes with it");

    // From the command line: in a pane, as long as the pane is.
    let local = free();
    let opened = a
        .call("command.proxy", &format!("{{\"args\": \"{local}\"}}"))
        .unwrap();
    assert_eq!(socks(&mut connect(local), "b.mesh", service_port), 0);
    a.call(
        "pane.close",
        &serde_json::json!({ "pane": opened["pane"] }).to_string(),
    )
    .unwrap();
    let stopped = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        std::net::TcpStream::connect(("127.0.0.1", local)).is_err()
    });
    assert!(stopped, "the proxy outlived its pane");

    // Its session renamed, the node's door is elsewhere: found again.
    let local = free();
    let mut kept = proxy(&[&local.to_string()]);
    assert_eq!(socks(&mut connect(local), "b.mesh", service_port), 0);
    let renamed = a.imux(&["rename", "-t", a.name, "proxyc"]);
    assert!(renamed.status.success(), "{renamed:?}");
    let again = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        socks(&mut connect(local), "b.mesh", service_port) == 0
    });
    a.imux(&["rename", "-t", "proxyc", a.name]);
    let _ = kept.kill();
    let _ = kept.wait();
    assert!(again, "the proxy still knocks where the door was");
}

#[cfg(target_os = "linux")]
trait ReadWrite: std::io::Read + std::io::Write {}
#[cfg(target_os = "linux")]
impl<T: std::io::Read + std::io::Write> ReadWrite for T {}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one story: rotated, followed, restarted, revoked"
)]
fn a_node_s_key_rotated_is_followed_by_its_peer_with_its_role_until_the_old_key_is_revoked() {
    let (a, b) = (Node::new("rotatea"), Node::new("rotateb"));
    let (old, b_id) = (a.id(), b.id());
    let (a_port, b_port) = (port(), port());
    let addr = |port: u16| format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\nrole = \"admin\"\naddr = [\"{}\"]\n",
            addr(a_port),
            addr(b_port)
        ),
    )
    .unwrap();
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.a]\nid = \"{old}\"\nrole = \"operator\"\ntags = [\"build\"]\naddr = [\"{}\"]\n",
            addr(b_port),
            addr(a_port)
        ),
    )
    .unwrap();
    let start = |node: &Node| {
        assert!(
            node.imux(&["new", "-s", node.name, "-d", "--", "sh"])
                .status
                .success()
        );
    };
    let peer_of = |peers: &Value, name: &str| {
        peers["peers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|peer| peer["peer"] == name)
            .cloned()
    };
    let listening = |node: &Node| {
        node.until("mesh.peers", "{}", |answer| {
            answer
                .as_ref()
                .is_ok_and(|peers| !peers["listening"].as_array().unwrap().is_empty())
        })
        .unwrap();
    };
    start(&a);
    start(&b);
    listening(&a);
    listening(&b);
    // Nothing under way yet.
    let none = a.mesh(&["key", "rotate", "--status"]);
    assert!(!none.status.success(), "{none:?}");

    // Rotated: b took it, and knows a by its new key, the old beside it.
    let rotated = a.mesh(&["key", "rotate"]);
    assert!(rotated.status.success(), "{rotated:?}");
    let said: Value = serde_json::from_slice(&rotated.stdout).unwrap();
    let new = said["new"].as_str().unwrap().to_owned();
    assert_eq!(said["took"], serde_json::json!(["b"]), "{said}");
    assert_eq!(said["was"], old.as_str());
    assert_eq!(a.id(), new, "the new key in place");
    let peers = b.call("mesh.peers", "{}").unwrap();
    let followed = peer_of(&peers, "a").unwrap();
    assert_eq!(followed["id"], new.as_str());
    assert_eq!(followed["role"], "operator", "its role, never more");
    assert_eq!(followed["tags"], serde_json::json!(["build"]));
    let beside = peers["peers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|peer| peer["id"] == old.as_str())
        .cloned()
        .unwrap();
    assert!(
        beside["peer"].as_str().unwrap().starts_with("a@"),
        "{beside}"
    );
    // Until a is started again it runs the old one: called by its name, it
    // answers.
    b.call("mesh.call", r#"{"node":"a","method":"pane.list"}"#)
        .unwrap();
    // A second rotation while one is under way: refused.
    let again = a.mesh(&["key", "rotate"]);
    assert!(!again.status.success(), "{again:?}");
    assert!(String::from_utf8_lossy(&again.stderr).contains("under way"));
    // The audit says so.
    let audit = b.audit(|log| log.contains("handed over to"));
    assert!(audit.contains("handed over to"), "{audit}");

    // a restarted on its new key: b lets it in as a, the old key no more.
    assert!(a.imux(&["kill", "-t", a.name]).status.success());
    // b's connection to the old one gone first: a restarted on the same
    // port is not taken for it.
    b.until("mesh.peers", "{}", |peers| {
        peers.as_ref().is_ok_and(|peers| {
            !peers["peers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|peer| peer["connected"] == true)
        })
    })
    .unwrap();
    start(&a);
    listening(&a);
    a.until(
        "mesh.call",
        r#"{"node":"b","method":"pane.list"}"#,
        Result::is_ok,
    )
    .unwrap();
    b.until("mesh.peers", "{}", |peers| {
        peers.as_ref().is_ok_and(|peers| {
            peer_of(peers, "a").is_some_and(|a| a["connected"] == true && a["id"] == new.as_str())
                && !peers["peers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|peer| peer["id"] == old.as_str())
        })
    })
    .unwrap();
    // b restarted: the handover was kept.
    assert!(b.imux(&["kill", "-t", b.name]).status.success());
    start(&b);
    b.until("mesh.peers", "{}", |peers| {
        peers
            .as_ref()
            .is_ok_and(|peers| peer_of(peers, "a").is_some_and(|a| a["id"] == new.as_str()))
    })
    .unwrap();

    // The old key revoked: what it handed over to goes with it.
    b.call(
        "mesh.revoke",
        &serde_json::json!({ "peer": old, "why": "lost" }).to_string(),
    )
    .unwrap();
    let peers = b.call("mesh.peers", "{}").unwrap();
    assert!(peer_of(&peers, "a").is_none(), "{peers}");
}
