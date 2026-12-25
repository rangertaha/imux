//! Joining a mesh network and leaving it: what `mesh.join` and
//! `mesh.leave` (`imux mesh join`, `leave`; an AI agent's `mesh_join`,
//! `mesh_leave`) do to the configuration.
//!
//! A network is what its nodes share: where to find them (bootstrap and
//! relay addresses), its private key when it has one (pnet: no node
//! without it connects), the CA whose certificates it trusts with this
//! node's own chain, and the peers named outright. The private key goes
//! to the system's keychain and the chain (no secret, but the node's own)
//! with the mesh's records ([`crate::records`]); the configuration names
//! both: no secret is kept in the configuration, the store, or an
//! answer. Leaving takes all of that out again and deletes them; what the
//! node is (its key, where it listens) stays.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::keychain::{NAMED, SHORT};
use crate::records::{KEPT, Records, ours};

/// A joined network's private key is kept in the keychain as
/// `mesh/network/network-N` (an older imux's in the state folder, as
/// `network-N.pnet`), this node's chain for its CA with the mesh's records
/// as `network-N` (`kept:network-N`; an older imux named its file): each
/// join writes its own, so a join that fails deletes only what it wrote,
/// never what the configuration still names.
const SECRET_STEM: &str = crate::records::NETWORK;
const PNET: &str = "pnet";

/// What joining a network adds.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Join {
    /// Addresses of its nodes to find the rest by.
    pub bootstrap: Vec<String>,
    /// Relays, for a node behind NAT.
    pub relays: Vec<String>,
    /// Where to listen, when said (otherwise as before, or a default).
    pub listen: Vec<String>,
    /// Whether to find peers on the LAN (mDNS).
    pub mdns: Option<bool>,
    /// The network's private key, as text (`/key/swarm/psk/1.0.0/…`).
    pub pnet_key: Option<String>,
    /// The CA's root key, as text (its public key).
    pub ca_root: Option<String>,
    /// The most a CA-signed peer may be (viewer when not said).
    pub ca_most: Option<String>,
    /// This node's certificate chain from that CA, as text.
    pub chain: Option<String>,
    /// The node that issued the chain, to renew it from (its peer ID).
    pub issuer: Option<String>,
    /// Peers named outright: mesh.toml's `[peer.NAME]`, as JSON.
    pub peers: Map<String, Value>,
}

impl Join {
    /// `params` as `mesh.join` takes them.
    pub fn from_params(params: &Value) -> Result<Self, String> {
        use imux_kernel::params::{text, words};
        let peers = match params.get("peers") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(peers)) => peers.clone(),
            Some(_) => return Err("peers: an object of peers by name".to_owned()),
        };
        let mdns = match params.get("mdns") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(on)) => Some(*on),
            Some(_) => return Err("mdns: true or false".to_owned()),
        };
        let join = Self {
            bootstrap: words(params, "bootstrap")?,
            relays: words(params, "relays")?,
            listen: words(params, "listen")?,
            mdns,
            pnet_key: text(params, "pnet_key")?,
            ca_root: text(params, "ca_root")?,
            ca_most: text(params, "ca_most")?,
            chain: text(params, "chain")?,
            issuer: text(params, "issuer")?,
            peers,
        };
        if join.chain.is_some() && join.ca_root.is_none() {
            return Err("chain: a chain needs the CA's root key (ca_root)".to_owned());
        }
        // Taken only with the CA they are of: never answered as joined
        // and dropped.
        for (key, given) in [("issuer", &join.issuer), ("ca_most", &join.ca_most)] {
            if given.is_some() && join.ca_root.is_none() {
                return Err(format!(
                    "{key}: given with the CA's root key (ca_root) only"
                ));
            }
        }
        if join == Self::default() {
            return Err(
                "mesh.join takes the network: bootstrap, relays, pnet_key, ca_root and chain, peers"
                    .to_owned(),
            );
        }
        Ok(join)
    }
}

/// What a join wrote and changed: what to keep, and what an answer says
/// of it (never a secret).
#[derive(Debug)]
pub struct Joined {
    /// The configuration, joined.
    pub config: Value,
    /// The secrets written, as the configuration names them.
    pub written: Vec<String>,
    /// What it says: the addresses, whether a key and a CA, the peers.
    pub said: Value,
}

