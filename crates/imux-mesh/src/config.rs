//! The mesh's configuration (`~/.config/imux/mesh.toml`) and the node's
//! key (`$XDG_STATE_HOME/imux/mesh/key`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::identity::Keypair;
use crate::identity::PeerId;
use imux_kernel::Role;
use libp2p::Multiaddr;
use libp2p::pnet::PreSharedKey;
use serde::{Deserialize, Serialize};

/// A peer's requests a second, at most, by default.
pub const RATE: f64 = 20.0;
/// How many requests a peer may send at once, by default.
pub const BURST: f64 = 40.0;
/// A peer's reads (calls made as a viewer, which change nothing) against
/// its other requests, by default: five times as many a second, and at
/// once.
pub const READS: f64 = 5.0;
/// The bytes a second a peer may type, by default (a burst is sixteen
/// seconds' worth).
pub const TYPING: f64 = 4096.0;

/// The mesh's configuration: where it listens, who it lets in.
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// The addresses it listens on: none, it listens on nothing.
    pub listen: Vec<Multiaddr>,
    /// The peers it allows, by name.
    pub peers: BTreeMap<String, Peer>,
    /// Nodes to find peers through (Kademlia), each `…/p2p/ID`: named by
    /// the owner, never found.
    pub bootstrap: Vec<(PeerId, Multiaddr)>,
    /// Relays to be reached through when behind NAT, each `…/p2p/ID`:
    /// named by the owner; a connection through one is made direct when
    /// it can be (hole punching).
    pub relays: Vec<(PeerId, Multiaddr)>,
    /// Whether it serves as a relay, for its allowed peers only.
    pub relay: bool,
    /// Whether it finds peers on the LAN by mDNS (its allowed peers only).
    pub mdns: bool,
    /// A private network's key: a stranger cannot even finish a
    /// handshake. TCP only.
    pub pnet: Option<PreSharedKey>,
    /// The mesh's topics it takes (from peers allowed to publish them),
    /// published here as `mesh.event.TOPIC`.
    pub subscribe: Vec<String>,
    /// This session's events it sends to the mesh, by topic.
    pub share: Vec<String>,
    /// Admission by certificate (`[ca]`): none, by mesh.toml's peers only.
    pub ca: Option<Ca>,
    /// The folders it shares for `imux cp` (`[files]`): none, none.
    pub files: crate::files::Shares,
    /// The services it forwards to for `imux forward` (`[forward]`):
    /// none, none.
    pub forward: crate::forward::Forwards,
}

/// Admission by certificate (`docs/pki.md`).
#[derive(Debug, Clone)]
pub struct Ca {
    /// The root's key, every chain checked up to it.
    pub root: crate::identity::PublicKey,
    /// The most a certificate gets here.
    pub most: Option<Role>,
    /// This node's tags: a certificate for other tags is not for it.
    pub tags: Vec<String>,
    /// This node's own chain, presented to the peers it reaches.
    pub chain: Vec<crate::cert::Cert>,
    /// Where it was read from: a renewed chain is kept there.
    pub chain_at: Option<crate::records::Chain>,
    /// How long a peer that is not in mesh.toml has to present its chain.
    pub wait: std::time::Duration,
    /// The CA's revocation list as given (`[ca] revocations`), as text.
    pub revocations: Option<String>,
    /// The issuing CA's folder (`[ca] issue`, as `ca init` makes it): this
    /// node signs nodes' certificates for enrollment codes and renewals
    /// (`docs/pki.md`, enrollment).
    pub issue: Option<PathBuf>,
    /// The node that issued this one's chain (`[ca] issuer`): renewed from
    /// it before it ends.
    pub issuer: Option<PeerId>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CaFile {
    root: String,
    #[serde(default = "viewer")]
    most: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain: Option<String>,
    #[serde(default = "ten")]
    wait: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    revocations: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    issuer: Option<String>,
}

const fn ten() -> u64 {
    10
}

impl CaFile {
    fn read(self) -> Result<Ca, String> {
        let most = match self.most.as_str() {
            "none" => None,
            most => Some(
                most.parse::<Role>()
                    .map_err(|err| format!("ca.most: {err}"))?,
            ),
        };
        let chain_at = self
            .chain
            .as_deref()
            .map(crate::records::Chain::named)
            .transpose()
            .map_err(|err| format!("ca.chain: {err}"))?;
        let chain = match &chain_at {
            Some(at) => {
                let text = at.read().map_err(|err| format!("ca.chain {err}"))?;
                crate::cert::chain_from_text(&text)?
            }
            None => Vec::new(),
        };
        Ok(Ca {
            root: crate::cert::key_from_text(&self.root)
                .map_err(|err| format!("ca.root: {err}"))?,
            most,
            tags: self.tags,
            chain,
            chain_at,
            wait: std::time::Duration::from_secs(self.wait.max(1)),
            revocations: match &self.revocations {
                Some(path) => {
                    let path = expand(path)?;
                    Some(
                        std::fs::read_to_string(&path)
                            .map_err(|err| format!("ca.revocations {}: {err}", path.display()))?,
                    )
                }
                None => None,
            },
            issue: self.issue.as_deref().map(expand).transpose()?,
            issuer: self
                .issuer
                .as_deref()
                .map(|id| {
                    id.parse()
                        .map_err(|_| format!("ca.issuer: {id}: not a peer ID"))
                })
                .transpose()?,
        })
    }
}

/// A peer it allows.
#[derive(Debug, Clone)]
pub struct Peer {
    /// Its peer ID: the hash of its key.
    pub id: PeerId,
    /// What it may do here: none, it may connect (a bootstrap node, a
    /// relay) but call nothing.
    pub role: Option<Role>,
    /// Where to reach it, for calls from here.
    pub addrs: Vec<Multiaddr>,
    /// Its requests a second, at most.
    pub rate: f64,
    /// How many it may send at once.
    pub burst: f64,
    /// Its reads a second, at most: calls made as a viewer (its every
    /// call, for a viewer), which change nothing, counted apart from the
    /// requests that act.
    pub reads: f64,
    /// How many reads it may send at once.
    pub reads_burst: f64,
    /// The sessions it is an operator in (elsewhere a viewer): all, when
    /// none are named.
    pub sessions: Option<Vec<String>>,
    /// The programs it may open panes with; when named, it may type only
    /// into the panes it opened, and nothing else an operator may do.
    pub open: Option<Vec<String>>,
    /// The bytes a second it may type.
    pub typing: f64,
    /// The mesh topics it may publish to this node (`message`, `revoke`,
    /// `*` for all events): none, unless named. `revoke` only by name.
    pub publish: Vec<String>,
    /// The channels kept open to it and bridged to this session (`crew.*`),
    /// each a stream of its own: what is published under them here is
    /// published there, and back, as far as it lets this node publish.
    pub channels: Vec<String>,
    /// Its tags: the tree groups peers by the first.
    pub tags: Vec<String>,
    /// Admitted by a certificate: when it ends (seconds since the epoch).
    pub until: Option<u64>,
}

impl Peer {
    /// Whether `other` may do no more here than this: the same grant
    /// (its role, sessions, programs, topics, channels and rates), where
    /// it is reached and until when aside.
    #[must_use]
    pub fn same_grant(&self, other: &Self) -> bool {
        self.id == other.id
            && self.role == other.role
            && self.sessions == other.sessions
            && self.open == other.open
            && self.publish == other.publish
            && self.channels == other.channels
            && self.rate.to_bits() == other.rate.to_bits()
            && self.burst.to_bits() == other.burst.to_bits()
            && self.reads.to_bits() == other.reads.to_bits()
            && self.reads_burst.to_bits() == other.reads_burst.to_bits()
            && self.typing.to_bits() == other.typing.to_bits()
    }
}

/// `mesh.toml` as written; the store keeps the same, as JSON.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    listen: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bootstrap: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    relays: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    relay: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    mdns: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pnet: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    subscribe: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    share: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ca: Option<CaFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<FilesFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    forward: Option<ForwardFile>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    peer: BTreeMap<String, PeerFile>,
}

