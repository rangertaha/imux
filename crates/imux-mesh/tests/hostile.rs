//! Nodes in one process, over QUIC on the loopback, with a session that
//! answers as the real one does for roles: what a stranger, a viewer
//! typing, a replayed or stale request and a flood get, and what the
//! audit log keeps (never what was typed).
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "tests: one scenario, start to end"
)]

use std::sync::{Arc, Mutex};

use imux_kernel::Role;
use imux_mesh::identity::Keypair;
use imux_mesh::node::request;
use imux_mesh::{Ask, Audit, Config, Local, Node, Started};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// A session that answers every method with who called it, refusing
/// `pane.type` below operator as the real one does.
type Kept<T> = Arc<Mutex<Vec<T>>>;

/// Session `main`, its streams off (no imux to read them with).
fn here() -> imux_mesh::Here {
    imux_mesh::Here {
        session: "main".into(),
        imux: None,
        trust: imux_mesh::trust::Trust::default(),
        token: None,
    }
}

fn session(mut local: mpsc::Receiver<Local>) -> (Kept<Value>, Kept<String>) {
    let audited = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&audited);
    let shown = Arc::new(Mutex::new(Vec::new()));
    let typed = Arc::clone(&shown);
    tokio::spawn(async move {
        while let Some(asked) = local.recv().await {
            match asked {
                Local::Call {
                    method,
                    params,
                    role,
                    reply,
                } => {
                    let answer = if method == "pane.type" && role < Role::Operator {
                        Err("pane.type needs the operator role".to_owned())
                    } else if method == "pane.open" {
                        Ok(json!({"pane": 42}))
                    } else if method == "pane.type" {
                        Ok(json!({"pane": params["pane"], "role": role.name()}))
                    } else {
                        Ok(json!({"method": method, "role": role.name(), "params": params}))
                    };
                    let _ = reply.send(answer);
                }
                Local::Audited(entry) => kept.lock().unwrap().push(entry),
                Local::Typed { peer, pane } => {
                    typed.lock().unwrap().push(format!("{peer} {pane}"));
                }
                Local::Event { .. }
                | Local::Trust(_)
                | Local::Peer(_)
                | Local::Invited(_)
                | Local::Notice(_) => {}
            }
        }
    });
    (audited, shown)
}

/// A node calling only `home` (at `addr`), allowed there or not.
async fn caller(key: Keypair, home: &Started) -> mpsc::Sender<Ask> {
    let config = Config::parse(&format!(
        "[peer.home]\nid = \"{}\"\naddr = [\"{}\"]\n",
        home.id, home.listening[0]
    ))
    .unwrap();
    let (local, _) = mpsc::channel(8);
    Node::start(config, key, here(), local, Audit::open(None).unwrap())
        .await
        .unwrap()
        .asks
}

async fn call(
    node: &mpsc::Sender<Ask>,
    method: &str,
    params: Value,
    role: Option<Role>,
) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    node.send(Ask::Call {
        node: "home".into(),
        method: method.into(),
        params,
        role,
        reply,
    })
    .await
    .unwrap();
    answer.await.unwrap()
}

