//! End to end: a session with both its mesh node and imux-store. The
//! mesh's records go to the store, and to the files all the same, never
//! older than the store: mesh.toml taken in once, then the store's
//! configuration changed by `imux-mesh peer` and taken at once, and
//! copied into the state folder; a revocation kept there and in the state
//! folder; the audit trail there and in audit.log; the node's door known
//! there. The store stopped, the node takes the files: no peer the store
//! took away is let back in.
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
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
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

/// Node `id` made a peer in `session`, its role lowered, then taken away:
/// each taken by the node of another session of this machine too.
fn another_session_follows(session: &Session, id: &str) {
    let started = session.run("imux", &["new", "-s", "other", "-d"]);
    assert!(started.status.success(), "{started:?}");
    let role = |wanted: Option<&str>| {
        let mut last = String::new();
        for _ in 0..200 {
            let out = session.run("imux", &["call", "-t", "other", "mesh.peers", "{}"]);
            last = String::from_utf8_lossy(&out.stdout).into_owned();
            let peers: Value = serde_json::from_str(&last).unwrap_or_default();
            let peers = peers["peers"].as_array().cloned().unwrap_or_default();
            let guest = peers.iter().find(|peer| peer["id"] == id);
            if !peers.is_empty() && guest.and_then(|guest| guest["role"].as_str()) == wanted {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the other session's node, {wanted:?} wanted: {last}");
    };
    let peer = |args: &[&str]| {
        let out = session.run("imux-mesh", &[&["-t", SESSION, "peer"][..], args].concat());
        assert!(out.status.success(), "{out:?}");
    };
    peer(&["add", "guest", "--id", id, "--role", "operator"]);
    role(Some("operator"));
    peer(&["add", "guest", "--id", id, "--role", "viewer"]);
    role(Some("viewer"));
    peer(&["rm", "guest"]);
    role(None);
    // Changed there, where the store does not run (this session's holds
    // the database): taken here.
    let there = |args: &[&str]| {
        let out = session.run("imux-mesh", &[&["-t", "other", "peer"][..], args].concat());
        assert!(out.status.success(), "{out:?}");
    };
    there(&["add", "guest", "--id", id]);
    session.until("mesh.peers", "{}", |peers| peers.to_string().contains(id));
    there(&["rm", "guest"]);
    session.until("mesh.peers", "{}", |peers| !peers.to_string().contains(id));
    let kept = session.call("store.mesh.config", "{}").unwrap();
    assert!(!kept.to_string().contains(id), "{kept}");
    let ended = session.run("imux", &["kill", "-t", "other"]);
    assert!(ended.status.success(), "{ended:?}");
}

#[test]
fn the_mesh_keeps_its_records_in_the_store() {
    let dir = std::env::temp_dir().join(format!("imux-mesh-stored-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let extensions = dir.join("config/imux/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    // The person's folder, as imux makes it: mesh.toml is written there
    // while no store runs.
    for folder in ["config", "config/imux"] {
        std::fs::set_permissions(
            dir.join(folder),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
    }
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
        imux_mesh::identity::Keypair::ed25519_from_seed(&[n; 32])
            .public()
            .to_peer_id()
            .to_string()
    };
    let (dash, laptop, eve, direct) = (peer(1), peer(2), peer(3), peer(4));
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

    // The index of chunks `imux cp` keeps: a file's, then found by hash.
    let hash = "ab".repeat(32);
    let kept = session.call(
        "store.chunks.keep",
        &format!(
            "{{\"path\": \"/data/one.bin\", \"size\": 10, \"mtime_ns\": 5, \"inode\": 7, \"chunks\": [[\"{hash}\", 0, 10]]}}"
        ),
    );
    assert_eq!(
        kept.as_ref().ok().map(|kept| kept["kept"].clone()),
        Some(1.into()),
        "{kept:?}"
    );
    let found = session
        .call(
            "store.chunks.find",
            &format!("{{\"hashes\": [\"{hash}\", \"{}\"]}}", "cd".repeat(32)),
        )
        .unwrap();
    assert_eq!(found["found"][&hash]["path"], "/data/one.bin", "{found}");
    assert_eq!(
        found["found"].as_object().map(serde_json::Map::len),
        Some(1),
        "{found}"
    );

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
    let state = dir.join("state/imux/mesh");
    let records = Records::of(&state, |state| {
        Some(Keychain::Folder(state.parent()?.join("keychain")))
    });
    let file = records.copy().unwrap().unwrap().to_string();
    assert!(
        file.contains(&laptop),
        "copied for when no store runs: {file}"
    );
    // Shown as mesh.toml's text.
    let shown = session.run("imux-mesh", &["-t", SESSION, "config", "show"]);
    let shown = String::from_utf8_lossy(&shown.stdout);
    assert!(
        shown.contains("# kept in: store") && shown.contains("[peer.laptop]"),
        "{shown}"
    );
    // Peers added at once, each by a command of its own: none lost (the
    // node makes each change on the configuration as it is then).
    let names: Vec<String> = (0..6).map(|n| format!("p{n}")).collect();
    let ids: Vec<String> = (10..16).map(peer).collect();
    let added: Vec<_> = names
        .iter()
        .zip(&ids)
        .map(|(name, id)| {
            let mut command = Command::new(bin("imux-mesh"));
            command.args(["-t", SESSION, "peer", "add", name, "--id", id]);
            session.env(&mut command);
            command.spawn().unwrap()
        })
        .collect();
    for mut one in added {
        assert!(one.wait().unwrap().success());
    }
    let config = session.call("store.mesh.config", "{}").unwrap();
    for name in &names {
        assert!(
            config["config"]["peer"].get(name).is_some(),
            "{name}: {config}"
        );
    }
    let taken: Vec<_> = names
        .iter()
        .map(|name| {
            let mut command = Command::new(bin("imux-mesh"));
            command.args(["-t", SESSION, "peer", "rm", name]);
            session.env(&mut command);
            command.spawn().unwrap()
        })
        .collect();
    for mut one in taken {
        assert!(one.wait().unwrap().success());
    }
    let config = session.call("store.mesh.config", "{}").unwrap();
    for name in &names {
        assert!(
            config["config"]["peer"].get(name).is_none(),
            "{name}: {config}"
        );
    }

    // A change made straight to the store, by an admin: the node takes
    // it at once, and its copy follows.
    let mut changed = config["config"].clone();
    changed["peer"]["direct"] = serde_json::json!({ "id": direct });
    session
        .call(
            "store.mesh.configure",
            &serde_json::json!({ "config": changed }).to_string(),
        )
        .unwrap();
    session.until("mesh.peers", "{}", |peers| {
        peers.to_string().contains(&direct)
    });
    let file = records.copy().unwrap().unwrap().to_string();
    assert!(file.contains(&direct), "{file}");
    assert!(!state.join("config.json").exists(), "in the database alone");

    another_session_follows(&session, &peer(20));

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

    // A revocation kept in the store, and in the state folder.
    session
        .call("mesh.revoke", r#"{"peer": "laptop", "why": "test"}"#)
        .unwrap();
    session.until("store.mesh.trust", "{}", |trust| {
        trust["revoked"] == serde_json::json!([laptop])
    });
    let revoked = || records.trust().unwrap().to_value()["revoked"].to_string();
    assert!(revoked().contains(&laptop), "kept here too: {}", revoked());

    // Another session's revocation, an older imux's, written to the file
    // it was in: this node takes it while it runs, the file set aside.
    let added = session.run(
        "imux-mesh",
        &["-t", SESSION, "peer", "add", "eve", "--id", &eve],
    );
    assert!(added.status.success(), "{added:?}");
    let revoked_file = state.join("revoked");
    std::fs::write(&revoked_file, format!("{eve}\n")).unwrap();
    session.until("store.mesh.trust", "{}", |trust| {
        trust["revoked"].to_string().contains(&eve)
    });
    assert!(!revoked_file.exists() && state.join("revoked.moved").exists());
    assert!(revoked().contains(&laptop) && revoked().contains(&eve));
    let audit = || {
        let said = session.run("imux-mesh", &["-t", SESSION, "audit"]);
        String::from_utf8(said.stdout).unwrap()
    };
    let log = (0..100)
        .map(|_| {
            std::thread::sleep(Duration::from_millis(100));
            audit()
        })
        .find(|log| {
            log.lines()
                .any(|line| line.contains(&eve) && line.contains("revoke"))
        })
        .unwrap_or_default();
    assert!(log.contains(&eve), "taken by the running node: {log}");

    // The audit trail in the store, and with this machine's records.
    session.until("store.events", r#"{"topic": "mesh.audit"}"#, |events| {
        events.to_string().contains("revoked here: test")
    });
    let log = audit();
    assert!(log.contains("revoked here: test"), "{log}");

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
    // (What mesh.toml said then is beside it, and counts for nothing.)
    let file = records.copy().unwrap().unwrap()["config"].to_string();
    assert!(!file.contains(&laptop), "gone from the copy too: {file}");
    // Its key was revoked: never said to be a peer again.
    let again = session.run(
        "imux-mesh",
        &["-t", SESSION, "peer", "add", "laptop", "--id", &laptop],
    );
    let why = String::from_utf8_lossy(&again.stderr);
    assert!(!again.status.success() && why.contains("revoked"), "{why}");

    // The store stopped: the node, reloaded, takes the files, which know
    // all the store knew: laptop neither a peer nor let back in.
    let stopped = session.run("imux", &["store", "stop", "-t", SESSION]);
    assert!(stopped.status.success(), "{stopped:?}");
    let reloaded = session.until("mesh.reload", "{}", |_| true);
    assert!(reloaded.is_object(), "{reloaded}");
    let config = session.until("mesh.config", "{}", |answer| answer["kept"] != "store");
    assert!(config["config"]["peer"].get("laptop").is_none(), "{config}");
    assert!(config["config"]["peer"].get("dash").is_some(), "{config}");
    let peers = session.call("mesh.peers", "{}").unwrap();
    assert!(!peers.to_string().contains(&laptop), "{peers}");
    // Revoked still: a revocation now goes to this machine's records alone.
    session
        .call("mesh.revoke", r#"{"peer": "dash", "why": "no store"}"#)
        .unwrap();
    let revoked = (0..100)
        .map(|_| {
            std::thread::sleep(Duration::from_millis(100));
            revoked()
        })
        .find(|revoked| revoked.contains(&dash))
        .unwrap_or_default();
    assert!(
        revoked.contains(&laptop) && revoked.contains(&dash),
        "{revoked}"
    );
    assert!(!revoked_file.exists(), "nothing written in the open");

    // A peer taken away while no store answers: the store, come back
    // with its older configuration, does not bring it back.
    let gone = session.run("imux-mesh", &["-t", SESSION, "peer", "rm", "dash"]);
    assert!(gone.status.success(), "{gone:?}");
    let started = session.run("imux", &["store", "start", "-t", SESSION]);
    assert!(started.status.success(), "{started:?}");
    let config = session.until("mesh.config", "{}", |answer| answer["kept"] == "store");
    assert!(config["config"]["peer"].get("dash").is_none(), "{config}");
    let kept = session.call("store.mesh.config", "{}").unwrap();
    assert!(kept["config"]["peer"].get("dash").is_none(), "{kept}");
    assert!(kept["config"]["peer"].get("direct").is_some(), "{kept}");
}

/// Runs where a token is given, as `tests/token.rs` does: `IMUX_TEST_PKCS11`
/// (`SoftHSM`'s module in CI), `IMUX_PKCS11_PIN` when its keys want one,
/// and a P-256 key with ID 03 (PIV slot 9d) that may derive.
#[test]
fn the_node_key_is_sealed_to_a_token_into_the_store_and_moves_with_export_and_import() {
    let Ok(module) = std::env::var("IMUX_TEST_PKCS11") else {
        eprintln!("no IMUX_TEST_PKCS11: no token to seal to");
        return;
    };
    let dir = std::env::temp_dir().join(format!("imux-mesh-keys-{}", std::process::id()));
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
    let state = dir.join("state/imux/mesh");
    let session = Session { dir: dir.clone() };
    let mesh = |args: &[&str]| {
        let mut all = vec!["-t", SESSION];
        all.extend_from_slice(args);
        session.run("imux-mesh", &all)
    };
    // The key as a machine with no YubiKey keeps it: open.
    let open = state.join("key");
    let before = imux_mesh::identity::Keypair::generate_ed25519();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(&open, before.to_protobuf_encoding().unwrap()).unwrap();
    std::fs::set_permissions(&open, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let id = before.public().to_peer_id().to_string();
    assert!(
        session
            .run("imux", &["new", "-s", SESSION, "-d"])
            .status
            .success()
    );
    session.until("store.mesh.keys", "{}", Value::is_array);
    // No YubiKey: the open file, never in the store.
    let said = mesh(&["id"]);
    assert_eq!(String::from_utf8_lossy(&said.stdout).trim(), id);
    assert_eq!(
        session.call("store.mesh.keys", "{}").unwrap(),
        Value::from(Vec::<Value>::new())
    );

    // Sealed to the token: in the store and the state folder, the same
    // peer ID, the open file gone.
    let unlocked = mesh(&["key", "seal", "--pkcs11", &module, "9d"]);
    assert!(unlocked.status.success(), "{unlocked:?}");
    let keys = session.call("store.mesh.keys", "{}").unwrap();
    assert_eq!(keys[0]["public"], id.as_str(), "{keys}");
    assert_eq!(keys[0]["name"], "node", "{keys}");
    assert!(!open.exists(), "the open key removed");
    let sealed = session
        .call("store.mesh.sealed", r#"{"name":"node"}"#)
        .unwrap();
    let sealed = sealed["sealed"].as_str().unwrap().to_owned();
    assert!(sealed.starts_with("imux-sealed-1:piv:9d:"), "{sealed}");
    assert_eq!(
        std::fs::read_to_string(state.join("key.sealed"))
            .unwrap()
            .trim(),
        sealed
    );
    let unlock = std::fs::read_to_string(state.join("unlock")).unwrap();
    assert!(unlock.starts_with("pkcs11 "), "{unlock}");
    let said = mesh(&["id"]);
    assert_eq!(String::from_utf8_lossy(&said.stdout).trim(), id, "{said:?}");

    // The state folder's copy lost: given back by the store.
    std::fs::remove_file(state.join("key.sealed")).unwrap();
    let said = mesh(&["id"]);
    assert_eq!(String::from_utf8_lossy(&said.stdout).trim(), id, "{said:?}");
    assert!(state.join("key.sealed").exists());

    // Listed; exported open (0600); another key imported, sealed too.
    let list: Value = serde_json::from_slice(&mesh(&["key", "list"]).stdout).unwrap();
    assert_eq!(list["store"][0]["public"], id.as_str(), "{list}");
    assert_eq!(list["yubikey"]["slot"], "9d", "{list}");
    assert_eq!(list["folder"]["sealed"], true, "{list}");
    assert_eq!(list["folder"]["open"], false, "{list}");
    let out = dir.join("exported.key");
    let exported = mesh(&["key", "export", out.to_str().unwrap()]);
    assert!(exported.status.success(), "{exported:?}");
    let back = imux_mesh::identity::Keypair::from_protobuf_encoding(&std::fs::read(&out).unwrap())
        .unwrap();
    assert_eq!(back.public().to_peer_id().to_string(), id);
    let mode =
        std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&out).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
    let refused = mesh(&["key", "export", out.to_str().unwrap()]);
    assert!(!refused.status.success(), "never over a file there");

    let other = imux_mesh::identity::Keypair::generate_ed25519();
    let other_id = other.public().to_peer_id().to_string();
    let file = dir.join("other.key");
    std::fs::write(&file, other.to_protobuf_encoding().unwrap()).unwrap();
    std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let imported = mesh(&["key", "import", file.to_str().unwrap()]);
    assert!(imported.status.success(), "{imported:?}");
    let imported: Value = serde_json::from_slice(&imported.stdout).unwrap();
    assert_eq!(imported["id"], other_id.as_str());
    assert_eq!(imported["was"], id.as_str());
    let keys = session.call("store.mesh.keys", "{}").unwrap();
    assert_eq!(keys[0]["public"], other_id.as_str(), "{keys}");
    let said = mesh(&["id"]);
    assert_eq!(String::from_utf8_lossy(&said.stdout).trim(), other_id);
    assert!(!open.exists(), "sealed, never left open");

    // A session started with no PIN: its node locked until imux mesh
    // unlock gives it one.
    assert!(
        session
            .run("imux", &["kill", "-t", SESSION])
            .status
            .success()
    );
    let mut new = Command::new(bin("imux"));
    new.args(["new", "-s", SESSION, "-d"]);
    session.env(&mut new);
    new.env_remove("IMUX_PKCS11_PIN");
    assert!(new.status().unwrap().success());
    let locked = session.until("mesh.peers", "{}", |peers| {
        peers["off"]
            .as_str()
            .is_some_and(|off| off.contains("locked"))
    });
    assert_eq!(locked["id"], "", "{locked}");
    let unlocked = mesh(&["unlock"]);
    assert!(unlocked.status.success(), "{unlocked:?}");
    let unlocked: Value = serde_json::from_slice(&unlocked.stdout).unwrap();
    assert_eq!(unlocked["id"], other_id.as_str(), "{unlocked}");
    let peers = session.call("mesh.peers", "{}").unwrap();
    assert_eq!(peers["id"], other_id.as_str(), "{peers}");
}

#[test]
fn a_node_whose_key_is_on_a_token_starts_locked_and_runs_with_a_key_of_its_own_once_unlocked() {
    let Ok(module) = std::env::var("IMUX_TEST_PKCS11") else {
        eprintln!("no IMUX_TEST_PKCS11: no token to keep the key on");
        return;
    };
    let dir = std::env::temp_dir().join(format!("imux-mesh-tokenkey-{}", std::process::id()));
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
    let session = Session { dir: dir.clone() };
    let mesh = |args: &[&str]| {
        let mut all = vec!["-t", SESSION];
        all.extend_from_slice(args);
        session.run("imux-mesh", &all)
    };
    // The node's key kept on the token (slot 9e): its key printed, for the
    // CA to sign; the node's certificate in [ca] chain.
    let marked = mesh(&["key", "token", "--pkcs11", &module]);
    assert!(marked.status.success(), "{marked:?}");
    let marked: Value = serde_json::from_slice(&marked.stdout).unwrap();
    let on_token = imux_mesh::cert::key_from_text(marked["key"].as_str().unwrap()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (root, ca) = (
        imux_mesh::identity::Keypair::generate_ecdsa(),
        imux_mesh::identity::Keypair::generate_ecdsa(),
    );
    let ca_cert = imux_mesh::cert::Cert::sign(
        &imux_mesh::cert::body(
            imux_mesh::cert::Kind::Ca,
            "fleet",
            &ca.public(),
            "admin",
            now,
            365,
        ),
        &root,
    )
    .unwrap();
    let node_cert = imux_mesh::cert::Cert::sign(
        &imux_mesh::cert::body(
            imux_mesh::cert::Kind::Node,
            "db1",
            &on_token,
            "operator",
            now,
            90,
        ),
        &ca,
    )
    .unwrap();
    let chain = dir.join("db1.chain");
    std::fs::write(
        &chain,
        format!("{}\n{}\n", node_cert.to_text(), ca_cert.to_text()),
    )
    .unwrap();
    std::fs::write(
        dir.join("config/imux/mesh.toml"),
        format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n[ca]\nroot = \"{}\"\nchain = '{}'\n",
            imux_mesh::cert::key_to_text(&root.public()),
            chain.display()
        ),
    )
    .unwrap();
    // Asked for itself, the node says its key is on a token.
    let id = mesh(&["id"]);
    assert!(!id.status.success());
    assert!(
        String::from_utf8_lossy(&id.stderr).contains("on a token"),
        "{id:?}"
    );

    // Started with no PIN: locked, saying where its key is.
    let mut new = Command::new(bin("imux"));
    new.args(["new", "-s", SESSION, "-d"]);
    session.env(&mut new);
    new.env_remove("IMUX_PKCS11_PIN");
    assert!(new.status().unwrap().success());
    let locked = session.until("mesh.peers", "{}", |peers| {
        peers["off"]
            .as_str()
            .is_some_and(|off| off.contains("locked: its key is on a YubiKey"))
    });
    assert_eq!(locked["id"], "", "{locked}");
    // Nor does a command go out with a key no peer knows.
    let asked = mesh(&["run", "nowhere", "--", "true"]);
    let said = String::from_utf8_lossy(&asked.stderr);
    assert!(said.contains("imux mesh unlock"), "{said}");

    // Unlocked: a key of its own for this run, never the token's.
    let unlocked = mesh(&["unlock"]);
    assert!(unlocked.status.success(), "{unlocked:?}");
    let unlocked: Value = serde_json::from_slice(&unlocked.stdout).unwrap();
    let running = unlocked["id"].as_str().unwrap().to_owned();
    assert_ne!(running, on_token.to_peer_id().to_string());
    assert_eq!(unlocked["off"], "", "started: {unlocked}");
    let peers = session.call("mesh.peers", "{}").unwrap();
    assert_eq!(peers["id"], running.as_str(), "{peers}");
    // A shell command still reaches the mesh, through the session's node:
    // answered by it (no such peer), not refused for want of a key.
    let asked = mesh(&["run", "nowhere", "--", "true"]);
    let said = String::from_utf8_lossy(&asked.stderr);
    assert!(!said.contains("on a token"), "{said}");
    assert!(!said.contains("imux mesh unlock"), "{said}");
    assert!(said.contains("nowhere"), "{said}");
}