/// `[files]`: the folders a node shares for `imux cp`, the least role
/// that may read from them or write to them (admin unless said), and the
/// most one transfer brings here.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FilesFile {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folders: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    most: Option<String>,
}

/// `[forward]`: the services a node forwards to for `imux forward`
/// (`HOST:PORT`, `HOST:*`), where it listens for `imux forward -R`, and
/// the least role that may.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ForwardFile {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    allow: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    listen: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
}

impl ForwardFile {
    fn read(self) -> Result<crate::forward::Forwards, String> {
        let targets = |key: &str, said: &[String]| {
            said.iter()
                .map(|target| {
                    crate::forward::Target::parse(target)
                        .map_err(|err| format!("forward.{key}: {err}"))
                })
                .collect::<Result<Vec<_>, _>>()
        };
        let allow = targets("allow", &self.allow)?;
        let listen = targets("listen", &self.listen)?;
        let role = match self.role.as_deref() {
            None => Role::Admin,
            Some(role) => role
                .parse::<Role>()
                .map_err(|err| format!("forward.role: {err}"))?,
        };
        if role < Role::Operator {
            return Err("forward.role: operator or admin (a viewer changes nothing)".to_owned());
        }
        Ok(crate::forward::Forwards {
            allow,
            listen,
            role,
        })
    }
}

impl FilesFile {
    fn read(self) -> Result<crate::files::Shares, String> {
        let home = imux_kernel::dirs::home();
        let mut folders = Vec::new();
        for folder in &self.folders {
            let path = crate::files::expand(folder, home.as_deref());
            if !path.is_absolute() {
                return Err(format!("files.folders: {folder:?}: a folder from / or ~"));
            }
            folders.push(path);
        }
        let role = match self.role.as_deref() {
            None => Role::Admin,
            Some(role) => role
                .parse::<Role>()
                .map_err(|err| format!("files.role: {err}"))?,
        };
        if role < Role::Operator {
            return Err("files.role: operator or admin (a viewer changes nothing)".to_owned());
        }
        let most = self
            .most
            .as_deref()
            .map(crate::files::parse_bytes)
            .transpose()
            .map_err(|err| format!("files.most: {err}"))?;
        Ok(crate::files::Shares {
            folders,
            role,
            most,
        })
    }
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if"
)]
const fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PeerFile {
    id: String,
    /// Viewer unless said: never the kernel's default role (admin, for
    /// the services the owner starts); `none` for no calls at all.
    #[serde(default = "viewer")]
    role: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    addr: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    burst: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reads: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reads_burst: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sessions: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    open: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    typing: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    publish: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    channels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
}