/// `config` (none: a node configured from nothing) with `join` added; the
/// secrets written into the keychain and `records`. One that fails leaves
/// none it wrote.
pub fn join(config: Option<Value>, join: &Join, records: &Records) -> Result<Joined, String> {
    let mut written = Vec::new();
    let joined = joining(config, join, records, &mut written);
    if joined.is_err() {
        forget(&written, records);
    }
    joined
}

/// [`join`], each secret written named in `written` as it is.
fn joining(
    config: Option<Value>,
    join: &Join,
    records: &Records,
    written: &mut Vec<String>,
) -> Result<Joined, String> {
    let mut config = config.unwrap_or_else(|| json!({}));
    let object = config
        .as_object_mut()
        .ok_or("the configuration is not an object")?;
    let mut add = |key: &str, items: &[String]| {
        let list = object
            .entry(key)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        let mut list: Vec<Value> = list;
        for item in items {
            if !list.iter().any(|known| known == item) {
                list.push(json!(item));
            }
        }
        object.insert(key.to_owned(), Value::Array(list));
    };
    add("bootstrap", &join.bootstrap);
    add("relays", &join.relays);
    listen(object, join);
    if let Some(on) = join.mdns {
        object.insert("mdns".to_owned(), json!(on));
    }
    if let Some(key) = &join.pnet_key {
        let name = keep_key(key)?;
        object.insert("pnet".to_owned(), json!(name));
        written.push(name);
    }
    if let Some(root) = &join.ca_root {
        let ca = object.entry("ca").or_insert_with(|| json!({}));
        // The same CA: what it had (its tags, wait, revocations) kept,
        // what is given replaced. Another root: nothing of the one before
        // carried over (its `most` would grant the new CA's certificates
        // as much, its chain be presented to the new network's peers).
        if !ca.is_object()
            || ca["root"]
                .as_str()
                .is_some_and(|was| was.trim() != root.trim())
        {
            *ca = json!({});
        }
        ca["root"] = json!(root.trim());
        if let Some(most) = &join.ca_most {
            ca["most"] = json!(most);
        }
        if let Some(chain) = &join.chain {
            let name = fresh();
            records.keep_chain(&name, chain)?;
            let name = format!("{KEPT}{name}");
            ca["chain"] = json!(name);
            written.push(name);
        }
        if let Some(issuer) = &join.issuer {
            issuer
                .parse::<crate::identity::PeerId>()
                .map_err(|_| format!("issuer: {issuer}: not a peer ID"))?;
            ca["issuer"] = json!(issuer);
        }
    }
    if !join.peers.is_empty() {
        let peers = object
            .entry("peer")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or("peer: not a table of peers")?;
        for (name, peer) in &join.peers {
            peers.insert(name.clone(), peer.clone());
        }
    }
    let said = json!({
        "joined": true,
        "listen": object.get("listen"),
        "bootstrap": object.get("bootstrap"),
        "relays": object.get("relays"),
        "pnet": join.pnet_key.is_some(),
        "ca": join.ca_root.is_some(),
        "chain": join.chain.is_some(),
        "peers": join.peers.keys().collect::<Vec<_>>(),
    });
    Ok(Joined {
        config,
        written: written.clone(),
        said,
    })
}

/// `config` with the network taken out: its addresses, key, CA and (when
/// `forget_peers`) its peers; the secrets to delete with it: those
/// a join wrote that this configuration names, never another's (a
/// session's whose configuration is its own, sharing the state folder).
#[must_use]
pub fn leave(mut config: Value, forget_peers: bool, records: &Records) -> (Value, Vec<String>) {
    let secrets = named(&config, records);
    if let Some(object) = config.as_object_mut() {
        for key in ["bootstrap", "relays", "pnet", "ca", "mdns"] {
            object.remove(key);
        }
        if forget_peers {
            object.remove("peer");
        }
    }
    (config, secrets)
}

/// The secrets a join wrote that `before` named and `after` does
/// not: the ones a join replaced, to delete once `after` is kept. Only
/// ever this configuration's own.
#[must_use]
pub fn replaced(before: Option<&Value>, after: &Value, records: &Records) -> Vec<String> {
    let after = named(after, records);
    before
        .map(|before| named(before, records))
        .unwrap_or_default()
        .into_iter()
        .filter(|name| !after.contains(name))
        .collect()
}

