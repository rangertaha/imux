//! Peers found by ID: a hub (a bootstrap node, allowed to connect but
//! to call nothing), a node known to it, and a node that knows the other
//! only by its peer ID, finding it through the hub.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::time::Duration;

use imux_mesh::{Ask, Audit, Config, Here, Local, Node, Started};
use libp2p::identity::Keypair;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// A node of `config`, its session answering every call with its name.
async fn node(config: &str, key: Keypair, session: &'static str) -> Started {
    let (local, mut asked) = mpsc::channel(64);
    tokio::spawn(async move {
        while let Some(asked) = asked.recv().await {
            if let Local::Call { reply, .. } = asked {
                let _ = reply.send(Ok(json!({ "session": session })));
            }
        }
    });
    let here = Here {
        session: session.into(),
        imux: None,
        trust: imux_mesh::trust::Trust::default(),
    };
    Node::start(
        Config::parse(config).unwrap(),
        key,
        here,
        local,
        Audit::open(None).unwrap(),
    )
    .await
    .unwrap()
}

async fn call(node: &Started, to: &str) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    node.asks
        .send(Ask::Call {
            node: to.into(),
            method: "pane.list".into(),
            params: json!({}),
            role: None,
            reply,
        })
        .await
        .unwrap();
    answer.await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_is_found_by_its_id_through_a_bootstrap_node() {
    let (hub_key, a_key, b_key) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let (a, b) = (a_key.public().to_peer_id(), b_key.public().to_peer_id());
    let hub = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n\
             [peer.a]\nid = \"{a}\"\nrole = \"none\"\n\
             [peer.b]\nid = \"{b}\"\nrole = \"none\"\n"
        ),
        hub_key,
        "hub",
    )
    .await;
    let bootstrap = format!("{}/p2p/{}", hub.listening[0], hub.id);
    let _b = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nbootstrap = [\"{bootstrap}\"]\n\
             [peer.a]\nid = \"{a}\"\n"
        ),
        b_key,
        "b",
    )
    .await;
    // a knows b by its ID only: no address.
    let a_node = node(
        &format!("bootstrap = [\"{bootstrap}\"]\n[peer.b]\nid = \"{b}\"\n"),
        a_key,
        "a",
    )
    .await;
    let mut answer = Err(String::new());
    for _ in 0..50 {
        answer = call(&a_node, "b").await;
        if answer.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(answer.unwrap()["session"], "b");

    // Without a bootstrap node, an ID alone reaches no one.
    let alone = node(
        &format!("[peer.b]\nid = \"{b}\"\n"),
        Keypair::generate_ed25519(),
        "c",
    )
    .await;
    assert!(call(&alone, "b").await.is_err());

    // The hub may connect to b, but b takes no calls from it.
    let hub_calls = call(&hub, "b").await;
    assert!(
        hub_calls.as_ref().unwrap_err().contains("not allowed"),
        "{hub_calls:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_behind_nat_is_reached_through_a_relay() {
    let (relay_key, a_key, b_key) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let (a, b) = (a_key.public().to_peer_id(), b_key.public().to_peer_id());
    let relay = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nrelay = true\n\
             [peer.a]\nid = \"{a}\"\nrole = \"none\"\n\
             [peer.b]\nid = \"{b}\"\nrole = \"none\"\n"
        ),
        relay_key,
        "relay",
    )
    .await;
    let through = format!("{}/p2p/{}", relay.listening[0], relay.id);
    // b listens on nothing of its own: only through the relay.
    let _b = node(
        &format!("relays = [\"{through}\"]\n[peer.a]\nid = \"{a}\"\n"),
        b_key,
        "b",
    )
    .await;
    let a_node = node(
        &format!(
            "[peer.relay]\nid = \"{}\"\nrole = \"none\"\n\
             [peer.b]\nid = \"{b}\"\naddr = [\"{through}/p2p-circuit/p2p/{b}\"]\n",
            relay.id
        ),
        a_key,
        "a",
    )
    .await;
    let mut answer = Err(String::new());
    for _ in 0..50 {
        answer = call(&a_node, "b").await;
        if answer.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(answer.unwrap()["session"], "b");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_network_lets_in_only_those_with_its_key() {
    let dir = std::env::temp_dir().join(format!("imux-mesh-pnet-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (ours, theirs) = (dir.join("ours.key"), dir.join("theirs.key"));
    std::fs::write(&ours, imux_mesh::config::new_pnet_key()).unwrap();
    std::fs::write(&theirs, imux_mesh::config::new_pnet_key()).unwrap();
    let (home_key, a_key, b_key, c_key) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let peers = format!(
        "[peer.a]\nid = \"{}\"\n[peer.b]\nid = \"{}\"\n[peer.c]\nid = \"{}\"\n",
        a_key.public().to_peer_id(),
        b_key.public().to_peer_id(),
        c_key.public().to_peer_id(),
    );
    let home = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/tcp/0\"]\npnet = \"{}\"\n{peers}",
            ours.display()
        ),
        home_key,
        "home",
    )
    .await;
    let to_home = |pnet: Option<&std::path::Path>| {
        format!(
            "{}[peer.home]\naddr = [\"{}\"]\nid = \"{}\"\n",
            pnet.map(|key| format!("pnet = \"{}\"\n", key.display()))
                .unwrap_or_default(),
            home.listening[0],
            home.id
        )
    };
    // The key: in. Another key, or none: not even a handshake.
    let a = node(&to_home(Some(&ours)), a_key, "a").await;
    assert_eq!(call(&a, "home").await.unwrap()["session"], "home");
    let b = node(&to_home(Some(&theirs)), b_key, "b").await;
    assert!(call(&b, "home").await.is_err());
    let c = node(&to_home(None), c_key, "c").await;
    assert!(call(&c, "home").await.is_err());

    // QUIC cannot carry the key: refused, not silently open.
    let quic = format!(
        "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\npnet = \"{}\"\n",
        ours.display()
    );
    assert!(Config::parse(&quic).unwrap_err().contains("QUIC"));
    let _ = std::fs::remove_dir_all(&dir);
}