impl PeerFile {
    /// Peer `name` as written, checked: its ID, addresses, role, rates,
    /// programs and topics well formed.
    fn checked(name: &str, peer: Self) -> Result<Peer, String> {
        let id: PeerId = peer
            .id
            .parse()
            .map_err(|err| format!("peer.{name}: id {:?}: {err}", peer.id))?;
        let addrs = peer
            .addr
            .iter()
            .map(|addr| {
                addr.parse()
                    .map_err(|err| format!("peer.{name}: addr {addr:?}: {err}"))
            })
            .collect::<Result<_, String>>()?;
        let role = match peer.role.as_str() {
            "none" => None,
            role => Some(
                role.parse::<Role>()
                    .map_err(|err| format!("peer.{name}: {err}"))?,
            ),
        };
        let (rate, burst) = (peer.rate.unwrap_or(RATE), peer.burst.unwrap_or(BURST));
        let reads = peer.reads.unwrap_or(rate * READS);
        let reads_burst = peer.reads_burst.unwrap_or(burst * READS);
        let typing = peer.typing.unwrap_or(TYPING);
        if !(rate > 0.0 && reads > 0.0 && burst >= 1.0 && reads_burst >= 1.0 && typing > 0.0) {
            return Err(format!(
                "peer.{name}: rate, reads and typing must be above 0, bursts at least 1"
            ));
        }
        for line in peer.open.iter().flatten() {
            crate::guard::Allowance::parse(line).map_err(|e| format!("peer.{name}: open: {e}"))?;
        }
        peer.channels
            .iter()
            .chain(&peer.publish)
            .try_for_each(|topic| imux_kernel::pattern_allowed(topic))
            .map_err(|why| format!("peer.{name}: {why}"))?;
        Ok(Peer {
            id,
            role,
            addrs,
            rate,
            burst,
            reads,
            reads_burst,
            sessions: peer.sessions,
            open: peer.open,
            typing,
            publish: peer.publish,
            channels: peer.channels,
            tags: peer.tags,
            until: None,
        })
    }
}

fn viewer() -> String {
    "viewer".to_owned()
}

/// Whether `topic` is a topic's name: `build.done`, not `build.*`.
fn is_topic(topic: &str) -> bool {
    !topic.is_empty()
        && topic.split('.').all(|word| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

impl Peer {
    /// Whether it may publish `topic` to this node. `revoke` (a peer
    /// barred here for good) only when named: `*`, given for events,
    /// never lets a peer bar another.
    #[must_use]
    pub fn may_publish(&self, topic: &str) -> bool {
        self.role.is_some()
            && self.publish.iter().any(|allowed| {
                if topic == "revoke" {
                    allowed == topic
                } else {
                    imux_kernel::matches(allowed, topic)
                }
            })
    }
}

/// Table `kept` made to say what `now` says, as little of it changed as
/// can be ([`Config::toml_over`]).
/// Tables taken out that had comments before them are told in
/// `orphans`: where each was, and its comments.
/// The keys added (not tables) are told in `added`, by their path (the
/// first of the pair is the path to `kept`).
fn merge_table(
    kept: &mut toml_edit::Table,
    now: &toml_edit::Table,
    orphans: &mut Vec<(isize, String)>,
    added: &mut (Vec<String>, &mut Vec<Vec<String>>),
) {
    let gone: Vec<String> = kept
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| !now.contains_key(key))
        .collect();
    // The comments before a value taken out go to the next value kept
    // (a commented-out `# pnet = …` above `bootstrap` outlives it); none
    // after it, to the next table.
    let mut said = String::new();
    let order: Vec<String> = kept.iter().map(|(key, _)| key.to_owned()).collect();
    for key in order {
        if gone.contains(&key) {
            if kept.get(&key).is_some_and(toml_edit::Item::is_value) {
                said.push_str(&comments_of(
                    kept.key(&key).and_then(|key| key.leaf_decor().prefix()),
                ));
            }
            if let Some(toml_edit::Item::Table(table)) = kept.remove(&key) {
                orphaned(&table, orphans);
            }
        } else if !said.is_empty()
            && kept.get(&key).is_some_and(toml_edit::Item::is_value)
            && let Some(mut at) = kept.key_mut(&key)
        {
            let was = at
                .leaf_decor()
                .prefix()
                .and_then(toml_edit::RawString::as_str)
                .unwrap_or_default()
                .to_owned();
            at.leaf_decor_mut()
                .set_prefix(format!("{}{was}", std::mem::take(&mut said)));
        }
    }
    if !said.is_empty() {
        orphans.push((kept.position().unwrap_or(isize::MIN), said));
    }
    for (key, item) in now {
        match (kept.get_mut(key), item) {
            (Some(toml_edit::Item::Table(was)), toml_edit::Item::Table(table)) => {
                added.0.push(key.to_owned());
                merge_table(was, table, orphans, added);
                added.0.pop();
            }
            (Some(toml_edit::Item::Value(was)), toml_edit::Item::Value(value)) => {
                if !same_value(was, value) {
                    // Its place and the comment before it kept.
                    let decor = was.decor().clone();
                    *was = value.clone();
                    *was.decor_mut() = decor;
                }
            }
            (Some(was), _) => *was = item.clone(),
            (None, _) => {
                if item.is_value() {
                    let mut path = added.0.clone();
                    path.push(key.to_owned());
                    added.1.push(path);
                }
                kept.insert(key, item.clone());
            }
        }
    }
}

/// The key at `path` in `table` taken out: whether it was there.
fn remove_at(table: &mut toml_edit::Table, path: &[String]) -> bool {
    match path {
        [] => false,
        [key] => table.remove(key).is_some(),
        [first, rest @ ..] => table
            .get_mut(first)
            .and_then(toml_edit::Item::as_table_mut)
            .is_some_and(|inner| remove_at(inner, rest)),
    }
}

/// The comment lines of decor `prefix`, each ending its line.
fn comments_of(prefix: Option<&toml_edit::RawString>) -> String {
    prefix
        .and_then(toml_edit::RawString::as_str)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.trim_start().starts_with('#'))
        .flat_map(|line| [line, "\n"])
        .collect()
}

