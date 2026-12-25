//! Peers found by ID: a hub (a bootstrap node, allowed to connect but
//! to call nothing), a node known to it, and a node that knows the other
//! only by its peer ID, finding it through the hub.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::time::Duration;

use imux_mesh::identity::{Keypair, PeerId};
use imux_mesh::{Ask, Audit, Config, Here, Local, Node, Started};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

/// Whether these tests are run over WireGuard.
fn over_wireguard() -> bool {
    std::env::var_os("IMUX_MESH_WIREGUARD").is_some()
}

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
        // Gone, so it is not a connection of before that answers next. Over
        // WireGuard the two have found the straight way, and keep it.
        if !over_wireguard() {
            assert!(call(&a_node, "b").await.is_err());
        }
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

#[tokio::test(flavor = "multi_thread")]
async fn a_node_reached_over_websocket_calls_back_over_the_same_connection() {
    // As a browser: it dials the node's /ws, listens on nothing, and is
    // named there by its key alone, no address.
    let (home_key, browser_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let home = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/tcp/0/ws\"]\n[peer.browser]\nid = \"{}\"\nrole = \"operator\"\n",
            browser_key.public().to_peer_id()
        ),
        home_key,
        "home",
    )
    .await;
    let ws = home.listening[0].to_string();
    assert!(ws.ends_with("/ws"), "{ws}");
    let browser = node(
        &format!(
            "[peer.home]\naddr = [\"{ws}\"]\nid = \"{}\"\nrole = \"operator\"\n",
            home.id
        ),
        browser_key,
        "browser",
    )
    .await;
    assert_eq!(call(&browser, "home").await.unwrap()["session"], "home");
    // Back: no address to dial, the browser's own connection used.
    assert_eq!(call(&home, "browser").await.unwrap()["session"], "browser");

    // TLS's would need a certificate browsers trust: refused, as a
    // private network's key is beside it.
    for listen in ["/ip4/0.0.0.0/tcp/443/tls/ws", "/ip4/0.0.0.0/tcp/443/wss"] {
        let refused = Config::parse(&format!("listen = [\"{listen}\"]\n")).unwrap_err();
        assert!(refused.contains("TLS WebSocket"), "{refused}");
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

    // QUIC cannot carry the key: refused, not silently open.
    let quic = format!(
        "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\npnet = '{}'\n",
        ours.display()
    );
    // WireGuard holds it itself.
    if over_wireguard() {
        assert!(Config::parse(&quic).unwrap().pnet.is_some());
    } else {
        assert!(Config::parse(&quic).unwrap_err().contains("QUIC"));
    }
    // Nor a browser, which holds no key: no WebSocket beside one.
    let ws = format!(
        "listen = [\"/ip4/127.0.0.1/tcp/0/ws\"]\npnet = '{}'\n",
        ours.display()
    );
    assert!(Config::parse(&ws).unwrap_err().contains("WebSocket"));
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

/// What a bare libp2p node asks of a mesh node: its identify, a
/// Kademlia lookup, its gossip, a relay reservation.
#[derive(libp2p::swarm::NetworkBehaviour)]
struct Raw {
    relay_client: libp2p::relay::client::Behaviour,
    identify: libp2p::identify::Behaviour,
    kad: libp2p::kad::Behaviour<libp2p::kad::store::MemoryStore>,
    events: libp2p::gossipsub::Behaviour,
}

/// A bare libp2p node of `key`, speaking the mesh's protocols.
fn raw(key: &Keypair) -> libp2p::Swarm<Raw> {
    use libp2p::{StreamProtocol, gossipsub, identify, kad, noise, yamux};
    let key = libp2p::identity::Keypair::try_from(key).unwrap();
    libp2p::SwarmBuilder::with_existing_identity(key)
        .with_tokio()
        .with_quic()
        .with_relay_client(noise::Config::new, yamux::Config::default)
        .unwrap()
        .with_behaviour(|key, relay_client| {
            let id = key.public().to_peer_id();
            let mut kad_config = kad::Config::new(StreamProtocol::new("/imux/mesh/kad/1.0.0"));
            kad_config.set_query_timeout(Duration::from_secs(4));
            Raw {
                relay_client,
                identify: identify::Behaviour::new(identify::Config::new(
                    "/imux/mesh/0".into(),
                    key.public(),
                )),
                kad: kad::Behaviour::with_config(id, kad::store::MemoryStore::new(id), kad_config),
                events: gossipsub::Behaviour::new(
                    gossipsub::MessageAuthenticity::Signed(key.clone()),
                    gossipsub::Config::default(),
                )
                .unwrap(),
            }
        })
        .unwrap()
        .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(60)))
        .build()
}

