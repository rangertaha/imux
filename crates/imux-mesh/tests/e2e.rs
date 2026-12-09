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

use serde_json::Value;

fn imux_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_imux-mesh")).with_file_name("imux")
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
            .env("XDG_STATE_HOME", self.dir.join("state"))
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

    fn imux(&self, args: &[&str]) -> std::process::Output {
        let mut command = Command::new(imux_bin());
        command.args(args);
        self.env(&mut command);
        command.output().unwrap()
    }

    fn call(&self, method: &str, params: &str) -> Result<Value, String> {
        let out = self.imux(&["call", "-t", self.name, method, params]);
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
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
        let _ = std::fs::remove_dir_all(&self.dir);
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
    let log = std::fs::read_to_string(a.dir.join("state/imux/mesh/audit.log")).unwrap();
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

    // Those went through a's own node, at its door; named another
    // configuration (the same file), a run is a node of its own's.
    let mut command = Command::new(env!("CARGO_BIN_EXE_imux-mesh"));
    command
        .arg("--config")
        .arg(a.dir.join("config/imux/mesh.toml"))
        .args(["run", "b", "--", "echo", "own-node"]);
    a.env(&mut command);
    let own = command.output().unwrap();
    assert!(
        own.status.success() && String::from_utf8_lossy(&own.stdout).contains("own-node"),
        "{own:?}"
    );
    assert!(a.dir.join("run/mesha.mesh").exists(), "a's door");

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

/// The first pane of `node`'s session.
fn pane_b(node: &Node) -> String {
    node.call("pane.list", "{}").unwrap()[0]["pane"].to_string()
}