/// The comments before `table` and its tables, as they go with it.
fn orphaned(table: &toml_edit::Table, orphans: &mut Vec<(isize, String)>) {
    let comments = comments_of(table.decor().prefix());
    if let Some(at) = table.position()
        && !comments.is_empty()
    {
        orphans.push((at, comments));
    }
    for (_, item) in table {
        if let toml_edit::Item::Table(inner) = item {
            orphaned(inner, orphans);
        }
    }
}

/// The position of the first table in `table` (at any depth) after
/// position `at`.
fn next_after(table: &toml_edit::Table, at: isize) -> Option<isize> {
    table
        .iter()
        .filter_map(|(_, item)| item.as_table())
        .flat_map(|inner| {
            let own = inner.position().filter(|its| *its > at);
            [own, next_after(inner, at)]
        })
        .flatten()
        .min()
}

/// The table in `table` (at any depth) at position `at`.
fn table_at(table: &mut toml_edit::Table, at: isize) -> Option<&mut toml_edit::Table> {
    let holds = |inner: &toml_edit::Table| {
        inner.position() == Some(at) || next_after(inner, at - 1) == Some(at)
    };
    let (_, item) = table
        .iter_mut()
        .find(|(_, item)| item.as_table().is_some_and(holds))?;
    let inner = item.as_table_mut()?;
    if inner.position() == Some(at) {
        Some(inner)
    } else {
        table_at(inner, at)
    }
}

/// Whether two TOML values say the same, however each is written.
fn same_value(a: &toml_edit::Value, b: &toml_edit::Value) -> bool {
    let read = |value: &toml_edit::Value| {
        format!("v = {}", value.to_string().trim())
            .parse::<toml::Table>()
            .ok()
    };
    read(a).is_some_and(|a| Some(a) == read(b))
}

/// The private network key at `path` (a file, or `keychain:NAME`), for a node listening on `listen`
/// (QUIC refused: it cannot carry the key).
fn pnet_key(path: &str, listen: &[Multiaddr]) -> Result<PreSharedKey, String> {
    let text = if let Some(name) = path.strip_prefix(crate::keychain::NAMED) {
        crate::join::kept_key(name)?
    } else {
        let file = expand(path)?;
        std::fs::read_to_string(&file).map_err(|err| format!("pnet {}: {err}", file.display()))?
    };
    let key: PreSharedKey = text.parse().map_err(|err| format!("pnet {path}: {err}"))?;
    if let Some(quic) = listen.iter().find(|addr| {
        addr.iter().any(|part| {
            matches!(
                part,
                libp2p::multiaddr::Protocol::QuicV1 | libp2p::multiaddr::Protocol::Quic
            )
        })
    }) {
        return Err(format!(
            "listen {quic}: QUIC cannot carry a pnet key; listen on TCP"
        ));
    }
    if let Some(ws) = listen.iter().find(|addr| is_websocket(addr)) {
        return Err(format!(
            "listen {ws}: a private network takes no WebSocket (a browser's) peers; listen on TCP"
        ));
    }
    Ok(key)
}

/// Whether `addr` is a WebSocket's (`…/tcp/P/ws`): where a browser,
/// which can dial neither QUIC nor TCP, reaches the node.
#[must_use]
pub fn is_websocket(addr: &Multiaddr) -> bool {
    use libp2p::multiaddr::Protocol;
    addr.iter()
        .any(|part| matches!(part, Protocol::Ws(_) | Protocol::Wss(_)))
}

/// A WebSocket listen address checked: a plain one (`/ws`), never TLS's
/// (`/tls/ws`, `/wss`), which would need a certificate the browser
/// trusts: put a proxy that holds one (Caddy, nginx) in front of a
/// `/ws` on 127.0.0.1 for a browser elsewhere.
fn websocket_listen(addr: &Multiaddr) -> Result<(), String> {
    use libp2p::multiaddr::Protocol;
    let tls = addr
        .iter()
        .any(|part| matches!(part, Protocol::Tls | Protocol::Wss(_)));
    if is_websocket(addr) && tls {
        return Err(format!(
            "listen {addr}: a TLS WebSocket needs a certificate browsers trust, which a node \
             does not hold; listen on /ws (127.0.0.1) behind a proxy that does"
        ));
    }
    Ok(())
}