/// What a bare node was told and given by a mesh node: of
/// `identify` (its addresses and protocols), `topics` (gossip's hello),
/// `event` (one published there), `relay` (a reservation); and a peer
/// of its found through its Kademlia (and dialled), at how many
/// addresses when it could be told.
#[derive(Debug, Default, PartialEq)]
struct Told {
    given: std::collections::BTreeSet<&'static str>,
    found: Option<usize>,
}

/// Drives `swarm` for `long`, noting what it is told by `of` in `told`.
async fn drive(
    swarm: &mut libp2p::Swarm<Raw>,
    long: Duration,
    of: PeerId,
    looked_for: PeerId,
    told: &mut Told,
) {
    use futures::StreamExt as _;
    use libp2p::{gossipsub, identify, kad, relay, swarm::SwarmEvent};
    let [of, looked_for] = [of, looked_for].map(libp2p::PeerId::from);
    let end = tokio::time::Instant::now() + long;
    loop {
        let event = tokio::select! {
            event = swarm.select_next_some() => event,
            () = tokio::time::sleep_until(end) => return,
        };
        // Peer `looked_for`, given by the lookup, is dialled: at all, and
        // at how many addresses (those it could not reach).
        let event = match event {
            SwarmEvent::Behaviour(event) => event,
            SwarmEvent::Dialing {
                peer_id: Some(peer),
                ..
            }
            | SwarmEvent::ConnectionEstablished { peer_id: peer, .. }
                if peer == looked_for =>
            {
                told.found.get_or_insert(0);
                continue;
            }
            SwarmEvent::OutgoingConnectionError {
                peer_id: Some(peer),
                error: libp2p::swarm::DialError::Transport(addrs),
                ..
            } if peer == looked_for => {
                told.found = Some(addrs.len());
                continue;
            }
            _ => continue,
        };
        match event {
            RawEvent::Identify(identify::Event::Received { peer_id, .. }) if peer_id == of => {
                told.given.insert("identify");
            }
            RawEvent::Events(gossipsub::Event::Subscribed { peer_id, .. }) if peer_id == of => {
                told.given.insert("topics");
            }
            RawEvent::Events(gossipsub::Event::Message { .. }) => {
                told.given.insert("event");
            }
            RawEvent::RelayClient(relay::client::Event::ReservationReqAccepted {
                relay_peer_id,
                ..
            }) if relay_peer_id == of => {
                told.given.insert("relay");
            }
            RawEvent::Kad(kad::Event::OutboundQueryProgressed {
                result: kad::QueryResult::GetClosestPeers(result),
                ..
            }) => {
                let peers = match result {
                    Ok(ok) => ok.peers,
                    Err(kad::GetClosestPeersError::Timeout { peers, .. }) => peers,
                };
                if let Some(info) = peers.into_iter().find(|info| info.peer_id == looked_for) {
                    told.found = Some(info.addrs.len());
                }
            }
            _ => {}
        }
    }
}

