//! The mesh's records (`imux mesh`), kept here while the store runs; the
//! mesh keeps them in files only when no store answers:
//!
//! * `mesh_config:machine`: what `mesh.toml` says (its listen addresses,
//!   bootstrap nodes and relays, its peers and their grants), as JSON;
//! * `mesh_trust:machine`: peers revoked here and the revocation lists
//!   taken. Only ever added to: a revocation is never lost to a write
//!   that did not know of it;
//! * `mesh_peer`: each node's peers as it last saw them (connected,
//!   where, until when admitted), by session and peer ID: a session's
//!   forgotten as its store starts and as it ends;
//! * `mesh_door`: where each session's node takes the machine's shell
//!   commands (`NAME.mesh`).
//!
//! Private keys are never kept here: they stay in their files, or on a
//! hardware key.

use serde_json::{Value, json};

use crate::database::Database;

/// The tables, defined when missing.
pub(crate) const TABLES: &str = "DEFINE TABLE IF NOT EXISTS mesh_config SCHEMALESS;
     DEFINE TABLE IF NOT EXISTS mesh_trust SCHEMALESS;
     DEFINE TABLE IF NOT EXISTS mesh_peer SCHEMALESS;
     DEFINE TABLE IF NOT EXISTS mesh_door SCHEMALESS;";

/// The methods, and the role each needs: reading what grants access an
/// operator may, changing it only an admin (the mesh's node is one).
pub(crate) const METHODS: [(&str, imux_kernel::Role); 7] = {
    use imux_kernel::Role::{Admin, Operator, Viewer};
    [
        ("store.mesh.config", Operator),
        ("store.mesh.configure", Admin),
        ("store.mesh.trust", Operator),
        ("store.mesh.trusted", Admin),
        ("store.mesh.peers", Viewer),
        ("store.mesh.doors", Viewer),
        ("store.mesh.door", Admin),
    ]
};

/// The topic a node tells its peers' state on.
pub(crate) const PEER_TOPIC: &str = "mesh.peer";

/// The topic a change of what grants access is told on (`{what:
/// "config" | "trust"}`), whoever made it: the session's mesh node takes
/// it at once (reloaded, its copy in the state folder refreshed), an
/// admin's call made straight to the store as much as its own.
pub(crate) const CHANGED_TOPIC: &str = "store.mesh.changed";

/// What call `method`, answered, changed: told on [`CHANGED_TOPIC`].
pub(crate) fn changes(method: &str) -> Option<&'static str> {
    match method {
        "store.mesh.configure" => Some("config"),
        "store.mesh.trusted" => Some("trust"),
        _ => None,
    }
}

/// The first row of the first statement's answer, if any.
fn first_row(results: Vec<Value>) -> Value {
    results
        .into_iter()
        .next()
        .and_then(|rows| rows.as_array().and_then(|rows| rows.first().cloned()))
        .unwrap_or(Value::Null)
}

/// The rows of the first statement's answer.
fn rows(results: Vec<Value>) -> Value {
    results
        .into_iter()
        .next()
        .filter(Value::is_array)
        .unwrap_or_else(|| json!([]))
}

/// A list of text at `key`, refused unless it is one.
fn texts(params: &Value, key: &str) -> Result<Vec<String>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{key}: a list of text"))
            })
            .collect(),
        Some(_) => Err(format!("{key}: a list of text")),
    }
}

/// Answers `store.mesh.*` call `method`; none when it is no such call.
pub(crate) fn call(
    db: &Database,
    session: &str,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    let text = |key: &str| imux_kernel::params::text(params, key);
    Some(match method {
        "store.mesh.config" => db
            .query("SELECT config, at FROM mesh_config:machine", Value::Null)
            .map(|results| {
                let row = first_row(results);
                json!({ "config": row["config"], "at": row["at"] })
            }),
        "store.mesh.configure" => match params.get("config") {
            Some(config) if config.is_object() => db
                .query(
                    "UPSERT mesh_config:machine CONTENT { config: $config, at: time::now() } RETURN NONE",
                    json!({ "config": config }),
                )
                .map(|_| json!({})),
            _ => Err("store.mesh.configure takes {config}: mesh.toml as JSON".to_owned()),
        },
        "store.mesh.trust" => db
            .query("SELECT revoked, revocations FROM mesh_trust:machine", Value::Null)
            .map(|results| {
                let row = first_row(results);
                let list = |key: &str| row.get(key).filter(|v| v.is_array()).cloned().unwrap_or_else(|| json!([]));
                json!({ "revoked": list("revoked"), "revocations": list("revocations") })
            }),
        "store.mesh.trusted" => (|| {
            let revoked = texts(params, "revoked")?;
            let revocations = texts(params, "revocations")?;
            // Added to, never replaced: what another write knew stays.
            db.query(
                "UPSERT mesh_trust:machine SET
                    revoked = array::union(revoked ?? [], $revoked),
                    revocations = array::union(revocations ?? [], $revocations),
                    at = time::now()
                 RETURN NONE",
                json!({ "revoked": revoked, "revocations": revocations }),
            )?;
            Ok(json!({}))
        })(),
        "store.mesh.peers" => db
            .query(
                // A record's `id` is its own: the peer's kept as `peer`.
                "SELECT session, peer AS id, name, connected, addr, until, at_ms FROM mesh_peer WHERE !$of OR session = $of ORDER BY session, name",
                json!({ "of": params.get("session").cloned().unwrap_or(Value::Null) }),
            )
            .map(rows),
        "store.mesh.doors" => db
            .query(
                "SELECT session, path, peer AS id FROM mesh_door WHERE !$id OR peer = $id ORDER BY session",
                json!({ "id": params.get("id").cloned().unwrap_or(Value::Null) }),
            )
            .map(rows),
        "store.mesh.door" => (|| {
            let path = text("path")?.ok_or("store.mesh.door takes {path, id, open}")?;
            let id = text("id")?.ok_or("store.mesh.door takes {path, id, open}")?;
            let door = text("session")?.unwrap_or_else(|| session.to_owned());
            if params["open"] == false {
                db.query(
                    "DELETE type::record('mesh_door', $sess) WHERE path = $path",
                    json!({ "sess": door, "path": path }),
                )?;
            } else {
                db.query(
                    "UPSERT type::record('mesh_door', $sess) CONTENT { session: $sess, path: $path, peer: $id, at: time::now() } RETURN NONE",
                    json!({ "sess": door, "path": path, "id": id }),
                )?;
            }
            Ok(json!({}))
        })(),
        _ => return None,
    })
}