/// A listen address the node's transports take: an IP's TCP port (a
/// WebSocket's, `/ws`, on it), or its UDP port's QUIC (`/quic-v1`).
/// Anything else would pass here and stop the node as it starts.
fn listenable(addr: &Multiaddr) -> Result<(), String> {
    use libp2p::multiaddr::Protocol;
    let parts: Vec<Protocol<'_>> = addr.iter().collect();
    let ok = match parts.as_slice() {
        [Protocol::Ip4(_) | Protocol::Ip6(_), rest @ ..] => matches!(
            rest,
            [Protocol::Tcp(_)]
                | [Protocol::Tcp(_), Protocol::Ws(_)]
                | [Protocol::Udp(_), Protocol::QuicV1]
        ),
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "listen {addr}: not an address this node listens on: /ip4/…/tcp/PORT, \
             /ip4/…/tcp/PORT/ws or /ip4/…/udp/PORT/quic-v1 (or /ip6/…)"
        ))
    }
}

/// TCP's ports and WebSocket's apart: both on one port would split the
/// connections that come between them (the port is shared), each failing
/// the other's half.
fn tcp_apart(listen: &[Multiaddr]) -> Result<(), String> {
    use libp2p::multiaddr::Protocol;
    let port = |addr: &Multiaddr| {
        addr.iter().find_map(|part| match part {
            // Port 0: each its own, chosen as it listens.
            Protocol::Tcp(port) if port != 0 => Some(port),
            _ => None,
        })
    };
    for ws in listen.iter().filter(|addr| is_websocket(addr)) {
        if let Some(tcp) = listen
            .iter()
            .find(|addr| !is_websocket(addr) && port(addr).is_some() && port(addr) == port(ws))
        {
            return Err(format!(
                "listen {ws}: on {tcp}'s port too; give the WebSocket a port of its own"
            ));
        }
    }
    Ok(())
}

/// `path`, `~/` expanded: an error when there is no home folder.
fn expand(path: &str) -> Result<PathBuf, String> {
    imux_kernel::dirs::expand_home(path).ok_or_else(|| format!("{path}: no home folder"))
}

/// A new private network key, in the swarm.key form other libp2p nodes
/// read.
#[must_use]
pub fn new_pnet_key() -> String {
    let bytes: [u8; 32] = rand::random();
    let hex = bytes.iter().fold(String::new(), |mut hex, byte| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
        hex
    });
    format!("/key/swarm/psk/1.0.0/\n/base16/\n{hex}\n")
}

/// Addresses each ending with its node's peer ID, as `key` lists them.
fn named(key: &str, addrs: &[String]) -> Result<Vec<(PeerId, Multiaddr)>, String> {
    addrs
        .iter()
        .map(|addr| {
            let parsed: Multiaddr = addr
                .parse()
                .map_err(|err| format!("{key} {addr:?}: {err}"))?;
            let id = peer_of(&parsed)
                .ok_or_else(|| format!("{key} {addr:?}: ends with /p2p/ and its peer ID"))?;
            Ok((id, parsed))
        })
        .collect()
}

/// The peer ID an address ends with (`…/p2p/ID`).
fn peer_of(addr: &Multiaddr) -> Option<PeerId> {
    match addr.iter().last() {
        Some(libp2p::multiaddr::Protocol::P2p(id)) => Some(id.into()),
        _ => None,
    }
}