/// The secrets a join wrote (into the keychain, or `records`) that
/// `config` names.
fn named(config: &Value, records: &Records) -> Vec<String> {
    [&config["pnet"], &config["ca"]["chain"]]
        .into_iter()
        .filter_map(Value::as_str)
        .filter(|name| {
            name.strip_prefix(NAMED)
                .or_else(|| name.strip_prefix(KEPT))
                .is_some_and(|name| name.starts_with(SECRET_STEM))
                || in_file(name, records.dir())
                || joined_chain(name, records).is_some()
        })
        .map(str::to_owned)
        .collect()
}

/// The name of the chain a join kept that the configuration names
/// `named`: `kept:NAME`, or the file an older imux wrote.
fn joined_chain(named: &str, records: &Records) -> Option<String> {
    named
        .strip_prefix(KEPT)
        .map(str::to_owned)
        .or_else(|| ours(Path::new(named), records.dir()))
        .filter(|name| name.starts_with(SECRET_STEM))
}

/// Whether `path` is a network's key a join wrote into `dir`.
fn in_file(path: &str, dir: &Path) -> bool {
    let path = Path::new(path);
    path.parent() == Some(dir)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(SECRET_STEM))
        && path.extension().is_some_and(|extension| extension == PNET)
}

/// The secrets a join wrote deleted, as the configuration named them.
pub fn forget(secrets: &[String], records: &Records) {
    for name in secrets {
        let gone = match (name.strip_prefix(NAMED), joined_chain(name, records)) {
            (Some(name), _) => crate::keychain::here().delete(&entry(name), SHORT),
            (None, Some(chain)) => records.forget_chain(&chain),
            (None, None) => match std::fs::remove_file(name) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.to_string()),
                _ => Ok(()),
            },
        };
        if let Err(err) = gone {
            eprintln!("imux mesh: {name}, no longer used, is still there: {err}");
        }
    }
}

/// What the keychain keeps a network's key `name` as.
pub(crate) fn entry(name: &str) -> String {
    format!("mesh/network/{name}")
}

/// The network's key the configuration names `name` (after `keychain:`).
pub fn kept_key(name: &str) -> Result<String, String> {
    let held = crate::keychain::here()
        .get(&entry(name), SHORT)?
        .ok_or_else(|| {
            format!("the system keychain holds no network key {name}: join the network again")
        })?;
    String::from_utf8(held.to_vec()).map_err(|_| format!("the network key {name} is not text"))
}

/// The configuration `config` with the network key an older imux's join
/// left in a file moved to the keychain, and that file; none when it names
/// no such file.
pub fn moved(config: &Value, dir: &Path) -> Result<Option<(Value, PathBuf)>, String> {
    let Some(path) = config["pnet"].as_str().filter(|path| in_file(path, dir)) else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(path).map_err(|err| format!("{path}: {err}"))?;
    let mut moved = config.clone();
    moved["pnet"] = json!(keep_key(&text)?);
    Ok(Some((moved, PathBuf::from(path))))
}

/// A name no other join's secret has.
fn fresh() -> String {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!("{SECRET_STEM}{stamp:x}")
}

/// A network's private key put in the keychain: how the configuration
/// names it.
fn keep_key(text: &str) -> Result<String, String> {
    let name = fresh();
    crate::keychain::here()
        .set(&entry(&name), format!("{}\n", text.trim()).as_bytes(), SHORT)
        .map_err(|err| {
            format!("the network's key: {err}; or keep it in a file of yours, named in mesh.toml: pnet = \"PATH\"")
        })?;
    Ok(format!("{NAMED}{name}"))
}

/// Where a node joining listens: as `join` says, else as before (QUIC
/// moved to TCP when a private key comes with it), else port 4001.
fn listen(object: &mut Map<String, Value>, join: &Join) {
    let wireguard = object.get("wireguard").and_then(Value::as_bool);
    // WireGuard takes a private key over UDP as well.
    let tcp =
        join.pnet_key.is_some() && !crate::config::over_wireguard(wireguard.unwrap_or_default());
    if !join.listen.is_empty() {
        object.insert("listen".to_owned(), json!(join.listen));
    } else if tcp && let Some(listen) = object.get_mut("listen").and_then(Value::as_array_mut) {
        // Kept from before, but QUIC cannot carry a private key: the same
        // host and port, on TCP.
        for addr in listen.iter_mut() {
            if let Some(tcp) = addr.as_str().and_then(quic_to_tcp) {
                *addr = json!(tcp);
            }
        }
    }
    // Somewhere to listen: QUIC, unless a private key needs TCP.
    let listens = object
        .get("listen")
        .and_then(Value::as_array)
        .is_some_and(|listen| !listen.is_empty());
    if !listens {
        let default = if tcp {
            "/ip4/0.0.0.0/tcp/4001"
        } else {
            "/ip4/0.0.0.0/udp/4001/quic-v1"
        };
        object.insert("listen".to_owned(), json!([default]));
    }
}

