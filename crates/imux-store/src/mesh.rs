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
//!   commands (`NAME.mesh`);
//! * `mesh_key`: the mesh's keys (`node`, this machine's identity), each
//!   sealed by the mesh before it comes here: its kind and public half in
//!   the clear, its private half never open in the database.

use sea_orm::ActiveValue::Set;
use serde_json::{Value, json};

use crate::database::{Database, said};
use crate::entity::{mesh_key, mesh_peer};

/// The methods, and the role each needs: reading what grants access an
/// operator may, changing it only an admin (the mesh's node is one).
pub(crate) const METHODS: [(&str, imux_kernel::Role); 11] = {
    use imux_kernel::Role::{Admin, Operator, Viewer};
    [
        ("store.mesh.config", Operator),
        ("store.mesh.configure", Admin),
        ("store.mesh.trust", Operator),
        ("store.mesh.trusted", Admin),
        ("store.mesh.peers", Viewer),
        ("store.mesh.doors", Viewer),
        ("store.mesh.door", Admin),
        ("store.mesh.keys", Operator),
        ("store.mesh.sealed", Admin),
        ("store.mesh.seal", Admin),
        ("store.mesh.forget_key", Admin),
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

/// `value`, unless it is null.
fn given(value: &Value) -> Option<Value> {
    (!value.is_null()).then(|| value.clone())
}

/// Text parameter `key`, when given.
fn text_of(params: &Value, key: &str) -> Option<String> {
    params.get(key).and_then(Value::as_str).map(str::to_owned)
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
        "store.mesh.config" => db.mesh_config().map(|row| match row {
            Some(row) => json!({ "config": row.config, "at": said(row.at) }),
            None => json!({ "config": null, "at": null }),
        }),
        "store.mesh.configure" => match params.get("config") {
            Some(config) if config.is_object() => db.configure_mesh(config).map(|()| json!({})),
            _ => Err("store.mesh.configure takes {config}: mesh.toml as JSON".to_owned()),
        },
        "store.mesh.trust" => db.mesh_trust().map(|row| {
            let list = |list: Option<&Value>| {
                list.filter(|list| list.is_array())
                    .cloned()
                    .unwrap_or_else(|| json!([]))
            };
            json!({
                "revoked": list(row.as_ref().map(|row| &row.revoked)),
                "revocations": list(row.as_ref().map(|row| &row.revocations)),
                "handovers": list(row.as_ref().and_then(|row| row.handovers.as_ref())),
            })
        }),
        "store.mesh.trusted" => (|| {
            let revoked = texts(params, "revoked")?;
            let revocations = texts(params, "revocations")?;
            let handovers = texts(params, "handovers")?;
            // Added to, never replaced: what another write knew stays.
            db.add_trust(revoked, revocations, handovers)?;
            Ok(json!({}))
        })(),
        "store.mesh.peers" => db.mesh_peers(text_of(params, "session")).map(|peers| {
            peers
                .into_iter()
                .map(|peer| {
                    json!({
                        "session": peer.session, "id": peer.peer, "name": peer.name,
                        "connected": peer.connected, "addr": peer.addr,
                        "until": peer.until, "at_ms": peer.at_ms,
                    })
                })
                .collect()
        }),
        "store.mesh.doors" => db.mesh_doors(text_of(params, "id")).map(|doors| {
            doors
                .into_iter()
                .map(|door| json!({ "session": door.session, "path": door.path, "id": door.peer }))
                .collect()
        }),
        "store.mesh.door" => (|| {
            let path = text("path")?.ok_or("store.mesh.door takes {path, id, open}")?;
            let id = text("id")?.ok_or("store.mesh.door takes {path, id, open}")?;
            let door = text("session")?.unwrap_or_else(|| session.to_owned());
            db.mesh_door(door, path, id, params["open"] != false)?;
            Ok(json!({}))
        })(),
        "store.mesh.keys" => db.mesh_keys().map(|keys| {
            keys.into_iter()
                .map(|key| {
                    json!({ "name": key.name, "kind": key.kind, "public": key.public, "at": said(key.at) })
                })
                .collect()
        }),
        "store.mesh.sealed" => (|| {
            let name = text("name")?.ok_or("store.mesh.sealed takes {name}")?;
            Ok(match db.mesh_key(name)? {
                Some(key) => json!({
                    "name": key.name, "kind": key.kind, "public": key.public,
                    "sealed": key.sealed, "at": said(key.at),
                }),
                None => json!({ "sealed": null }),
            })
        })(),
        "store.mesh.seal" => (|| {
            let usage = "store.mesh.seal takes {name, kind, public, sealed}";
            let (Some(name), Some(kind), Some(public), Some(sealed)) =
                (text("name")?, text("kind")?, text("public")?, text("sealed")?)
            else {
                return Err(usage.to_owned());
            };
            // Sealed by the mesh, never an open key: one that does not say
            // it is sealed is refused.
            if !sealed.starts_with(SEALED) {
                return Err(format!("{usage}: sealed is not a sealed key"));
            }
            db.keep_mesh_key(mesh_key::ActiveModel {
                name: Set(name),
                kind: Set(kind),
                public: Set(public),
                sealed: Set(sealed),
                at: Set(chrono::Utc::now()),
            })?;
            Ok(json!({}))
        })(),
        "store.mesh.forget_key" => (|| {
            let name = text("name")?.ok_or("store.mesh.forget_key takes {name}")?;
            Ok(json!({ "forgotten": db.forget_mesh_key(name)? }))
        })(),
        _ => return None,
    })
}

