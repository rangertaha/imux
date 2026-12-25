//! Revocation as one record every way in reads: a peer barred (revoked
//! here, or by the CA's list, by its key or by a certificate it held)
//! stays barred through any rebuild of the peers (a reload, another
//! admission, a certificate's end), whether it is a peer of mesh.toml, a
//! bootstrap node or a relay; it is never handed out by Kademlia. And
//! where a peer telling many addresses is kept, its admission's first
//! call.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use imux_mesh::cert::{self, Cert, Kind};
use imux_mesh::identity::{Keypair, PeerId};
use imux_mesh::{Ask, Audit, Config, Here, Local, Node, Started};
use libp2p::multiaddr::Protocol;
use serde_json::{Value, json};
use tokio::sync::oneshot;

const QUIC: &str = "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A node of `config`, its session answering every call with the
/// caller's role.
async fn node(config: &str, key: Keypair) -> Started {
    let (local, mut asked) = tokio::sync::mpsc::channel(256);
    tokio::spawn(async move {
        while let Some(asked) = asked.recv().await {
            if let Local::Call { role, reply, .. } = asked {
                let _ = reply.send(Ok(json!({ "role": role.name() })));
            }
        }
    });
    let here = Here {
        session: "main".into(),
        imux: None,
        trust: imux_mesh::trust::Trust::default(),
        token: None,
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
    let ask = Ask::Call {
        node: to.into(),
        method: "pane.list".into(),
        params: json!({}),
        role: None,
        reply,
    };
    node.asks.send(ask).await.unwrap();
    answer.await.unwrap()
}

async fn reload(node: &Started, config: &str) -> Value {
    let (reply, said) = oneshot::channel();
    let config = Box::new(Config::parse(config).unwrap());
    node.asks.send(Ask::Reload { config, reply }).await.unwrap();
    said.await.unwrap()
}

async fn revoke(node: &Started, peer: &str) {
    let (reply, said) = oneshot::channel();
    let ask = Ask::Revoke {
        peer: peer.into(),
        why: "test".into(),
        reply,
    };
    node.asks.send(ask).await.unwrap();
    said.await.unwrap().unwrap();
}

async fn stop(node: Started) {
    let (reply, done) = oneshot::channel();
    node.asks.send(Ask::Stop { reply }).await.unwrap();
    let _ = done.await;
}

/// The fleet: a root and a CA, and where chains go.
struct Fleet {
    root: Keypair,
    ca: Keypair,
    ca_cert: Cert,
    dir: PathBuf,
}

impl Fleet {
    fn new() -> Self {
        static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "imux-mesh-revocation-{}-{made}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (root, ca) = (Keypair::generate_ecdsa(), Keypair::generate_ecdsa());
        let ca_cert = Cert::sign(
            &cert::body(Kind::Ca, "fleet", &ca.public(), "admin", now(), 365),
            &root,
        )
        .unwrap();
        Self {
            root,
            ca,
            ca_cert,
            dir,
        }
    }

    /// A node's certificate for `key`, its serial, and its chain's file.
    fn chain(&self, name: &str, key: &Keypair, role: &str, publish: &[&str]) -> (Vec<u8>, PathBuf) {
        let mut body = cert::body(Kind::Node, name, &key.public(), role, now(), 90);
        body.publish = publish.iter().map(|topic| (*topic).to_owned()).collect();
        let serial = body.serial.clone();
        let leaf = Cert::sign(&body, &self.ca).unwrap();
        let path = self.dir.join(format!("{name}.chain"));
        std::fs::write(
            &path,
            format!("{}\n{}\n", leaf.to_text(), self.ca_cert.to_text()),
        )
        .unwrap();
        (serial, path)
    }

    /// `[ca]`, presenting `chain` when there is one.
    fn section(&self, chain: Option<&Path>) -> String {
        format!(
            "[ca]\nroot = \"{}\"\nmost = \"operator\"\nwait = 2\n{}",
            cert::key_to_text(&self.root.public()),
            chain
                .map(|chain| format!("chain = '{}'\n", chain.display()))
                .unwrap_or_default()
        )
    }

    /// The CA's list revoking `serials`, taken by `node`.
    async fn revoke(&self, node: &Started, serials: Vec<Vec<u8>>) {
        let list = cert::RevocationList {
            issued: now(),
            serials,
            keys: Vec::new(),
        };
        let text = cert::sign_revocations(&list, &self.ca, &self.ca_cert).unwrap();
        let (reply, said) = oneshot::channel();
        node.asks
            .send(Ask::Revocations { text, reply })
            .await
            .unwrap();
        let said = said.await.unwrap().unwrap();
        assert_eq!(said["taken"], true, "{said}");
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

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

/// What a bare node was told and given by a mesh node: `identify`,
/// `topics`, `event`, `relay`; and a peer found through its Kademlia, at
/// how many addresses (`addrs`, when told).
#[derive(Debug, Default, PartialEq)]
struct Told {
    given: std::collections::BTreeSet<&'static str>,
    found: Option<usize>,
    addrs: Option<Vec<libp2p::Multiaddr>>,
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
                    told.addrs = Some(info.addrs);
                }
            }
            _ => {}
        }
    }
}

