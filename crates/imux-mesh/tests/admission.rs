//! Admission by certificate (`docs/pki.md`, step 2): a node that lists
//! no peers lets in those whose chain checks out up to its root, with
//! what their certificates grant, and closes on the rest: a chain for
//! another key, an expired one, one for other nodes' tags, none at all.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![expect(
    clippy::unwrap_used,
    clippy::too_many_lines,
    reason = "tests: one scenario"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use imux_kernel::Role;
use imux_mesh::cert::{self, Cert, Kind};
use imux_mesh::identity::Keypair;
use imux_mesh::{Ask, Audit, Config, Here, Local, Node, Started};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

const DAY: u64 = 86_400;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The fleet: a root and a CA (P-256, as on `YubiKeys`), and where chains go.
struct Fleet {
    root: Keypair,
    ca: Keypair,
    ca_cert: Cert,
    dir: PathBuf,
}

impl Fleet {
    fn new() -> Self {
        // One folder each: the tests run side by side.
        static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("imux-mesh-admission-{}-{made}", std::process::id()));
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

    /// A chain file: `certs`, then the CA's.
    fn chain(&self, file: &str, certs: &[Cert]) -> PathBuf {
        let path = self.dir.join(file);
        let text: String = certs
            .iter()
            .chain([&self.ca_cert])
            .map(|cert| cert.to_text() + "\n")
            .collect();
        std::fs::write(&path, text).unwrap();
        path
    }

    /// A node's certificate for `key`.
    fn node(&self, name: &str, key: &Keypair, role: &str, tags: &[&str]) -> Cert {
        let mut body = cert::body(Kind::Node, name, &key.public(), role, now(), 90);
        body.tags = tags.iter().map(|tag| (*tag).to_owned()).collect();
        Cert::sign(&body, &self.ca).unwrap()
    }

    /// `[ca]`, for a node of `tags` presenting `chain`.
    fn section(&self, chain: Option<&Path>, tags: &[&str]) -> String {
        format!(
            "[ca]\nroot = \"{}\"\nmost = \"operator\"\nwait = 1\ntags = {:?}\n{}",
            cert::key_to_text(&self.root.public()),
            tags,
            chain
                .map(|chain| format!("chain = '{}'\n", chain.display()))
                .unwrap_or_default()
        )
    }
}

type Heard = Arc<Mutex<Vec<Value>>>;

/// A node of `config`, its session answering with the caller's role and
/// refusing pane.open below operator.
async fn node(config: &str, key: Keypair) -> (Started, Heard) {
    node_in(config, key).await
}