/// How a sealed key begins (`imux_mesh::vault`): what the store takes.
const SEALED: &str = "imux-sealed-";

/// A node's word on one of its peers (`mesh.peer`): kept as its last
/// state, by session and peer ID.
pub(crate) fn keep_peer(db: &Database, session: &str, data: &Value) {
    let Some(id) = data["id"].as_str() else {
        return;
    };
    db.keep_peer(mesh_peer::ActiveModel {
        session: Set(session.to_owned()),
        peer: Set(id.to_owned()),
        name: Set(given(&data["name"])),
        connected: Set(given(&data["connected"])),
        addr: Set(given(&data["addr"])),
        until: Set(given(&data["until"])),
        at_ms: Set(given(&data["at_ms"])),
    });
}

/// Session `session`'s nodes' word on their peers forgotten: kept while
/// it runs, never past it (its node's last word, a run before, no longer
/// true). Done as its store starts and as its session ends.
pub(crate) fn forget_peers(db: &Database, session: &str) {
    db.forget_peers(session);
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
        assert_eq!(
            ask("store.mesh.trust", json!({}))?["handovers"],
            json!([]),
            "a row with no handovers (as one kept before them) reads as none"
        );
        ask(
            "store.mesh.trusted",
            json!({ "revoked": ["b"], "handovers": ["h1"] }),
        )?;
        ask("store.mesh.trusted", json!({ "handovers": ["h2", "h1"] }))?;
        let trust = ask("store.mesh.trust", json!({}))?;
        assert_eq!(trust["revoked"], json!(["a", "b"]));
        assert_eq!(trust["revocations"], json!(["l1\n"]));
        assert_eq!(trust["handovers"], json!(["h1", "h2"]));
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

        // A key, sealed: listed without its sealed half, which only
        // the call that asks for it by name gives.
        let key = json!({
            "name": "node", "kind": "ed25519", "public": "12D3KooWme",
            "sealed": "imux-sealed-1:piv:9d:AAAA",
        });
        ask("store.mesh.seal", key)?;
        let keys = ask("store.mesh.keys", json!({}))?;
        assert_eq!(keys[0]["public"], "12D3KooWme");
        assert!(keys[0].get("sealed").is_none(), "{keys}");
        let sealed = ask("store.mesh.sealed", json!({ "name": "node" }))?;
        assert_eq!(sealed["sealed"], "imux-sealed-1:piv:9d:AAAA");
        assert_eq!(
            ask("store.mesh.sealed", json!({ "name": "other" }))?["sealed"],
            Value::Null
        );
        // An open key is never taken.
        let open =
            json!({ "name": "node", "kind": "ed25519", "public": "x", "sealed": "CAESQ..." });
        assert!(ask("store.mesh.seal", open).is_err());
        assert_eq!(
            ask("store.mesh.forget_key", json!({ "name": "node" }))?["forgotten"],
            true
        );
        assert_eq!(ask("store.mesh.keys", json!({}))?, json!([]));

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