/// A bare node of `key` asking `hub` (at `addr`) everything it can: its
/// identify, its topics, an event it publishes on `secret`, a relay
/// reservation, and where peer `a` is.
async fn ask_as(key: Keypair, hub: &Started, a: PeerId) -> Told {
    use libp2p::multiaddr::Protocol;
    let mut swarm = raw(&key);
    let at = hub.listening[0].clone().with(Protocol::P2p(hub.id.into()));
    swarm
        .behaviour_mut()
        .kad
        .add_address(&hub.id.into(), at.clone());
    swarm
        .behaviour_mut()
        .events
        .subscribe(&libp2p::gossipsub::IdentTopic::new("imux/secret"))
        .unwrap();
    swarm.dial(at.clone()).unwrap();
    let mut told = Told::default();
    drive(&mut swarm, Duration::from_secs(2), hub.id, a, &mut told).await;
    // A reservation, on the connection it has.
    swarm.listen_on(at.with(Protocol::P2pCircuit)).unwrap();
    // Published while the bare node listens.
    let asks = hub.asks.clone();
    let publishing = tokio::spawn(async move {
        for n in 0..10 {
            let (reply, done) = oneshot::channel();
            let data = json!({ "n": n, "pw": "hunter2" });
            let ask = Ask::Publish {
                topic: "secret".into(),
                data,
                reply,
            };
            asks.send(ask).await.unwrap();
            let _ = done.await;
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    });
    let _ = swarm
        .behaviour_mut()
        .kad
        .get_closest_peers(libp2p::PeerId::from(a));
    drive(&mut swarm, Duration::from_secs(5), hub.id, a, &mut told).await;
    publishing.await.unwrap();
    told
}

/// A hub with `[ca]` (stranger's time: thirty seconds), serving as a
/// relay, subscribed to `secret`, knowing `a` and, by `knows`, the peer
/// of key `bare`; and `a`, connected to it.
async fn ca_hub(knows: Option<PeerId>) -> (Started, Started, PeerId) {
    let (hub_key, a_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let a = a_key.public().to_peer_id();
    let root = Keypair::generate_ecdsa();
    let entry = knows.map_or_else(String::new, |bare| {
        format!("[peer.bare]\nid = \"{bare}\"\nrole = \"none\"\npublish = [\"secret\"]\n")
    });
    let hub = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nrelay = true\nsubscribe = [\"secret\"]\n\
             [peer.a]\nid = \"{a}\"\nrole = \"none\"\n{entry}\
             [ca]\nroot = \"{}\"\nwait = 30\n",
            imux_mesh::cert::key_to_text(&root.public())
        ),
        hub_key,
        "hub",
    )
    .await;
    let bootstrap = format!("{}/p2p/{}", hub.listening[0], hub.id);
    let a_node = node(
        &format!("listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nbootstrap = [\"{bootstrap}\"]\n"),
        a_key,
        "a",
    )
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    (hub, a_node, a)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_to_a_ca_node_gets_nothing_from_any_protocol() {
    // A peer the hub knows is told and given all of it: what is asked
    // below is what a stranger would get if a protocol let it.
    let bare = Keypair::generate_ed25519();
    let (hub, _a, a) = ca_hub(Some(bare.public().to_peer_id())).await;
    let known = ask_as(bare, &hub, a).await;
    assert_eq!(
        known.given,
        ["event", "identify", "relay", "topics"].into(),
        "{known:?}"
    );
    assert!(known.found.is_some(), "{known:?}");
    // A stranger, connected for its time to present a chain: nothing.
    let (hub, _a, a) = ca_hub(None).await;
    let stranger = ask_as(Keypair::generate_ed25519(), &hub, a).await;
    assert_eq!(stranger, Told::default());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ca_taken_away_by_a_reload_still_tells_strangers_nothing() {
    let (hub, _a, a) = ca_hub(None).await;
    // `[ca]` taken out of the hub's file: the answer says it waits for a
    // restart, and so it does.
    let (reply, said) = oneshot::channel();
    let config = Config::parse(&format!(
        "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nrelay = true\nsubscribe = [\"secret\"]\n\
         [peer.a]\nid = \"{a}\"\nrole = \"none\"\n"
    ))
    .unwrap();
    hub.asks
        .send(Ask::Reload {
            config: Box::new(config),
            reply,
        })
        .await
        .unwrap();
    let said = said.await.unwrap();
    assert!(said["restart"].as_str().unwrap().contains("ca"), "{said}");
    let stranger = ask_as(Keypair::generate_ed25519(), &hub, a).await;
    assert_eq!(stranger, Told::default());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_telling_new_addresses_again_and_again_keeps_at_most_sixteen() {
    use libp2p::multiaddr::Protocol;
    let (p_key, q_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let (p, q) = (p_key.public().to_peer_id(), q_key.public().to_peer_id());
    let hub = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n\
             [peer.p]\nid = \"{p}\"\nrole = \"none\"\n\
             [peer.q]\nid = \"{q}\"\nrole = \"none\"\n"
        ),
        Keypair::generate_ed25519(),
        "hub",
    )
    .await;
    let at = hub.listening[0].clone().with(Protocol::P2p(hub.id.into()));
    let mut p_swarm = raw(&p_key);
    p_swarm.dial(at.clone()).unwrap();
    let mut ignored = Told::default();
    drive(
        &mut p_swarm,
        Duration::from_secs(2),
        hub.id,
        p,
        &mut ignored,
    )
    .await;
    // Forty rounds of fifteen new addresses, each told to the hub.
    let mut told: Vec<libp2p::Multiaddr> = Vec::new();
    for round in 0..40 {
        for addr in told.drain(..) {
            p_swarm.remove_external_address(&addr);
        }
        for n in 0..15 {
            let addr: libp2p::Multiaddr = format!("/ip4/10.0.{round}.{n}/udp/4001/quic-v1")
                .parse()
                .unwrap();
            p_swarm.add_external_address(addr.clone());
            told.push(addr);
        }
        p_swarm.behaviour_mut().identify.push([hub.id.into()]);
        drive(
            &mut p_swarm,
            Duration::from_millis(150),
            hub.id,
            p,
            &mut ignored,
        )
        .await;
    }
    let p_task = tokio::spawn(async move {
        let mut ignored = Told::default();
        drive(
            &mut p_swarm,
            Duration::from_secs(30),
            hub.id,
            p,
            &mut ignored,
        )
        .await;
    });
    let mut q_swarm = raw(&q_key);
    q_swarm.behaviour_mut().kad.add_address(&hub.id.into(), at);
    let _ = q_swarm
        .behaviour_mut()
        .kad
        .get_closest_peers(libp2p::PeerId::from(p));
    let mut found = Told::default();
    // Its addresses made up: each dial fails, in turn.
    drive(&mut q_swarm, Duration::from_secs(25), hub.id, p, &mut found).await;
    p_task.abort();
    // The last told, no more: the lookup answered.
    assert!(found.found.is_some(), "p found through the hub");
    let addrs = found.found.unwrap();
    assert!((1..=16).contains(&addrs), "{addrs} addresses");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_gone_is_no_longer_handed_out_by_kademlia() {
    let (a_key, q_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let (a, q) = (a_key.public().to_peer_id(), q_key.public().to_peer_id());
    let listen = "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n";
    let q_entry = format!("[peer.q]\nid = \"{q}\"\nrole = \"none\"\n");
    let hub = node(
        &format!("{listen}[peer.a]\nid = \"{a}\"\nrole = \"none\"\n{q_entry}"),
        Keypair::generate_ed25519(),
        "hub",
    )
    .await;
    let bootstrap = format!("{}/p2p/{}", hub.listening[0], hub.id);
    let _a = node(
        &format!("{listen}bootstrap = [\"{bootstrap}\"]\n"),
        a_key,
        "a",
    )
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    // a taken out of the hub's peers (as a revocation or an expired
    // certificate takes it out).
    let (reply, said) = oneshot::channel();
    let config = Box::new(Config::parse(&format!("{listen}{q_entry}")).unwrap());
    hub.asks.send(Ask::Reload { config, reply }).await.unwrap();
    said.await.unwrap();
    let mut q_swarm = raw(&q_key);
    let at = hub.listening[0]
        .clone()
        .with(libp2p::multiaddr::Protocol::P2p(hub.id.into()));
    q_swarm.behaviour_mut().kad.add_address(&hub.id.into(), at);
    let _ = q_swarm
        .behaviour_mut()
        .kad
        .get_closest_peers(libp2p::PeerId::from(a));
    let mut found = Told::default();
    drive(&mut q_swarm, Duration::from_secs(5), hub.id, a, &mut found).await;
    assert_eq!(found.found, None);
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
    // a down: the dial fails, and the swarm forgets the address.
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