impl Config {
    /// The configuration in `text`, checked: every address and peer ID
    /// well formed, no peer named twice.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|err| err.to_string())?;
        Self::checked(file)
    }

    /// The configuration the store keeps (mesh.toml's own fields, as
    /// JSON), checked as [`Config::parse`] checks a file.
    pub fn from_value(value: &serde_json::Value) -> Result<Self, String> {
        let file: File = serde_json::from_value(value.clone()).map_err(|err| err.to_string())?;
        Self::checked(file)
    }

    /// mesh.toml's text as the store keeps it, as JSON: checked first,
    /// so nothing the mesh would refuse is kept.
    pub fn value_of(text: &str) -> Result<serde_json::Value, String> {
        let file: File = toml::from_str(text).map_err(|err| err.to_string())?;
        let value = serde_json::to_value(&file).map_err(|err| err.to_string())?;
        Self::checked(file)?;
        Ok(value)
    }

    /// mesh.toml's text as JSON, not checked: what a change starts from
    /// (a join, a leave), which must be made even when what the file
    /// names (a key's file deleted) no longer checks. What the change
    /// makes is checked before it is kept.
    pub fn unchecked_value_of(text: &str) -> Result<serde_json::Value, String> {
        let file: File = toml::from_str(text).map_err(|err| err.to_string())?;
        serde_json::to_value(&file).map_err(|err| err.to_string())
    }

    /// What the store keeps, as mesh.toml's text.
    pub fn toml_of(value: &serde_json::Value) -> Result<String, String> {
        let file: File = serde_json::from_value(value.clone()).map_err(|err| err.to_string())?;
        toml::to_string_pretty(&file).map_err(|err| err.to_string())
    }

    /// What the store keeps, as mesh.toml's text, written over `was`
    /// (the file as it is): what did not change kept as written, its
    /// comments (a `# pnet = …` set aside), its order and its spacing
    /// with it; what changed replaced in its place, its comment kept;
    /// what is new added at the end of its table; what is gone taken
    /// out. A file that does not read as TOML is written afresh.
    pub fn toml_over(was: &str, value: &serde_json::Value) -> Result<String, String> {
        let fresh = Self::toml_of(value)?;
        let (Ok(mut kept), Ok(now)) = (
            was.parse::<toml_edit::DocumentMut>(),
            fresh.parse::<toml_edit::DocumentMut>(),
        ) else {
            return Ok(fresh);
        };
        let mut orphans = Vec::new();
        let mut added = Vec::new();
        merge_table(
            kept.as_table_mut(),
            now.as_table(),
            &mut orphans,
            &mut (Vec::new(), &mut added),
        );
        // What the serializer writes that the file left to its default
        // (a peer's role, a rate): not added when the file says the same
        // without it.
        let says = |doc: &toml_edit::DocumentMut| {
            Self::unchecked_value_of(&doc.to_string()).ok().as_ref() == Some(value)
        };
        for path in added {
            let mut without = kept.clone();
            if remove_at(without.as_table_mut(), &path) && says(&without) {
                kept = without;
            }
        }
        // The comments before a table taken out (often the last lines of
        // the table above it): before the table that followed it, else
        // at the end of the file.
        for (at, comments) in orphans {
            let next = next_after(kept.as_table(), at);
            if let Some(next) = next.and_then(|next| table_at(kept.as_table_mut(), next)) {
                let was = next
                    .decor()
                    .prefix()
                    .and_then(toml_edit::RawString::as_str)
                    .unwrap_or_default()
                    .to_owned();
                next.decor_mut().set_prefix(format!("{comments}{was}"));
            } else {
                let was = kept.trailing().as_str().unwrap_or_default().to_owned();
                kept.set_trailing(format!("{was}{comments}"));
            }
        }
        Ok(kept.to_string())
    }

    fn checked(file: File) -> Result<Self, String> {
        let listen = file
            .listen
            .iter()
            .map(|addr| {
                addr.parse()
                    .map_err(|err| format!("listen {addr:?}: {err}"))
            })
            .collect::<Result<Vec<Multiaddr>, String>>()?;
        for addr in &listen {
            websocket_listen(addr)?;
            listenable(addr)?;
        }
        tcp_apart(&listen)?;
        let mut peers = BTreeMap::new();
        for (name, peer) in file.peer {
            let peer = PeerFile::checked(&name, peer)?;
            if let Some((other, _)) = peers
                .iter()
                .find(|(_, known): &(_, &Peer)| known.id == peer.id)
            {
                return Err(format!("peer.{name}: the same id as peer.{other}"));
            }
            peers.insert(name, peer);
        }
        let pnet = file
            .pnet
            .as_deref()
            .map(|path| pnet_key(path, &listen))
            .transpose()?;
        // Gossip's topics are named whole: what a node subscribes to (or
        // shares) is a topic, never a pattern, which only `publish` (a
        // peer's, what it may send) takes.
        for (key, topics) in [("subscribe", &file.subscribe), ("share", &file.share)] {
            if let Some(topic) = topics.iter().find(|topic| !is_topic(topic)) {
                return Err(format!(
                    "{key}: {topic:?}: a topic is words joined by dots, each one named \
                     (patterns are for a peer's publish)"
                ));
            }
        }
        Ok(Self {
            listen,
            peers,
            pnet,
            subscribe: file.subscribe,
            share: file.share,
            ca: file.ca.map(CaFile::read).transpose()?,
            files: file
                .files
                .map(FilesFile::read)
                .transpose()?
                .unwrap_or_default(),
            forward: file
                .forward
                .map(ForwardFile::read)
                .transpose()?
                .unwrap_or_default(),
            bootstrap: named("bootstrap", &file.bootstrap)?,
            relays: named("relays", &file.relays)?,
            relay: file.relay,
            mdns: file.mdns,
        })
    }

    /// The configuration at `path`: none when there is no file (the mesh
    /// is off).
    pub fn load(path: &Path) -> Result<Option<Self>, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text)
                .map(Some)
                .map_err(|err| format!("{}: {err}", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("{}: {err}", path.display())),
        }
    }

    /// The peer named `name` (or with peer ID `name`).
    #[must_use]
    pub fn peer(&self, name: &str) -> Option<(&str, &Peer)> {
        self.peers
            .iter()
            .find(|(known, peer)| *known == name || peer.id.to_string() == name)
            .map(|(known, peer)| (known.as_str(), peer))
    }

    /// The name of the peer with `id`.
    #[must_use]
    pub fn name_of(&self, id: &PeerId) -> Option<&str> {
        self.peers
            .iter()
            .find(|(_, peer)| peer.id == *id)
            .map(|(name, _)| name.as_str())
    }
}

/// `~/.config/imux/mesh.toml`, under `$XDG_CONFIG_HOME` when it is set.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    imux_kernel::dirs::config_home().map(|config| config.join("imux/mesh.toml"))
}

/// The mesh's state folder: `$XDG_STATE_HOME/imux/mesh`, else
/// `~/.local/state/imux/mesh`.
#[must_use]
pub fn state_dir() -> Option<PathBuf> {
    imux_kernel::dirs::state_home().map(|state| state.join("imux/mesh"))
}

/// The node's key at `path`, made (Ed25519, mode 0600) when there is
/// none. A key others may read is refused, as ssh refuses one. Only
/// for a key that is the node's own to begin: one that must be there
/// already (a CA's, a file to import) is [`existing_key`]'s.
pub fn key(path: &Path) -> Result<Keypair, String> {
    key_of_kind(path, false)
}

/// The key at `path`, which must be there: never made, so a path
/// mistyped is an error, not a key no one trusts.
pub fn existing_key(path: &Path) -> Result<Keypair, String> {
    let shown = path.display();
    let bytes = std::fs::read(path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => format!("{shown}: no key there"),
        _ => format!("{shown}: {err}"),
    })?;
    refuse_open(path)?;
    Keypair::from_protobuf_encoding(&bytes).map_err(|err| format!("{shown}: {err}"))
}