/// What `key`, dialling `node`, is told and given in `long`, while
/// `node` publishes on `secret`.
async fn asked_as(key: Keypair, node: &Started, long: Duration) -> Told {
    let at = node.listening[0]
        .clone()
        .with(Protocol::P2p(node.id.into()));
    let mut swarm = raw(&key);
    swarm
        .behaviour_mut()
        .events
        .subscribe(&libp2p::gossipsub::IdentTopic::new("imux/secret"))
        .unwrap();
    swarm.dial(at).unwrap();
    let asks = node.asks.clone();
    let publishing = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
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
    let mut told = Told::default();
    drive(&mut swarm, long, node.id, node.id, &mut told).await;
    publishing.abort();
    told
}

/// A peer of mesh.toml that presented a chain, its certificate then
/// revoked by the CA's list (by serial): refused, and still refused
/// after a reload of the same file (its chain forgotten, the file's
/// entry, with its file role, back as it was).
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_revoked_by_serial_stays_barred_after_a_reload() {
    let fleet = Fleet::new();
    let (hub_key, a_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let hub_id = hub_key.public().to_peer_id();
    let (serial, chain) = fleet.chain("hub", &hub_key, "operator", &[]);
    let a_file = format!(
        "{QUIC}[peer.hub]\nid = \"{hub_id}\"\nrole = \"operator\"\n{}",
        fleet.section(None)
    );
    let a = node(&a_file, a_key).await;
    let hub_file = |chain: Option<&Path>| {
        format!(
            "[peer.home]\nid = \"{}\"\naddr = [\"{}\"]\n{}",
            a.id,
            a.listening[0],
            fleet.section(chain)
        )
    };
    let hub = node(&hub_file(Some(&chain)), hub_key).await;
    call(&hub, "home").await.unwrap();
    fleet.revoke(&a, vec![serial]).await;
    // The hub no longer presents its (revoked) chain: a peer of a's file.
    reload(&hub, &hub_file(None)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(call(&hub, "home").await.is_err(), "revoked");
    reload(&a, &a_file).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = call(&hub, "home").await;
    assert!(after.is_err(), "barred after a reload too: {after:?}");
    stop(hub).await;
    stop(a).await;
}

/// A bootstrap node admitted by its certificate, the certificate then
/// revoked by serial: after a reload of the same file, the gate still
/// lets it in to nothing, as a stranger.
#[tokio::test(flavor = "multi_thread")]
async fn a_bootstrap_revoked_by_serial_gets_nothing_after_a_reload() {
    let fleet = Fleet::new();
    let (hub_key, a_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let (hub_serial, hub_chain) = fleet.chain("hub", &hub_key, "none", &[]);
    let (_, a_chain) = fleet.chain("a", &a_key, "none", &["secret"]);
    let hub_base = format!("{QUIC}subscribe = [\"secret\"]\n");
    let hub = node(
        &format!("{hub_base}{}", fleet.section(Some(&hub_chain))),
        hub_key.clone(),
    )
    .await;
    let a_file = format!(
        "{QUIC}subscribe = [\"secret\"]\nbootstrap = [\"{}/p2p/{}\"]\n{}",
        hub.listening[0],
        hub.id,
        fleet.section(Some(&a_chain))
    );
    let a = node(&a_file, a_key).await;
    // The hub learns where a is; calling it, it presents its chain and
    // is admitted by a.
    reload(
        &hub,
        &format!(
            "{hub_base}[peer.home]\nid = \"{}\"\naddr = [\"{}\"]\nrole = \"none\"\npublish = [\"secret\"]\n{}",
            a.id,
            a.listening[0],
            fleet.section(Some(&hub_chain))
        ),
    )
    .await;
    // Admitted (a has no other word of it), with no role: refused a call.
    let called = call(&hub, "home").await;
    assert_eq!(
        called,
        Err("this peer makes no calls here (role none)".into())
    );
    fleet.revoke(&a, vec![hub_serial]).await;
    stop(hub).await;
    reload(&a, &a_file).await;
    let stranger = asked_as(Keypair::generate_ed25519(), &a, Duration::from_secs(4)).await;
    assert_eq!(
        stranger.given,
        std::collections::BTreeSet::new(),
        "a stranger: nothing"
    );
    let revoked = asked_as(hub_key, &a, Duration::from_secs(4)).await;
    assert_eq!(
        revoked.given,
        std::collections::BTreeSet::new(),
        "the revoked hub: nothing"
    );
    stop(a).await;
}

/// A node revoking its bootstrap node: it is out of the routing table,
/// never handed to a lookup again, and told nothing when it comes back.
#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_bootstrap_is_not_handed_out_by_kademlia() {
    let (hub_key, a_key, q_key) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let (a_id, q) = (a_key.public().to_peer_id(), q_key.public().to_peer_id());
    let hub_id = hub_key.public().to_peer_id();
    let root = Keypair::generate_ecdsa();
    let hub = node(
        &format!("{QUIC}[peer.a]\nid = \"{a_id}\"\nrole = \"none\"\n"),
        hub_key.clone(),
    )
    .await;
    let a = node(
        &format!(
            "{QUIC}subscribe = [\"secret\"]\nbootstrap = [\"{}/p2p/{}\"]\n\
             [peer.q]\nid = \"{q}\"\nrole = \"none\"\n\
             [ca]\nroot = \"{}\"\nwait = 30\n",
            hub.listening[0],
            hub.id,
            cert::key_to_text(&root.public())
        ),
        a_key,
    )
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    revoke(&a, &hub_id.to_string()).await;
    stop(hub).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    // q, a peer of a's, looks the revoked hub up through a.
    let at = a.listening[0].clone().with(Protocol::P2p(a.id.into()));
    let mut q_swarm = raw(&q_key);
    q_swarm.behaviour_mut().kad.add_address(&a.id.into(), at);
    let _ = q_swarm
        .behaviour_mut()
        .kad
        .get_closest_peers(libp2p::PeerId::from(hub_id));
    let mut found = Told::default();
    drive(
        &mut q_swarm,
        Duration::from_secs(5),
        a.id,
        hub_id,
        &mut found,
    )
    .await;
    assert_eq!(found.found, None, "the revoked hub handed out");
    let back = asked_as(hub_key, &a, Duration::from_secs(3)).await;
    assert_eq!(
        back.given,
        std::collections::BTreeSet::new(),
        "the revoked hub: nothing"
    );
    stop(a).await;
}

/// A peer telling far more addresses than are kept (a host of many
/// interfaces), its one reachable among them: kept, every time.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_of_many_addresses_is_found_at_the_one_it_is_reached_at() {
    use futures::StreamExt as _;
    use libp2p::swarm::SwarmEvent;

    // libp2p's table, asked by libp2p's own nodes.
    if std::env::var_os("IMUX_MESH_WIREGUARD").is_some() {
        return;
    }
    for trial in 0..4 {
        let (p_key, q_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let (p, q) = (p_key.public().to_peer_id(), q_key.public().to_peer_id());
        let hub = node(
            &format!(
                "{QUIC}[peer.p]\nid = \"{p}\"\nrole = \"none\"\n[peer.q]\nid = \"{q}\"\nrole = \"none\"\n"
            ),
            Keypair::generate_ed25519(),
        )
        .await;
        let at = hub.listening[0].clone().with(Protocol::P2p(hub.id.into()));
        let mut p_swarm = raw(&p_key);
        p_swarm
            .listen_on("/ip4/127.0.0.1/udp/0/quic-v1".parse().unwrap())
            .unwrap();
        let real = loop {
            if let SwarmEvent::NewListenAddr { address, .. } = p_swarm.select_next_some().await {
                break address;
            }
        };
        // Its other addresses: made up, public and private.
        for n in 0..20 {
            for at in [
                format!("/ip4/10.9.0.{n}/udp/4001/quic-v1"),
                format!("/ip4/203.0.113.{n}/udp/4001/quic-v1"),
            ] {
                p_swarm.add_external_address(at.parse().unwrap());
            }
        }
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
        let p_task = tokio::spawn(async move {
            let mut ignored = Told::default();
            drive(
                &mut p_swarm,
                Duration::from_secs(20),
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
        drive(&mut q_swarm, Duration::from_secs(5), hub.id, p, &mut found).await;
        p_task.abort();
        let addrs = found.addrs.unwrap_or_default();
        assert!(
            addrs
                .iter()
                .any(|addr| addr.to_string().starts_with(&real.to_string())),
            "trial {trial}: {real} not among the {} handed out",
            addrs.len()
        );
        assert!(addrs.len() <= 16, "{} addresses", addrs.len());
        stop(hub).await;
    }
}

/// A peer of mesh.toml presenting a certificate narrower than its file
/// grant: its first call, made as it presents, goes through, under the
/// narrower grant.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_call_goes_through_as_a_certificate_narrows_its_peer() {
    let fleet = Fleet::new();
    let (hub_key, a_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let hub_id = hub_key.public().to_peer_id();
    let (_, chain) = fleet.chain("hub", &hub_key, "viewer", &[]);
    let a = node(
        &format!(
            "{QUIC}[peer.hub]\nid = \"{hub_id}\"\nrole = \"operator\"\n{}",
            fleet.section(None)
        ),
        a_key,
    )
    .await;
    let hub = node(
        &format!(
            "[peer.home]\nid = \"{}\"\naddr = [\"{}\"]\n{}",
            a.id,
            a.listening[0],
            fleet.section(Some(&chain))
        ),
        hub_key,
    )
    .await;
    let first = call(&hub, "home").await;
    assert_eq!(first, Ok(json!({ "role": "viewer" })), "the first call");
    assert_eq!(call(&hub, "home").await, Ok(json!({ "role": "viewer" })));
    stop(hub).await;
    stop(a).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_of_no_ca_answers_a_certified_peer_it_lists_by_id() {
    let fleet = Fleet::new();
    let (hub_key, a_key) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
    let hub_id = hub_key.public().to_peer_id();
    let (_, chain) = fleet.chain("hub", &hub_key, "viewer", &[]);
    // No [ca]: it takes no certificates, and lists the hub by its ID.
    let a = node(
        &format!("{QUIC}[peer.hub]\nid = \"{hub_id}\"\nrole = \"operator\"\n"),
        a_key,
    )
    .await;
    let hub = node(
        &format!(
            "[peer.home]\nid = \"{}\"\naddr = [\"{}\"]\n{}",
            a.id,
            a.listening[0],
            fleet.section(Some(&chain))
        ),
        hub_key,
    )
    .await;
    for _ in 0..3 {
        assert_eq!(call(&hub, "home").await, Ok(json!({ "role": "operator" })));
    }
    stop(hub).await;
    stop(a).await;
}
