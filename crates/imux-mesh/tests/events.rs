//! Events across the mesh: a message from a peer allowed to publish it
//! taken; one from a peer not allowed dropped; a revocation from a peer
//! allowed to revoke ending the revoked peer's access, for good.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use imux_mesh::identity::Keypair;
use imux_mesh::{Ask, Audit, Config, Here, Local, Node, Started};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

type Heard = Arc<Mutex<Vec<(String, Value)>>>;

/// A node of `config`; what its session hears (events, audit entries).
async fn node(config: &str, key: Keypair) -> (Started, Heard) {
    let (local, mut asked) = mpsc::channel(256);
    let heard: Heard = Arc::default();
    let kept = Arc::clone(&heard);
    tokio::spawn(async move {
        while let Some(asked) = asked.recv().await {
            match asked {
                Local::Call { reply, .. } => {
                    let _ = reply.send(Ok(json!({})));
                }
                Local::Event { topic, data } => kept.lock().unwrap().push((topic, data)),
                Local::Audited(entry) => kept.lock().unwrap().push(("audit".into(), entry)),
                Local::Trust(trust) => kept
                    .lock()
                    .unwrap()
                    .push(("trust".into(), trust.to_value())),
                Local::Typed { .. } | Local::Peer(_) | Local::Invited(_) | Local::Notice(_) => {}
            }
        }
    });
    let here = Here {
        session: "main".into(),
        imux: None,
        trust: imux_mesh::trust::Trust::default(),
        token: None,
    };
    let started = Node::start(
        Config::parse(config).unwrap(),
        key,
        here,
        local,
        Audit::open(None).unwrap(),
    )
    .await
    .unwrap();
    (started, heard)
}

async fn call(node: &Started) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    let ask = Ask::Call {
        node: "b".into(),
        method: "pane.list".into(),
        params: json!({}),
        role: None,
        reply,
    };
    node.asks.send(ask).await.unwrap();
    answer.await.unwrap()
}

/// Publishes until it goes out: the mesh forms on a heartbeat.
async fn publish(node: &Started, topic: &str, data: Value) {
    for _ in 0..50 {
        let (reply, answer) = oneshot::channel();
        let ask = Ask::Publish {
            topic: topic.into(),
            data: data.clone(),
            reply,
        };
        node.asks.send(ask).await.unwrap();
        if answer.await.unwrap().is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("{topic} never went out");
}

/// Waits until `heard` holds an entry `done` likes.
async fn until(heard: &Heard, done: impl Fn(&(String, Value)) -> bool) {
    for _ in 0..100 {
        if heard.lock().unwrap().iter().any(&done) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never heard it: {:?}", heard.lock().unwrap());
}

/// An event reaches a peer nothing has connected to yet: it is called.
#[tokio::test(flavor = "multi_thread")]
async fn an_event_calls_the_peers_not_connected() {
    let (a_key, b_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let (a, b) = (a_key.public().to_peer_id(), b_key.public().to_peer_id());
    let (b_node, b_heard) = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nsubscribe = [\"message\"]\n\
             [peer.a]\nid = \"{a}\"\npublish = [\"message\"]\n"
        ),
        b_key,
    )
    .await;
    let (a_node, _) = node(
        &format!(
            "[peer.b]\nid = \"{b}\"\naddr = [\"{}\"]\n",
            b_node.listening[0]
        ),
        a_key,
    )
    .await;
    let (reply, answer) = oneshot::channel();
    a_node
        .asks
        .send(Ask::Publish {
            topic: "message".into(),
            data: json!({"text": "first"}),
            reply,
        })
        .await
        .unwrap();
    assert_eq!(answer.await.unwrap(), Ok(()));
    // Those said while it is called come after, in order.
    for n in 0..20 {
        let (reply, _) = oneshot::channel();
        let ask = Ask::Publish {
            topic: "message".into(),
            data: json!({"text": n}),
            reply,
        };
        a_node.asks.send(ask).await.unwrap();
    }
    until(&b_heard, |(topic, data)| {
        topic == "message" && data["data"]["text"] == 19
    })
    .await;
    let heard: Vec<Value> = b_heard
        .lock()
        .unwrap()
        .iter()
        .filter(|(topic, _)| topic == "message")
        .map(|(_, data)| data["data"]["text"].clone())
        .collect();
    let said: Vec<Value> = std::iter::once(json!("first"))
        .chain((0..20).map(|n| json!(n)))
        .collect();
    assert_eq!(heard, said);
}

#[tokio::test(flavor = "multi_thread")]
async fn events_are_taken_from_those_allowed_and_revocations_hold() {
    let (a_key, b_key, c_key) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let (a, b, c) = (
        a_key.public().to_peer_id(),
        b_key.public().to_peer_id(),
        c_key.public().to_peer_id(),
    );
    let (b_node, b_heard) = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nsubscribe = [\"message\"]\n\
             [peer.a]\nid = \"{a}\"\npublish = [\"message\", \"revoke\"]\n\
             [peer.c]\nid = \"{c}\"\n"
        ),
        b_key,
    )
    .await;
    let to_b = format!(
        "[peer.b]\nid = \"{b}\"\naddr = [\"{}\"]\n",
        b_node.listening[0]
    );
    let (a_node, _) = node(&to_b, a_key).await;
    let (c_node, _) = node(&to_b, c_key).await;
    call(&a_node).await.unwrap();
    call(&c_node).await.unwrap();

    // c may not publish here: its message is dropped, and audited.
    publish(&c_node, "message", json!({"text": "from c"})).await;
    until(&b_heard, |(topic, entry)| {
        topic == "audit"
            && entry["method"] == "event message"
            && entry["status"]
                .as_str()
                .unwrap()
                .contains("may not publish")
    })
    .await;
    // a may: b's session hears it, with who it came from.
    publish(&a_node, "message", json!({"text": "deploying at 5"})).await;
    until(&b_heard, |(topic, data)| {
        topic == "message" && data["from"] == "a" && data["data"]["text"] == "deploying at 5"
    })
    .await;
    assert!(
        !b_heard
            .lock()
            .unwrap()
            .iter()
            .any(|(topic, data)| topic == "message" && data["from"] == "c"),
        "c's message was taken"
    );

    // a revokes c across the mesh: b drops it, and keeps that it did.
    let (reply, answer) = oneshot::channel();
    a_node
        .asks
        .send(Ask::Revoke {
            peer: c.to_string(),
            why: "laptop stolen".into(),
            reply,
        })
        .await
        .unwrap();
    assert_eq!(answer.await.unwrap().unwrap()["told"], true);
    until(&b_heard, |(topic, entry)| {
        topic == "audit"
            && entry["method"] == "revoke"
            && entry["status"].as_str().unwrap().contains("laptop stolen")
    })
    .await;
    assert!(call(&c_node).await.is_err(), "c still reaches b");
    // Told to keep (the store, else the state folder).
    until(&b_heard, |(topic, trust)| {
        topic == "trust" && trust["revoked"] == json!([c.to_string()])
    })
    .await;
    // a is untouched.
    call(&a_node).await.unwrap();
}
