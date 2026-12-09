//! End to end: a session with both its mesh node and imux-store. The
//! mesh's records go to the store, not to files: mesh.toml taken in once,
//! then the store's configuration changed by `imux-mesh peer` and taken
//! at once; a revocation kept there, not in the state folder; the audit
//! trail there, not in audit.log; the node's door known there.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests: one scenario, start to end")]

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

const SESSION: &str = "meshstored";

fn bin(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_imux-mesh")).with_file_name(name)
}

struct Session {
    dir: PathBuf,
}

impl Session {
    fn env(&self, command: &mut Command) {
        command
            .env("IMUX_DIR", self.dir.join("run"))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION");
    }

    fn run(&self, program: &str, args: &[&str]) -> std::process::Output {
        let mut command = Command::new(bin(program));
        command.args(args);
        self.env(&mut command);
        command.output().unwrap()
    }

    fn call(&self, method: &str, params: &str) -> Result<Value, String> {
        let out = self.run("imux", &["call", "-t", SESSION, method, params]);
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Calls `method` until `done` holds of its answer, for up to thirty
    /// seconds (the store's database opens slowly in a debug build).
    fn until(&self, method: &str, params: &str, done: impl Fn(&Value) -> bool) -> Value {
        let mut last = Err(String::new());
        for _ in 0..300 {
            last = self.call(method, params);
            if last.as_ref().is_ok_and(&done) {
                return last.unwrap();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("{method} {params}: {last:?}");
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.run("imux", &["kill", "-t", SESSION]);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_mesh_keeps_its_records_in_the_store() {
    let dir = std::env::temp_dir().join(format!("imux-mesh-stored-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let extensions = dir.join("config/imux/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    for name in ["mesh", "store"] {
        std::fs::write(
            extensions.join(format!("{name}.toml")),
            format!(
                "command = [{}]\nrole = \"admin\"\n",
                Value::from(bin(&format!("imux-{name}")).display().to_string())
            ),
        )
        .unwrap();
    }
    let peer = |n: u8| {
        libp2p::identity::Keypair::ed25519_from_bytes([n; 32])
            .unwrap()
            .public()
            .to_peer_id()
            .to_string()
    };
    let (dash, laptop) = (peer(1), peer(2));
    std::fs::write(
        dir.join("config/imux/mesh.toml"),
        format!("[peer.dash]\nid = \"{dash}\"\n"),
    )
    .unwrap();
    let session = Session { dir: dir.clone() };
    assert!(
        session
            .run("imux", &["new", "-s", SESSION, "-d"])
            .status
            .success()
    );

    // mesh.toml taken into the store (the store up first or after the
    // node: either way), and the node says it is kept there.
    let kept = session.until("store.mesh.config", "{}", |answer| {
        answer["config"]["peer"]["dash"]["id"] == dash.as_str()
    });
    assert!(kept["at"].is_string(), "{kept}");
    session.until("mesh.config", "{}", |answer| answer["kept"] == "store");

    // A peer added: kept in the store, taken by the node at once.
    let added = session.run(
        "imux-mesh",
        &[
            "-t", SESSION, "peer", "add", "laptop", "--id", &laptop, "--role", "operator",
        ],
    );
    assert!(added.status.success(), "{added:?}");
    let config = session.call("store.mesh.config", "{}").unwrap();
    assert_eq!(config["config"]["peer"]["laptop"]["role"], "operator");
    let peers = session.call("mesh.peers", "{}").unwrap();
    assert!(peers.to_string().contains(&laptop), "{peers}");
    // Shown as mesh.toml's text.
    let shown = session.run("imux-mesh", &["-t", SESSION, "config", "show"]);
    let shown = String::from_utf8_lossy(&shown.stdout);
    assert!(
        shown.contains("# kept in: store") && shown.contains("[peer.laptop]"),
        "{shown}"
    );
    // What the mesh would refuse is not kept.
    let refused = session.run(
        "imux-mesh",
        &["-t", SESSION, "peer", "add", "bad", "--id", "nope"],
    );
    assert!(!refused.status.success());
    assert!(
        session.call("store.mesh.config", "{}").unwrap()["config"]["peer"]
            .get("bad")
            .is_none()
    );

    // A revocation kept in the store, not in the state folder.
    session
        .call("mesh.revoke", r#"{"peer": "laptop", "why": "test"}"#)
        .unwrap();
    session.until("store.mesh.trust", "{}", |trust| {
        trust["revoked"] == serde_json::json!([laptop])
    });
    let state = dir.join("state/imux/mesh");
    assert!(!state.join("revoked").exists(), "kept in a file too");

    // The audit trail in the store; audit.log not written.
    session.until("store.events", r#"{"topic": "mesh.audit"}"#, |events| {
        events.to_string().contains("revoked here: test")
    });
    let log = std::fs::read_to_string(state.join("audit.log")).unwrap_or_default();
    assert!(log.is_empty(), "{log}");

    // The node's door known in the store.
    let doors = session.until("store.mesh.doors", "{}", |doors| {
        doors.as_array().is_some_and(|doors| !doors.is_empty())
    });
    assert!(
        doors[0]["path"]
            .as_str()
            .unwrap()
            .ends_with(&format!("{SESSION}.mesh")),
        "{doors}"
    );

    // Taken away again.
    let gone = session.run("imux-mesh", &["-t", SESSION, "peer", "rm", "laptop"]);
    assert!(gone.status.success(), "{gone:?}");
    assert!(
        session.call("store.mesh.config", "{}").unwrap()["config"]["peer"]
            .get("laptop")
            .is_none()
    );
}