/// The key at `path`, made when there is none: P-256 when `ecdsa` (as a
/// `YubiKey` holds them), else Ed25519.
pub fn key_of_kind(path: &Path, ecdsa: bool) -> Result<Keypair, String> {
    let shown = path.display();
    match std::fs::read(path) {
        Ok(bytes) => {
            refuse_open(path)?;
            Keypair::from_protobuf_encoding(&bytes).map_err(|err| format!("{shown}: {err}"))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let key = if ecdsa {
                Keypair::generate_ecdsa()
            } else {
                Keypair::generate_ed25519()
            };
            let bytes = key
                .to_protobuf_encoding()
                .map_err(|err| format!("{shown}: {err}"))?;
            // Whole or not at all, never over one there: two making the
            // first key at once (the session's node, `imux mesh id`) both
            // end with the one that got there first.
            if put_new(path, &bytes).map_err(|err| format!("{shown}: {err}"))? {
                Ok(key)
            } else {
                existing_key(path)
            }
        }
        Err(err) => Err(format!("{shown}: {err}")),
    }
}

#[cfg(unix)]
#[expect(clippy::verbose_bit_mask, reason = "permission bits, read as such")]
pub(crate) fn refuse_open(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(path)
        .map_err(|err| format!("{}: {err}", path.display()))?
        .permissions()
        .mode();
    // Group's and others' bits: none.
    if mode & 0o077 == 0 {
        Ok(())
    } else {
        Err(format!(
            "{}: others may read this key (mode {:o}): chmod 600 it",
            path.display(),
            mode & 0o777
        ))
    }
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "the same as on unix")]
pub(crate) fn refuse_open(_: &Path) -> Result<(), String> {
    Ok(())
}

