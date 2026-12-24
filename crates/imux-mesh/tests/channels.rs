//! A channel between two sessions: a QUIC stream of its own, kept open by
//! one node (`channels = ["crew.*"]`) and bridged to each session, so
//! `imux pub crew.x` in one is heard by `imux sub 'crew.*'` in the other,
//! both ways; what a peer may not publish here is dropped on the way in.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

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
        let dir =
            std::env::temp_dir().join(format!("imux-mesh-chan-{name}-{}", std::process::id()));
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

    fn command(&self, program: PathBuf, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION");
        command
    }

    fn imux(&self, args: &[&str]) -> std::process::Output {
        let imux = PathBuf::from(env!("CARGO_BIN_EXE_imux-mesh")).with_file_name("imux");
        self.command(imux, args).output().unwrap()
    }

    fn id(&self) -> String {
        let out = self
            .command(PathBuf::from(env!("CARGO_BIN_EXE_imux-mesh")), &["id"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// `imux sub 'crew.*'` in this session, into a file: the file.
    fn listen(&self) -> (Child, PathBuf) {
        let file = self.dir.join("heard");
        let imux = PathBuf::from(env!("CARGO_BIN_EXE_imux-mesh")).with_file_name("imux");
        let child = self
            .command(imux, &["sub", "-t", self.name, "--topic", "crew.*"])
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&file).unwrap())
            .spawn()
            .unwrap();
        (child, file)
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

/// Publishes `text` under `topic` in `from` until `file` has `wanted`, for
/// up to twenty seconds (the channel opens as the nodes find each other).
fn until_heard(from: &Node, topic: &str, text: &str, file: &PathBuf, wanted: &str) {
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(20) {
        assert!(
            from.imux(&["pub", "-t", from.name, topic, text])
                .status
                .success()
        );
        std::thread::sleep(Duration::from_millis(300));
        if std::fs::read_to_string(file)
            .unwrap_or_default()
            .contains(wanted)
        {
            return;
        }
    }
    panic!(
        "{wanted:?} never heard: {:?}",
        std::fs::read_to_string(file)
    );
}

#[test]
fn a_channel_carries_its_topics_both_ways_as_far_as_each_may_publish() {
    let (a, b) = (Node::new("chana"), Node::new("chanb"));
    let (a_id, b_id) = (a.id(), b.id());
    let (a_port, b_port) = (port(), port());
    let addr = |port: u16| format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    // a keeps the channel open to b; b may publish crew.ok on a, no more.
    std::fs::write(
        a.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.b]\nid = \"{b_id}\"\naddr = [\"{}\"]\nchannels = [\"crew.*\"]\npublish = [\"crew.ok\"]\n",
            addr(a_port),
            addr(b_port)
        ),
    )
    .unwrap();
    // a may publish all of crew.* on b.
    std::fs::write(
        b.dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"{}\"]\n[peer.a]\nid = \"{a_id}\"\naddr = [\"{}\"]\npublish = [\"crew.*\"]\n",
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
    }
    let (mut a_heard, a_file) = a.listen();
    let (mut b_heard, b_file) = b.listen();
    // a to b, over the channel.
    until_heard(&a, "crew.hello", "from-a", &b_file, "crew.hello from-a");
    // b to a: what b may publish on a comes; what it may not is dropped.
    until_heard(&b, "crew.ok", "from-b", &a_file, "crew.ok from-b");
    assert!(
        b.imux(&["pub", "-t", "chanb", "crew.no", "not-for-a"])
            .status
            .success()
    );
    assert!(
        b.imux(&["pub", "-t", "chanb", "crew.ok", "after"])
            .status
            .success()
    );
    let since = Instant::now();
    while !std::fs::read_to_string(&a_file)
        .unwrap()
        .contains("crew.ok after")
    {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "the second crew.ok"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let heard = std::fs::read_to_string(&a_file).unwrap();
    assert!(!heard.contains("not-for-a"), "{heard}");
    // `imux mesh channel` with nothing to send (stdin ended at once):
    // what b publishes still comes, line after line, never one at most.
    let read = a.dir.join("read");
    let mut channel = a
        .command(
            PathBuf::from(env!("CARGO_BIN_EXE_imux-mesh")),
            &["channel", "b", "crew.*"],
        )
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&read).unwrap())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for n in 1..=3 {
        until_heard(&b, "crew.half", &format!("n{n}"), &read, &format!("n{n}"));
    }
    assert!(channel.try_wait().unwrap().is_none(), "still reading");
    let _ = channel.kill();
    let _ = channel.wait();
    let _ = a_heard.kill();
    let _ = b_heard.kill();
}