/// A node of `config`: what it tells to keep heard too (`{"trust"}`).
async fn node_in(config: &str, key: Keypair) -> (Started, Heard) {
    let (local, mut asked) = mpsc::channel(256);
    let heard: Heard = Arc::default();
    let kept = Arc::clone(&heard);
    tokio::spawn(async move {
        while let Some(asked) = asked.recv().await {
            match asked {
                Local::Call {
                    method,
                    role,
                    reply,
                    ..
                } => {
                    let _ = reply.send(if method == "pane.open" && role < Role::Operator {
                        Err("pane.open needs the operator role".into())
                    } else {
                        Ok(json!({ "role": role.name(), "pane": 9 }))
                    });
                }
                Local::Audited(entry) => kept.lock().unwrap().push(entry),
                Local::Trust(trust) => kept
                    .lock()
                    .unwrap()
                    .push(json!({ "trust": trust.to_value() })),
                _ => {}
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

async fn call(node: &Started, method: &str, params: Value) -> Result<Value, String> {
    let (reply, answer) = oneshot::channel();
    let ask = Ask::Call {
        node: "home".into(),
        method: method.into(),
        params,
        role: None,
        reply,
    };
    node.asks.send(ask).await.unwrap();
    answer.await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn certificates_admit_their_peers_and_nothing_else() {
    let fleet = Fleet::new();
    let home_key = Keypair::generate_ed25519();
    let home_chain = fleet.chain(
        "home.chain",
        &[fleet.node("home", &home_key, "none", &["web"])],
    );
    let (home, heard) = node_in(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n{}",
            fleet.section(Some(&home_chain), &["web"])
        ),
        home_key,
    )
    .await;
    // A caller lists home (to reach it) and presents `chain`.
    let to_home = |chain: Option<&Path>| {
        format!(
            "{}[peer.home]\nid = \"{}\"\naddr = [\"{}\"]\nrole = \"none\"\n",
            fleet.section(chain, &[]),
            home.id,
            home.listening[0]
        )
    };

    // A node certified for web: in, as its certificate says.
    let web_a = Keypair::generate_ed25519();
    let a_chain = fleet.chain("a.chain", &[fleet.node("a", &web_a, "operator", &["web"])]);
    let (a_node, _) = node(&to_home(Some(&a_chain)), web_a).await;
    assert_eq!(
        call(&a_node, "pane.type", json!({"pane": 1, "text": "x"}))
            .await
            .unwrap()["role"],
        "operator"
    );

    // A person, from their laptop: an admin by their session's asking,
    // an operator by their certificate, narrowed to make; named alice.
    let (alice, laptop) = (Keypair::generate_ecdsa(), Keypair::generate_ed25519());
    let mut user = cert::body(Kind::User, "alice", &alice.public(), "admin", now(), 365);
    user.open = vec!["make".into()];
    let user_cert = Cert::sign(&user, &fleet.ca).unwrap();
    let alice_serial = user.serial.clone();
    let session = Cert::sign(
        &cert::body(
            Kind::Session,
            "alice@laptop",
            &laptop.public(),
            "admin",
            now(),
            1,
        ),
        &alice,
    )
    .unwrap();
    let alice_chain = fleet.chain("alice.chain", &[session, user_cert]);
    let (alice_node, _) = node(&to_home(Some(&alice_chain)), laptop).await;
    assert_eq!(
        call(&alice_node, "pane.list", json!({})).await.unwrap()["role"],
        "viewer",
        "narrowed: anything else as a viewer"
    );
    assert!(
        call(&alice_node, "pane.open", json!({"command": ["sh"]}))
            .await
            .unwrap_err()
            .contains("only make")
    );
    assert_eq!(
        call(&alice_node, "pane.open", json!({"command": ["make"]}))
            .await
            .unwrap()["role"],
        "operator",
        "capped by most"
    );

    // Another's chain, an expired one, one for db nodes: refused.
    let thief = Keypair::generate_ed25519();
    let (b_node, _) = node(&to_home(Some(&a_chain)), thief).await;
    assert!(call(&b_node, "pane.list", json!({})).await.is_err());
    let stale = Keypair::generate_ed25519();
    let mut old = cert::body(
        Kind::Node,
        "c",
        &stale.public(),
        "operator",
        now() - 10 * DAY,
        1,
    );
    old.not_after = now() - DAY;
    let c_chain = fleet.chain("c.chain", &[Cert::sign(&old, &fleet.ca).unwrap()]);
    let (c_node, _) = node(&to_home(Some(&c_chain)), stale).await;
    assert!(call(&c_node, "pane.list", json!({})).await.is_err());
    let db = Keypair::generate_ed25519();
    let d_chain = fleet.chain("d.chain", &[fleet.node("d", &db, "operator", &["db"])]);
    let (d_node, _) = node(&to_home(Some(&d_chain)), db).await;
    assert!(call(&d_node, "pane.list", json!({})).await.is_err());
    // A CA of its own making.
    let counterfeiter = Keypair::generate_ed25519();
    let impostor = Keypair::generate_ecdsa();
    let forged = Cert::sign(
        &cert::body(Kind::Node, "e", &counterfeiter.public(), "admin", now(), 90),
        &impostor,
    )
    .unwrap();
    let e_chain = fleet.chain("e.chain", &[forged]);
    let (e_node, _) = node(&to_home(Some(&e_chain)), counterfeiter).await;
    assert!(call(&e_node, "pane.list", json!({})).await.is_err());

    // No chain at all: its calls refused, and it is closed in time.
    let stranger = Keypair::generate_ed25519();
    let stranger_id = stranger.public().to_peer_id().to_string();
    let (f_node, _) = node(&to_home(None), stranger).await;
    assert!(
        call(&f_node, "pane.list", json!({}))
            .await
            .unwrap_err()
            .contains("not allowed")
    );
    // Its calls in a loop: refused each, but a line a while in the
    // audit, never one each (a stranger never pushes it off the disk).
    for _ in 0..50 {
        assert!(call(&f_node, "pane.list", json!({})).await.is_err());
    }
    let written = heard
        .lock()
        .unwrap()
        .iter()
        .filter(|entry| entry["id"] == stranger_id.as_str() && entry["method"] == "pane.list")
        .count();
    assert_eq!(written, 1, "one line for 51 refusals");
    tokio::time::sleep(Duration::from_millis(2500)).await;

    // The CA revokes alice (her person's certificate): her session goes
    // with it, at once; the node certified for web stays.
    let list = |issued: u64, serials: Vec<Vec<u8>>| {
        let list = cert::RevocationList {
            issued,
            serials,
            keys: Vec::new(),
        };
        cert::sign_revocations(&list, &fleet.ca, &fleet.ca_cert).unwrap()
    };
    let revoke = |text: String| {
        let asks = home.asks.clone();
        async move {
            let (reply, answer) = oneshot::channel();
            asks.send(Ask::Revocations { text, reply }).await.unwrap();
            answer.await.unwrap()
        }
    };
    let taken = revoke(list(now(), vec![alice_serial])).await.unwrap();
    assert_eq!(taken["closed"], json!(["alice"]), "{taken}");
    assert!(call(&alice_node, "pane.list", json!({})).await.is_err());
    assert_eq!(
        call(&a_node, "pane.list", json!({})).await.unwrap()["role"],
        "operator"
    );
    // The CA revokes a person by key, not certificate: the session it
    // signed, admitted already, goes with it at once.
    let (bob, bob_laptop) = (Keypair::generate_ecdsa(), Keypair::generate_ed25519());
    let bob_cert = Cert::sign(
        &cert::body(Kind::User, "bob", &bob.public(), "operator", now(), 365),
        &fleet.ca,
    )
    .unwrap();
    let bob_session = Cert::sign(
        &cert::body(
            Kind::Session,
            "bob@laptop",
            &bob_laptop.public(),
            "operator",
            now(),
            1,
        ),
        &bob,
    )
    .unwrap();
    let bob_chain = fleet.chain("bob.chain", &[bob_session, bob_cert]);
    let (bob_node, _) = node(&to_home(Some(&bob_chain)), bob_laptop).await;
    assert!(call(&bob_node, "pane.list", json!({})).await.is_ok());
    let by_key = cert::RevocationList {
        issued: now(),
        serials: Vec::new(),
        keys: vec![bob.public().to_peer_id().to_bytes()],
    };
    let by_key = cert::sign_revocations(&by_key, &fleet.ca, &fleet.ca_cert).unwrap();
    let taken = revoke(by_key).await.unwrap();
    assert_eq!(taken["closed"], json!(["bob"]), "{taken}");
    assert!(call(&bob_node, "pane.list", json!({})).await.is_err());

    // Kept; an older list is not taken; a forged one is refused.
    assert!(
        heard
            .lock()
            .unwrap()
            .iter()
            .any(|told| told["trust"]["revocations"]
                .as_array()
                .is_some_and(|kept| kept.len() == 2)),
        "the lists told to keep"
    );
    assert_eq!(
        revoke(list(now() - 30, Vec::new())).await.unwrap()["taken"],
        false
    );
    let impostor = Keypair::generate_ecdsa();
    let forged =
        cert::sign_revocations(&cert::RevocationList::default(), &impostor, &fleet.ca_cert)
            .unwrap();
    assert!(revoke(forged).await.is_err());

    let audit = heard.lock().unwrap().clone();
    let said = |status: &str| {
        audit
            .iter()
            .filter(|entry| {
                entry["status"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(status)
            })
            .count()
    };
    assert_eq!(said("ok: certificate"), 3, "a, alice and bob: {audit:#?}");
    assert!(said("another key") >= 1, "{audit:#?}");
    assert!(said("not valid now") >= 1, "{audit:#?}");
    assert!(said("not for this node's tags") >= 1, "{audit:#?}");
    assert!(said("not signed") >= 1, "{audit:#?}");
    assert!(said("no certificate in time") >= 1, "{audit:#?}");
    let _ = std::fs::remove_dir_all(&fleet.dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reload_checks_every_admission_against_the_ca_anew() {
    let fleet = Fleet::new();
    let home_key = Keypair::generate_ed25519();
    let home_chain = fleet.chain(
        "home2.chain",
        &[fleet.node("home", &home_key, "none", &["web"])],
    );
    let listen = "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\n";
    let home_config = |most: &str, tags: &[&str]| {
        format!("{listen}{}", fleet.section(Some(&home_chain), tags))
            .replace("most = \"operator\"", &format!("most = \"{most}\""))
    };
    let (home, _) = node(&home_config("operator", &["web"]), home_key).await;
    let web = Keypair::generate_ed25519();
    let chain = fleet.chain("w.chain", &[fleet.node("w", &web, "operator", &["web"])]);
    let (web_node, _) = node(
        &format!(
            "{}[peer.home]\nid = \"{}\"\naddr = [\"{}\"]\nrole = \"none\"\n",
            fleet.section(Some(&chain), &[]),
            home.id,
            home.listening[0]
        ),
        web,
    )
    .await;
    assert_eq!(
        call(&web_node, "pane.list", json!({})).await.unwrap()["role"],
        "operator"
    );
    let reload = |config: String| {
        let asks = home.asks.clone();
        async move {
            let (reply, answer) = oneshot::channel();
            let config = Box::new(Config::parse(&config).unwrap());
            asks.send(Ask::Reload { config, reply }).await.unwrap();
            answer.await.unwrap()
        }
    };
    // `most` lowered: the peer admitted before is capped by it now.
    reload(home_config("viewer", &["web"])).await;
    let mut role = Value::Null;
    for _ in 0..50 {
        if let Ok(answer) = call(&web_node, "pane.list", json!({})).await {
            role = answer["role"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(role, "viewer");
    // The node's tags changed: a certificate for web is not for it.
    reload(home_config("viewer", &["db"])).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(call(&web_node, "pane.list", json!({})).await.is_err());
    let _ = std::fs::remove_dir_all(&fleet.dir);
}

/// A relay that knows the fleet's root and no node by name: those with a
/// certificate are reached through it, and may call nothing on it.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_serves_the_nodes_its_root_certifies() {
    let fleet = Fleet::new();
    let key = Keypair::generate_ed25519;
    let (relay_key, a_key, b_key) = (key(), key(), key());
    let b = b_key.public().to_peer_id();
    let root = cert::key_to_text(&fleet.root.public());
    let (relay, _) = node(
        &format!(
            "listen = [\"/ip4/127.0.0.1/udp/0/quic-v1\"]\nrelay = true\n\
             [ca]\nroot = \"{root}\"\nmost = \"none\"\n"
        ),
        relay_key,
    )
    .await;
    let through = format!("{}/p2p/{}", relay.listening[0], relay.id);
    let relays = format!("relays = [\"{through}\"]\n");
    let certified = |name: &str, key: &Keypair| {
        let chain = fleet.chain(name, &[fleet.node(name, key, "operator", &[])]);
        fleet.section(Some(&chain), &[])
    };
    let _b = node(&format!("{relays}{}", certified("b", &b_key)), b_key).await;
    let (a_node, _) = node(
        &format!(
            "{relays}{}[peer.relay]\nid = \"{}\"\nrole = \"none\"\naddr = [\"{}\"]\n\
             [peer.b]\nid = \"{b}\"\naddr = [\"{through}/p2p-circuit/p2p/{b}\"]\n",
            certified("a", &a_key),
            relay.id,
            relay.listening[0]
        ),
        a_key,
    )
    .await;
    let list = |node| async {
        let (reply, answer) = oneshot::channel();
        let ask = Ask::Call {
            node,
            method: "pane.list".into(),
            params: json!({}),
            role: None,
            reply,
        };
        a_node.asks.send(ask).await.unwrap();
        answer.await.unwrap()
    };
    let mut answer = Err(String::new());
    for _ in 0..100 {
        answer = list("b".to_owned()).await;
        if answer.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(answer.unwrap()["pane"], 9);
    assert!(list("relay".to_owned()).await.is_err());
}
