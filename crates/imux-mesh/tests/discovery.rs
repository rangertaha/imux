//! Peers found by ID: a hub (a bootstrap node, allowed to connect but
//! to call nothing), a node known to it, and a node that knows the other
//! only by its peer ID, finding it through the hub.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::time::Duration;

use imux_mesh::identity::Keypair;
use imux_mesh::{Ask, Audit, Config, Here, Local, Node, Started};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// A node of `config`, its session answering every call with its name.
async fn node(config: &str, key: Keypair, session: &'static str) -> Started {
    node_told(config, key, session).await.0
}

/// A node of `config`, as [`node`], and what it tells its session: its
/// audit's lines (`{"audit": line}`) and events (`{"event": topic,
/// "data": data}`).
async fn node_told(
    config: &str,
    key: Keypair,
    session: &'static str,
) -> (Started, mpsc::UnboundedReceiver<Value>) {
    let (local, mut asked) = mpsc::channel(64);
    let (told, heard) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(asked) = asked.recv().await {
            match asked {
                Local::Call { reply, .. } => {
                    let _ = reply.send(Ok(json!({ "session": session })));
                }
                Local::Audited(line) => {
                    let _ = told.send(json!({ "audit": line }));
                }
                Local::Event { topic, data } => {
                    let _ = told.send(json!({ "event": topic, "data": data }));
                }
                _ => {}
            }
        }
    });
    let here = Here {
        session: session.into(),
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

/// Why a node cannot listen is said, which its restart goes by.
#[tokio::test(flavor = "multi_thread")]
async fn an_address_in_use_is_said_to_be() {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let (local, _asked) = mpsc::channel(1);
    let refused = Node::start(
        Config::parse(&format!(
            "listen = [\"/ip4/127.0.0.1/udp/{port}/quic-v1\"]\n"
        ))
        .unwrap(),
        Keypair::generate_ed25519(),
        Here::default(),
        local,
        Audit::open(None).unwrap(),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("in use"), "{refused}");
}

/// A relay not there yet as the node starts, then restarted: the node is
/// reached through it each time it is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_went_is_asked_again() {
    let (relay_key, a_key, b_key) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let id = |key: &Keypair| key.public().to_peer_id();
    let (relay_id, a, b) = (id(&relay_key), id(&a_key), id(&b_key));
    // A port that was free a moment ago: the relay comes back to it.
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .and_then(|socket| socket.local_addr())
        .unwrap()
        .port();
    let at = format!("/ip4/127.0.0.1/udp/{port}/quic-v1");
    let through = format!("{at}/p2p/{relay_id}");
    let _b = node(
        &format!("relays = [\"{through}\"]\n[peer.a]\nid = \"{a}\"\n"),
        b_key,
        "b",
    )
    .await;
    let a_node = node(
        &format!(
            "[peer.relay]\nid = \"{relay_id}\"\nrole = \"none\"\n\
             [peer.b]\nid = \"{b}\"\naddr = [\"{through}/p2p-circuit/p2p/{b}\"]\n"
        ),
        a_key,
        "a",
    )
    .await;
    for _ in 0..2 {
        let relay = node(
            &format!(
                "listen = [\"{at}\"]\nrelay = true\n\
                 [peer.a]\nid = \"{a}\"\nrole = \"none\"\n\
                 [peer.b]\nid = \"{b}\"\nrole = \"none\"\n"
            ),
            relay_key.clone(),
            "relay",
        )
        .await;
        let mut answer = Err(String::new());
        for _ in 0..200 {
            answer = call(&a_node, "b").await;
            if answer.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert_eq!(answer.unwrap()["session"], "b");
        let (reply, stopped) = oneshot::channel();
        relay.asks.send(Ask::Stop { reply }).await.unwrap();
        stopped.await.unwrap();
        // (The two may have found the straight way since, and keep it.)
        // Its socket is let go a moment after it stopped: the session tries
        // again, and so does this.
        for _ in 0..50 {
            if std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// A node behind a NAT, which its peer has no address of, is called over
/// the connection it made.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_is_called_back_over_the_connection_it_made() {
    let (home_key, away_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let home = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/tcp/0\"]\n[peer.away]\nid = \"{}\"\nrole = \"operator\"\n",
            away_key.public().to_peer_id()
        ),
        home_key,
        "home",
    )
    .await;
    let away = node(
        &format!(
            "[peer.home]\naddr = [\"{}\"]\nid = \"{}\"\nrole = \"operator\"\n",
            home.listening[0], home.id
        ),
        away_key,
        "away",
    )
    .await;
    assert_eq!(call(&away, "home").await.unwrap()["session"], "home");
    assert_eq!(call(&home, "away").await.unwrap()["session"], "away");
    // A browser's way in, which WireGuard has none of: said, not dropped.
    for listen in ["/ip4/0.0.0.0/tcp/80/ws", "/ip4/0.0.0.0/tcp/443/tls/ws"] {
        let refused = Config::parse(&format!("listen = [\"{listen}\"]\n")).unwrap_err();
        assert!(refused.contains("browser"), "{refused}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_network_lets_in_only_those_with_its_key() {
    let dir = std::env::temp_dir().join(format!("imux-mesh-pnet-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (ours, theirs) = (dir.join("ours.key"), dir.join("theirs.key"));
    std::fs::write(&ours, imux_mesh::netkey::NetworkKey::generate().to_text()).unwrap();
    std::fs::write(&theirs, imux_mesh::netkey::NetworkKey::generate().to_text()).unwrap();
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
            "listen = [\"/ip4/127.0.0.1/tcp/0\"]\npnet = '{}'\n{peers}",
            ours.display()
        ),
        home_key,
        "home",
    )
    .await;
    let to_home = |pnet: Option<&std::path::Path>| {
        format!(
            "{}[peer.home]\naddr = [\"{}\"]\nid = \"{}\"\n",
            pnet.map(|key| format!("pnet = '{}'\n", key.display()))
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

    // With it over UDP too, which is the usual way.
    let udp = format!(
        "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\npnet = '{}'\n",
        ours.display()
    );
    assert!(Config::parse(&udp).unwrap().pnet.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hub_with_a_ca_tells_strangers_nothing_of_the_mesh() {
    let (hub_key, a_key, k_key, s_key) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let (a, k, s) = (
        a_key.public().to_peer_id(),
        k_key.public().to_peer_id(),
        s_key.public().to_peer_id(),
    );
    let root = Keypair::generate_ecdsa();
    // The hub admits by certificate: a stranger may connect, for its
    // time to present a chain (two seconds), and no longer.
    let hub = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n\
             [peer.a]\nid = \"{a}\"\nrole = \"none\"\n\
             [peer.k]\nid = \"{k}\"\nrole = \"none\"\n\
             [ca]\nroot = \"{}\"\nwait = 2\n",
            imux_mesh::cert::key_to_text(&root.public())
        ),
        hub_key,
        "hub",
    )
    .await;
    let bootstrap = format!("{}/p2p/{}", hub.listening[0], hub.id);
    // a is known to the hub, and lets both k and s call it.
    let _a = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nbootstrap = [\"{bootstrap}\"]\n\
             [peer.k]\nid = \"{k}\"\n[peer.s]\nid = \"{s}\"\n"
        ),
        a_key,
        "a",
    )
    .await;
    // k, a peer of the hub's, finds a through it.
    let k_node = node(
        &format!("bootstrap = [\"{bootstrap}\"]\n[peer.a]\nid = \"{a}\"\n"),
        k_key,
        "k",
    )
    .await;
    let mut answer = Err(String::new());
    for _ in 0..50 {
        answer = call(&k_node, "a").await;
        if answer.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(answer.unwrap()["session"], "a");

    // s, a stranger to the hub, learns nothing from it: a not found.
    let s_node = node(
        &format!("bootstrap = [\"{bootstrap}\"]\n[peer.a]\nid = \"{a}\"\n"),
        s_key,
        "s",
    )
    .await;
    for _ in 0..3 {
        let asked = tokio::time::timeout(Duration::from_secs(20), call(&s_node, "a")).await;
        assert!(!matches!(asked, Ok(Ok(_))), "{asked:?}");
    }
}

/// Whether `key`, a node of its own that calls `hub` (as a peer, and as
/// its hub), hears what `hub` publishes on `secret` meanwhile.
async fn hears(key: Keypair, hub: &Started) -> bool {
    let (at, id) = (&hub.listening[0], hub.id);
    let (asking, mut told) = node_told(
        &format!(
            "subscribe = [\"secret\"]\nbootstrap = [\"{at}/p2p/{id}\"]\n\
             [peer.hub]\nid = \"{id}\"\naddr = [\"{at}\"]\npublish = [\"secret\"]\n"
        ),
        key,
        "asking",
    )
    .await;
    let _ = call(&asking, "hub").await;
    for n in 0..10 {
        let (reply, done) = oneshot::channel();
        let ask = Ask::Publish {
            topic: "secret".into(),
            data: json!({ "n": n, "pw": "hunter2" }),
            reply,
        };
        hub.asks.send(ask).await.unwrap();
        let _ = done.await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    std::iter::from_fn(|| told.try_recv().ok()).any(|told| told["event"] == "secret")
}

/// A stranger, connected for its time to present a chain, is told no
/// event: nor once `[ca]` is taken out of the file, which waits for a
/// restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_to_a_ca_node_hears_nothing() {
    let known = Keypair::generate_ed25519();
    let file = format!(
        "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nrelay = true\nsubscribe = [\"secret\"]\n\
         [peer.known]\nid = \"{}\"\nrole = \"none\"\n",
        known.public().to_peer_id()
    );
    let root = Keypair::generate_ecdsa().public();
    let root = imux_mesh::cert::key_to_text(&root);
    let hub = node(
        &format!("{file}[ca]\nroot = \"{root}\"\nwait = 30\n"),
        Keypair::generate_ed25519(),
        "hub",
    )
    .await;
    assert!(hears(known.clone(), &hub).await, "a peer it knows does");
    assert!(!hears(Keypair::generate_ed25519(), &hub).await);
    let (reply, said) = oneshot::channel();
    let config = Box::new(Config::parse(&file).unwrap());
    hub.asks.send(Ask::Reload { config, reply }).await.unwrap();
    let said = said.await.unwrap();
    assert!(said["restart"].as_str().unwrap().contains("ca"), "{said}");
    assert!(!hears(Keypair::generate_ed25519(), &hub).await);
    assert!(hears(known, &hub).await);
}

/// A peer taken out of the hub's file, or revoked there, is no longer
/// found through it.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_gone_is_no_longer_found_through_the_hub() {
    for revoked in [false, true] {
        let keys: [Keypair; 3] = std::array::from_fn(|_| Keypair::generate_ed25519());
        let [a, q, late] = keys.each_ref().map(|key| key.public().to_peer_id());
        let [a_key, q_key, late_key] = keys;
        let entry = |name: &str, id| format!("[peer.{name}]\nid = \"{id}\"\nrole = \"none\"\n");
        let listen = "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n";
        let without = format!(
            "{listen}relay = true\n{}{}",
            entry("q", q),
            entry("late", late)
        );
        let hub = node(
            &format!("{without}{}", entry("a", a)),
            Keypair::generate_ed25519(),
            "hub",
        )
        .await;
        let through = format!("bootstrap = [\"{}/p2p/{}\"]\n", hub.listening[0], hub.id);
        let _a = node(
            &format!("{listen}{through}[peer.q]\nid = \"{q}\"\n[peer.late]\nid = \"{late}\"\n"),
            a_key,
            "a",
        )
        .await;
        let asking = format!("{through}[peer.a]\nid = \"{a}\"\n");
        let q = node(&asking, q_key, "q").await;
        let mut answer = Err(String::new());
        for _ in 0..50 {
            answer = call(&q, "a").await;
            if answer.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(answer.unwrap()["session"], "a", "found while it is a peer");
        if revoked {
            let (reply, said) = oneshot::channel();
            let (peer, why) = (a.to_string(), "test".to_owned());
            let ask = Ask::Revoke { peer, why, reply };
            hub.asks.send(ask).await.unwrap();
            said.await.unwrap().unwrap();
        } else {
            let (reply, said) = oneshot::channel();
            let config = Box::new(Config::parse(&without).unwrap());
            hub.asks.send(Ask::Reload { config, reply }).await.unwrap();
            said.await.unwrap();
        }
        // One that never spoke with it has only the hub to ask.
        let late = node(&asking, late_key, "late").await;
        for _ in 0..3 {
            let asked = tokio::time::timeout(Duration::from_secs(8), call(&late, "a")).await;
            assert!(!matches!(asked, Ok(Ok(_))), "revoked {revoked}: {asked:?}");
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_added_by_a_reload_while_connected_is_let_in_on_its_connection() {
    let (hub_key, s_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let s = s_key.public().to_peer_id();
    let hub_id = hub_key.public().to_peer_id();
    let root = Keypair::generate_ecdsa();
    let ca = format!(
        "[ca]\nroot = \"{}\"\nwait = 3\n",
        imux_mesh::cert::key_to_text(&root.public())
    );
    let listen = "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nsubscribe = [\"news\"]\n";
    let (hub, mut hub_told) = node_told(&format!("{listen}{ca}"), hub_key, "hub").await;
    let addr = &hub.listening[0];
    let (_s, mut s_told) = node_told(
        &format!(
            "subscribe = [\"news\"]\nbootstrap = [\"{addr}/p2p/{hub_id}\"]\n\
             [peer.hub]\nid = \"{hub_id}\"\naddr = [\"{addr}\"]\npublish = [\"news\"]\n"
        ),
        s_key,
        "s",
    )
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    // s, connected as a stranger, made a peer by the hub's file.
    let (reply, said) = oneshot::channel();
    let config = Config::parse(&format!(
        "{listen}[peer.s]\nid = \"{s}\"\nrole = \"viewer\"\n{ca}"
    ))
    .unwrap();
    hub.asks
        .send(Ask::Reload {
            config: Box::new(config),
            reply,
        })
        .await
        .unwrap();
    said.await.unwrap();
    // Past its time as a stranger: not closed, and told the hub's news
    // on the connection it had.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let mut heard = false;
    for n in 0..20 {
        let (reply, done) = oneshot::channel();
        let ask = Ask::Publish {
            topic: "news".into(),
            data: json!({ "n": n }),
            reply,
        };
        hub.asks.send(ask).await.unwrap();
        let _ = done.await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        while let Ok(told) = s_told.try_recv() {
            heard |= told["event"] == "news";
        }
        if heard {
            break;
        }
    }
    assert!(heard, "s heard the hub's news");
    while let Ok(told) = hub_told.try_recv() {
        let status = told["audit"]["status"].as_str().unwrap_or_default();
        assert!(!status.contains("no certificate in time"), "{told}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_of_the_file_down_once_is_reached_when_it_comes_back() {
    // A free port for a, taken when it starts later.
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (a_key, b_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let (a, b) = (a_key.public().to_peer_id(), b_key.public().to_peer_id());
    let b_node = node(
        &format!("[peer.a]\nid = \"{a}\"\naddr = [\"/ip4/127.0.0.1/udp/{port}/quic-v1\"]\n"),
        b_key,
        "b",
    )
    .await;
    // a down: the call fails.
    assert!(call(&b_node, "a").await.is_err());
    let _a_node = node(
        &format!("listen = [\"/ip4/127.0.0.1/udp/{port}/quic-v1\"]\n[peer.b]\nid = \"{b}\"\n"),
        a_key,
        "a",
    )
    .await;
    let mut answer = Err(String::new());
    for _ in 0..25 {
        answer = call(&b_node, "a").await;
        if answer.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(answer.unwrap()["session"], "a");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_revoked_while_connected_is_told_gone() {
    // What a's session keeps of its peers: each state told.
    let (local, mut asked) = mpsc::channel(64);
    let (told, mut peers) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(asked) = asked.recv().await {
            match asked {
                Local::Call { reply, .. } => {
                    let _ = reply.send(Ok(json!({ "session": "a" })));
                }
                Local::Peer(state) => {
                    let _ = told.send(state);
                }
                _ => {}
            }
        }
    });
    let (a_key, b_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let (a, b) = (a_key.public().to_peer_id(), b_key.public().to_peer_id());
    let a_node = Node::start(
        Config::parse(&format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n[peer.b]\nid = \"{b}\"\n"
        ))
        .unwrap(),
        a_key,
        Here {
            session: "a".into(),
            imux: None,
            trust: imux_mesh::trust::Trust::default(),
            token: None,
        },
        local,
        Audit::open(None).unwrap(),
    )
    .await
    .unwrap();
    let b_node = node(
        &format!(
            "[peer.a]\nid = \"{a}\"\naddr = [\"{}\"]\n",
            a_node.listening[0]
        ),
        b_key,
        "b",
    )
    .await;
    assert_eq!(call(&b_node, "a").await.unwrap()["session"], "a");
    let up = next_told(&mut peers).await.unwrap();
    assert_eq!(
        (up["name"].as_str(), up["connected"].as_bool()),
        (Some("b"), Some(true))
    );
    let (reply, said) = oneshot::channel();
    a_node
        .asks
        .send(Ask::Revoke {
            peer: b.to_string(),
            why: "test".into(),
            reply,
        })
        .await
        .unwrap();
    said.await.unwrap().unwrap();
    // Gone from the file before its connection closed: told gone still.
    let mut gone = None;
    while let Some(state) = next_told(&mut peers).await {
        if state["connected"] == false {
            gone = Some(state);
            break;
        }
    }
    assert_eq!(gone.unwrap()["name"], "b");
}

/// The next state told, five seconds at most.
async fn next_told(peers: &mut mpsc::UnboundedReceiver<Value>) -> Option<Value> {
    tokio::time::timeout(Duration::from_secs(5), peers.recv())
        .await
        .ok()
        .flatten()
}

/// `node`'s hubs in `mesh.peers`, once the first is as `wanted`.
async fn hubs(node: &Started, wanted: impl Fn(&Value) -> bool) -> Value {
    let mut said = Value::Null;
    for _ in 0..100 {
        let (reply, answer) = oneshot::channel();
        node.asks.send(Ask::Peers { reply }).await.unwrap();
        said = answer.await.unwrap()["hubs"].clone();
        if wanted(&said[0]) {
            return said;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("never as wanted: {said}");
}

/// Why a node is not reached through its relay is said: the relay does
/// not know the node, or does not relay.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_is_of_no_use_is_said_to_be() {
    let (a_key, b_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let a = a_key.public().to_peer_id();
    let hub = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n\
             [peer.a]\nid = \"{a}\"\nrole = \"none\"\n"
        ),
        Keypair::generate_ed25519(),
        "hub",
    )
    .await;
    let config = format!("relays = [\"{}/p2p/{}\"]\n", hub.listening[0], hub.id);
    let known = node(&config, a_key, "a").await;
    let stranger = node(&config, b_key, "b").await;
    let (known, stranger) = tokio::join!(
        hubs(&known, |hub| hub["connected"] == true),
        hubs(&stranger, |hub| hub["why"].is_string()),
    );
    assert_eq!(known[0]["relays"], false, "{known}");
    assert_eq!(known[0]["id"], hub.id.to_string());
    assert_eq!(stranger[0]["connected"], false, "{stranger}");
}
