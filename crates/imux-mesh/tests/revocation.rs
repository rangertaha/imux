//! Revocation as one record every way in reads: a peer barred (revoked
//! here, or by the CA's list, by its key or by a certificate it held)
//! stays barred through any rebuild of the peers (a reload, another
//! admission, a certificate's end), whether it is a peer of mesh.toml, a
//! bootstrap node or a relay; and a peer's first call as it is admitted.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(clippy::unwrap_used, reason = "tests")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use imux_mesh::cert::{self, Cert, Kind};
use imux_mesh::identity::Keypair;
use imux_mesh::{Ask, Audit, Config, Here, Local, Node, Started};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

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
    let (local, mut asked) = mpsc::channel(256);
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

/// The events on `secret` that a node of `key` hears from `node`, which
/// it calls and takes for its hub, while `node` publishes them.
async fn heard_as(key: Keypair, node: &Started) -> usize {
    let (local, mut asked) = mpsc::channel(64);
    let (at, id) = (&node.listening[0], node.id);
    let config = format!(
        "subscribe = [\"secret\"]\nbootstrap = [\"{at}/p2p/{id}\"]\n\
         [peer.it]\nid = \"{id}\"\naddr = [\"{at}\"]\npublish = [\"secret\"]\n"
    );
    let asking = Node::start(
        Config::parse(&config).unwrap(),
        key,
        Here::default(),
        local,
        Audit::open(None).unwrap(),
    )
    .await
    .unwrap();
    let _ = call(&asking, "it").await;
    for n in 0..10 {
        let (reply, done) = oneshot::channel();
        let ask = Ask::Publish {
            topic: "secret".into(),
            data: json!({ "n": n, "pw": "hunter2" }),
            reply,
        };
        node.asks.send(ask).await.unwrap();
        let _ = done.await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    std::iter::from_fn(|| asked.try_recv().ok())
        .filter(|told| matches!(told, Local::Event { .. }))
        .count()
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
    assert_eq!(heard_as(hub_key, &a).await, 0, "the revoked hub: nothing");
    let stranger = Keypair::generate_ed25519();
    assert_eq!(heard_as(stranger.clone(), &a).await, 0, "nor a stranger");
    // The same one, once a peer, hears: what is asked is there to hear.
    let listed = format!(
        "{a_file}[peer.now]\nid = \"{}\"\nrole = \"none\"\n",
        stranger.public().to_peer_id()
    );
    reload(&a, &listed).await;
    assert!(heard_as(stranger, &a).await > 0);
    stop(a).await;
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