/// QUIC address `addr` (`/ip4/H/udp/P/quic-v1`) as TCP's on the same
/// host and port; none for any other.
fn quic_to_tcp(addr: &str) -> Option<String> {
    let at = addr
        .strip_suffix("/quic-v1")
        .or_else(|| addr.strip_suffix("/quic"))?;
    at.contains("/udp/")
        .then(|| at.replacen("/udp/", "/tcp/", 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("imux-join-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn files(dir: &Path) -> Records {
        Records::of(dir, |_| None)
    }

    #[test]
    fn a_network_joined_keeps_its_key_in_the_keychain_and_its_chain_with_the_records() {
        let dir = dir("join");
        let records = files(&dir);
        let join = Join::from_params(&json!({
            "bootstrap": ["/ip4/10.0.0.1/tcp/4001/p2p/12D3KooWAbc"],
            "pnet_key": "/key/swarm/psk/1.0.0/\n/base16/\nabc",
            "ca_root": " ed25519:ROOT ",
            "chain": "CHAIN",
            "peers": { "hub": { "id": "12D3KooWHub", "role": "operator" } },
        }));
        let Ok(join) = join else { panic!("{join:?}") };
        let joined = super::join(
            Some(json!({ "peer": { "old": { "id": "x" } } })),
            &join,
            &records,
        );
        let Ok(joined) = joined else {
            panic!("{joined:?}")
        };
        let config = &joined.config;
        assert_eq!(
            config["listen"],
            json!(["/ip4/0.0.0.0/tcp/4001"]),
            "TCP: a pnet key"
        );
        assert_eq!(config["ca"]["root"], "ed25519:ROOT");
        assert!(config["peer"]["old"].is_object() && config["peer"]["hub"].is_object());
        let pnet = config["pnet"].as_str().unwrap_or_default().to_owned();
        let held = pnet.strip_prefix(NAMED).map(kept_key);
        assert_eq!(
            held,
            Some(Ok("/key/swarm/psk/1.0.0/\n/base16/\nabc\n".to_owned())),
            "{pnet}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let chain = config["ca"]["chain"].as_str().unwrap_or_default();
            let name = chain.strip_prefix(KEPT).unwrap_or_default();
            assert_eq!(records.chain(name), Ok(Some("CHAIN\n".to_owned())));
            let mode = std::fs::metadata(dir.join(format!("{name}.chain")))
                .map(|meta| meta.permissions().mode());
            assert_eq!(mode.map(|mode| mode & 0o777).ok(), Some(0o600));
        }
        assert!(
            replaced(Some(config), config, &records).is_empty(),
            "both named"
        );
        // A second join's key replaces the first's: the first is unnamed.
        let again = Join {
            pnet_key: Some("/key/swarm/psk/1.0.0/\n/base16/\ndef".to_owned()),
            ..Join::default()
        };
        let Ok(rejoined) = super::join(Some(config.clone()), &again, &records) else {
            panic!("joined again")
        };
        assert_eq!(
            replaced(Some(config), &rejoined.config, &records),
            vec![pnet.clone()]
        );
        assert_eq!(rejoined.config["ca"]["root"], "ed25519:ROOT", "the CA kept");
        forget(&rejoined.written, &records);
        // No secret in what it says.
        let said = joined.said.to_string();
        assert!(!said.contains("abc") && !said.contains("CHAIN"), "{said}");
        // Left: the network gone, its files with it; the peers kept unless asked.
        // Another session's join, its secrets in the same folder.
        let theirs = super::join(None, &again, &records).map(|theirs| theirs.written);
        let theirs = theirs.unwrap_or_default();
        assert_eq!(theirs.len(), 1);
        let (left, files) = leave(joined.config.clone(), false, &records);
        assert!(left.get("pnet").is_none() && left.get("ca").is_none());
        assert!(left.get("bootstrap").is_none() && left["peer"]["hub"].is_object());
        assert_eq!(files.len(), 2);
        assert!(!files.contains(&theirs[0]), "only its own: {files:?}");
        // A file named outside the state folder is the person's: kept.
        let (_, left) = leave(
            json!({ "pnet": "/etc/imux/network-1.pnet" }),
            false,
            &records,
        );
        assert_eq!(left, Vec::<String>::new());
        // A chain an older imux's join named by its file: its own still.
        let older = dir.join("network-7.chain").display().to_string();
        assert!(records.keep_chain("network-7", "OLD").is_ok());
        let (_, left) = leave(json!({ "ca": { "chain": &older } }), false, &records);
        assert_eq!(left, [older]);
        forget(&left, &records);
        assert_eq!(records.chain("network-7"), Ok(None));
        forget(&joined.written, &records);
        forget(&theirs, &records);
        assert!(
            pnet.strip_prefix(NAMED)
                .is_some_and(|n| kept_key(n).is_err())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_older_join_s_key_file_moves_to_the_keychain() -> Result<(), String> {
        let dir = dir("older");
        let path = dir.join("network-1.pnet");
        std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        std::fs::write(&path, "KEY\n").map_err(|err| err.to_string())?;
        let config = json!({ "pnet": path.display().to_string(), "mdns": true });
        let (now, was) = moved(&config, &dir)?.ok_or("moved")?;
        assert_eq!(was, path);
        assert_eq!(now["mdns"], true);
        let name = now["pnet"].as_str().unwrap_or_default().to_owned();
        assert_eq!(
            name.strip_prefix(NAMED).map(kept_key),
            Some(Ok("KEY\n".to_owned()))
        );
        // Moved once; a file of the person's own is left where it is.
        assert_eq!(moved(&now, &dir)?, None);
        assert_eq!(moved(&json!({ "pnet": "/etc/net.key" }), &dir)?, None);
        forget(&[name], &files(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_private_key_joined_later_moves_a_quic_listen_to_tcp_and_a_new_root_starts_afresh() {
        let dir = dir("later");
        let records = files(&dir);
        let was = json!({
            "listen": ["/ip4/0.0.0.0/udp/4001/quic-v1", "/ip6/::/udp/4002/quic-v1"],
            "ca": { "root": "ed25519:OLD", "most": "admin", "chain": "/old/chain", "issuer": "x" },
        });
        let join = Join {
            pnet_key: Some("/key/swarm/psk/1.0.0/\n/base16/\nabc".to_owned()),
            ca_root: Some("ed25519:NEW".to_owned()),
            ..Join::default()
        };
        let Ok(joined) = super::join(Some(was), &join, &records) else {
            panic!("joined")
        };
        assert_eq!(
            joined.config["listen"],
            json!(["/ip4/0.0.0.0/tcp/4001", "/ip6/::/tcp/4002"])
        );
        assert_eq!(joined.config["ca"], json!({ "root": "ed25519:NEW" }));
        // The same root again: what it had kept.
        let same = json!({ "ca": { "root": "ed25519:NEW", "most": "operator" } });
        let Ok(again) = super::join(
            Some(same),
            &Join {
                pnet_key: None,
                ..join
            },
            &records,
        ) else {
            panic!("joined again")
        };
        assert_eq!(again.config["ca"]["most"], "operator");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_join_that_fails_leaves_no_secret_behind() {
        let dir = dir("failed");
        let records = files(&dir);
        // Its peers cannot be added (no table of peers), after both its
        // secrets were written.
        let join = Join {
            pnet_key: Some("/key/swarm/psk/1.0.0/\n/base16/\nabc".to_owned()),
            ca_root: Some("ed25519:ROOT".to_owned()),
            chain: Some("CHAIN".to_owned()),
            ..Join::default()
        };
        let joined = super::join(
            Some(json!({ "peer": "not a table" })),
            &Join {
                peers: Map::from_iter([("hub".to_owned(), json!({}))]),
                ..join
            },
            &records,
        );
        assert!(joined.is_err());
        let left: Vec<_> = std::fs::read_dir(&dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .collect()
            })
            .unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_join_says_what_it_needs() {
        assert!(Join::from_params(&json!({})).is_err());
        assert!(Join::from_params(&json!({ "chain": "C" })).is_err());
        assert!(Join::from_params(&json!({ "peers": [] })).is_err());
    }
}
