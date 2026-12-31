//! End to end: the store in a session, keeping its events and a pane's
//! output (what it showed before the watch too), searched.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![cfg(unix)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

fn imux_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_imux-store")).with_file_name("imux")
}

struct Session {
    dir: PathBuf,
}

impl Session {
    fn imux(&self, args: &[&str]) -> std::process::Output {
        Command::new(imux_bin())
            .args(args)
            .env("IMUX_DIR", self.dir.join("run"))
            .env("IMUX_DIE_WITH", std::process::id().to_string())
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env("IMUX_KEYCHAIN_DIR", self.dir.join("state").join("keychain"))
            .env("XDG_CONFIG_HOME", self.dir.join("config"))
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION")
            .output()
            .unwrap()
    }

    fn new_session(&self, name: &str) {
        let new = self.imux(&["new", "-s", name, "-d"]);
        assert!(new.status.success(), "{new:?}");
    }

    fn call(&self, method: &str, params: &str) -> Result<serde_json::Value, String> {
        self.call_in("store", method, params)
    }

    /// [`Session::call`] in session `target`.
    fn call_in(
        &self,
        target: &str,
        method: &str,
        params: &str,
    ) -> Result<serde_json::Value, String> {
        let out = self.imux(&["call", "-t", target, method, params]);
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    /// Calls `method` until `done` holds of its answer, for up to thirty
    /// seconds.
    fn until(
        &self,
        method: &str,
        params: &str,
        done: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        self.until_in("store", method, params, done)
    }

    /// [`Session::until`] in session `target`, for up to a minute.
    fn until_in(
        &self,
        target: &str,
        method: &str,
        params: &str,
        done: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let mut last = Err(String::new());
        for _ in 0..600 {
            last = self.call_in(target, method, params);
            if let Ok(answer) = &last
                && done(answer)
            {
                return answer.clone();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("{method} {params}: {last:?}");
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for session in ["store", "other"] {
            let _ = self.imux(&["kill", "-t", session]);
        }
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

/// A session `store` whose store is this build's, in a folder `name` of
/// its own (under `target/`: never the system's small temporary folder).
fn session(name: &str) -> Session {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("imux-store-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("config/imux/extensions")).unwrap();
    std::fs::write(
        dir.join("config/imux/extensions/store.toml"),
        format!(
            "command = [{}]\nrole = \"admin\"\n",
            serde_json::Value::from(env!("CARGO_BIN_EXE_imux-store"))
        ),
    )
    .unwrap();
    Session { dir }
}

#[test]
fn a_store_asked_to_end_forgets_its_session_s_peers() {
    let session = session("peers");
    session.new_session("store");
    session.until("store.events", "{}", serde_json::Value::is_array);
    // What the session's mesh node said of a peer (`mesh.peer`, a topic
    // of the session's own): its row, as the store keeps it, written into
    // the store's database beside it.
    let folder = session.dir.join("state/imux/store");
    let file = folder.join("store.sqlite3");
    let id = std::fs::read_to_string(folder.join("key.id")).unwrap();
    let sealed = format!("state/keychain/store.{}", id.trim());
    let mut key = String::new();
    for byte in std::fs::read(session.dir.join(sealed)).unwrap() {
        std::fmt::Write::write_fmt(&mut key, format_args!("{byte:02x}")).unwrap();
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            use sqlx::Connection as _;
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&file)
                .pragma("key", format!("\"x'{key}'\""));
            let mut db = sqlx::SqliteConnection::connect_with(&options)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO mesh_peer (session, peer, name, connected) \
                 VALUES ('store', 'p1', '\"one\"', 'true')",
            )
            .execute(&mut db)
            .await
            .unwrap();
        });
    let peers = session.until("store.mesh.peers", "{}", |peers| {
        peers.as_array().is_some_and(|peers| !peers.is_empty())
    });
    assert_eq!(peers.as_array().map(Vec::len), Some(1), "{peers}");
    // Asked to end (SIGTERM), its session going on.
    let stopped = session.imux(&["store", "stop", "-t", "store"]);
    assert!(stopped.status.success(), "{stopped:?}");
    // Another session's store, on the same database once it is let go.
    session.new_session("other");
    let peers = session.until_in(
        "other",
        "store.mesh.peers",
        "{}",
        serde_json::Value::is_array,
    );
    assert_eq!(
        peers,
        serde_json::json!([]),
        "the stopped session's peers: {peers}"
    );
}

#[test]
fn events_and_output_are_kept_and_found() {
    let session = session("e2e");
    session.new_session("store");
    // The store joins as the session starts.
    session.until("store.events", "{}", serde_json::Value::is_array);

    let opened = session.imux(&[
        "open",
        "-t",
        "store",
        "--",
        "sh",
        "-c",
        "echo before-the-watch; sleep 1; echo after-the-watch; sleep 30",
    ]);
    assert!(opened.status.success());
    let pane = session.until("store.events", r#"{"topic":"pane.opened"}"#, |events| {
        events.as_array().is_some_and(|events| events.len() >= 2)
    })[0]["data"]["pane"]
        .clone();
    session
        .call(
            "store.watch",
            &serde_json::json!({ "pane": pane }).to_string(),
        )
        .unwrap();

    for text in ["before-the-watch", "after-the-watch"] {
        let hits = session.until(
            "store.search",
            &serde_json::json!({ "text": text }).to_string(),
            |hits| hits.as_array().is_some_and(|hits| !hits.is_empty()),
        );
        assert_eq!(hits[0]["pane"], pane, "{hits}");
    }
    let none = session.call("store.search", r#"{"text":"never-printed"}"#);
    assert_eq!(none, Ok(serde_json::json!([])));
    // Every word, in any order.
    let hits = session
        .call("store.search", r#"{"text":"watch AFTER"}"#)
        .unwrap();
    assert!(hits.to_string().contains("after-the-watch"), "{hits}");
    let none = session
        .call("store.search", r#"{"text":"watch never"}"#)
        .unwrap();
    assert_eq!(none, serde_json::json!([]));
    // How the store counts its archive, in SQL, read only.
    let count = session
        .call(
            "store.query",
            r#"{"query":"SELECT count(*) AS n FROM archive WHERE pane = ?","params":[PANE]}"#
                .replace("PANE", &pane.to_string())
                .as_str(),
        )
        .unwrap();
    assert!(count[0]["n"].as_u64().is_some_and(|n| n >= 1), "{count}");
    // A write is refused: the store is read through it, never changed.
    let refused = session.call("store.query", r#"{"query":"DELETE FROM archive"}"#);
    assert!(refused.is_err(), "{refused:?}");
    // Nor after a SELECT, the guard undone first, or a transaction left
    // open: one SELECT is all it takes.
    for query in [
        "PRAGMA query_only = OFF; DELETE FROM archive",
        "SELECT 1; DELETE FROM archive",
        "BEGIN",
        // Before a NUL a whole statement: never the store held after it.
        "SELECT 1)\u{0}",
    ] {
        let refused = session.call(
            "store.query",
            &serde_json::json!({ "query": query }).to_string(),
        );
        assert!(refused.is_err(), "{query}: {refused:?}");
    }
    let again = session
        .call(
            "store.query",
            r#"{"query":"SELECT count(*) AS n FROM archive;"}"#,
        )
        .unwrap();
    assert_eq!(again[0]["n"], count[0]["n"], "nothing taken away");

    // The session's metrics, sampled every ten seconds, are kept.
    let samples = session.until("store.metrics", r#"{"since":"1h"}"#, |samples| {
        samples
            .as_array()
            .is_some_and(|samples| !samples.is_empty())
    });
    assert!(samples[0]["frames"].is_u64(), "{samples}");
    assert!(samples[0]["at"].is_string(), "{samples}");
}

#[test]
fn the_channels_a_session_changed_are_the_next_sessions() {
    let session = session("channels");
    session.new_session("store");
    session.until("store.events", "{}", serde_json::Value::is_array);
    let added = session.call_in(
        "store",
        "fdc3.channel.add",
        r##"{"channel": "desk", "name": "Rates desk", "colour": "#123456"}"##,
    );
    assert!(added.is_ok(), "{added:?}");
    let kept_ids = r#"{"query": "SELECT id FROM fdc3_channel ORDER BY place"}"#;
    session.until("store.query", kept_ids, |rows| {
        rows.as_array()
            .and_then(|rows| rows.last())
            .is_some_and(|row| row["id"] == "desk")
    });
    assert!(session.imux(&["kill", "-t", "store"]).status.success());
    // The next session is given them as its store starts.
    session.new_session("other");
    let channels = session.until_in("other", "fdc3.channels", "{}", |answer| {
        answer["channels"]
            .as_array()
            .is_some_and(|channels| channels.iter().any(|channel| channel["id"] == "desk"))
    });
    let desk = channels["channels"]
        .as_array()
        .and_then(|channels| channels.iter().find(|channel| channel["id"] == "desk"))
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        (&desk["name"], &desk["colour"]),
        (
            &serde_json::json!("Rates desk"),
            &serde_json::json!("#123456")
        )
    );
    // Reset: the config's again, none kept.
    assert!(session.call_in("other", "fdc3.channel.reset", "{}").is_ok());
    session.until_in("other", "store.query", kept_ids, |rows| {
        rows.as_array().is_some_and(Vec::is_empty)
    });
}

#[test]
fn a_fleet_changed_from_imux_is_the_stores_until_it_is_reset() {
    let session = session("fleet");
    std::fs::write(
        session.dir.join("config/imux/fleet.toml"),
        "[node.file1]\nssh = \"deploy@file1\"\n",
    )
    .unwrap();
    session.new_session("store");
    session.until("store.events", "{}", serde_json::Value::is_array);
    assert!(
        session
            .imux(&["fleet", "start", "-t", "store"])
            .status
            .success()
    );
    let names = |nodes: &serde_json::Value| -> Vec<String> {
        nodes
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|node| node["node"].as_str().map(str::to_owned))
            .collect()
    };
    session.until("fleet.nodes", "{}", |nodes| names(nodes) == ["file1"]);
    // Added from imux: the file's nodes and the new one, kept by the
    // store, and the fleet reads them at once.
    let added = session.imux(&[
        "fleet",
        "add",
        "web1",
        "--ssh",
        "deploy@web1",
        "--tag",
        "web",
        "-t",
        "store",
    ]);
    assert!(added.status.success(), "{added:?}");
    let kept = session.call("store.fleet", "{}").unwrap();
    assert!(
        kept["text"]
            .as_str()
            .is_some_and(|text| text.contains("file1") && text.contains("web1")),
        "{kept}"
    );
    session.until("fleet.nodes", "{}", |nodes| {
        names(nodes) == ["file1", "web1"]
    });
    // The file changed now changes nothing: the store's is the inventory.
    std::fs::write(session.dir.join("config/imux/fleet.toml"), "").unwrap();
    assert!(
        session
            .imux(&["fleet", "tag", "web1", "prod", "-t", "store"])
            .status
            .success()
    );
    let nodes = session.until("fleet.nodes", "{}", |nodes| {
        nodes.as_array().into_iter().flatten().any(|node| {
            node["node"] == "web1" && node["tags"] == serde_json::json!(["web", "prod"])
        })
    });
    assert_eq!(names(&nodes), ["file1", "web1"]);
    // A change that would not read is refused, nothing kept.
    let bad = session.imux(&["fleet", "add", "bad", "-t", "store"]);
    assert!(!bad.status.success());
    // Reset: the file's again.
    assert!(
        session
            .imux(&["fleet", "reset", "-t", "store"])
            .status
            .success()
    );
    assert!(session.call("store.fleet", "{}").unwrap()["text"].is_null());
    session.until("fleet.nodes", "{}", |nodes| names(nodes).is_empty());
}

/// Renamed, a session keeps what was kept of it, and what it archives goes
/// on being archived; its old name has none of it.
#[test]
fn a_renamed_session_takes_its_history_with_it() {
    let session = session("renamed");
    session.new_session("store");
    session.until("store.events", "{}", serde_json::Value::is_array);
    let go = session.dir.join("go");
    let script = format!(
        "echo said-before; until [ -e '{}' ]; do sleep 0.1; done; echo said-after; sleep 300",
        go.display()
    );
    let opened = session.imux(&["open", "-t", "store", "--", "sh", "-c", &script]);
    assert!(opened.status.success(), "{opened:?}");
    let panes = session.call("pane.list", "{}").unwrap();
    let pane = &panes.as_array().unwrap().last().unwrap()["pane"];
    let watch = serde_json::json!({ "pane": pane }).to_string();
    session.call("store.watch", &watch).unwrap();
    // One that is not there is refused, never said to be watched.
    let refused = session.call("store.watch", r#"{"pane":999}"#);
    assert!(refused.is_err(), "{refused:?}");
    let some = |hits: &serde_json::Value| hits.as_array().is_some_and(|hits| !hits.is_empty());
    session.until("store.search", r#"{"text":"said-before"}"#, some);
    let out = session.imux(&["rename", "-t", "store", "other"]);
    assert!(out.status.success(), "{out:?}");
    std::fs::write(&go, "").unwrap();
    for text in ["said-before", "said-after"] {
        let asked = serde_json::json!({ "text": text }).to_string();
        session.until_in("other", "store.search", &asked, some);
    }
    let old = r#"{"text":"said-before","session":"store"}"#;
    let left = session.call_in("other", "store.search", old);
    assert_eq!(left, Ok(serde_json::json!([])));
}

/// A store started again goes on archiving what the one before it did:
/// the rest of a long task is there to be found.
#[test]
fn a_store_started_again_goes_on_with_the_panes_it_archived() {
    let session = session("again");
    // The store as its manifest runs it, its process known.
    let line = format!(
        "echo $$ > '{}'; exec '{}'",
        session.dir.join("store.pid").display(),
        env!("CARGO_BIN_EXE_imux-store")
    );
    std::fs::write(
        session.dir.join("config/imux/extensions/store.toml"),
        format!(
            "command = {}\nrole = \"admin\"\n",
            serde_json::json!(["sh", "-c", line])
        ),
    )
    .unwrap();
    session.new_session("store");
    session.until("store.events", "{}", |_| true);
    let mark = session.dir.join("go");
    let opened = session
        .call(
            "pane.open",
            &serde_json::json!({ "command": ["sh", "-c", format!(
                "echo before; until [ -e '{}' ]; do sleep 0.1; done; echo quokka after; sleep 60",
                mark.display()
            )] })
            .to_string(),
        )
        .unwrap();
    let pane = opened["pane"].as_u64().unwrap();
    session
        .call(
            "store.watch",
            &format!(r#"{{"pane": {pane}, "title": "long"}}"#),
        )
        .unwrap();
    // Killed, it is started again by the session.
    let store = std::fs::read_to_string(session.dir.join("store.pid")).unwrap();
    let killed = Command::new("kill").arg("-9").arg(store.trim()).status();
    assert!(killed.unwrap().success());
    std::thread::sleep(Duration::from_secs(1));
    session.until("store.events", "{}", |_| true);
    std::fs::write(&mark, "").unwrap();
    let hits = session.until("store.search", r#"{"text": "quokka"}"#, |hits| {
        hits.as_array().is_some_and(|hits| !hits.is_empty())
    });
    assert_eq!(hits[0]["title"], "long", "{hits}");
}

/// A reader slow to connect to the pane's stream: what the pane writes
/// meanwhile is archived all the same.
#[test]
fn what_a_pane_writes_as_its_stream_opens_is_archived() {
    use std::os::unix::fs::PermissionsExt as _;
    let session = session("opening");
    let slow = session.dir.join("slow-imux");
    std::fs::write(
        &slow,
        format!(
            "#!/bin/sh\n[ \"$1\" = stream ] && sleep 2\nexec '{}' \"$@\"\n",
            imux_bin().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        session.dir.join("config/imux/extensions/store.toml"),
        format!(
            "command = {}\nrole = \"admin\"\n",
            serde_json::json!([env!("CARGO_BIN_EXE_imux-store"), "--imux", slow])
        ),
    )
    .unwrap();
    session.new_session("store");
    session.until("store.events", "{}", |_| true);
    let opened = session
        .call(
            "pane.open",
            &serde_json::json!({
                "command": ["sh", "-c", "echo before; sleep 1; echo quokka between; sleep 60"]
            })
            .to_string(),
        )
        .unwrap();
    let pane = opened["pane"].as_u64().unwrap();
    session
        .call("store.watch", &format!(r#"{{"pane": {pane}}}"#))
        .unwrap();
    std::thread::sleep(Duration::from_secs(5));
    session.until("store.search", r#"{"text": "quokka"}"#, |hits| {
        hits.as_array().is_some_and(|hits| !hits.is_empty())
    });
}