/// Writes a new file only its owner may read.
/// `bytes` put at `path` whole (written beside it, then linked in), mode
/// 0600, only when nothing is there: false when something was, which is
/// left as it is. A reader never sees half a file, and a crash leaves
/// none.
fn put_new(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    use std::io::Write as _;
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(
        ".new-{}-{}",
        std::process::id(),
        rand::random::<u32>()
    ));
    let beside = std::path::PathBuf::from(beside);
    let written = imux_kernel::dirs::private_file(&beside, imux_kernel::dirs::Private::New)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        });
    let linked = written.and_then(|()| std::fs::hard_link(&beside, path));
    let _ = std::fs::remove_file(&beside);
    match linked {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err),
    }
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    imux_kernel::dirs::private_file(path, imux_kernel::dirs::Private::New)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;
    use serde_json::json;

    #[test]
    fn a_change_kept_in_mesh_toml_keeps_its_comments_and_order() {
        let was = "\
# This node: the office's.
listen = [\"/ip4/0.0.0.0/udp/4001/quic-v1\"]   # QUIC for now
# pnet = \"~/.config/imux/mesh/swarm.key\"

# The laptop, Alice's.
[peer.laptop]
id = \"12D3KooWLaptop\"
role = \"viewer\"   # until she needs more
# reads = 100.0

[peer.old]
id = \"12D3KooWOld\"
";
        let mut value = Config::unchecked_value_of(was).unwrap();
        value["peer"]["laptop"]["role"] = json!("operator");
        value["peer"].as_object_mut().unwrap().remove("old");
        value["peer"]["ci"] = json!({ "id": "12D3KooWCi", "role": "operator" });
        let text = Config::toml_over(was, &value).unwrap();
        for kept in [
            "# This node: the office's.",
            "# QUIC for now",
            "# pnet = \"~/.config/imux/mesh/swarm.key\"",
            "# The laptop, Alice's.",
            "# reads = 100.0",
        ] {
            assert!(text.contains(kept), "{kept:?} lost:\n{text}");
        }
        assert!(
            text.contains("role = \"operator\"   # until she needs more"),
            "{text}"
        );
        assert!(!text.contains("12D3KooWOld"), "{text}");
        assert!(
            text.find("[peer.laptop]") < text.find("12D3KooWCi"),
            "{text}"
        );
        // It says what was kept, no more and no less.
        assert_eq!(Config::unchecked_value_of(&text).unwrap(), value);
        // Nothing changed: the file as it was.
        let same = Config::unchecked_value_of(was).unwrap();
        assert_eq!(Config::toml_over(was, &same).unwrap(), was);
        // The last table taken out: the comments before it at the end.
        let mut no_old = Config::unchecked_value_of(was).unwrap();
        no_old["peer"].as_object_mut().unwrap().remove("old");
        let text = Config::toml_over(was, &no_old).unwrap();
        assert!(text.trim_end().ends_with("# reads = 100.0"), "{text}");
        // A value taken out: the comments before it kept, before the next
        // value, else the next table.
        let was = "\
listen = [\"/ip4/0.0.0.0/tcp/4001\"]
# Office network. To go private again:
# pnet = \"~/.config/imux/mesh/swarm.key\"
bootstrap = [\"/ip4/10.0.0.1/tcp/4001\"]
mdns = false

[peer.laptop]
id = \"12D3KooWLaptop\"
";
        for gone in [&["bootstrap"][..], &["bootstrap", "mdns"]] {
            let mut left = Config::unchecked_value_of(was).unwrap();
            for key in gone {
                left.as_object_mut().unwrap().remove(*key);
            }
            let text = Config::toml_over(was, &left).unwrap();
            assert!(!text.contains("bootstrap"), "{text}");
            assert!(
                text.contains("# Office network. To go private again:\n# pnet = "),
                "{text}"
            );
            assert!(text.find("# pnet") < text.find("[peer.laptop]"), "{text}");
            assert_eq!(Config::unchecked_value_of(&text).unwrap(), left);
        }
        // A pattern to subscribe to: refused, saying where.
        let refused = Config::parse("subscribe = [\"browser.*\"]\n").unwrap_err();
        assert!(refused.starts_with("subscribe: "), "{refused}");
        // Not TOML: written afresh.
        assert_eq!(
            Config::toml_over("not = [toml", &same).unwrap(),
            Config::toml_of(&same).unwrap()
        );
    }

    /// `revoke` only when named: a pattern for events bars no one.
    #[test]
    fn a_pattern_lets_a_peer_publish_events_but_never_revoke() {
        let id = Keypair::generate_ed25519().public().to_peer_id();
        let peer = |publish: &[&str]| {
            let config = Config::parse(&format!(
                "[peer.p]\nid = \"{id}\"\nrole = \"viewer\"\npublish = {publish:?}\n"
            ))
            .unwrap();
            config.peer("p").unwrap().1.clone()
        };
        assert!(peer(&["*"]).may_publish("build.done"));
        assert!(!peer(&["*"]).may_publish("revoke"));
        assert!(peer(&["message", "revoke"]).may_publish("revoke"));
    }

    /// Only what the node's transports listen on is taken; a WebSocket's
    /// port is its own.
    #[test]
    fn a_listen_address_the_node_cannot_listen_on_is_refused() {
        for addr in [
            "/ip4/0.0.0.0/udp/4001/quic",
            "/ip4/0.0.0.0/udp/4001",
            "/dns4/example.com/tcp/4001",
            "/ip4/0.0.0.0/tcp/4001/http",
        ] {
            let refused = Config::parse(&format!("listen = [\"{addr}\"]\n"));
            assert!(refused.is_err(), "{addr}");
        }
        assert!(
            Config::parse("listen = [\"/ip4/0.0.0.0/tcp/4001\", \"/ip4/0.0.0.0/tcp/4001/ws\"]\n")
                .is_err()
        );
        assert!(
            Config::parse(
                "listen = [\"/ip4/0.0.0.0/tcp/4001\", \"/ip4/127.0.0.1/tcp/4002/ws\", \
                 \"/ip6/::/udp/4001/quic-v1\"]\n"
            )
            .is_ok()
        );
    }

    #[test]
    fn peers_are_read_and_checked() {
        let one = Keypair::generate_ed25519().public().to_peer_id();
        let config = Config::parse(&format!(
            "listen = [\"/ip4/0.0.0.0/udp/4001/quic-v1\"]\n\
             [peer.laptop]\nid = \"{one}\"\nrole = \"operator\"\n\
             addr = [\"/ip4/10.0.0.2/udp/4001/quic-v1\"]\nrate = 5.0\n"
        ))
        .unwrap();
        let (name, peer) = config.peer("laptop").unwrap();
        assert_eq!(
            (name, peer.role, peer.rate, peer.burst),
            ("laptop", Some(Role::Operator), 5.0, BURST)
        );
        // Its reads five times its rate and burst, unless said.
        assert_eq!((peer.reads, peer.reads_burst), (25.0, BURST * READS));
        assert_eq!(config.peer(&one.to_string()).unwrap().0, "laptop");
        assert_eq!(config.name_of(&one), Some("laptop"));

        // A viewer unless said; nothing unknown, nothing malformed.
        let viewer = Config::parse(&format!("[peer.dash]\nid = \"{one}\"\n")).unwrap();
        assert_eq!(viewer.peers["dash"].role, Some(Role::Viewer));
        let hub = Config::parse(&format!(
            "bootstrap = [\"/ip4/10.0.0.1/udp/4001/quic-v1/p2p/{one}\"]\n[peer.hub]\nid = \"{one}\"\nrole = \"none\"\n"
        ))
        .unwrap();
        assert_eq!((hub.peers["hub"].role, hub.bootstrap[0].0), (None, one));
        assert!(viewer.listen.is_empty(), "listens on nothing unless told");
        for bad in [
            "[peer.x]\nid = \"nope\"\n".to_owned(),
            format!("[peer.x]\nid = \"{one}\"\nrole = \"root\"\n"),
            format!("[peer.x]\nid = \"{one}\"\n[peer.y]\nid = \"{one}\"\n"),
            format!("[peer.x]\nid = \"{one}\"\nrate = 0.0\n"),
            format!("[peer.x]\nid = \"{one}\"\nreads_burst = 0.5\n"),
            format!("[peer.x]\nid = \"{one}\"\nsudo = true\n"),
            "listen = [\"0.0.0.0:4001\"]\n".to_owned(),
            "bootstrap = [\"/ip4/10.0.0.1/udp/4001/quic-v1\"]\n".to_owned(),
        ] {
            assert!(Config::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_key_is_made_once_and_kept_private() {
        let dir = std::env::temp_dir().join(format!("imux-mesh-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("mesh/key");
        let made = key(&path).unwrap();
        assert_eq!(
            key(&path).unwrap().public(),
            made.public(),
            "the same key again"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o600);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(key(&path).unwrap_err().contains("chmod 600"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