/// A node's word on one of its peers (`mesh.peer`): kept as its last
/// state, by session and peer ID.
pub(crate) fn keep_peer(db: &Database, session: &str, data: &Value) {
    let Some(id) = data["id"].as_str() else {
        return;
    };
    db.write(
        "UPSERT type::record('mesh_peer', [$sess, $id]) MERGE $data",
        json!({
            "sess": session,
            "id": id,
            "data": {
                "session": session,
                "peer": id,
                "name": data["name"],
                "connected": data["connected"],
                "addr": data["addr"],
                "until": data["until"],
                "at_ms": data["at_ms"],
            },
        }),
    );
}

/// Session `session`'s nodes' word on their peers forgotten: kept while
/// it runs, never past it (its node's last word, a run before, no longer
/// true). Done as its store starts and as its session ends.
pub(crate) fn forget_peers(db: &Database, session: &str) {
    db.write(
        "DELETE mesh_peer WHERE session = $sess",
        json!({ "sess": session }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(clippy::expect_used, reason = "tests")]
    fn the_mesh_s_records_kept_and_never_fewer_revocations() -> Result<(), String> {
        let folder = crate::scratch::Scratch::new("mesh");
        let db = Database::open(&folder.path().join("db"))?;
        let ask = |method: &str, params: Value| {
            call(&db, "main", method, &params).expect("a store.mesh method")
        };

        // None kept yet; then kept as given.
        assert_eq!(ask("store.mesh.config", json!({}))?["config"], Value::Null);
        let config = json!({ "peer": { "dash": { "id": "12D3KooWdash", "role": "viewer" } } });
        ask("store.mesh.configure", json!({ "config": config }))?;
        assert_eq!(ask("store.mesh.config", json!({}))?["config"], config);
        assert!(ask("store.mesh.configure", json!({ "config": "text" })).is_err());
        // Changes of what grants access are told; reads are not.
        assert_eq!(changes("store.mesh.configure"), Some("config"));
        assert_eq!(changes("store.mesh.trusted"), Some("trust"));
        assert_eq!(changes("store.mesh.config"), None);

        // Revocations added to, never replaced.
        ask(
            "store.mesh.trusted",
            json!({ "revoked": ["a"], "revocations": ["l1\n"] }),
        )?;
        ask("store.mesh.trusted", json!({ "revoked": ["b"] }))?;
        let trust = ask("store.mesh.trust", json!({}))?;
        assert_eq!(trust["revoked"], json!(["a", "b"]));
        assert_eq!(trust["revocations"], json!(["l1\n"]));
        assert!(ask("store.mesh.trusted", json!({ "revoked": [1] })).is_err());

        // A door, and gone.
        let door = json!({ "path": "/run/imux/main.mesh", "id": "12D3KooWme", "open": true });
        ask("store.mesh.door", door)?;
        let doors = ask("store.mesh.doors", json!({ "id": "12D3KooWme" }))?;
        assert_eq!(doors[0]["path"], "/run/imux/main.mesh");
        assert_eq!(
            ask("store.mesh.doors", json!({ "id": "other" }))?,
            json!([])
        );
        ask(
            "store.mesh.door",
            json!({ "path": "/run/imux/main.mesh", "id": "12D3KooWme", "open": false }),
        )?;
        assert_eq!(ask("store.mesh.doors", json!({}))?, json!([]));

        // A peer's last state, by session and ID.
        for connected in [true, false] {
            keep_peer(
                &db,
                "main",
                &json!({ "id": "12D3KooWdash", "name": "dash", "connected": connected, "at_ms": 1 }),
            );
        }
        let peers = ask("store.mesh.peers", json!({}))?;
        // Its session ended: forgotten, another's kept.
        keep_peer(&db, "other", &json!({ "id": "12D3KooWx", "name": "x" }));
        forget_peers(&db, "main");
        let left = ask("store.mesh.peers", json!({}))?;
        drop(db);
        assert_eq!(left.as_array().map(Vec::len), Some(1), "{left}");
        assert_eq!(left[0]["session"], "other");
        assert_eq!(peers.as_array().map(Vec::len), Some(1), "{peers}");
        assert_eq!(peers[0]["connected"], false);
        assert_eq!(peers[0]["session"], "main");
        Ok(())
    }
}