async fn raw(node: &mpsc::Sender<Ask>, request: imux_mesh::wire::Request) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    node.send(Ask::Raw {
        node: "home".into(),
        request,
        reply,
    })
    .await
    .unwrap();
    answer.await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn hostile_peers_get_nothing_they_may_not_have() {
    let (viewer, operator, flooder, stranger, builder) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let config = Config::parse(&format!(
        "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n\
         [peer.dash]\nid = \"{}\"\n\
         [peer.ci]\nid = \"{}\"\nrole = \"operator\"\n\
         [peer.noisy]\nid = \"{}\"\nreads = 1.0\nreads_burst = 5.0\n\
         [peer.build]\nid = \"{}\"\nrole = \"operator\"\nopen = [\"make *\"]\n",
        viewer.public().to_peer_id(),
        operator.public().to_peer_id(),
        flooder.public().to_peer_id(),
        builder.public().to_peer_id(),
    ))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("imux-mesh-hostile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let log = dir.join("audit.log");
    let (local, asked) = mpsc::channel(256);
    let home = Node::start(
        config,
        Keypair::generate_ed25519(),
        here(),
        local,
        Audit::open(Some(&log)).unwrap(),
    )
    .await
    .unwrap();
    let (audited, shown) = session(asked);

    // A viewer reads, with its role; asking for more gets it nothing.
    let dash = caller(viewer, &home).await;
    let answer = call(&dash, "pane.list", json!({}), None).await.unwrap();
    assert_eq!(answer["role"], "viewer");
    let answer = call(&dash, "pane.list", json!({}), Some(Role::Admin))
        .await
        .unwrap();
    assert_eq!(answer["role"], "viewer", "a role asked for is a ceiling");

    // A viewer typing is refused by the session; the audit keeps that it
    // tried, never the text.
    let typed = call(
        &dash,
        "pane.type",
        json!({"pane": 3, "text": "hunter2"}),
        None,
    )
    .await;
    assert!(typed.unwrap_err().contains("operator"));
    // An operator may, and may lower itself.
    let ci = caller(operator, &home).await;
    assert_eq!(
        call(&ci, "pane.type", json!({"pane": 3, "text": "make"}), None)
            .await
            .unwrap()["role"],
        "operator"
    );
    assert!(
        call(&ci, "pane.type", json!({}), Some(Role::Viewer))
            .await
            .is_err()
    );

    // An operator narrowed to `make`: opens with it, types only into
    // what it opened; the session is told who typed.
    let build = caller(builder, &home).await;
    assert!(
        call(&build, "pane.open", json!({"command": ["sh"]}), None)
            .await
            .unwrap_err()
            .contains("only make")
    );
    let opened = call(
        &build,
        "pane.open",
        json!({"command": ["make", "-k"]}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(opened["pane"], 42);
    assert!(
        call(&build, "pane.type", json!({"pane": 3, "text": "x"}), None)
            .await
            .unwrap_err()
            .contains("opened")
    );
    let typed_in = call(
        &build,
        "pane.type",
        json!({"pane": 42, "text": "y\n"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(typed_in["role"], "operator");
    assert!(
        shown.lock().unwrap().contains(&"build 42".to_owned()),
        "{shown:?}"
    );
    home.asks.send(Ask::Closed { pane: 42 }).await.unwrap();
    assert!(
        call(&build, "pane.type", json!({"pane": 42, "text": "y"}), None)
            .await
            .is_err()
    );

    // The mesh is not a relay: a node's own methods are not for peers.
    let onward = call(&ci, "mesh.call", json!({"node": "other"}), None).await;
    assert!(onward.unwrap_err().contains("another node"));

    // Replayed, stale: refused before the session sees them.
    let once = request("pane.list", &json!({}), None);
    raw(&dash, once.clone()).await.unwrap();
    assert!(raw(&dash, once).await.unwrap_err().starts_with("replayed"));
    let mut stale = request("pane.list", &json!({}), None);
    stale.at_ms -= 60_000;
    assert!(raw(&dash, stale).await.unwrap_err().starts_with("stale"));
    let mut garbled = request("pane.list", &json!({}), None);
    garbled.params = "[1, 2]".into();
    assert!(raw(&dash, garbled).await.is_err());

    // A stranger's connection is closed before it can ask anything.
    let nobody = caller(stranger, &home).await;
    assert!(call(&nobody, "pane.list", json!({}), None).await.is_err());

    // Streams: a stranger's never opens; on a node without them, none do.
    let open = |node: mpsc::Sender<Ask>| async move {
        let (reply, opened) = oneshot::channel();
        let ask = Ask::Open {
            node: "home".into(),
            kind: "output".into(),
            params: serde_json::json!({ "pane": 1 }),
            reply,
        };
        node.send(ask).await.unwrap();
        opened.await.unwrap().map(|_| ())
    };
    assert!(open(nobody.clone()).await.is_err());
    assert!(
        open(dash.clone())
            .await
            .unwrap_err()
            .contains("streams are off")
    );

    // A flood of reads (a viewer's calls): cut to its reads, the others
    // not slowed.
    let noisy = caller(flooder, &home).await;
    let answers =
        futures::future::join_all((0..40).map(|_| call(&noisy, "pane.list", json!({}), None)))
            .await;
    let through = answers.iter().filter(|answer| answer.is_ok()).count();
    assert!((5..=7).contains(&through), "{through} through");
    assert!(
        answers
            .iter()
            .filter_map(|answer| answer.as_ref().err())
            .all(|why| why.starts_with("rate limited"))
    );
    assert!(call(&dash, "pane.list", json!({}), None).await.is_ok());

    // The audit trail: every request answered, nothing typed in it.
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(!text.contains("hunter2"), "{text}");
    let entries: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(entries.iter().any(|entry| entry["peer"] == "dash"
        && entry["method"] == "pane.type"
        && entry["pane"] == 3
        && entry["status"].as_str().unwrap().starts_with("failed")));
    assert!(entries.iter().any(|entry| {
        entry["status"]
            .as_str()
            .unwrap()
            .starts_with("refused: replayed")
    }));
    assert!(
        entries.iter().all(|entry| entry["peer"] != "?"),
        "no stranger got as far as a request"
    );
    assert_eq!(
        audited.lock().unwrap().len(),
        entries.len(),
        "the same entries, as events"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
